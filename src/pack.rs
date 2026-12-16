use crate::common::*;
use crate::repair::{self, MORE_CULLING, SODIUM};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs, io,
    path::Path,
    time::{Duration, Instant},
};
use zip::ZipArchive;

const ROOTS: &[&str] = &[
    "mods",
    "config",
    "defaultconfigs",
    "kubejs",
    "resourcepacks",
    "journeymap/config",
];
pub const MANIFEST: &str = "config/liwo-linked-mods.json";
const PUBLIC: &str =
    "https://github.com/Leshy152/States-Server-minecraft-Public/releases/download/";
pub fn current(root: &Path) -> Option<Value> {
    ["installed.json", "game/.liwo-installation.json"]
        .iter()
        .find_map(|p| {
            let state = read(&root.join(p)).ok()?;
            validate(&state["release"]).ok()?;
            state["files"].is_object().then_some(state)
        })
}
pub fn validate(r: &Value) -> Result<()> {
    version(r["version"].as_str().context("Версия сборки")?)?;
    ensure!(
        r["minecraft"] == "1.21.1" && r["neoforge"] == "21.1.266",
        "Несовместимая версия Minecraft"
    );
    ensure!(
        r["url"]
            .as_str()
            .is_some_and(|s| s.starts_with(PUBLIC) && s.ends_with("/states-client.zip"))
            && r["sha256"].as_str().is_some_and(|s| s.len() == 64)
            && (1..=2_147_483_648).contains(&r["size"].as_u64().unwrap_or(0)),
        "Неверный манифест сборки"
    );
    ensure!(
        matches!(
            r["layout"].as_str().unwrap_or("pack"),
            "pack" | "legacy" | "linked-legacy"
        ),
        "Неизвестный формат сборки"
    );
    Ok(())
}
pub const MIN_PACK: [u32; 3] = [1, 3, 6];

