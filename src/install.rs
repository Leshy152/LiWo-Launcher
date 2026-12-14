use crate::common::*;
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use sha1::{Digest, Sha1};
use std::{
    collections::BTreeMap,
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::Duration,
};
use zip::ZipArchive;

const JAVA_FEED:&str="https://launchermeta.mojang.com/v1/products/java-runtime/2ec0cc96c44e5a76b9c8b7c39df7210883d12871/all.json";
const INSTALLER:&str="https://maven.neoforged.net/releases/net/neoforged/neoforge/21.1.266/neoforge-21.1.266-installer.jar";
const INSTALLER_HASH: &str = "4f312ec39ff935c661f4053ef398056a8f946057b04be1c1eebf0518a18b2ba2";
fn artifact(client: &reqwest::blocking::Client, source: &Value, target: &Path) -> Result<()> {
    artifact_bytes(client,source,target).map(|_|())
}
fn artifact_bytes(client: &reqwest::blocking::Client, source: &Value, target: &Path) -> Result<u64> {
    let sha = source["sha1"].as_str().context("SHA-1 файла")?;
    let size = source["size"].as_u64().context("Размер файла")?;
    let url = source["url"].as_str().context("Ссылка на файл")?;
    ensure!(
        size <= 128 * 1024 * 1024 && sha.len() == 40 && sha.bytes().all(|c|c.is_ascii_hexdigit()) && url.starts_with("https://"),
        "Неверные данные о файле установки"
    );
    if let Ok(mut file) = fs::File::open(target) {
        if file.metadata()?.len() == size {
            let mut digest = Sha1::new();
            std::io::copy(&mut file, &mut digest)?;
            if hex::encode(digest.finalize()) == sha {
                return Ok(0);
            }
        }
    }
    let dir = target.parent().context("Папка файла")?;
    fs::create_dir_all(dir)?;
    if size>=1024*1024 {
        let partial=target.with_file_name(format!("{}.{}.part",target.file_name().unwrap().to_string_lossy(),sha));
        crate::pack::ensure_plain(&partial)?;
        for _ in 0..3 {
            let mut have=partial.metadata().map_or(0,|m|m.len());
            if have<size {
                let _net=crate::session::resource_transfer();
                let mut request=client.get(url).timeout(Duration::from_secs(80));
                if have>0 {request=request.header("Range",format!("bytes={have}-"));}
                let Ok(mut response)=request.send().and_then(|r|r.error_for_status()) else {continue;};
                if response.status()==reqwest::StatusCode::OK {have=0;} else {
                    ensure!(response.status()==reqwest::StatusCode::PARTIAL_CONTENT && response.headers().get("Content-Range").and_then(|h|h.to_str().ok())==Some(format!("bytes {have}-{}/{size}",size-1).as_str()),"Диапазон файла");
                }
                let mut file=fs::OpenOptions::new().create(true).write(true).truncate(have==0).append(have!=0).open(&partial)?;
                if std::io::copy(&mut response.by_ref().take(size-have),&mut file).is_err(){continue;}
                if file.metadata()?.len()<size {continue;}
            }
            let mut digest=Sha1::new();
            std::io::copy(&mut fs::File::open(&partial)?,&mut digest)?;
            if partial.metadata()?.len()==size && hex::encode(digest.finalize())==sha {
                fs::rename(&partial,target)?;
                return Ok(size.saturating_sub(have));
            }
            fs::remove_file(&partial)?;
        }
        anyhow::bail!("Не удалось получить или проверить файл {}",target.display());
    }
    let attempt = || -> Result<()> {
        let _net=crate::session::resource_transfer();
        let mut response = client
            .get(url)
            .timeout(Duration::from_secs(80))
            .send()?
            .error_for_status()?;
        let mut payload = tempfile::NamedTempFile::new_in(dir)?;
        let mut count = 0;
        let mut digest = Sha1::new();
        let mut buffer = [0; 65536];
        loop {
            let n = response.read(&mut buffer)?;
            if n == 0 {
                break;
            }
            count += n as u64;
            ensure!(count <= size, "Файл превышает размер");
            digest.update(&buffer[..n]);
            payload.write_all(&buffer[..n])?;
        }
        ensure!(
            count == size && hex::encode(digest.finalize()) == sha,
            "Контрольная сумма файла не совпала"
        );
        payload.persist(target)?;
        Ok(())
    };
    let mut result = attempt();
    for delay in [1, 3] {
        if result.is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_secs(delay));
        result = attempt();
    }
    result.map(|_|size).with_context(|| {
        format!(
            "Не удалось получить {}",
            target.file_name().unwrap_or_default().to_string_lossy()
        )
    })
}
fn artifacts(
    files: Vec<(PathBuf, Value)>,
    label: &str,
    progress: &mut impl FnMut(&str, f32) -> Result<()>,
) -> Result<()> {
    let total = files.len();
    if total == 0 {
        return Ok(());
    }
    let next = AtomicUsize::new(0);
    let client = client()?;
    std::thread::scope(|scope| {
        let (done, finished) = mpsc::channel();
        for _ in 0..total.min(8) {
            let next = &next;
            let files = &files;
            let done = done.clone();
            let client = &client;
            scope.spawn(move || loop {
                let Some((path, meta)) = files.get(next.fetch_add(1, Ordering::Relaxed)) else {
                    break;
                };
                if done.send(artifact_bytes(client, meta, path).map(|n|(n,meta["size"].as_u64().unwrap()))).is_err() {
                    break;
                }
            });
        }
        drop(done);
        let mut rate=Rate::default();
        let mut transferred=0;
        let mut left=files.iter().map(|(_,m)|m["size"].as_u64().unwrap_or(0)).sum::<u64>();
        rate.label(label,0,left);
        for (i, result) in finished.into_iter().enumerate() {
            if let Err(e) = result.and_then(|(n,size)|{
                transferred+=n;
                left=left.saturating_sub(size);
                progress(&rate.label(label,transferred,transferred+left),(i+1) as f32/total as f32)
            }) {
                next.store(total, Ordering::Relaxed);
                return Err(e);
            }
        }
        Ok(())
    })
}
pub fn java(base: &Path, progress: &mut impl FnMut(&str, f32) -> Result<()>) -> Result<PathBuf> {
    let r = json_url(JAVA_FEED)?;
    let m = &r[jvm_platform()]["java-runtime-delta"][0]["manifest"];
    let dest = base.join("runtime/java-runtime-delta").join(jvm_platform()).join("java-runtime-delta");
    let index = base.join("runtime/liwo-java-manifest.json");
    artifact(&client()?, m, &index)?;
    let entries = read(&index)?;
    let mut downloads = Vec::new();
    for (name, record) in entries["files"]
        .as_object()
        .context("Неверные файлы Java")?
    {
        let dest = dest.join(relative(name)?);
        match record["type"].as_str() {
            Some("directory") => fs::create_dir_all(dest)?,
            Some("file") => downloads.push((dest, record["downloads"]["raw"].clone())),
            #[cfg(unix)] Some("link") => {},
            _ => anyhow::bail!("Тип записи Java не поддерживается"),
        }
    }
    artifacts(downloads, "Java 21", progress)?;
    #[cfg(unix)] crate::paths::finish_runtime(&dest,&entries)?;
    let exe=mc_launcher_core::runtime::get_executable_path("java-runtime-delta",base).context("Java 21 не найдена")?;
    ensure!(exe.is_file(), "Java 21 не установилась");
    Ok(exe)
}
pub fn vanilla_assets(
    base: &Path,
    version: &mc_launcher_core::core::version::VersionJson,
    progress: &mut impl FnMut(&str, f32) -> Result<()>,
) -> Result<()> {
    let raw = serde_json::to_value(version)?;
    let index = &raw["assetIndex"];
    let id = index["id"].as_str().context("Версия ресурсов Minecraft")?;
    ensure!(
        id.bytes().all(|c| c.is_ascii_digit()),
        "Недействительная версия ресурсов"
    );
    let file = base.join("assets/indexes").join(format!("{id}.json"));
    artifact(&client()?, index, &file)?;
    let manifest = read(&file)?;
    let entries = manifest["objects"]
        .as_object()
        .context("Индекс ресурсов Minecraft")?;
    let mut files = BTreeMap::new();
    for item in entries.values() {
        let sha = item["hash"].as_str().context("SHA-1 ресурса")?;
        ensure!(
            sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit()),
            "Неверный SHA-1 ресурса"
        );
        let name = format!("{}/{sha}", &sha[..2]);
        let dest = base.join("assets/objects").join(&name);
        files.insert(dest,serde_json::json!({"sha1":sha,"size":item["size"],"url":format!("https://resources.download.minecraft.net/{name}")}));
    }
    artifacts(
        files.into_iter().collect(),
        "Ресурсы",
        progress,
    )
}
pub fn neoforge(
    base: &Path,
    progress: &mut impl FnMut(&str, f32) -> Result<()>,
) -> Result<(PathBuf, PathBuf)> {
    let setup = base.join("setup");
    let installer = setup.join("build/libs/neoforge-21.1.266-installer.jar");
    let client = client()?;
    if hash(&installer).ok().as_deref() != Some(INSTALLER_HASH) {
        let _net=crate::session::resource_transfer();
        let mut data = Vec::new();
        client
            .get(INSTALLER)
            .timeout(Duration::from_secs(80))
            .send()?
            .error_for_status()?
            .take(32 * 1024 * 1024)
            .read_to_end(&mut data)?;
        ensure!(
            hex::encode(sha2::Sha256::digest(&data)) == INSTALLER_HASH,
            "SHA-256 установщика NeoForge не совпала"
        );
        write(&installer, &data)?;
    }
    let mc = read(&base.join("versions/1.21.1/1.21.1.json"))?;
    artifact(
        &client,
        &mc["downloads"]["client_mappings"],
        &setup.join("src/main/resources/maven/minecraft/1.21.1/client_mappings.txt"),
    )?;
    let mut archive = ZipArchive::new(fs::File::open(&installer)?)?;
    let mut jars = BTreeMap::<PathBuf, Value>::new();
    for path in ["install_profile.json", "version.json"] {
        let v: Value = serde_json::from_reader(archive.by_name(path)?.take(4 * 1024 * 1024))?;
        for lib in v["libraries"]
            .as_array()
            .context("Список библиотек NeoForge")?
        {
            let entry = &lib["downloads"]["artifact"];
            let path = base.join("libraries").join(relative(
                entry["path"]
                    .as_str()
                    .context("Путь к библиотеке NeoForge")?,
            )?);
            if let Some(old) = jars.get(&path) {
                ensure!(
                    old["sha1"] == entry["sha1"],
                    "Разные хеши библиотеки NeoForge"
                );
            }
            jars.insert(path, entry.clone());
        }
    }
    artifacts(
        jars.into_iter().collect(),
        "NeoForge",
        progress,
    )?;
    let profiles = base.join("launcher_profiles.json");
    if !profiles.exists() {
        save(&profiles, &serde_json::json!({"profiles":{}}))?;
    }
    Ok((installer, setup))
}

