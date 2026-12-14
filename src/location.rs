use crate::{common, game_setup, pack, paths, profile_lock};
use anyhow::{bail, ensure, Context, Result};
use fs2::FileExt;
use std::{
    env, fs, io,
    os::windows::fs::MetadataExt,
    path::{Component, Path, PathBuf, Prefix},
    sync::atomic::{AtomicBool, Ordering},
};
use windows::{core::PCWSTR, Win32::Storage::FileSystem::MoveFileW};

#[derive(Clone)]
pub struct Location {
    local: PathBuf,
    control: PathBuf,
    pub default: PathBuf,
    inno_preview: bool,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Preference {
    pub directory: PathBuf,
    pub desktop_shortcut: bool,
}

pub fn available_bytes(path: &Path) -> Option<u64> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetDiskFreeSpaceExW(
            path: *const u16,
            available: *mut u64,
            total: *mut u64,
            free: *mut u64,
        ) -> i32;
    }
    let existing = path.ancestors().find(|folder| folder.is_dir())?;
    let name = paths::wide(existing.as_os_str());
    let mut available = 0;
    let success = unsafe {
        GetDiskFreeSpaceExW(
            name.as_ptr(),
            &mut available,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
        )
    };
    (success != 0).then_some(available)
}

impl Location {
    pub fn from_local_app_data() -> Result<Self> {
        let local =
            PathBuf::from(env::var_os("LOCALAPPDATA").context("Папка LOCALAPPDATA недоступна")?);
        Ok(Self::at(local, paths::uses_inno_preview()))
    }

    fn at(local: PathBuf, inno_preview: bool) -> Self {
        let (control, default) = if inno_preview {
            ("LiWoInnoPreviewState", "LiWo Inno Preview")
        } else {
            ("LiWoUpdater", "LiWoUpdaterPreview")
        };
        Self {
            control: local.join(control),
            default: local.join(default),
            local,
            inno_preview,
        }
    }

    pub fn register_inno(&self, directory: &Path, desktop_shortcut: bool) -> Result<()> {
        ensure!(
            self.inno_preview,
            "Эта команда предназначена для пробного установщика"
        );
        let _lock = self.lock()?;
        self.check_path(directory)?;
        if self.control.join("install-location.txt").is_file() {
            self.check_current(directory)?;
        }
        common::write(
            &directory.join(paths::INNO_PREVIEW_MARKER),
            b"LiWo Inno Preview\n",
        )?;
        self.save(&Preference {
            directory: directory.to_owned(),
            desktop_shortcut,
        })
    }

    pub fn register_inno_program(&self, program: &Path, desktop_shortcut: bool) -> Result<()> {
        ensure!(
            self.inno_preview,
            "Эта команда предназначена для пробного установщика"
        );
        let _lock = self.lock()?;
        let mut preference = self.current()?;
        self.check_path(&preference.directory)?;
        check_program_data(program, &preference.directory)?;
        preference.desktop_shortcut = desktop_shortcut;
        self.save(&preference)
    }

