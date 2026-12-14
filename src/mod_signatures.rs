//! Trust the publisher's catalog, never a writable installation record.
use crate::{common::{hash,parallel_check},pack,repair};
use anyhow::{ensure,Context,Result};
use base64::{engine::general_purpose::STANDARD,Engine};
use ed25519_dalek::{Signature,VerifyingKey};
use serde_json::{Value,json};
use std::{collections::{BTreeMap,BTreeSet},fs,path::Path,sync::OnceLock};

const PINNED:&str=include_str!("../assets/mods-136.json");
const EXPERIMENT:&str="liwo-performance-0.3.0.jar";
use crate::components::HELPERS;
#[derive(Clone)]
pub struct Catalog(BTreeMap<String,(u64,String)>);

fn key()->Result<VerifyingKey>{
    let raw:[u8;32]=STANDARD.decode(include_str!("../assets/launcher-signing.pub").trim())?
        .try_into().ok().context("Ключ модов")?;
    Ok(VerifyingKey::from_bytes(&raw)?)
}
fn verify(mut val:Value,domain:&str,key:&VerifyingKey)->Result<Value>{
    let encoded=val.as_object_mut().context("Запись модов")?.remove("signature").context("Отсутствует подпись")?;
    let sig=Signature::from_slice(&STANDARD.decode(encoded.as_str().context("Формат подписи")?)?)?;
    val.sort_all_objects();
    key.verify_strict(format!("{domain}\n{}",serde_json::to_string(&val)?).as_bytes(),&sig)
        .context("Неверная подпись LiWo")?;
    Ok(val)
}
fn parse(input:Value,release:&Value)->Result<Catalog>{
    let k=key()?;
    let doc=verify(input,"LiWo catalog v1",&k)?;
    ensure!(doc["schema"]==1 && doc["archive"]==release["sha256"] && doc["version"]==release["version"],"Список модов от другой сборки");
    let entries=doc["entries"].as_object().context("Нет списка модов")?;
    ensure!((1..=1500).contains(&entries.len()),"Размер списка модов");
    let mut mods=BTreeMap::new();
    let mut seen=BTreeSet::new();
    for (name,item) in entries {
        ensure!(name.to_ascii_lowercase().ends_with(".jar") && !name.contains(['/', '\\', ':']) &&
            !name.chars().any(char::is_control) && seen.insert(name.to_ascii_lowercase()) &&
            !HELPERS.iter().any(|(n,..)|name.eq_ignore_ascii_case(n)),"Недопустимое имя мода {name}");
        let mut record=item.clone();
        let obj=record.as_object_mut().context("Формат записи")?;
        ensure!(obj.len()==4 && ["sha256","size","source","signature"].iter().all(|s|obj.contains_key(*s)),"Неверные поля мода");
        record["archive"]=doc["archive"].clone();
        record["version"]=doc["version"].clone();
        record["name"]=json!(name);
        verify(record,"LiWo mod v1",&k).with_context(||format!("Подпись мода {name}"))?;
        let digest=item["sha256"].as_str().context("SHA-256")?;
        let size=item["size"].as_u64().context("Размер мода")?;
        ensure!(digest.len()==64 && digest.bytes().all(|b|b.is_ascii_hexdigit()) && size>0 &&
            matches!(item["source"].as_str(),Some("archive"|"modrinth")),"Неверная запись {name}");
        mods.insert(normalize(name),(size,digest.into()));
    }
    Ok(Catalog(mods))
}
fn normalize(name:&str)->String{
    if cfg!(windows){name.to_ascii_lowercase()}else{name.to_owned()}
}
pub fn catalog(release:&Value)->Result<Catalog>{
    pack::trusted(release).context("Проверьте версию и подпись сборки через LiWoUpdater")?;
    if release["version"]=="1.3.6" {
        static CACHE:OnceLock<Catalog>=OnceLock::new();
        if let Some(c)=CACHE.get(){return Ok(c.clone())}
        let c=parse(serde_json::from_str(PINNED)?,release)?;
        let _=CACHE.set(c.clone());
        Ok(c)
    }else{
        parse(release["mod_index"].clone(),release)
    }
}
impl Catalog{
    pub fn check_install(&self,files:&BTreeMap<String,String>)->Result<()>{
        let mut count=0;
        for (path,digest) in files {
            if let Some(name)=path.strip_prefix("mods/").filter(|n|n.to_ascii_lowercase().ends_with(".jar")){
                ensure!(self.0.get(&normalize(name)).is_some_and(|(_,sha)|sha==digest),"Мод не соответствует подписанному списку: {name}");
                count+=1;
            }
        }
        ensure!(count==self.0.len(),"В сборке отсутствуют подписанные моды");
        Ok(())
    }
    // Before repair or quarantine, reject user files without moving or deleting them.
    pub fn check_names(&self,root:&Path,performance:bool)->Result<()>{
        let game=root.join("game");
        pack::ensure_plain(&game)?;
        let mods=game.join("mods");
        pack::ensure_plain(&mods)?;
        if !mods.try_exists()? {return Ok(())}
        let mut stack=vec![mods.clone()];
        while let Some(dir)=stack.pop(){
            for entry in fs::read_dir(&dir)?{
                let path=entry?.path();
                pack::ensure_plain(&path)?;
                if path.is_dir(){stack.push(path);continue}
                if !path.file_name().is_some_and(|x|x.to_string_lossy().to_ascii_lowercase().ends_with(".jar")){continue}
                let name=path.file_name().and_then(|s|s.to_str()).context("Недопустимое имя JAR")?;
                ensure!(path.is_file(),"Недопустимый файл {name}");
                if dir==mods {
                    if self.0.contains_key(&normalize(name)){continue}
                    if let Some((n,_,len,sha))=HELPERS.iter().find(|(n,..)|*n==normalize(name)){
                        ensure!((*n!=EXPERIMENT || performance) && path.metadata()?.len()==*len as u64 &&
                            hash(&path)?==*sha,"Обнаружен неподтверждённый мод {name}. Переместите его из папки mods.");
                        continue
                    }
                }
                anyhow::bail!("Запуск остановлен. Сторонний мод «{}» отсутствует в подписанной сборке LiWo. Переместите его из папки mods и повторите запуск.",path.strip_prefix(&mods)?.display());
            }
        }
        Ok(())
    }
    pub fn check_launch(&self,root:&Path,performance:bool)->Result<()>{
        self.check_names(root,performance)?;
        let dir=root.join("game/mods");
        let items:Vec<_>=self.0.iter().collect();
        parallel_check(&items,|(name,(size,digest))|{
            let path=dir.join(name);
            if !path.try_exists()? && repair::disabled_optimization(root,&format!("mods/{name}"),digest){return Ok(true)}
            pack::ensure_plain(&path)?;
            ensure!(path.is_file() && path.metadata()?.len()==*size && hash(&path)?==*digest,
                "Проверка подписи не пройдена для «{name}». Восстановите официальную сборку LiWo.");
            Ok(true)
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn signed_catalog_is_bound_to_archive_and_version() {
        let mut release:Value=serde_json::from_str(include_str!("../assets/pack-136.json")).unwrap();
        let mut doc:Value=serde_json::from_str(PINNED).unwrap();
        assert_eq!(parse(doc.clone(),&release).unwrap().0.len(),316);
        let original=release.clone();
        release["version"]=json!("1.3.7");
        assert!(parse(doc.clone(),&release).is_err());
        release=original.clone();
        release["sha256"]=json!("0".repeat(64));
        assert!(parse(doc.clone(),&release).is_err());
        doc["entries"].as_object_mut().unwrap().values_mut().next().unwrap()["size"]=json!(1);
        assert!(parse(doc,&original).is_err());
    }
}