const GENERATED: &[&str] = &[
    "libraries/net/minecraft/client/1.21.1-20240808.144430/client-1.21.1-20240808.144430-srg.jar",
    "libraries/net/minecraft/client/1.21.1-20240808.144430/client-1.21.1-20240808.144430-extra.jar",
];

pub fn record_generated(base: &Path) -> Result<()> {
    let files = GENERATED
        .iter()
        .map(|p| Ok((*p, hash(&base.join(p))?)))
        .collect::<Result<BTreeMap<_, _>>>()?;
    save(
        &base.join("liwo-neo-generated.json"),
        &serde_json::to_value(files)?,
    )
}

pub fn verify_runtime(base: &Path, version: &str) -> Result<bool> {
    use mc_launcher_core::{
        install::{
            assets::{asset_index_path, plan_asset_object_downloads_from_index},
            vanilla::plan_vanilla_downloads,
        },
        launcher::Launcher,
        net::download::{should_skip_existing, Checksum, DownloadTask},
    };
    let manifest = read(&base.join("runtime/liwo-java-manifest.json"))?;
    let java = base.join("runtime/java-runtime-delta").join(jvm_platform()).join("java-runtime-delta");
    let files = manifest["files"].as_object().context("Файлы Java 21")?;
    let entries=files.iter().collect::<Vec<_>>();
    if !parallel_check(&entries,|&(path,item)| {
        if item["type"] != "file" {return Ok(true);}
        let target = java.join(relative(path)?);
        let raw = &item["downloads"]["raw"];
        let Some(expected) = raw["sha1"].as_str() else {
            return Ok(false);
        };
        if fs::metadata(&target).ok().map(|m| m.len()) != raw["size"].as_u64() {
            return Ok(false);
        }
        let mut digest = Sha1::new();
        std::io::copy(&mut fs::File::open(target)?, &mut digest)?;
        if hex::encode(digest.finalize()) != expected {
            return Ok(false);
        }
        Ok(true)
    })? {return Ok(false);}
    let generated = read(&base.join("liwo-neo-generated.json"))?;
    for &path in GENERATED {
        if generated[path].as_str() != Some(&hash(&base.join(path))?) {
            return Ok(false);
        }
    }
    let metadata = Launcher::new(base).load_version(version)?;
    let verify = |task: &DownloadTask| -> Result<bool> {
        match &task.checksum {
            Some(Checksum::Sha256(sum)) => {
                Ok(hash(&task.destination).is_ok_and(|actual| actual == *sum))
            }
            _ => Ok(should_skip_existing(task)?),
        }
    };
    if !parallel_check(&plan_vanilla_downloads(&metadata,base)?.tasks,&verify)? {return Ok(false);}
    if let Some(asset)=&metadata.asset_index {
        let path=asset_index_path(base,&asset.id);
        let bytes=fs::read(path)?;
        let key=hex::encode(sha2::Sha256::digest(&bytes));
        let index=serde_json::from_slice(&bytes)?;
        let plan=plan_asset_object_downloads_from_index(&index,base);
        let cache=base.join("liwo-assets-verified.json");
        let old=read(&cache).unwrap_or_default();
        let same=old["index"]==key;
        let stamps=std::sync::Mutex::new(BTreeMap::new());
        if !parallel_check(&plan.tasks,|task|{
            let p=&task.destination;
            let name=p.file_name().and_then(|n|n.to_str()).context("Ресурс Minecraft")?;
            let stamp=asset_stamp(p);
            if !(same && stamp.is_some() && old["objects"][name]==stamp.as_ref().unwrap().as_str()) && !verify(task)? {return Ok(false);}
            if let Some(v)=stamp {stamps.lock().unwrap().insert(name.to_string(),v);}
            Ok(true)
        })? {return Ok(false);}
        let new=serde_json::json!({"index":key,"objects":stamps.into_inner().unwrap()});
        if new!=old {let _=save(&cache,&new);}
    }
    Ok(true)
}

