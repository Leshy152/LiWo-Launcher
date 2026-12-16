use crate::{common, game_setup, profile_is_locked, profile_lock, updater};
use anyhow::{bail, ensure, Context, Result};
use fs2::FileExt;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    process::{Child, Command},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};

const READY_TIMEOUT: Duration = Duration::from_secs(35);
const READY_STABILITY: Duration = Duration::from_secs(1);
const MAX_LAUNCHER_BYTES: u64 = 180 * 1024 * 1024;

pub enum Progress {
    Checking,
    Downloading {
        version: String,
        fraction: f32,
    },
    Game {
        message: String,
        fraction: f32,
        installed: bool,
    },
    Launching {
        version: String,
        fallback: bool,
    },
}

pub enum Outcome {
    AlreadyRunning,
    Started { version: String, fallback: bool },
}

pub struct Bundle<'a> {
    pub bytes: &'a [u8],
    pub sha256: &'a str,
}

type LauncherOffer = Value;

#[derive(Default)]
struct Offers {
    launcher: Option<Result<LauncherOffer>>,
    pack: Option<Result<Value>>,
}

fn check_offers(local_only:&AtomicBool)->Offers {
    if local_only.load(Ordering::Relaxed) { return Offers::default(); }
    let (tx,rx)=mpsc::channel();
    thread::spawn(move || { let _=tx.send(updater::published()); });
    while !local_only.load(Ordering::Relaxed) {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(Ok((launcher,pack)))=>return Offers{launcher:Some(Ok(launcher)),pack:Some(Ok(pack))},
            Ok(Err(e))=>return Offers{launcher:Some(Err(e)),pack:None},
            Err(mpsc::RecvTimeoutError::Disconnected)=>break,
            Err(mpsc::RecvTimeoutError::Timeout)=>{}
        }
    }
    Offers::default()
}

#[derive(Clone, Deserialize, Serialize)]
enum Release {
    Bundle,
    Published(Value),
}

#[derive(Default, Deserialize, Serialize)]
struct Installation {
    active: Option<Release>,
    previous: Option<Release>,
}

#[derive(Clone)]
struct Candidate {
    release: Release,
    version: String,
    sha256: String,
    bytes: Option<u64>,
    executable: PathBuf,
}

impl Candidate {
    fn resolve(release: Release, directory: &Path, bundle: Option<&Bundle<'_>>) -> Result<Self> {
        let (version, sha256, bytes) = match &release {
            Release::Bundle => {
                let bundle = bundle.context("В обновлятор не встроена комплектная версия LiWo")?;
                (
                    common::VERSION.to_owned(),
                    bundle.sha256.to_owned(),
                    Some(bundle.bytes.len() as u64),
                )
            }
            Release::Published(manifest) => (
                manifest["version"]
                    .as_str()
                    .context("Версия LiWo")?
                    .to_owned(),
                manifest["sha256"]
                    .as_str()
                    .context("Контрольная сумма LiWo")?
                    .to_owned(),
                Some(manifest["size"].as_u64().context("Размер файла LiWo")?),
            ),
        };
        ensure!(
            sha256.len() == 64 && sha256.bytes().all(|byte| byte.is_ascii_hexdigit()),
            "Неверная контрольная сумма LiWo"
        );
        let sha256 = sha256.to_ascii_lowercase();
        let executable = directory.join("releases").join(&sha256).join("LiWo.exe");
        Ok(Self {
            release,
            version,
            sha256,
            bytes,
            executable,
        })
    }

    fn marker(&self) -> PathBuf {
        self.executable.with_extension("failed")
    }

    fn available(&self) -> bool {
        !self.marker().is_file() && self.matches_file(&self.executable)
    }

    fn matches_file(&self, file: &Path) -> bool {
        fs::symlink_metadata(file).is_ok_and(|metadata| {
            metadata.is_file()
                && metadata.file_attributes() & 0x400 == 0
                && (1..=MAX_LAUNCHER_BYTES).contains(&metadata.len())
                && self.bytes.is_none_or(|bytes| bytes == metadata.len())
                && common::hash(file).is_ok_and(|hash| hash == self.sha256)
        })
    }

