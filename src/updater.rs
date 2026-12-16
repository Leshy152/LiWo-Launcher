use crate::common::*;
use anyhow::{ensure, Context, Result};
use base64::{engine::general_purpose::STANDARD, Engine};
use ed25519_dalek::{Signature, VerifyingKey};
use serde_json::Value;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
};

fn canonical(value: &Value) -> Result<String> {
    // The Rust channel signs sorted, compact UTF-8 JSON. The Python channel used ASCII escapes.
    let sorted: std::collections::BTreeMap<&String, &Value> =
        value.as_object().context("Манифест")?.iter().collect();
    Ok(serde_json::to_string(&sorted)?)
}
pub fn verify(mut record: Value) -> Result<Value> {
    let raw: [u8; 32] = STANDARD
        .decode(include_str!("../assets/launcher-signing.pub").trim())?
        .try_into()
        .ok()
        .context("Открытый ключ")?;
    verify_using(&mut record, &VerifyingKey::from_bytes(&raw)?)?;
    Ok(record)
}
pub(crate) fn verify_using(record: &mut Value, key: &VerifyingKey) -> Result<()> {
    let obj = record.as_object_mut().context("Формат манифеста")?;
    ensure!(
        obj.len() == 8
            && [
                "schema",
                "kind",
                "version",
                "size",
                "url",
                "sha256",
                "notes",
                "signature"
            ]
            .iter()
            .all(|k| obj.contains_key(*k)),
        "Поля манифеста"
    );
    let sig = obj.remove("signature").unwrap();
    let signature = Signature::from_slice(&STANDARD.decode(sig.as_str().context("Подпись")?)?)?;
    key.verify_strict(canonical(record)?.as_bytes(), &signature)?;
    let ver = record["version"].as_str().context("Версия")?;
    ensure!(version(ver)? >= [1,4,50], "Выпуск старше нового канала LiWo");
    ensure!(
        record["schema"] == 1
            && record["kind"] == "liwo-rust-exe"
            && record["url"] == format!("{CHANNEL}LiWo-Rust-{ver}.exe")
            && (65536..=180 * 1024 * 1024).contains(&record["size"].as_u64().unwrap_or(0))
            && record["sha256"]
                .as_str()
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())),
        "Неверный выпуск"
    );
    record["signature"] = sig;
    Ok(())
}
fn target(root: &Path, m: &Value) -> PathBuf {
    root.join("rust-rebuilt-updates")
        .join(m["version"].as_str().unwrap())
        .join("LiWo.exe")
}