pub fn trusted(r: &Value) -> Result<()> {
    use base64::{engine::general_purpose::STANDARD, Engine};
    use ed25519_dalek::{Signature, VerifyingKey};
    validate(r)?;
    let ver = r["version"].as_str().context("Версия")?;
    ensure!(version(ver)? >= MIN_PACK && r["url"] == format!("{PUBLIC}client-v{ver}/states-client.zip"), "Устаревшая сборка или неверный адрес");
    let pinned: Value = serde_json::from_str(include_str!("../assets/pack-136.json"))?;
    let mut body = r.clone();
    let supplied = body.as_object_mut().context("Манифест")?.remove("signature");
    let signature = if ver == "1.3.6" {
        let mut reference = pinned;
        let sig = reference.as_object_mut().unwrap().remove("signature").context("Подпись 1.3.6")?;
        ensure!(body == reference, "Содержимое 1.3.6 изменилось");
        supplied.unwrap_or(sig)
    } else {
        supplied.context("Нет подписи сборки LiWo")?
    };
    body.sort_all_objects();
    let key:[u8;32] = STANDARD.decode(include_str!("../assets/launcher-signing.pub").trim())?
        .try_into().ok().context("Ключ сборки")?;
    let sig = Signature::from_slice(&STANDARD.decode(signature.as_str().context("Подпись сборки")?)?)?;
    let message = format!("LiWo pack v1\n{}",serde_json::to_string(&body)?);
    VerifyingKey::from_bytes(&key)?.verify_strict(message.as_bytes(),&sig)?;
    Ok(())
}
fn install_policy(release: &Value, prior: Option<&Value>) -> Result<()> {
    let proposed = version(release["version"].as_str().context("Версия")?)?;
    if let Some(old) = prior {
        let installed = version(old["version"].as_str().context("Версия")?)?;
        ensure!(proposed >= installed, "Откат сборки запрещён");
        if installed == proposed {
            ensure!(old["sha256"] == release["sha256"], "Архив с той же версией изменён");
            if installed == [1,3,5] {
                let pinned:Value = serde_json::from_str(include_str!("../assets/defaults.json"))?;
                ensure!(release == &pinned["bootstrap"], "Неверная копия 1.3.5");
                return Ok(());
            }
        }
    }
    trusted(release)
}
pub fn latest() -> Result<Value> {
    if let Ok((_,release))=crate::updater::published(){ return Ok(release); }
    let v = json_url(&format!("{GITHUB_RELEASES}/latest"))
        .and_then(|release| release_json_asset(&release, "states-update.json"))
        .or_else(|_| json_url(PACK_FEED))?;
    trusted(&v)?;
    Ok(v)
}
fn download_pack(
    url: &str,
    path: &Path,
    size: u64,
    sha: &str,
    mut progress: impl FnMut(u64) -> Result<()>,
) -> Result<()> {
    if path.is_file() && fs::metadata(path)?.len() == size && hash(path)? == sha {
        return Ok(());
    }
    ensure!(url.starts_with(PUBLIC) && url.ends_with("/states-client.zip"),"Адрес сборки");
    mirrored(&format!("{CHANNEL}packs/{sha}.zip"),url,path,size,sha,&mut progress)
}
fn root_for(name: &str) -> Option<&'static str> {
    ROOTS.iter().copied().find(|r| {
        name.strip_prefix(r)
            .is_some_and(|tail| tail.starts_with('/'))
    })
}
fn editable(name: &str) -> bool {
    name == "options.txt"
        || ((name.starts_with("config/")
            || name.starts_with("defaultconfigs/")
            || name.starts_with("journeymap/"))
            && name != MANIFEST)
}
pub fn ensure_plain(path: &Path) -> Result<()> {
    if let Ok(meta) = fs::symlink_metadata(path) {
        ensure!(
            !crate::common::is_link(&meta),
            "Папка или файл ссылается на другое место: {}",
            path.display()
        );
    }
    Ok(())
}
pub fn verify_game(
    root: &Path,
    progress: &mut impl FnMut(&str, f32) -> Result<()>,
) -> Result<bool> {
    let state = current(root).context("Сначала установи сборку LiWo")?;
    verify_profile(root,&state,false,progress)
}
pub fn prepare_launch(root:&Path,progress:&mut impl FnMut(&str,f32)->Result<()>)
    ->Result<(crate::mod_signatures::Catalog,bool)>{
    let state=current(root).context("Сначала установи сборку LiWo")?;
    let catalog=crate::mod_signatures::catalog(&state["release"])?;
    catalog.check_names(root,false)?;
    let excluded=verify_profile(root,&state,true,progress)?;
    Ok((catalog,excluded))
}
fn verify_profile(root:&Path,state:&Value,defer_mod_hash:bool,progress:&mut impl FnMut(&str,f32)->Result<()>)->Result<bool>{
    let game = root.join("game");
    ensure_plain(&game)?;
    let files = state["files"].as_object().unwrap();
    let mut checks=Vec::new();
    for (i, (name, digest)) in files.iter().enumerate() {
        let f = game.join(relative(name)?);
        ensure!(
            root_for(name).is_some() || name == "options.txt",
            "Неверный путь в списке файлов"
        );
        for ancestor in f.ancestors().take_while(|p| *p != game) {
            ensure_plain(ancestor)?;
        }
        if !f.exists()
            && digest
                .as_str()
                .is_some_and(|sha| repair::disabled_optimization(root, name, sha))
        {
            continue;
        }
        let jar=defer_mod_hash && name.starts_with("mods/") && name.to_ascii_lowercase().ends_with(".jar");
        checks.push((f,if editable(name)||jar{None}else{digest.as_str()}));
        if i%64==0 {progress("Проверяю список файлов",0.)?;}
    }
    for (i,batch) in checks.chunks(256).enumerate(){
        progress("Проверяю файлы сборки",(i*256) as f32/checks.len() as f32)?;
        if !parallel_check(batch,|(f,d)|Ok(f.is_file() && d.is_none_or(|sha|hash(f).ok().as_deref()==Some(sha))))? {
            progress("Восстанавливаю файлы сборки",0.)?;
            install(root,&state["release"],None,true,0.,progress)?;
            return Ok(false);
        }
    }
    let excluded = repair::exclude_known_culling_conflict(
        root,
        &game,
        state["files"][MORE_CULLING].as_str(),
        state["files"][SODIUM].as_str(),
    )?;
    if excluded {
        progress(
            "MoreCulling отключён из-за конфликта с Sodium. Резервная копия сохранена",
            0.,
        )?;
    }
    Ok(excluded)
}
pub fn recover(root: &Path) -> Result<()> {
    let journal = root.join("pack-transaction");
    let record = journal.join("journal.json");
    if !record.is_file() {
        return Ok(());
    }
    let state = read(&record)?;
    if let Some(committed) = current(root).filter(|version| version["transaction"] == state["id"]) {
        for record in ["installed.json", "game/.liwo-installation.json"] {
            let path = root.join(record);
            if read(&path).ok().as_ref() != Some(&committed) {
                save(&path, &committed)?;
            }
        }
        fs::remove_dir_all(journal)?;
        return Ok(());
    }
    let game = root.join("game");
    ensure_plain(&game)?;
    let roots = state["roots"]
        .as_object()
        .context("Повреждён журнал установки")?;
    for (name, existed) in roots {
        ensure!(
            ROOTS.contains(&name.as_str()) || name == "options.txt",
            "Недопустимый журнал"
        );
        let dest = game.join(name);
        let old = journal.join("backup").join(name);
        if old.exists() {
            remove(&dest)?;
            fs::rename(old, dest)?;
        } else if existed == &json!(false) {
            remove(&dest)?;
        }
    }
    fs::remove_dir_all(journal)?;
    Ok(())
}
fn remove(path: &Path) -> Result<()> {
    ensure_plain(path)?;
    if path.is_dir() {
        fs::remove_dir_all(path)?;
    } else if path.exists() {
        fs::remove_file(path)?;
    }
    Ok(())
}
pub fn install(
    root: &Path,
    release: &Value,
    local: Option<&Path>,
    keep_config: bool,
    limit: f64,
    progress: &mut impl FnMut(&str, f32) -> Result<()>,
) -> Result<()> {
    validate(release)?;
    let game = root.join("game");
    ensure_plain(&game)?;
    for name in ROOTS {
        let p = game.join(name);
        for a in p.ancestors().take_while(|a| *a != game) {
            ensure_plain(a)?;
        }
    }
    recover(root)?;
    let prior = current(root);
    install_policy(release,prior.as_ref().map(|p| &p["release"]))?;
    let catalog=if release["version"]=="1.3.5"{None}else{Some(crate::mod_signatures::catalog(release)?)};
    if let Some(old)=prior.as_ref().filter(|s|s["release"]["version"]!="1.3.5"){
        crate::mod_signatures::catalog(&old["release"])?.check_names(root,false)?;
    }else if prior.is_none(){
        if let Some(c)=&catalog{c.check_names(root,false)?;}
    }
    install_verified(root,release,local,keep_config,limit,progress,prior,catalog.as_ref())
}
fn install_verified(
    root:&Path, release:&Value, local:Option<&Path>, keep_config:bool,
    limit:f64, progress:&mut impl FnMut(&str,f32)->Result<()>, prior:Option<Value>,
    catalog:Option<&crate::mod_signatures::Catalog>
) -> Result<()> {
    let game=root.join("game");
    let size = release["size"].as_u64().unwrap();
    let sha = release["sha256"].as_str().unwrap();
    ensure!(
        sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()),
        "Неверный SHA-256 сборки"
    );
    let cached = root.join("downloads").join(format!("{sha}.zip"));
    let started = Instant::now();
    let archive_path = match local {
        Some(path) => {
            ensure!(
                fs::metadata(path)?.len() == size && hash(path)? == sha,
                "SHA-256 локального архива не совпал"
            );
            path
        }
        None => {
            let d=&release["delta"];
            let hex_hash=|s:&str|s.len()==64 && s.bytes().all(|c|c.is_ascii_hexdigit());
            if let (Some(from),Some(digest),Some(len))=(d["from"].as_str(),d["sha256"].as_str(),d["size"].as_u64()) {
                if hex_hash(from) && hex_hash(digest) && len>0 && len<size && !cached.exists() &&
                    prior.as_ref().is_some_and(|p|p["release"]["sha256"]==from) {
                    let old=root.join("downloads").join(format!("{from}.zip"));
                    if old.is_file() {
                        ensure_plain(&old)?;
                        let patch=root.join("downloads").join(format!("{digest}.delta"));
                        let mut rate=Rate::default();
                        let mut start=None;
                        let result=mirrored(&format!("{CHANNEL}{digest}.delta"),&format!("{MIRROR}client-v{}/{digest}.delta",release["version"].as_str().unwrap()),&patch,len,digest,|n|{
                            let initial=*start.get_or_insert(n);
                            if limit>0. {
                                let expected=Duration::from_secs_f64(n.saturating_sub(initial) as f64/(limit*1048576.0));
                                std::thread::sleep(expected.saturating_sub(started.elapsed()));
                            }
                            progress(&rate.label("Изменения",n,len),n as f32/len as f32)
                        }).and_then(|_|{
                            progress("Собираю и проверяю ZIP",0.)?;
                            crate::delta::apply(&old,&patch,&cached,size,sha)
                        });
                        if result.is_err(){progress("Нужен полный архив сборки",0.)?;}
                    }
                }
            }
            let started=Instant::now();
            let mut rate=Rate::default();
            let mut offset = None;
            download_pack(release["url"].as_str().unwrap(), &cached, size, sha, |n| {
                let initial = *offset.get_or_insert(n);
                let transferred = n.saturating_sub(initial);
                if limit > 0.0 {
                    let expected =
                        Duration::from_secs_f64(transferred as f64 / (limit * 1024.0 * 1024.0));
                    std::thread::sleep(expected.saturating_sub(started.elapsed()));
                }
                progress(
                    &rate.label("Сборка",n,size),
                    n as f32 / size as f32,
                )
            })?;
            &cached
        }
    };
    let mut zip = ZipArchive::new(fs::File::open(archive_path)?)?;
    ensure!(zip.len() <= 60_000, "В архиве слишком много файлов");
    let legacy = release["layout"] == "legacy" || release["layout"] == "linked-legacy";
    let mut prefixes = BTreeSet::new();
    if legacy {
        for name in zip.file_names() {
            if let Some((p, rest)) = name?.rsplit_once("mods/") {
                if rest.ends_with(".jar") && !rest.contains('/') {
                    prefixes.insert(p.to_owned());
                }
            }
        }
    }
    ensure!(
        !legacy || prefixes.len() == 1,
        "В архиве должна быть одна папка клиентской сборки"
    );
    let prefix = prefixes.first().map(String::as_str).unwrap_or("");
    let staging = tempfile::tempdir_in(root)?;
    let mut seen = std::collections::BTreeSet::new();
    let mut files = BTreeMap::new();
    let mut expanded = 0u64;
    let count = zip.len();
    for index in 0..count {
        let mut item = zip.by_index(index)?;
        let Some(name) = item.name()?.strip_prefix(prefix).map(str::to_owned) else {
            continue;
        };
        if item.is_dir() {
            continue;
        }
        if root_for(&name).is_none() && name != "options.txt" {
            continue;
        }
        let relative = relative(&name)?;
        ensure!(
            item.unix_mode().unwrap_or(0) & 0o170000 != 0o120000,
            "Ссылка в архиве"
        );
        expanded = expanded
            .checked_add(item.size())
            .context("Архив слишком большой")?;
        ensure!(
            expanded < 8 * 1024 * 1024 * 1024 && seen.insert(name.to_ascii_lowercase()),
            "Некорректный архив сборки"
        );
        let output = staging.path().join(&relative);
        fs::create_dir_all(output.parent().unwrap())?;
        io::copy(
            &mut item,
            &mut fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&output)?,
        )?;
        if keep_config && editable(&name) && game.join(&relative).is_file() {
            let local = game.join(&relative);
            for component in local.ancestors().take_while(|p| *p != game) {
                ensure_plain(component)?;
            }
            fs::copy(local, &output)?;
        }
        files.insert(if cfg!(windows){name.to_ascii_lowercase()}else{name.to_string()}, hash(&output)?);
        if index % 20 == 0 {
            progress("Распаковываю сборку", index as f32 / count as f32)?;
        }
    }
    ensure!(
        files.keys().any(|x| x.starts_with("mods/")),
        "Моды отсутствуют в архиве"
    );
    if release["layout"] == "linked-legacy" {
        let manifest = read(&staging.path().join(MANIFEST))?;
        let mods = manifest["mods"].as_array().context("Нет списка модов")?;
        ensure!(
            manifest["schema"] == 1 && (1..=64).contains(&mods.len()),
            "Неверный список модов"
        );
        for item in mods {
            let name = item["name"].as_str().context("Имя мода")?;
            let path = relative(name)?;
            let url = item["url"].as_str().context("URL мода")?;
            let sha = item["sha256"].as_str().context("Хеш мода")?;
            ensure!(
                path.components().count() == 1
                    && name.ends_with(".jar")
                    && url.starts_with("https://cdn.modrinth.com/data/")
                    && url.contains("/versions/")
                    && !url.contains(['?', '#']),
                "Неверный URL мода"
            );
            let target = staging.path().join("mods").join(path);
            let size = item["size"].as_u64().context("Размер мода")?;
            let key = format!("mods/{}", if cfg!(windows){name.to_ascii_lowercase()}else{name.to_string()});
            ensure!(
                seen.insert(key.to_ascii_lowercase()),
                "Мод повторяется в архиве или списке"
            );
            ensure!(
                sha.len() == 64 && sha.bytes().all(|b| b.is_ascii_hexdigit()),
                "Неверный SHA-256 мода"
            );
            let cache = root.join("downloads").join(format!("modrinth-{sha}.jar"));
            #[cfg(unix)] {
                let prior_mod=game.join(&key);
                if !cache.exists() && prior_mod.is_file() && !prior_mod.is_symlink() && hash(&prior_mod).ok().as_deref()==Some(sha) {
                    fs::create_dir_all(cache.parent().unwrap())?;
                    fs::copy(&prior_mod,&cache)?;
                }
            }
            let mut rate=Rate::default();
            download(url, &cache, size, sha, |n| {
                progress(&rate.label("Моды",n,size), n as f32 / size as f32)
            })?;
            fs::copy(cache, &target)?;
            ensure!(hash(&target)?==sha,"Хеш загруженного мода не совпал: {name}");
            files.insert(key, sha.into());
        }
    }
    if let Some(c)=catalog{c.check_install(&files)?;}
    if repair::exclude_known_culling_conflict(
        root,
        staging.path(),
        files.get(MORE_CULLING).map(String::as_str),
        files.get(SODIUM).map(String::as_str),
    )? {
        progress(
            "MoreCulling отключён из-за конфликта с Sodium. Резервная копия сохранена",
            0.,
        )?;
    }
    fs::create_dir_all(&game)?;
    let tx = root.join("pack-transaction");
    let id = uuid::Uuid::new_v4().to_string();
    let mut roots = BTreeMap::new();
    for name in ROOTS.iter().copied().chain(std::iter::once("options.txt")) {
        if staging.path().join(name).exists()
            || prior.as_ref().is_some_and(|p| {
                p["files"]
                    .as_object()
                    .unwrap()
                    .keys()
                    .any(|k| root_for(k) == Some(name))
            })
        {
            let dest = game.join(name);
            if name == "options.txt" && dest.exists() {
                continue;
            }
            roots.insert(name, dest.exists());
        }
    }
    save(&tx.join("journal.json"), &json!({"id":id,"roots":roots}))?;
    let commit = (|| -> Result<()> {
        for (name, existed) in roots {
            let dest = game.join(name);
            if existed {
                let old = tx.join("backup").join(name);
                fs::create_dir_all(old.parent().unwrap())?;
                fs::rename(&dest, old)?;
            }
            let new = staging.path().join(name);
            if new.exists() {
                fs::create_dir_all(dest.parent().unwrap())?;
                fs::rename(new, dest)?;
            }
        }
        let state = json!({"release":release,"files":files,"transaction":id});
        save(&root.join("installed.json"), &state)?;
        Ok(())
    })();
    recover(root)?;
    commit?;
    Ok(())
}

