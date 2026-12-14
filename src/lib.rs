pub mod telemetry;
pub mod session;
pub mod delta;
#[cfg(windows)] pub mod bootstrap;
pub mod common;
pub mod components;
#[cfg_attr(unix,path="unix_desktop.rs")] pub mod desktop;
pub mod game_setup;
pub mod install;
#[cfg(windows)] pub mod location;
pub mod pack;
pub mod mod_signatures;
#[cfg_attr(unix,path="unix_paths.rs")] pub mod paths;
pub mod repair;
pub mod updater;

use fs2::FileExt;
use std::{fs, io, path::Path};

pub fn preview_binary(path: &Path) -> bool {
    path.file_stem()
        .is_some_and(|name| name.eq_ignore_ascii_case("LiWo-Preview"))
}

pub fn profile_lock(root: &Path) -> io::Result<fs::File> {
    fs::create_dir_all(root)?;
    let file = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("launcher.lock"))?;
    FileExt::try_lock_exclusive(&file)?;
    Ok(file)
}

pub fn profile_is_locked(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::WouldBlock || matches!(error.raw_os_error(), Some(32 | 33 | 158))
}