    fn adopt_bundle(&self, bundle: &Bundle<'_>) -> Result<()> {
        if !self.executable.is_file() || !self.matches_file(&self.executable) {
            ensure!(
                (1..=MAX_LAUNCHER_BYTES).contains(&(bundle.bytes.len() as u64))
                    && format!("{:x}", Sha256::digest(bundle.bytes)) == self.sha256,
                "Комплектная копия LiWo повреждена"
            );
            create_plain_directory(self.executable.parent().unwrap())?;
            common::write(&self.executable, bundle.bytes)?;
        }
        Ok(())
    }
}

fn create_plain_directory(path: &Path) -> Result<()> {
    fs::create_dir_all(path)?;
    let meta = fs::symlink_metadata(path)?;
    ensure!(
        meta.is_dir() && meta.file_attributes() & 0x400 == 0,
        "Недопустимая папка обновлений"
    );
    Ok(())
}

fn record_error(directory: &Path, error: &anyhow::Error) {
    let _ = common::write(
        &directory.join("last-error.log"),
        format!("{error:#}").as_bytes(),
    );
}

pub fn run(
    profile: &Path,
    bundle: Option<Bundle<'_>>,
    installed_updater: Option<&Path>,
    local_only: &AtomicBool,
    mut progress: impl FnMut(Progress),
) -> Result<Outcome> {
    let directory = profile.join("standalone-updater");
    create_plain_directory(&directory)?;
    create_plain_directory(&directory.join("releases"))?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(directory.join("updater.lock"))?;
    if let Err(error) = FileExt::try_lock_exclusive(&lock) {
        if profile_is_locked(&error) {
            return Ok(Outcome::AlreadyRunning);
        }
        return Err(error.into());
    }
    match profile_lock(profile) {
        Ok(guard) => drop(guard),
        Err(error) if profile_is_locked(&error) => return Ok(Outcome::AlreadyRunning),
        Err(error) => return Err(error.into()),
    }

    let installation = common::read(&directory.join("state.json"))
        .and_then(|value| Ok(serde_json::from_value::<Installation>(value)?))
        .unwrap_or_default();
    let mut available = Vec::new();
    for release in installation.active.into_iter().chain(installation.previous) {
        let verified = match release {
            Release::Bundle => Ok(Release::Bundle),
            Release::Published(record) => updater::verify(record).map(Release::Published),
        };
        match verified.and_then(|release| Candidate::resolve(release, &directory, bundle.as_ref()))
        {
            Ok(candidate) if candidate.available() => available.push(candidate),
            Ok(_) => {}
            Err(error) => record_error(&directory, &error),
        }
    }
    if let Some((bundle, seed)) = bundle.as_ref().and_then(|bundle| {
        Candidate::resolve(Release::Bundle, &directory, Some(bundle))
            .ok()
            .map(|seed| (bundle, seed))
    }) {
        if !available
            .iter()
            .any(|candidate| candidate.sha256 == seed.sha256)
        {
            if let Err(error) = seed.adopt_bundle(bundle) {
                record_error(&directory, &error);
            } else if seed.available() {
                available.push(seed);
            }
        }
    }
    available.sort_by_key(|candidate| std::cmp::Reverse(common::version(&candidate.version).ok()));

    progress(Progress::Checking);
    let offers = check_offers(local_only);
    let update = if offers.launcher.is_none() || local_only.load(Ordering::Relaxed) {
        None
    } else {
        let update = offers
            .launcher
            .unwrap_or_else(|| Err(anyhow::anyhow!("Не удалось проверить выпуск LiWo")));
        match update
            .and_then(|offer| {
                updater::accept_offer(profile, &offer)?;
                find_update(&directory, &available, offer, local_only, &mut progress)
            })
        {
            Ok(update) => update,
            Err(error) => {
                record_error(&directory, &error);
                if available.is_empty() {
                    return Err(error);
                }
                None
            }
        }
    };

    // The user's launcher may have been opened while a download ran.
    ensure!(
        !available.is_empty() || (update.is_some() && !local_only.load(Ordering::Relaxed)),
        "Нет доступной рабочей копии LiWo"
    );
    let game_lock = match profile_lock(profile) {
        Ok(guard) => guard,
        Err(error) if profile_is_locked(&error) => return Ok(Outcome::AlreadyRunning),
        Err(error) => return Err(error.into()),
    };
    game_setup::prepare_profile(
        profile,
        offers.pack,
        local_only,
        |message, fraction, installed| {
            progress(Progress::Game {
                message: message.into(),
                fraction,
                installed,
            });
        },
    )?;
    drop(game_lock);
    let update = update.filter(|_| !local_only.load(Ordering::Relaxed));
    let updater_exe = std::env::current_exe()?;
    activate(&directory, update, &available, &mut progress, |candidate| {
        let accepts_ready_file = common::version(&candidate.version)? >= [1, 4, 34];
        launch(
            profile,
            &directory,
            &candidate.executable,
            Some((
                installed_updater.unwrap_or(&updater_exe),
                installed_updater.is_some(),
            )),
            accepts_ready_file,
            local_only.load(Ordering::Relaxed),
            READY_TIMEOUT,
        )?;
        Ok(())
    })
}