// Applies to incoming offers only. Local recovery after a failed launch stays available.
pub(crate) fn accept_offer(root: &Path, offer: &Value) -> Result<()> {
    accept_using(root, offer, verify)
}
fn accept_using(root: &Path, offer: &Value, validate: impl Fn(Value) -> Result<Value>) -> Result<()> {
    let offer = validate(offer.clone())?;
    let next = version(offer["version"].as_str().context("Версия выпуска")?)?;
    ensure!(next >= version(VERSION)?, "Предложена устаревшая версия LiWo");
    let dir = root.join("rust-rebuilt-updates");
    crate::pack::ensure_plain(&dir)?;
    fs::create_dir_all(&dir)?;
    let lock_path = dir.join("offer.lock");
    crate::pack::ensure_plain(&lock_path)?;
    let lock = fs::OpenOptions::new().read(true).write(true).create(true).truncate(false).open(lock_path)?;
    fs2::FileExt::lock_exclusive(&lock)?;
    let stamp = dir.join("highest-signed.json");
    let mut known = false;
    for path in [&stamp, &dir.join("active.json")] {
        crate::pack::ensure_plain(path)?;
        if !path.try_exists()? { continue; }
        let old = validate(read(path)?)?;
        let prior = version(old["version"].as_str().context("Сохранённая версия")?)?;
        ensure!(next >= prior, "Получен более старый выпуск LiWo. Проверьте канал обновлений.");
        if next == prior {
            ensure!(old["sha256"] == offer["sha256"], "Контрольная сумма той же версии изменилась");
            known |= path == &stamp;
        }
    }
    if !known { save(&stamp, &offer)?; }
    Ok(())
}
pub fn published() -> Result<(Value,Value)> {
    let http = client()?;
    let fetch = |url: &str, seconds| {
        json_with_timeout(http.get(url).header("Cache-Control", "no-cache"), seconds)
            .and_then(validate_publication)
    };
    let primary = "https://glg-studio.com/liwo-status.php?releases=1";
    fetch(primary, 8)
        .or_else(|_| fetch("https://raw.githubusercontent.com/Leshy152/States-Server-minecraft-Public/main/mirror/published.json", 8))
        .or_else(|_| fetch(primary, 18))
}
pub fn validate_publication(mut v:Value) -> Result<(Value,Value)> {
    let launcher=verify(v["launcher"].take())?;
    let pack=v["pack"].take();
    crate::pack::trusted(&pack)?;
    ensure!(pack["url"]==format!("https://github.com/Leshy152/States-Server-minecraft-Public/releases/download/client-v{}/states-client.zip",pack["version"].as_str().unwrap()),"Адрес сборки");
    Ok((launcher,pack))
}
pub fn latest_manifest() -> Result<Value> {
    let url = format!("{CHANNEL}states-rust.json");
    let mut retries = 2;
    loop {
        match json_url(&url) {
            Ok(manifest) => return verify(manifest),
            Err(error) => {
                let transient = error.downcast_ref::<reqwest::Error>().is_some_and(|e|
                    e.is_timeout() || e.is_connect() || e.status().is_some_and(|s| s.is_server_error()));
                if retries == 0 || !transient { return published().map(|(launcher,_)|launcher).map_err(|_|error); }
                retries -= 1;
                std::thread::sleep(std::time::Duration::from_millis(450));
            }
        }
    }
}

pub fn check(root: &Path) -> Result<Option<Value>> {
    pending(root,latest_manifest()?)
}
pub fn pending(root:&Path, manifest:Value)->Result<Option<Value>> {
    if version(manifest["version"].as_str().context("Версия LiWo")?)? <= version(VERSION)?
        || target(root, &manifest).with_extension("failed").exists()
    {
        return Ok(None);
    }
    accept_offer(root, &manifest)?;
    Ok(Some(manifest))
}
pub(crate) fn fetch_launcher(
    dest: &Path,
    manifest: &Value,
    progress: &mut dyn FnMut(&str, f32) -> Result<()>,
) -> Result<()> {
    let size = manifest["size"].as_u64().unwrap();
    let mut rate=Rate::default();
    progress("Скачиваю обновление лаунчера", 0.)?;
    let v=manifest["version"].as_str().unwrap();
    mirrored(
        manifest["url"].as_str().unwrap(),
        &format!("{MIRROR}liwo-v{v}/LiWo-Rust-{v}.exe"),
        dest,
        size,
        manifest["sha256"].as_str().unwrap(),
        |count| progress(&rate.label("LiWo",count,size), count as f32 / size as f32),
    )
}
pub fn stage(
    root: &Path,
    manifest: &Value,
    progress: &mut dyn FnMut(&str, f32) -> Result<()>,
) -> Result<()> {
    let manifest = verify(manifest.clone())?;
    accept_offer(root, &manifest)?;
    let dest = target(root, &manifest);
    fetch_launcher(&dest, &manifest, progress)?;
    save(&root.join("rust-rebuilt-updates/pending.json"), &manifest)
}

pub fn reinstall(
    root: &Path,
    progress: &mut dyn FnMut(&str, f32) -> Result<()>,
) -> Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let directory = root
        .join("launcher-reinstall")
        .join(uuid::Uuid::new_v4().to_string());
    if crate::preview_binary(&exe) {
        progress("Восстанавливаю файлы LiWo Preview", 0.)?;
        let output = directory.join("LiWo-Preview.exe");
        let original = hash(&exe)?;
        write(&output, &fs::read(&exe)?)?;
        ensure!(
            hash(&output)? == original,
            "Контрольная сумма копии LiWo не совпала"
        );
        return Ok(output);
    }
    let manifest = latest_manifest()?;
    accept_offer(root, &manifest)?;
    ensure!(
        version(manifest["version"].as_str().unwrap())? >= version(VERSION)?,
        "На канале нет подписанного выпуска этой или более новой версии"
    );
    let output = directory.join("LiWo.exe");
    fetch_launcher(&output, &manifest, progress)?;
    Ok(output)
}
pub fn redirect(root: &Path) -> Result<bool> {
    redirect_using(root, verify)
}

