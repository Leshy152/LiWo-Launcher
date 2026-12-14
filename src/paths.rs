use std::env;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
#[link(name = "kernel32")]
extern "system" {
    fn GetShortPathNameW(path: *const u16, buffer: *mut u16, size: u32) -> u32;
    fn QueryDosDeviceW(name: *const u16, buffer: *mut u16, size: u32) -> u32;
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> isize;
    fn WaitForSingleObject(handle: isize, millis: u32) -> u32;
    fn CloseHandle(handle: isize) -> i32;
    fn GetCurrentPackageFamilyName(length: *mut u32, name: *mut u16) -> i32;
}

pub fn msix_profile(local: &Path) -> io::Result<PathBuf> {
    const NO_PACKAGE: i32 = 15700;
    let mut buffer = [0u16; 128];
    let mut length = buffer.len() as u32;
    match unsafe { GetCurrentPackageFamilyName(&mut length, buffer.as_mut_ptr()) } {
        0 => {
            let family = OsString::from_wide(&buffer[..length as usize - 1]);
            Ok(local.join("Packages").join(family).join("LocalState"))
        }
        NO_PACKAGE => Ok(local.join("LiWoMsixPreview")),
        code => Err(io::Error::from_raw_os_error(code)),
    }
}

pub(crate) const UPDATER_EXE: &str = "LIWO_MANAGED_UPDATER_EXE";
pub(crate) const MANAGED_LOCATION: &str = "LIWO_MANAGED_LOCATION";
pub(crate) const INNO_PREVIEW_ENV: &str = "LIWO_MANAGED_INNO_PREVIEW";
pub const INNO_PREVIEW_ARG: &str = "--inno-preview";
pub const INNO_PREVIEW_MARKER: &str = ".liwo-inno-preview";
pub const INNO_PROGRAM_MARKER: &str = ".liwo-inno-program";

pub fn inno_program_installation(exe: &Path) -> bool {
    exe.parent()
        .is_some_and(|folder| folder.join(INNO_PROGRAM_MARKER).is_file())
}

pub fn uses_inno_preview() -> bool {
    env::var_os(INNO_PREVIEW_ENV).is_some_and(|value| value == "1")
        || env::args_os().any(|arg| arg == INNO_PREVIEW_ARG)
        || env::current_exe().ok().is_some_and(|exe| {
            inno_program_installation(&exe)
                || exe
                    .parent()
                    .is_some_and(|folder| folder.join(INNO_PREVIEW_MARKER).is_file())
        })
}

pub fn updater_exe() -> Option<PathBuf> {
    env::var_os(UPDATER_EXE)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
}

pub fn uses_managed_location() -> bool {
    env::var_os(MANAGED_LOCATION).is_some_and(|value| value == "1")
}

pub fn after_pid() -> Option<u32> {
    env::args_os()
        .skip_while(|arg| arg != "--after")
        .nth(1)?
        .to_str()?
        .parse()
        .ok()
}

pub fn wait_for_exit(pid: u32) {
    unsafe {
        let process = OpenProcess(0x00100000, 0, pid);
        if process != 0 {
            WaitForSingleObject(process, 15000);
            CloseHandle(process);
        }
    }
}
pub fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

fn ascii(path: &Path) -> bool {
    path.as_os_str().encode_wide().all(|c| c < 128)
}

fn short_path(path: &Path) -> Option<PathBuf> {
    let input = wide(path.as_os_str());
    let count = unsafe { GetShortPathNameW(input.as_ptr(), std::ptr::null_mut(), 0) };
    if count == 0 {
        return None;
    }
    let mut out = vec![0; count as usize];
    let len = unsafe { GetShortPathNameW(input.as_ptr(), out.as_mut_ptr(), count) };
    if len == 0 || len >= count {
        return None;
    }
    let short = PathBuf::from(OsString::from_wide(&out[..len as usize]));
    ascii(&short).then_some(short)
}

fn device(letter: char) -> io::Result<Option<OsString>> {
    let name = wide(OsStr::new(&format!("{letter}:")));
    let mut out = vec![0; 32768];
    let len = unsafe { QueryDosDeviceW(name.as_ptr(), out.as_mut_ptr(), out.len() as u32) };
    if len == 0 {
        let err = io::Error::last_os_error();
        return if err.kind() == io::ErrorKind::NotFound {
            Ok(None)
        } else {
            Err(err)
        };
    }
    let end = out.iter().position(|&c| c == 0).unwrap_or(len as usize);
    Ok(Some(OsString::from_wide(&out[..end])))
}

// SUBST creates a drive in the user's logon session. Reuse an existing alias;
// keep it available for the game and for the original launcher's update handoff.
fn maps_to(value: &OsStr, target: &Path) -> bool {
    let name = value.to_string_lossy();
    name.strip_prefix(r"\??\")
        .and_then(|path| fs::canonicalize(path).ok())
        .as_deref()
        == Some(target)
}

fn mapped_path(path: &Path) -> io::Result<PathBuf> {
    let target = fs::canonicalize(path)?;
    let mut free = Vec::new();
    for letter in ('D'..='Z').rev() {
        let drive = PathBuf::from(format!("{letter}:\\"));
        match device(letter)? {
            None => free.push(letter),
            Some(value) if maps_to(&value, &target) => return Ok(drive),
            _ => {}
        }
    }
    let system =
        env::var_os("SystemRoot").ok_or_else(|| io::Error::other("SystemRoot отсутствует"))?;
    for letter in free {
        let drive = PathBuf::from(format!("{letter}:\\"));
        let status = Command::new(Path::new(&system).join("System32/subst.exe"))
            .arg(format!("{letter}:"))
            .arg(path)
            .creation_flags(0x08000000)
            .status()?;
        if status.success() && device(letter)?.is_some_and(|v| maps_to(&v, &target)) {
            return Ok(drive);
        }
    }
    Err(io::Error::other(
        "Не удалось создать буквенный путь к папке. Проверьте доступность свободной буквы диска.",
    ))
}

pub fn compatible_path(path: &Path) -> io::Result<PathBuf> {
    let path = std::path::absolute(path)?;
    if ascii(&path) {
        return Ok(path);
    }
    if let Some(short) = short_path(&path) {
        return Ok(short);
    }
    mapped_path(&path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn relative_profile_becomes_absolute_before_java_uses_it() {
        let relative = Path::new(".");
        assert!(compatible_path(relative).unwrap().is_absolute());
    }

    #[test]
    fn mapped_profile_is_reused() {
        let dir = env::temp_dir().join(format!("LiWo-map-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let alias = mapped_path(&dir).unwrap();
        assert_eq!(fs::read_dir(&alias).unwrap().count(), 0);
        assert_eq!(alias, mapped_path(&dir).unwrap());
        let drive = alias.to_string_lossy();
        assert!(Command::new("subst")
            .args([&drive[..2], "/D"])
            .status()
            .unwrap()
            .success());
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn profile_alias_reaches_the_original_files() {
        let dir = env::temp_dir().join(format!("ЛиВо проба {}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let alias = compatible_path(&dir).unwrap();
        assert!(ascii(&alias));
        fs::write(alias.join("check"), b"liwo").unwrap();
        assert_eq!(fs::read(dir.join("check")).unwrap(), b"liwo");
        fs::remove_file(dir.join("check")).unwrap();
        if alias.parent().is_none() {
            let drive = alias.to_string_lossy();
            Command::new("subst")
                .args([&drive[..2], "/D"])
                .status()
                .unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }
}