/// Use the same content-addressed cache as LiWoUpdater, including older installations.
/// Only the updater activates the executable and records the fallback version.
pub fn prefetch(profile: &Path, manifest: &Value,
                progress: &mut dyn FnMut(&str, f32) -> Result<()>) -> Result<()> {
    let offer = updater::verify(manifest.clone())?;
    updater::accept_offer(profile, &offer)?;
    let directory = profile.join("standalone-updater");
    create_plain_directory(&directory)?;
    create_plain_directory(&directory.join("releases"))?;
    let candidate = Candidate::resolve(Release::Published(offer.clone()), &directory, None)?;
    ensure!(!candidate.marker().exists(), "Эта версия LiWo ранее не запустилась");
    create_plain_directory(candidate.executable.parent().unwrap())?;
    crate::pack::ensure_plain(&candidate.executable)?;
    updater::fetch_launcher(&candidate.executable, &offer, progress)?;
    ensure!(candidate.available(), "Не удалось проверить скачанный лаунчер");
    Ok(())
}

fn find_update(
    directory: &Path,
    available: &[Candidate],
    manifest: LauncherOffer,
    local_only: &AtomicBool,
    progress: &mut impl FnMut(Progress),
) -> Result<Option<Candidate>> {
    let ver = common::version(manifest["version"].as_str().context("Версия LiWo")?)?;
    if local_only.load(Ordering::Relaxed)
        || available
            .iter()
            .any(|candidate| common::version(&candidate.version).is_ok_and(|v| v >= ver))
    {
        return Ok(None);
    }
    let candidate = Candidate::resolve(Release::Published(manifest.clone()), directory, None)?;
    if candidate.marker().is_file() {
        return Ok(None);
    }
    create_plain_directory(candidate.executable.parent().unwrap())?;
    updater::fetch_launcher(
        &candidate.executable,
        &manifest,
        &mut |label, fraction| {
            ensure!(
                !local_only.load(Ordering::Relaxed),
                "Загрузка обновления отменена"
            );
            progress(Progress::Downloading {
                version: label.into(),
                fraction,
            });
            Ok(())
        },
    )?;
    ensure!(candidate.available(), "Скачанный LiWo не прошёл проверку");
    Ok(Some(candidate))
}