#[cfg(unix)] fn asset_stamp(p:&Path)->Option<String>{use std::os::unix::fs::MetadataExt;let m=fs::symlink_metadata(p).ok()?; if !m.is_file(){return None;}Some(format!("{}:{}:{}:{}",m.ino(),m.len(),m.mtime(),m.mtime_nsec()))}
#[cfg(windows)] fn asset_stamp(p:&Path)->Option<String>{
    use std::os::windows::fs::MetadataExt;
    let m=fs::symlink_metadata(p).ok()?;
    if !m.is_file() || m.file_attributes()&0x400!=0 {return None;}
    Some(format!("{}:{}:{}",m.len(),m.creation_time(),m.last_write_time()))
}
#[test]
fn asset_changed(){
    let tmp=tempfile::tempdir().unwrap();
    let p=tmp.path().join("resource");
    fs::write(&p,"one").unwrap();
    let before=asset_stamp(&p);
    assert!(before.is_some());
    fs::write(&p,"changed").unwrap();
    assert_ne!(before,asset_stamp(&p));
}


#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn verifies_runtime_and_detects_damage() {
        let Some(path) = std::env::var_os("LIWO_TEST_INTEGRITY") else {
            return;
        };
        let base = PathBuf::from(path).join("base");
        record_generated(&base).unwrap();
        for _ in 0..2 {
            let at=std::time::Instant::now();
            assert!(verify_runtime(&base,"neoforge-21.1.266").unwrap());
            eprintln!("Verified runtime in {:?}",at.elapsed());
        }
        let generated = base.join(GENERATED[1]);
        let backup = generated.with_extension("test-held");
        assert!(!backup.exists());
        fs::rename(&generated, &backup).unwrap();
        let detected = !verify_runtime(&base, "neoforge-21.1.266").unwrap_or(false);
        fs::rename(backup, generated).unwrap();
        assert!(detected, "Недостающий файл NeoForge должен быть выявлен");
    }
}

fn jvm_platform()->&'static str{match (std::env::consts::OS,std::env::consts::ARCH){("macos","aarch64")=>"mac-os-arm64",("macos",_)=>"mac-os",("linux","x86_64")=>"linux",("windows","x86_64")=>"windows-x64",_=>"unsupported"}}