    pub fn current(&self) -> Result<Preference> {
        let file = match fs::File::open(self.control.join(if self.inno_preview {
            "install-location.txt"
        } else {
            "install-location.json"
        })) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Preference {
                    directory: self.default.clone(),
                    desktop_shortcut: true,
                })
            }
            Err(error) => return Err(error.into()),
        };
        let preference = if self.inno_preview {
            use std::io::Read;
            let mut record = String::new();
            file.take(64 * 1024).read_to_string(&mut record)?;
            let mut fields = record.lines();
            let directory: PathBuf = fields
                .next()
                .context("Не сохранена папка установки LiWo")?
                .into();
            let desktop_shortcut = match fields.next() {
                Some("1") => true,
                Some("0") => false,
                _ => bail!("Не удалось прочитать настройку ярлыка LiWo"),
            };
            Preference {
                directory,
                desktop_shortcut,
            }
        } else {
            serde_json::from_reader(file).context("Не удалось прочитать папку установки LiWo")?
        };
        self.check_path(&preference.directory)?;
        Ok(preference)
    }

    fn save(&self, preference: &Preference) -> Result<()> {
        if self.inno_preview {
            let path = preference
                .directory
                .to_str()
                .context("Некорректный путь установки LiWo")?;
            let desktop = u8::from(preference.desktop_shortcut);
            return common::write(
                &self.control.join("install-location.txt"),
                format!("{path}\n{desktop}\n").as_bytes(),
            );
        }
        common::write(
            &self.control.join("install-location.json"),
            &serde_json::to_vec(preference)?,
        )
    }

    fn lock(&self) -> Result<fs::File> {
        fs::create_dir_all(&self.control)?;
        let lock = fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(self.control.join("location.lock"))?;
        FileExt::try_lock_exclusive(&lock).context("Папка установки уже меняется в другом окне")?;
        Ok(lock)
    }

    pub fn existing(&self, path: &Path) -> bool {
        !self.inno_preview && self.check_path(path).is_ok() && recognized(path)
    }

    pub fn discover(&self, beside: Option<&Path>) -> Vec<PathBuf> {
        let mut paths = Vec::new();
        if let Some(dir) = beside { paths.push(dir.to_owned()); }
        for name in ["LiWoRust", "LeshyStatesLauncher", "LiWoUpdaterPreview", "LiWoRustPreview", "LiWo Inno Preview", "LiWo"] {
            paths.push(self.local.join(name));
        }
        if let Ok(saved) = Self::at(self.local.clone(), true).current() {
            paths.push(saved.directory);
        }
        let mut found = Vec::<PathBuf>::new();
        for path in paths {
            if path.is_dir() && self.existing(&path)
                && !found.iter().any(|other| same(&comparable(other), &comparable(&path))) {
                found.push(path);
            }
        }
        found
    }

    fn check_path(&self, target: &Path) -> Result<()> {
        ensure!(
            target.is_absolute() && target.parent().is_some(),
            "Выберите папку на диске, например D:\\LiWo"
        );
        let actual = comparable(target);
        let drive = match actual.components().next() {
            Some(Component::Prefix(prefix)) => match prefix.kind() {
                Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => letter,
                _ => bail!("Выберите папку на локальном диске"),
            },
            _ => bail!("Выберите папку на локальном диске"),
        };
        let drive_root = paths::wide(format!("{}:\\", char::from(drive)).as_ref());
        #[link(name = "kernel32")]
        extern "system" {
            fn GetDriveTypeW(root: *const u16) -> u32;
        }
        ensure!(
            matches!(unsafe { GetDriveTypeW(drive_root.as_ptr()) }, 2 | 3),
            "Для LiWo нужен доступный локальный диск"
        );
        let in_minecraft = |path: &Path| {
            path.components().any(|component| {
                matches!(
                    component
                        .as_os_str()
                        .to_string_lossy()
                        .to_lowercase()
                        .as_str(),
                    ".minecraft" | ".майнкрафт" | ".майкрафт"
                )
            })
        };
        ensure!(
            !in_minecraft(target) && !in_minecraft(&actual),
            "Выберите отдельную папку LiWo вне .minecraft"
        );
        let mut system = ["WINDIR", "ProgramFiles", "ProgramFiles(x86)", "ProgramData"]
            .into_iter()
            .filter_map(env::var_os)
            .map(PathBuf::from);
        let protected = [
            self.control.clone(),
            self.local.join("LiWoRust"),
            self.local.join("LiWoRustPreview"),
            self.local.join("LeshyStatesLauncher"),
            self.local.join(if self.inno_preview {
                "LiWoUpdater"
            } else {
                "LiWoInnoPreviewState"
            }),
            self.local.join(if self.inno_preview {
                "LiWoUpdaterPreview"
            } else {
                "LiWo Inno Preview"
            }),
        ];
        // Only the exact root of a validated earlier LiWo installation is reusable.
        let legacy = !self.inno_preview && ["LiWoRust", "LiWoRustPreview", "LeshyStatesLauncher", "LiWo Inno Preview"]
            .iter().any(|p| same(&actual, &self.local.join(p))) && recognized(target);
        ensure!(
            !system.any(|root| below(&actual, &comparable(&root)))
                && (legacy || !protected.into_iter().any(|root| below(&actual, &comparable(&root)))),
            "Эта папка используется Windows или другим лаунчером. Выберите отдельную папку LiWo"
        );
        if let Ok(metadata) = fs::symlink_metadata(target) {
            ensure!(
                metadata.is_dir() && metadata.file_attributes() & 0x400 == 0,
                "Выберите обычную папку без перенаправления"
            );
        }
        ensure!(
            actual.parent().is_some(),
            "Нельзя использовать корень диска"
        );
        Ok(())
    }

    // Resolve the preview without creating directories until Download is pressed.
    pub fn download_folder(&self, source: &Path, chosen: &Path) -> Result<PathBuf> {
        ensure!(chosen.is_absolute(), "Выберите папку на локальном диске");
        if chosen.parent().is_some() {
            self.check_path(chosen)?;
            if self.existing(chosen) || !chosen.try_exists()?
                || fs::read_dir(chosen)?.next().is_none()
                || (same(&comparable(chosen), &comparable(source))
                    && chosen.join("LiWoUpdater.exe").is_file()
                    && self.control.join("install-location.json").is_file())
            {
                self.check_target(source, chosen, true)?;
                return Ok(chosen.to_owned());
            }
        }
        let base = if same(&comparable(chosen), &comparable(source)) {
            chosen.parent().context("Выберите папку на диске")?
        } else { chosen };
        for index in 1..=99 {
            let folder = base.join(if index == 1 { "LiWo".to_owned() } else { format!("LiWo {index}") });
            if same(&comparable(&folder), &comparable(source)) { continue; }
            match fs::symlink_metadata(&folder) {
                Ok(m) if !m.is_dir() || m.file_attributes() & 0x400 != 0 => continue,
                Ok(_) if !self.existing(&folder) && fs::read_dir(&folder)?.next().is_some() => continue,
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
            self.check_target(source, &folder, true)?;
            return Ok(folder);
        }
        bail!("Не удалось выбрать свободную папку LiWo")
    }

    pub fn check_target(&self, source: &Path, target: &Path, first_install: bool) -> Result<()> {
        self.check_path(target)?;
        let source = comparable(source);
        let actual = comparable(target);
        if first_install && same(&actual, &source) {
            ensure!(!target.try_exists()? || self.existing(target) || fs::read_dir(target)?.next().is_none()
                || (target.join("LiWoUpdater.exe").is_file() && self.control.join("install-location.json").is_file()),
                "Папка уже занята. Выберите другую папку через «Обзор»");
            return Ok(());
        }
        ensure!(
            !below(&actual, &source) && !below(&source, &actual),
            "Выберите папку отдельно от текущей установки LiWo"
        );
        ensure!(
            (first_install && (!target.try_exists()? || self.existing(target))) || fs::read_dir(target)
                .context("Выберите папку LiWo или пустую папку")?
                .next()
                .is_none(),
            "Выберите папку готовой сборки LiWo или пустую папку"
        );
        Ok(())
    }

    pub fn select(&self, current: &Path, target: &Path, desktop_shortcut: bool) -> Result<()> {
        let _lock = self.lock()?;
        self.check_current(current)?;
        self.check_target(current, target, true)?;
        fs::create_dir_all(target).context("Не удалось создать папку LiWo")?;
        self.check_target(current, target, true)?;
        self.save(&Preference {
            directory: target.to_owned(),
            desktop_shortcut,
        })
    }

    fn check_current(&self, expected: &Path) -> Result<Preference> {
        let preference = self.current()?;
        ensure!(
            same(&comparable(&preference.directory), &comparable(expected)),
            "Папка установки уже изменена. Откройте обновлятор заново"
        );
        Ok(preference)
    }

    pub fn install_updater(&self, profile: &Path, source: &Path) -> Result<PathBuf> {
        let _lock = self.lock()?;
        self.check_current(profile)?;
        self.check_path(profile)?;
        fs::create_dir_all(profile)?;
        let target = profile.join("LiWoUpdater.exe");
        if same(&comparable(&target), &comparable(source)) {
            return Ok(target);
        }
        if let Ok(meta) = fs::symlink_metadata(&target) {
            ensure!(
                meta.is_file() && meta.file_attributes() & 0x400 == 0,
                "Путь LiWoUpdater.exe уже занят"
            );
            if common::hash(&target)? == common::hash(source)? {
                return Ok(target);
            }
        }
        common::write(&target, &fs::read(source)?)
            .context("Не удалось установить LiWoUpdater.exe")?;
        Ok(target)
    }

    pub fn relocate(
        &self,
        source: &Path,
        target: &Path,
        cancelled: &AtomicBool,
        mut progress: impl FnMut(f32),
    ) -> Result<()> {
        let _location_lock = self.lock()?;
        let mut preference = self.check_current(source)?;
        self.check_target(source, target, false)?;
        let _profile_lock =
            profile_lock(source).context("Закройте Minecraft и LiWo перед переносом")?;
        let stage = tempfile::Builder::new()
            .prefix(".liwo-transfer-")
            .tempdir_in(target)?;
        let files = fs::read_dir(source)?.collect::<io::Result<Vec<_>>>()?;
        let ready = game_setup::installed_for_play(source);
        let installed = pack::current(source);
        for (index, entry) in files.iter().enumerate() {
            if entry.file_name() == "launcher.lock" {
                continue;
            }
            progress(index as f32 / files.len() as f32);
            copy_data(
                &entry.path(),
                &stage.path().join(entry.file_name()),
                cancelled,
            )?;
        }
        require_transfer(cancelled)?;
        ensure!(
            installed == pack::current(stage.path())
                && (!ready || game_setup::installed_for_play(stage.path())),
            "Не удалось проверить скопированную установку"
        );
        let mut published = Vec::new();
        let result = (|| -> Result<()> {
            let entries = fs::read_dir(stage.path())?.collect::<io::Result<Vec<_>>>()?;
            for entry in entries {
                require_transfer(cancelled)?;
                let final_path = target.join(entry.file_name());
                move_to_empty(&entry.path(), &final_path)?;
                published.push((entry.path(), final_path));
            }
            require_transfer(cancelled)?;
            preference.directory = target.to_owned();
            self.save(&preference)
        })();
        if result.is_err() {
            for (temporary, final_path) in published.into_iter().rev() {
                let _ = move_to_empty(&final_path, &temporary);
            }
        }
        result?;
        progress(1.);
        Ok(())
    }
}