fn activate(
    directory: &Path,
    update: Option<Candidate>,
    available: &[Candidate],
    progress: &mut impl FnMut(Progress),
    mut launch: impl FnMut(&Candidate) -> Result<()>,
) -> Result<Outcome> {
    let mut failed = false;
    let mut seen = Vec::new();
    for candidate in update.iter().chain(available) {
        if seen.contains(&candidate.sha256) {
            continue;
        }
        seen.push(candidate.sha256.clone());
        progress(Progress::Launching {
            version: candidate.version.clone(),
            fallback: failed,
        });
        if let Err(error) = launch(candidate) {
            record_error(directory, &error);
            let _ = common::write(&candidate.marker(), b"startup");
            failed = true;
            continue;
        }
        let previous = available.iter().find(|older| {
            older.sha256 != candidate.sha256
                && !seen.contains(&older.sha256)
                && !older.marker().is_file()
        });
        let installation = Installation {
            active: Some(candidate.release.clone()),
            previous: previous.map(|older| older.release.clone()),
        };
        if let Err(error) = serde_json::to_value(installation)
            .map_err(anyhow::Error::from)
            .and_then(|value| common::save(&directory.join("state.json"), &value))
        {
            record_error(directory, &error);
        }
        return Ok(Outcome::Started {
            version: candidate.version.clone(),
            fallback: failed,
        });
    }
    bail!(
        "Не удалось открыть доступные версии LiWo. Подробности в standalone-updater/last-error.log"
    )
}

fn launch(
    profile: &Path,
    directory: &Path,
    executable: &Path,
    updater_entry: Option<(&Path, bool)>,
    ready_file: bool,
    skipped: bool,
    timeout: Duration,
) -> Result<Child> {
    let ready = directory.join(format!("{}.ready", uuid::Uuid::new_v4()));
    let mut command = Command::new(executable);
    crate::session::handoff(&mut command);
    command.arg("--profile").arg(profile);
    if let Some((updater_exe, managed_location)) = updater_entry {
        command
            .env(crate::paths::UPDATER_EXE, updater_exe)
            .env(
                crate::paths::MANAGED_LOCATION,
                if managed_location { "1" } else { "0" },
            )
            .env(
                crate::paths::INNO_PREVIEW_ENV,
                if managed_location && crate::paths::uses_inno_preview() {
                    "1"
                } else {
                    "0"
                },
            );
    }
    if skipped { command.arg("--skip-auto-update"); }
    if ready_file {
        command.arg("--managed-updater").arg("--ready").arg(&ready);
    }
    let mut child = command.spawn().context("Не удалось запустить EXE LiWo")?;
    let result = wait_ready(&mut child, &ready, ready_file, timeout);
    let _ = fs::remove_file(ready);
    if let Err(error) = result {
        let _ = child.kill();
        let _ = child.wait();
        return Err(error);
    }
    Ok(child)
}

fn wait_ready(child: &mut Child, ready: &Path, ready_file: bool, timeout: Duration) -> Result<()> {
    let started = Instant::now();
    let mut shown = None;
    loop {
        if let Some(status) = child.try_wait()? {
            bail!("LiWo завершился во время запуска ({status})");
        }
        if let Some(first) = shown {
            if Instant::elapsed(&first) >= READY_STABILITY {
                return Ok(());
            }
        } else if started.elapsed() >= timeout {
            bail!("LiWo не открыл окно за отведённое время");
        } else {
            let visible = if ready_file {
                fs::read(ready).is_ok_and(|bytes| bytes == b"ready")
            } else {
                legacy_window_is_visible(child.id())
            };
            if visible {
                shown = Some(Instant::now());
            }
        }
        thread::sleep(Duration::from_millis(100));
    }
}

fn legacy_window_is_visible(pid: u32) -> bool {
    use windows::Win32::{
        Foundation::{BOOL, HWND, LPARAM},
        UI::WindowsAndMessaging::{
            EnumWindows, GetClassNameW, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
        },
    };
    unsafe extern "system" fn check(window: HWND, parameter: LPARAM) -> BOOL {
        let expected = &mut *(parameter.0 as *mut (u32, bool));
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        if pid == expected.0 && IsWindowVisible(window).as_bool() {
            let mut title = [0; 16];
            let mut class = [0; 64];
            let title_len = GetWindowTextW(window, &mut title);
            let class_len = GetClassNameW(window, &mut class);
            if title_len == 4
                && title[..4] == [76, 105, 87, 111]
                && class_len > 0
                && String::from_utf16_lossy(&class[..class_len as usize]) != "#32770"
            {
                expected.1 = true;
                return BOOL(0);
            }
        }
        BOOL(1)
    }
    let mut target = (pid, false);
    unsafe {
        let _ = EnumWindows(
            Some(check),
            LPARAM((&mut target as *mut (u32, bool)) as isize),
        );
    }
    target.1
}