fn redirect_using(root: &Path, check: impl Fn(Value) -> Result<Value>) -> Result<bool> {
    let state = root.join("rust-rebuilt-updates");
    fs::create_dir_all(&state)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .read(true)
        .open(state.join("activation.lock"))?;
    fs2::FileExt::lock_exclusive(&lock)?;
    let mut problem = None;
    for name in ["pending.json", "active.json"] {
        let record = state.join(name);
        if !record.is_file() {
            continue;
        }
        let m = match read(&record).and_then(&check) {
            Ok(record) => record,
            Err(err) => {
                problem = Some(err);
                continue;
            }
        };
        let v = m["version"].as_str().unwrap();
        if version(v)? <= version(VERSION)? {
            continue;
        }
        if name == "pending.json" {
            if let Err(err) = accept_using(root, &m, &check) {
                problem = Some(err);
                continue;
            }
        }
        let exe = target(root, &m);
        if exe.with_extension("failed").exists() {
            continue;
        }
        if !hash(&exe).is_ok_and(|sha| sha == m["sha256"].as_str().unwrap()) {
            problem = Some(anyhow::anyhow!("Контрольная сумма обновления изменилась"));
            continue;
        }
        let ready = state.join(format!("{}.ready", uuid::Uuid::new_v4()));
        let spawned = Command::new(&exe)
            .arg("--profile")
            .arg(root)
            .arg("--ready")
            .arg(&ready)
            .spawn();
        let mut child = match spawned {
            Ok(child) => child,
            Err(err) => {
                problem = Some(anyhow::Error::from(err));
                write(&exe.with_extension("failed"), b"spawn")?;
                continue;
            }
        };
        let until = std::time::Instant::now() + std::time::Duration::from_secs(35);
        while std::time::Instant::now() < until && !ready.is_file() && child.try_wait()?.is_none() {
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
        if ready.is_file() {
            let _ = fs::remove_file(ready);
            if name == "pending.json" {
                save(&state.join("active.json"), &m)?;
                fs::remove_file(record)?;
            }
            return Ok(true);
        }
        let _ = child.kill();
        let _ = child.wait();
        write(&exe.with_extension("failed"), b"startup")?;
    }
    match problem {
        Some(error) => Err(error),
        None => Ok(false),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reject_signed_downgrade_and_version_replacement() {
        use ed25519_dalek::{Signer, SigningKey};
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let key = SigningKey::from_bytes(&[57; 32]);
        let check = |mut m: Value| {
            verify_using(&mut m, &key.verifying_key())?;
            Ok(m)
        };
        let issue = |v: &str, digit: &str| {
            let mut m = serde_json::json!({"schema":1,"kind":"liwo-rust-exe","version":v,"size":70000,
                "url":format!("{CHANNEL}LiWo-Rust-{v}.exe"),"sha256":digit.repeat(64),"notes":"test"});
            let sig = key.sign(canonical(&m).unwrap().as_bytes());
            m["signature"] = STANDARD.encode(sig.to_bytes()).into();
            m
        };
        let a = issue("98.1.0","a");
        let b = issue("98.2.0","b");
        let mut fake = issue("98.9.0","c");
        fake["size"] = 71000.into();
        assert!(accept_using(root,&fake,check).is_err());
        accept_using(root,&a,check).unwrap();
        accept_using(root,&b,check).unwrap();
        assert!(accept_using(root,&a,check).is_err());
        assert!(accept_using(root,&issue("98.2.0","d"),check).is_err());
        accept_using(root,&b,check).unwrap();
        assert_eq!(read(&root.join("rust-rebuilt-updates/highest-signed.json")).unwrap(),b);
    }
    #[test]
    fn publisher_signature() {
        let m: Value =
            serde_json::from_str(include_str!("../assets/test-signed-release.json")).unwrap();
        verify(m.clone()).unwrap();
        let old: Value = serde_json::from_str(include_str!("../assets/legacy-release.json")).unwrap();
        assert!(verify(old).is_err());
        let mut bad = m;
        bad["notes"] = "modified".into();
        assert!(verify(bad).is_err());
    }
    #[test]
    fn standalone_api_validates_signed_release_and_downloads_exe() {
        if std::env::var_os("LIWO_TEST_UPDATER_API").is_none() {
            return;
        }
        let manifest = latest_manifest().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let downloaded = temp.path().join("LiWo.exe");
        fetch_launcher(&downloaded, &manifest, &mut |_, _| {
            Ok(())
        })
        .unwrap();
        assert_eq!(
            hash(&downloaded).unwrap(),
            manifest["sha256"].as_str().unwrap()
        );
    }
    #[test]
    fn cancelled_download_resumes() {
        if std::env::var_os("LIWO_TEST_RETRY").is_none() {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let manifest = verify(
            serde_json::from_str(include_str!("../assets/test-signed-release.json")).unwrap(),
        )
        .unwrap();
        let target = temp.path().join("LiWo.exe");
        let cancelled = fetch_launcher(&target, &manifest, &mut |_, p| {
            ensure!(p < 0.16, "Тестовая отмена");
            Ok(())
        });
        assert!(cancelled.is_err() && !target.exists());
        let partial = temp.path().join("LiWo.exe.part");
        let retained = fs::metadata(&partial).unwrap().len();
        assert!(retained > 0 && retained < manifest["size"].as_u64().unwrap());
        fetch_launcher(&target, &manifest, &mut |_, _| Ok(())).unwrap();
        assert_eq!(hash(&target).unwrap(), manifest["sha256"].as_str().unwrap());
    }
    #[test]
    fn starts_verified_update_and_falls_back_when_next_fails() {
        use ed25519_dalek::{Signer, SigningKey};
        let (Some(ok), Some(broken)) = (
            std::env::var_os("LIWO_TEST_UPDATE_OK"),
            std::env::var_os("LIWO_TEST_UPDATE_BROKEN"),
        ) else {
            return;
        };
        let path = tempfile::tempdir().unwrap();
        let root = path.path();
        let key = SigningKey::from_bytes(&[33; 32]);
        let reader = |mut m| {
            verify_using(&mut m, &key.verifying_key())?;
            Ok(m)
        };
        let seed = |source: &Path, ver: &str| {
            let mut m = serde_json::json!({"schema":1,"kind":"liwo-rust-exe","version":ver,"size":fs::metadata(source).unwrap().len(),
                "notes":"Тестовый выпуск","sha256":hash(source).unwrap(),"url":format!("{CHANNEL}LiWo-Rust-{ver}.exe")});
            let sign = key.sign(canonical(&m).unwrap().as_bytes());
            m["signature"] = STANDARD.encode(sign.to_bytes()).into();
            let destination = target(root, &m);
            fs::create_dir_all(destination.parent().unwrap()).unwrap();
            fs::copy(source, destination).unwrap();
            save(&root.join("rust-rebuilt-updates/pending.json"), &m).unwrap();
            m
        };
        let first = seed(Path::new(&ok), "98.1.0");
        assert!(redirect_using(root, reader).unwrap());
        let second = seed(Path::new(&broken), "98.2.0");
        assert!(redirect_using(root, reader).unwrap());
        assert!(target(root, &second).with_extension("failed").is_file());
        assert_eq!(
            read(&root.join("rust-rebuilt-updates/active.json")).unwrap(),
            first
        );
    }
}

#[test]
fn publication_authentication(){
    let l:Value=serde_json::from_str(include_str!("../assets/test-signed-release.json")).unwrap();
    let p:Value=serde_json::from_str(include_str!("../assets/pack-136.json")).unwrap();
    let mut v=serde_json::json!({"launcher":l,"pack":p});
    assert!(validate_publication(v.clone()).is_ok());
    v["launcher"]["version"]=Value::from("99.0.0");
    assert!(validate_publication(v).is_err());
}