pub fn check_program_data(program: &Path, profile: &Path) -> Result<()> {
    let program = comparable(program);
    let profile = comparable(profile);
    ensure!(
        !below(&profile, &program) && !below(&program, &profile),
        "Выберите папку сборки отдельно от папки программы LiWo"
    );
    Ok(())
}

fn recognized(root: &Path) -> bool {
    if ![root.to_owned(), root.join("game"), root.join("game/mods")].iter().all(|p|
        fs::symlink_metadata(p).is_ok_and(|m| m.is_dir() && m.file_attributes() & 0x400 == 0)) {
        return false;
    }
    pack::current(root).is_some_and(|state| state["files"].as_object().is_some_and(|files| !files.is_empty()))
        && fs::read_dir(root.join("game/mods")).is_ok_and(|mut items| items.any(|entry|
            entry.is_ok_and(|e| e.path().extension().is_some_and(|ext| ext.eq_ignore_ascii_case("jar"))
                && e.file_type().is_ok_and(|t| t.is_file()))))
}

fn comparable(path: &Path) -> PathBuf {
    let path = path
        .ancestors()
        .find_map(|parent| {
            let parent_path = parent.canonicalize().ok()?;
            let remaining = path.strip_prefix(parent).ok()?;
            Some(if remaining.as_os_str().is_empty() {
                parent_path
            } else {
                parent_path.join(remaining)
            })
        })
        .unwrap_or_else(|| path.to_owned());
    if let Some(normal) = path.to_str().and_then(|path| path.strip_prefix(r"\\?\")) {
        if normal.as_bytes().get(1) == Some(&b':') {
            return PathBuf::from(normal);
        }
    }
    path
}

fn same(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

fn below(path: &Path, root: &Path) -> bool {
    path.ancestors().any(|parent| same(parent, root))
}

fn require_transfer(cancelled: &AtomicBool) -> Result<()> {
    ensure!(
        !cancelled.load(Ordering::Relaxed),
        "Перенос отменён. Текущая установка сохранена"
    );
    Ok(())
}

fn copy_data(source: &Path, target: &Path, cancelled: &AtomicBool) -> Result<()> {
    require_transfer(cancelled)?;
    let meta = fs::symlink_metadata(source)?;
    ensure!(
        meta.file_attributes() & 0x400 == 0,
        "Перенос остановлен: {} перенаправляется в другую папку",
        source.display()
    );
    if meta.is_dir() {
        fs::create_dir(target)?;
        for entry in fs::read_dir(source)? {
            let entry = entry?;
            copy_data(&entry.path(), &target.join(entry.file_name()), cancelled)?;
        }
    } else {
        let copied = fs::copy(source, target)
            .with_context(|| format!("Не удалось скопировать {}", source.display()))?;
        ensure!(
            copied == meta.len(),
            "Размер файла изменился при переносе: {}",
            source.display()
        );
    }
    Ok(())
}

fn move_to_empty(source: &Path, target: &Path) -> Result<()> {
    let source = paths::wide(source.as_os_str());
    let target = paths::wide(target.as_os_str());
    unsafe { MoveFileW(PCWSTR(source.as_ptr()), PCWSTR(target.as_ptr())) }.ok()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registering_the_program_preserves_the_players_previous_folder() {
        let home = tempfile::tempdir().unwrap();
        let setup = Location::at(home.path().to_owned(), true);
        let program = home.path().join("LiWo program");
        let data = home.path().join("LiWo game");
        fs::create_dir(&program).unwrap();
        fs::create_dir(&data).unwrap();
        setup.register_inno(&data, true).unwrap();
        fs::write(data.join("world.txt"), b"world").unwrap();

        setup.register_inno_program(&program, false).unwrap();
        let preference = setup.current().unwrap();
        assert_eq!(preference.directory, data);
        assert!(!preference.desktop_shortcut);
        assert_eq!(fs::read(data.join("world.txt")).unwrap(), b"world");
        assert!(fs::read_dir(&program).unwrap().next().is_none());
        assert!(setup.register_inno_program(&data, true).is_err());
        assert!(check_program_data(&program, &program.join("data")).is_err());
    }

    #[test]
    fn inno_remembers_one_location_until_the_player_moves_it() {
        let home = tempfile::tempdir().unwrap();
        let inno = Location::at(home.path().to_owned(), true);
        let normal = Location::at(home.path().to_owned(), false);
        let chosen = home.path().join("LiWo на диске");
        let next = home.path().join("Новая папка LiWo");
        fs::create_dir(&chosen).unwrap();
        fs::create_dir(&next).unwrap();
        inno.register_inno(&chosen, true).unwrap();
        assert!(inno.register_inno(&next, false).is_err());
        assert_eq!(inno.current().unwrap().directory, chosen);
        assert_eq!(normal.current().unwrap().directory, normal.default);
        inno.relocate(&chosen, &next, &AtomicBool::new(false), |_| {})
            .unwrap();
        assert_eq!(inno.current().unwrap().directory, next);
        assert!(inno.current().unwrap().desktop_shortcut);
        assert!(next.join(paths::INNO_PREVIEW_MARKER).is_file());
    }

    #[test]
    fn discover_existing_profile_and_reuse_without_copy() {
        let home = tempfile::tempdir().unwrap();
        let loc = Location::at(home.path().to_owned(), false);
        let old = home.path().join("LiWoRust");
        fs::create_dir_all(old.join("game/mods")).unwrap();
        fs::write(old.join("game/mods/a.jar"), b"jar").unwrap();
        assert!(loc.discover(None).is_empty());
        let defaults: serde_json::Value = serde_json::from_str(include_str!("../assets/defaults.json")).unwrap();
        let state = serde_json::json!({"release":defaults["bootstrap"],"files":{"mods/a.jar":"test"}});
        fs::write(old.join("game/.liwo-installation.json"), state.to_string()).unwrap();
        assert_eq!(loc.discover(Some(&old)), vec![old.clone()]);
        assert!(loc.check_target(&loc.default, &old, false).is_err());
        loc.select(&loc.default, &old, false).unwrap();
        assert_eq!(loc.current().unwrap().directory, old);
        assert!(loc.check_target(&old, &old.join("game"), true).is_err());
    }

    #[test]
    fn detect_real_installation_read_only() {
        if let Some(path) = std::env::var_os("LIWO_DETECT_PROFILE") {
            let path = PathBuf::from(path);
            let loc = Location::at(path.parent().unwrap().to_path_buf(), false);
            assert!(loc.discover(None).contains(&path));
            assert!(game_setup::installed_for_play(&path));
        }
    }

    #[test]
    fn download_into_occupied_parent_creates_only_after_confirmation() {
        let home = tempfile::tempdir().unwrap();
        let loc = Location::at(home.path().to_owned(), false);
        let parent = home.path().join("Мои игры");
        fs::create_dir_all(&parent).unwrap();
        fs::write(parent.join("keep.txt"), b"user").unwrap();
        let target = loc.download_folder(&loc.default, &parent).unwrap();
        assert_eq!(target, parent.join("LiWo"));
        assert!(!target.exists());
        fs::create_dir(&target).unwrap();
        fs::write(target.join("data"), b"keep").unwrap();
        assert!(loc.select(&loc.default, &target, true).is_err());
        let next = loc.download_folder(&loc.default, &parent).unwrap();
        assert_eq!(next, parent.join("LiWo 2"));
        loc.select(&loc.default, &next, true).unwrap();
        assert!(next.is_dir());
        assert_eq!(loc.current().unwrap().directory, next);
        assert_eq!(fs::read(parent.join("keep.txt")).unwrap(), b"user");
        assert_eq!(fs::read(target.join("data")).unwrap(), b"keep");
    }

    #[test]
    fn download_supports_drive_empty_and_protected_paths() {
        let home = tempfile::tempdir().unwrap();
        let loc = Location::at(home.path().to_owned(), false);
        let drive = home.path().ancestors().last().unwrap();
        assert_eq!(loc.download_folder(&loc.default, drive).unwrap().parent(), Some(drive));
        assert!(loc.download_folder(&loc.default, home.path()).is_err());
        let empty = home.path().join("Empty");
        fs::create_dir(&empty).unwrap();
        assert_eq!(loc.download_folder(&loc.default, &empty).unwrap(), empty);
        assert!(loc.download_folder(&loc.default, &home.path().join(".minecraft")).is_err());
        assert!(loc.download_folder(&loc.default, &loc.control).is_err());
        loc.select(&loc.default, &loc.default, true).unwrap();
        assert!(loc.default.is_dir());
    }

    #[test]
    fn setup_checks_for_conflicts_and_remembers_the_installation() {
        let home = tempfile::tempdir().unwrap();
        let setup = Location::at(home.path().to_owned(), false);
        let default = setup.current().unwrap();
        assert_eq!(default.directory, setup.default);
        assert!(default.desktop_shortcut);
        let vanilla = home.path().join(".minecraft").join("inner");
        fs::create_dir_all(&vanilla).unwrap();
        assert!(setup.check_target(&setup.default, &vanilla, true).is_err());
        let custom = home.path().join("Мой LiWo");
        fs::create_dir(&custom).unwrap();
        setup.select(&setup.default, &custom, false).unwrap();
        let saved = setup.current().unwrap();
        assert_eq!(saved.directory, custom);
        assert!(!saved.desktop_shortcut);
        assert!(setup.select(&setup.default, &custom, true).is_err());
        let unrelated = home.path().join("unrelated");
        fs::create_dir(&unrelated).unwrap();
        fs::write(unrelated.join("notes.txt"), b"keep me").unwrap();
        assert!(setup
            .check_target(&saved.directory, &unrelated, false)
            .is_err());
    }

    #[test]
    fn move_custom_profile_and_reopen_from_new_location() {
        let home = tempfile::tempdir().unwrap();
        let setup = Location::at(home.path().to_owned(), false);
        let source = home.path().join("Мой LiWo");
        let target = home.path().join("Игры на диске");
        fs::create_dir(&source).unwrap();
        fs::create_dir(&target).unwrap();
        setup.select(&setup.default, &source, true).unwrap();
        let files = ["game/saves/Мир/level.dat", "game/options.txt", "game/mods/test.jar", "LiWoUpdater.exe", "settings.json"];
        for file in files {
            fs::create_dir_all(source.join(file).parent().unwrap()).unwrap();
            fs::write(source.join(file), file).unwrap();
        }
        let defaults: serde_json::Value = serde_json::from_str(include_str!("../assets/defaults.json")).unwrap();
        let state = serde_json::json!({"release":defaults["bootstrap"],"files":{}});
        fs::write(source.join("installed.json"), state.to_string()).unwrap();
        assert!(pack::current(&source).is_some());
        setup.relocate(&source, &target, &AtomicBool::new(false), |_| {}).unwrap();
        let reopened = Location::at(home.path().to_owned(), false).current().unwrap();
        assert_eq!(reopened.directory, target);
        assert!(reopened.desktop_shortcut);
        assert_eq!(pack::current(&target), pack::current(&source));
        for file in files {
            assert_eq!(fs::read(target.join(file)).unwrap(), file.as_bytes());
            assert_eq!(fs::read(source.join(file)).unwrap(), file.as_bytes());
        }
    }

    #[test]
    fn relocation_switches_only_after_copying_and_preserves_original_data() {
        let home = tempfile::tempdir().unwrap();
        let setup = Location::at(home.path().to_owned(), false);
        let world = Path::new("game/saves/test/level.dat");
        fs::create_dir_all(setup.default.join(world.parent().unwrap())).unwrap();
        fs::write(setup.default.join(world), b"world").unwrap();
        let target = home.path().join("another LiWo");
        fs::create_dir(&target).unwrap();
        let cancelled = AtomicBool::new(true);
        assert!(setup
            .relocate(&setup.default, &target, &cancelled, |_| {})
            .is_err());
        assert_eq!(setup.current().unwrap().directory, setup.default);
        assert!(fs::read_dir(&target).unwrap().next().is_none());
        cancelled.store(false, Ordering::Relaxed);
        setup
            .relocate(&setup.default, &target, &cancelled, |_| {})
            .unwrap();
        assert_eq!(setup.current().unwrap().directory, target);
        assert_eq!(fs::read(setup.default.join(world)).unwrap(), b"world");
        assert_eq!(fs::read(target.join(world)).unwrap(), b"world");
        assert!(!target.join("launcher.lock").exists());
    }
}