#[cfg(test)]
mod tests {
    use super::*;

    fn candidate(version: &str, path: &Path, release: Release) -> Candidate {
        Candidate {
            release,
            version: version.into(),
            sha256: common::hash(path).unwrap(),
            bytes: Some(fs::metadata(path).unwrap().len()),
            executable: path.into(),
        }
    }

    #[test]
    fn signed_channel_upgrade_and_no_repeat() {
        let Some(old) = std::env::var_os("LIWO_UPGRADE_FROM_59") else { return };
        let dir = tempfile::tempdir().unwrap();
        let prior = candidate("1.4.59", Path::new(&old), Release::Bundle);
        let manifest = updater::latest_manifest().unwrap();
        let flag = AtomicBool::new(false);
        let next = find_update(dir.path(), std::slice::from_ref(&prior), manifest.clone(), &flag, &mut |_| {}).unwrap().unwrap();
        assert!(next.available());
        assert!(find_update(dir.path(), std::slice::from_ref(&next), manifest, &flag, &mut |_| {}).unwrap().is_none());
        let target = next.version.clone();
        let outcome = activate(dir.path(), Some(next), &[prior], &mut |_| {}, |verified| {
            ensure!(verified.available(), "Invalid release");
            Ok(())
        }).unwrap();
        assert!(matches!(outcome, Outcome::Started{version, fallback:false} if version == target));
        let state: Installation = serde_json::from_value(common::read(&dir.path().join("state.json")).unwrap()).unwrap();
        assert!(matches!(state.previous, Some(Release::Bundle)));
        let Some(Release::Published(saved)) = state.active else { panic!() };
        assert_eq!(updater::verify(saved).unwrap()["version"], target);
    }

    #[test]
    fn damaged_bundle_is_never_selected() {
        let temp = tempfile::tempdir().unwrap();
        let sha = format!("{:x}", Sha256::digest(b"expected"));
        let bundled = Bundle {
            bytes: b"tampered",
            sha256: &sha,
        };
        let selected = Candidate::resolve(Release::Bundle, temp.path(), Some(&bundled)).unwrap();
        assert!(selected.adopt_bundle(&bundled).is_err());
        assert!(!selected.available());
        selected
            .adopt_bundle(&Bundle {
                bytes: b"expected",
                ..bundled
            })
            .unwrap();
        assert!(selected.available());
    }

    #[test]
    fn rollback_starts_previous_process_and_remembers_bad_release() {
        let (Some(ok), Some(bad)) = (
            std::env::var_os("LIWO_BOOTSTRAP_OK"),
            std::env::var_os("LIWO_BOOTSTRAP_BROKEN"),
        ) else {
            return;
        };
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let working = root.join("known.exe");
        let broken = root.join("broken.exe");
        fs::copy(ok, &working).unwrap();
        fs::copy(bad, &broken).unwrap();
        let active = candidate("1.4.42", &working, Release::Bundle);
        let update = candidate("1.4.43", &broken, Release::Published(Value::Null));
        let marker = update.marker();
        let mut child = None;
        let result = activate(root, Some(update), &[active], &mut |_| {}, |candidate| {
            child = Some(launch(
                root,
                root,
                &candidate.executable,
                None,
                true,
                false,
                Duration::from_secs(5),
            )?);
            Ok(())
        });
        if let Some(mut child) = child {
            child.kill().unwrap();
            child.wait().unwrap();
        }
        assert!(
            matches!(result.unwrap(), Outcome::Started { version, fallback: true } if version == "1.4.42")
        );
        assert_eq!(fs::read(marker).unwrap(), b"startup");
        let state: Installation =
            serde_json::from_value(common::read(&root.join("state.json")).unwrap()).unwrap();
        assert!(matches!(state.active, Some(Release::Bundle)));
    }
}
