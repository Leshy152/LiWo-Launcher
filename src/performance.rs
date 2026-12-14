use anyhow::{ensure, Context, Result};
use liwo::{common::{hash, write}, pack::ensure_plain, repair::jar_ids};
use std::{fs, path::Path};

const MOD: &str = "liwo-performance-0.3.0.jar";
const MARK: &str = ".liwo-performance-030.active";
const OLD: [(&str, &str); 2] = [
    ("liwo-join-0.1.0.jar", "43ca29a910e165f82a2fcde5619c99a1e655828878e24e8665a880380a0062c9"),
    ("liwo-join-0.2.0.jar", "536776c0125aa06f34d6b9d77c811689c3d737bef79ef521bc78727af1bcdfea"),
];
const REQUIRED: [&str; 9] = [
    "create-1.21.1-6.0.10.jar", "sodium-neoforge-0.8.13+mc1.21.1.jar",
    "jei-1.21.1-neoforge-19.64.0.455.jar", "farsight-1.21.1-5.8.jar",
    "cupboard-1.21.1-4.2.jar", "protection_pixel-2.2.1-neoforge-1.21.1.jar",
    "modernfix-neoforge-5.27.27+mc1.21.1.jar","particular-1.21.1-NeoForge-1.6.1.jar",
    "SubtleEffects-neoforge-1.21.1-1.15.3.jar"
];

// A marker survives an interrupted launch. Never restore an arbitrary path from it.
pub fn restore(root: &Path) -> Result<()> {
    let dir = root.join("game/mods");
    let mark = dir.join(MARK);
    if !mark.try_exists()? { return Ok(()); }
    for p in [root.join("game"), dir.clone(), mark.clone(), dir.join(MOD)] { ensure_plain(&p)?; }
    let old = fs::read_to_string(&mark)?;
    let target = dir.join(MOD);
    let mut swap = None;
    if !old.is_empty() {
        let (_, expected) = OLD.iter().find(|(name,_)| *name == old).context("Неизвестная версия LiWo Join")?;
        let source = dir.join(&old);
        let backup = dir.join(format!("{old}.liwo-backup"));
        ensure_plain(&source)?;
        ensure_plain(&backup)?;
        if backup.try_exists()? {
            ensure!(!source.try_exists()? && hash(&backup)? == *expected, "Файлы LiWo Join изменились. Копия сохранена.");
            swap = Some((backup, source));
        } else {
            ensure!(hash(&source)? == *expected, "Исходный LiWo Join не найден");
        }
    }
    if target.try_exists()? {
        ensure!(liwo::components::valid(MOD,&fs::read(&target)?), "Файл LiWo Performance изменён вручную. Проверьте папку mods.");
        fs::remove_file(target)?;
    }
    if let Some((backup,source)) = swap { fs::rename(backup,source)?; }
    fs::remove_file(mark)?;
    Ok(())
}

pub fn activate(root: &Path) -> Result<()> {
    let dir = root.join("game/mods");
    ensure_plain(&root.join("game"))?;
    ensure_plain(&dir)?;
    for dep in REQUIRED {
        ensure!(dir.join(dep).is_file(), "LiWo Performance 0.3.0 ожидает {dep}. Отключите мод в «Экспериментальных».");
    }
    let mut old = "";
    for entry in fs::read_dir(&dir)? {
        let path = entry?.path();
        if !path.extension().is_some_and(|e|e.eq_ignore_ascii_case("jar")) { continue; }
        ensure_plain(&path)?;
        let name = path.file_name().unwrap().to_string_lossy();
        if let Some(&(file, sha)) = OLD.iter().find(|(k,_)| name.eq_ignore_ascii_case(k)) {
            ensure!(old.is_empty() && hash(&path)? == sha, "Найдена другая версия LiWo Join. Проверьте папку mods.");
            old = file;
        } else {
            ensure!(!name.eq_ignore_ascii_case(MOD) && !jar_ids(&path).is_some_and(|ids|ids.contains("liwo_join")),
                "В mods уже есть {name}. Отключите эксперимент или уберите ручную установку.");
        }
    }
    let mark = dir.join(MARK);
    let backup = dir.join(format!("{old}.liwo-backup"));
    for p in [&mark,&backup,&dir.join(MOD)] { ensure_plain(p)?; ensure!(!p.try_exists()?, "Конфликт файлов LiWo Performance"); }
    let bytes=liwo::components::load(root,MOD)?;
    write(&mark,old.as_bytes())?;
    if !old.is_empty() { fs::rename(dir.join(old),backup)?; }
    write(&dir.join(MOD),&bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "Requires LIWO_TEST_MODS pointing to a local test pack"]
    fn full_test_pack() -> Result<()> {
        let src = std::env::var_os("LIWO_TEST_MODS").context("LIWO_TEST_MODS")?;
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let dir = root.join("game/mods");
        fs::create_dir_all(&dir)?;
        let mut files = Vec::new();
        for item in fs::read_dir(src)? {
            let entry = item?;
            if entry.file_type()?.is_file() {
                let path = dir.join(entry.file_name());
                fs::copy(entry.path(), &path)?;
                files.push((path.clone(), hash(&path)?));
            }
        }
        activate(root)?;
        let active = fs::read_dir(&dir)?.filter_map(Result::ok)
            .filter(|e| e.path().extension().is_some_and(|x|x.eq_ignore_ascii_case("jar")))
            .filter(|e| jar_ids(&e.path()).is_some_and(|ids|ids.contains("liwo_join")))
            .count();
        assert_eq!(active,1);
        assert!(dir.join(MOD).exists());
        restore(root)?;
        assert_eq!(files.len(), fs::read_dir(&dir)?.count());
        for (path,digest) in &files { assert_eq!(hash(path)?,*digest); }
        println!("Restored {} files",files.len());
        Ok(())
    }

    #[test]
    fn reject_unknown_jar_without_changing_it() -> Result<()> {
        let temp=tempfile::tempdir()?;
        let dir=temp.path().join("game/mods");
        fs::create_dir_all(&dir)?;
        for dep in REQUIRED { fs::write(dir.join(dep),[])?; }
        fs::write(dir.join(MOD),b"unknown")?;
        assert!(activate(temp.path()).is_err());
        assert_eq!(fs::read(dir.join(MOD))?,b"unknown");
        assert!(!dir.join(MARK).exists());
        Ok(())
    }
}