#[test]
fn authenticated_pack_policy() {
    let signed:Value=serde_json::from_str(include_str!("../assets/pack-136.json")).unwrap();
    trusted(&signed).unwrap();
    let mut compat=signed.clone();
    compat.as_object_mut().unwrap().remove("signature");
    trusted(&compat).unwrap();
    for path in ["/sha256","/size","/delta/from","/delta/sha256","/url","/notes","/signature","/layout"] {
        let mut bad=signed.clone();
        *bad.pointer_mut(path).unwrap()=json!("0".repeat(64));
        assert!(trusted(&bad).is_err(),"{path}");
    }
    let mut next=compat.clone();
    next["version"]=json!("1.3.7");
    next["url"]=json!(format!("{PUBLIC}client-v1.3.7/states-client.zip"));
    assert!(trusted(&next).is_err());
    next["signature"]=signed["signature"].clone();
    assert!(trusted(&next).is_err());
    assert!(install_policy(&signed,Some(&next)).is_err());
    let defaults:Value=serde_json::from_str(include_str!("../assets/defaults.json")).unwrap();
    let old=&defaults["bootstrap"];
    assert!(install_policy(old,Some(old)).is_ok());
    assert!(install_policy(old,None).is_err());
    assert!(install_policy(old,Some(&signed)).is_err());
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn known_conflict_stays_disabled_across_verification_and_reinstall() {
        let Some(fixture) = std::env::var_os("LIWO_TEST_CULLING") else {
            return;
        };
        let fixture = Path::new(&fixture);
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let culling = fs::read(fixture.join("startup-recovery").join(MORE_CULLING)).unwrap();
        let sodium = fs::read(fixture.join("game").join(SODIUM)).unwrap();
        let archive = root.join("local-pack.zip");
        let mut zip = zip::ZipWriter::new(fs::File::create(&archive).unwrap());
        for (name, bytes) in [(MORE_CULLING, &culling), (SODIUM, &sodium)] {
            zip.start_file(name, zip::write::SimpleFileOptions::default())
                .unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
        let release = json!({
            "version": "1.3.5",
            "minecraft": "1.21.1",
            "neoforge": "21.1.266",
            "url": format!("{PUBLIC}fixture/states-client.zip"),
            "sha256": hash(&archive).unwrap(),
            "size": archive.metadata().unwrap().len(),
        });
        let mut progress = |_: &str, _: f32| Ok(());
        let game = root.join("game");
        install_verified(root, &release, Some(&archive), false, 0., &mut progress,current(root),None).unwrap();
        let original = current(root).unwrap();
        let culling_hash = original["files"][MORE_CULLING].as_str().unwrap();
        assert!(repair::disabled_optimization(
            root,
            MORE_CULLING,
            culling_hash
        ));
        assert!(!game.join(MORE_CULLING).exists());
        assert!(game.join(SODIUM).is_file());
        assert_eq!(
            read(&game.join(".liwo-installation.json")).unwrap(),
            original
        );
        assert!(!verify_game(root, &mut progress).unwrap());

        // Reproduce the restored JAR on a profile upgraded from a previous LiWo.
        fs::write(game.join(MORE_CULLING), &culling).unwrap();
        assert!(verify_game(root, &mut progress).unwrap());
        assert!(!game.join(MORE_CULLING).exists());
        install_verified(root, &release, Some(&archive), false, 0., &mut progress,current(root),None).unwrap();
        assert!(!game.join(MORE_CULLING).exists());
        assert!(!verify_game(root, &mut progress).unwrap());
        let installed = current(root).unwrap();
        assert_eq!(installed["files"], original["files"]);

        // A restart between writing the two records must restore the mirror.
        save(&game.join(".liwo-installation.json"), &original).unwrap();
        save(
            &root.join("pack-transaction/journal.json"),
            &json!({"id": installed["transaction"]}),
        )
        .unwrap();
        recover(root).unwrap();
        assert_eq!(
            read(&game.join(".liwo-installation.json")).unwrap(),
            installed
        );
    }
}
