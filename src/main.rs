#![cfg_attr(not(test), windows_subsystem = "windows")]
mod art;
mod auth;
mod game;
mod official;
mod graphics;
mod performance;
mod links;
mod report;
mod season;
mod server;
mod server_list;
mod settings;
mod ui;
#[cfg(windows)] mod uninstall;

use anyhow::{Context, Result};
use fs2::FileExt;
use liwo::{
    common, desktop, game_setup, pack, paths, preview_binary, profile_is_locked, profile_lock,
    repair, updater,
};
use std::{
    fs,
    path::{Path, PathBuf},
};

fn default_profile(local: &Path, preview: bool) -> PathBuf {
    if cfg!(feature="cross-preview"){return local.join("LiWo-Cross-Preview")}
    if preview {
        return local.join("LiWoRustPreview");
    }
    #[cfg(unix)] return local.join("LiWo");
    #[cfg(windows)] let root = local.join("LiWoRust");
    #[cfg(windows)] {
    let legacy = local.join("LeshyStatesLauncher");
    if !root.join("installed.json").exists() && legacy.join("installed.json").is_file() {
        legacy
    } else {
        root
    }
}}

#[cfg(windows)]
#[link(name = "user32")]
extern "system" {
    fn FindWindowW(class: *const u16, title: *const u16) -> isize;
    fn ShowWindow(hwnd: isize, show: i32) -> i32;
    fn SetForegroundWindow(hwnd: isize) -> i32;
    fn MessageBoxW(hwnd: isize, text: *const u16, title: *const u16, flags: u32) -> i32;
}
#[cfg(unix)] fn dialog(message:&str){eprintln!("{message}")}
#[cfg(unix)] fn focus(){}
#[cfg(windows)] fn dialog(message: &str) {
    let text = paths::wide(message.as_ref());
    let title = paths::wide("LiWo".as_ref());
    unsafe {
        MessageBoxW(0, text.as_ptr(), title.as_ptr(), 0x10);
    }
}
#[cfg(windows)] fn focus() {
    let title = paths::wide("LiWo".as_ref());
    let hwnd = unsafe { FindWindowW(std::ptr::null(), title.as_ptr()) };
    if hwnd != 0 {
        unsafe {
            ShowWindow(hwnd, 9);
            SetForegroundWindow(hwnd);
        }
    }
}
fn run() -> Result<()> {
    if let Some(pid) = paths::after_pid() {
        paths::wait_for_exit(pid);
    }
    #[cfg(unix)] let local=paths::data_home()?;
    #[cfg(windows)] let local =
        PathBuf::from(std::env::var_os("LOCALAPPDATA").context("Папка LOCALAPPDATA недоступна")?);
    let exe = std::env::current_exe()?;
    let managed_update = cfg!(windows) && !cfg!(feature="cross-preview") && (common::MSIX_BUILD || std::env::args_os().any(|argument| argument == "--managed-updater"));
    let mut ancestors = exe.ancestors().skip(2);
    if !managed_update
        && ancestors
            .next()
            .and_then(Path::file_name)
            .is_some_and(|name| name == "releases")
        && ancestors
            .next()
            .and_then(Path::file_name)
            .is_some_and(|name| name == "standalone-updater")
    {
        anyhow::bail!("Запустите LiWoUpdater.exe, чтобы открыть LiWo.");
    }
    let exe_is_preview = cfg!(feature="cross-preview") || preview_binary(&exe);
    let override_root = std::env::args_os()
        .skip_while(|arg| arg != "--profile")
        .nth(1)
        .map(PathBuf::from);
    let original_root = match override_root {
        Some(root) => root,
        None if common::MSIX_BUILD => {
            paths::msix_profile(&local).context("Папка данных пакета LiWo")?
        }
        None => default_profile(&local, exe_is_preview),
    };
    fs::create_dir_all(&original_root)?;
    let root = if common::MSIX_BUILD { original_root } else { paths::compatible_path(&original_root)? };
    let canonical = fs::canonicalize(&root)?;
    let is_default = |preview| {
        fs::canonicalize(default_profile(&local, preview)).is_ok_and(|path| path == canonical)
    };
    let preview = exe_is_preview || is_default(true);
    let use_default_shortcuts = is_default(preview);
    #[cfg(windows)] if !common::MSIX_BUILD && std::env::args_os().any(|arg| arg == "--create-shortcuts") {
        let prefs = settings::Settings::read(&root);
        let winter = prefs
            .winter_theme(season::winter_year(chrono::Local::now().date_naive()))
            .is_some();
        return desktop::shortcuts(&root, preview, use_default_shortcuts, winter, true);
    }
    let ready = std::env::args_os()
        .skip_while(|arg| arg != "--ready")
        .nth(1)
        .map(PathBuf::from);
    let lock = match profile_lock(&root) {
        Ok(file) => file,
        Err(err) if profile_is_locked(&err) => {
            focus();
            return Ok(());
        }
        Err(err) => return Err(err.into()),
    };
    if cfg!(windows) && !cfg!(feature="cross-preview") && ready.is_none() && !managed_update {
        // A running child takes its own profile lock before it creates the window.
        FileExt::unlock(&lock)?;
        match updater::redirect(&root) {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(error) => {
                let _ = common::write(
                    &root.join("liwo-update-error.log"),
                    error.to_string().as_bytes(),
                );
            }
        }
        if FileExt::try_lock_exclusive(&lock).is_err() {
            focus();
            return Ok(());
        }
    }
    pack::recover(&root)?;
    #[cfg(unix)] liwo::paths::import_legacy(&root)?;
    let prefs = settings::Settings::read(&root);
    let winter = prefs
        .winter_theme(season::winter_year(chrono::Local::now().date_naive()))
        .is_some();
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_icon(icon(winter))
            .with_inner_size([1160.0, 728.0])
            .with_min_inner_size([850.0, 650.0]),
        ..Default::default()
    };
    let reopen = eframe::run_native(
        "LiWo",
        options,
        Box::new(move |cc| {
            Ok(Box::new(ui::LiWo::new(
                cc,
                root,
                ready,
                prefs,
                preview,
                use_default_shortcuts,
                managed_update,
            )))
        }),
    )
    .map_err(|e| anyhow::anyhow!("{e}"));
    drop(lock);
    reopen
}
fn icon(winter: bool) -> std::sync::Arc<eframe::egui::IconData> {
    let raw = if winter {
        include_bytes!("../assets/liwo-winter-icon.png").as_slice()
    } else {
        include_bytes!("../assets/launcher.ico").as_slice()
    };
    let data = image::load_from_memory(raw)
        .map(|image| {
            let image = image.into_rgba8();
            eframe::egui::IconData {
                width: image.width(),
                height: image.height(),
                rgba: image.into_raw(),
            }
        })
        .unwrap_or_default();
    std::sync::Arc::new(data)
}
fn main() {
    liwo::session::begin();
    if let Err(error) = run() {
        dialog(&format!("Не удалось открыть LiWo\n\n{error:#}"));
    }
}
