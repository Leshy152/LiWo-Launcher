use anyhow::{ensure, Context, Result};
use eframe::egui::Color32;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::{
    ffi::OsString,
    os::windows::ffi::OsStringExt,
    path::{Path, PathBuf},
};
use windows::{
    core::{ComInterface, PCWSTR, PWSTR},
    Win32::{
        Foundation::HWND,
        Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_COLOR_NONE},
        System::Com::{
            CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ,
        },
        UI::Shell::{
            FOLDERID_Desktop, FOLDERID_Programs, FileOpenDialog, IFileOpenDialog, IShellLinkW,
            SHChangeNotify, SHGetKnownFolderPath, ShellLink, FOS_FORCEFILESYSTEM, FOS_PICKFOLDERS,
            KF_FLAG_DEFAULT, SHCNE_UPDATEITEM, SHCNF_PATHW, SIGDN_FILESYSPATH, SLGP_RAWPATH,
        },
    },
};

const INSTALL_SHORTCUT: &str = "LiWo Launcher";
const INSTALL_SHORTCUT_DESCRIPTION: &str = "LiWo Launcher (LiWoUpdater)";
const INNO_SHORTCUT_DESCRIPTION: &str = "LiWo Launcher (Inno Preview)";

fn hwnd(window: &impl HasWindowHandle) -> HWND {
    match window.window_handle().map(|handle| handle.as_raw()) {
        Ok(RawWindowHandle::Win32(window)) => HWND(window.hwnd.get()),
        _ => HWND(0),
    }
}

pub fn chrome(window: &impl HasWindowHandle, caption: Color32) {
    let handle = hwnd(window);
    if handle.0 == 0 {
        return;
    }
    let rgb = |c: Color32| u32::from(c.r()) | (u32::from(c.g()) << 8) | (u32::from(c.b()) << 16);
    unsafe {
        for (attr, value) in [
            (20, 1),
            (34, DWMWA_COLOR_NONE),
            (35, rgb(caption)),
            (36, 0xf5f8ed),
        ] {
            let _ = DwmSetWindowAttribute(
                handle,
                windows::Win32::Graphics::Dwm::DWMWINDOWATTRIBUTE(attr),
                (&value as *const u32).cast(),
                4,
            );
        }
    }
}

struct Apartment(bool);
impl Apartment {
    fn start() -> Result<Self> {
        match unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) } {
            Ok(()) => Ok(Self(true)),
            Err(error) if error.code().0 == 0x80010106_u32 as i32 => Ok(Self(false)),
            Err(error) => Err(error.into()),
        }
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        if self.0 {
            unsafe { CoUninitialize() }
        }
    }
}
unsafe fn take_path(path: PWSTR) -> Result<PathBuf> {
    let value = path.to_string();
    CoTaskMemFree(Some(path.0.cast()));
    Ok(PathBuf::from(value?))
}

pub fn choose_path(window: HWND, folder: bool, title: &str) -> Result<Option<PathBuf>> {
    let _com = Apartment::start()?;
    unsafe {
        let dialog: IFileOpenDialog =
            CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)?;
        let mut options = dialog.GetOptions()? | FOS_FORCEFILESYSTEM;
        if folder {
            options |= FOS_PICKFOLDERS;
        }
        dialog.SetOptions(options)?;
        let title = crate::paths::wide(title.as_ref());
        dialog.SetTitle(PCWSTR(title.as_ptr()))?;
        if let Err(error) = dialog.Show(window) {
            if error.code().0 == 0x800704c7_u32 as i32 {
                return Ok(None);
            }
            return Err(error.into());
        }
        let item = dialog.GetResult()?;
        Ok(Some(take_path(item.GetDisplayName(SIGDN_FILESYSPATH)?)?))
    }
}

pub fn window_handle(window: &impl HasWindowHandle) -> HWND {
    hwnd(window)
}

pub fn physical_gib() -> Option<u32> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetPhysicallyInstalledSystemMemory(kib: *mut u64) -> i32;
    }
    let mut kib = 0;
    if unsafe { GetPhysicallyInstalledSystemMemory(&mut kib) } != 0 {
        Some(((kib + 524288) / 1048576).max(2) as u32)
    } else {
        None
    }
}

pub fn shortcuts(
    profile: &Path,
    preview: bool,
    default_profile: bool,
    winter: bool,
    create: bool,
) -> Result<()> {
    let _com = Apartment::start()?;
    let updater = crate::paths::updater_exe();
    let managed = updater.is_some();
    let exe = updater.map_or_else(std::env::current_exe, Ok)?;
    let title = if crate::paths::uses_managed_location() {
        INSTALL_SHORTCUT
    } else if managed {
        "LiWo Updater"
    } else if preview {
        "LiWo Preview"
    } else {
        "LiWo Launcher"
    };
    let inno = crate::paths::uses_managed_location() && crate::paths::uses_inno_preview();
    let args = if inno {
        crate::paths::INNO_PREVIEW_ARG.into()
    } else if crate::paths::uses_managed_location()
        || (!managed && default_profile && (!preview || crate::preview_binary(&exe)))
    {
        String::new()
    } else {
        let path = profile.to_string_lossy();
        let escape = if path.ends_with('\\') { "\\" } else { "" };
        format!("--profile \"{path}{escape}\"")
    };
    let shortcut = Shortcut {
        exe: &exe,
        title,
        description: if inno {
            INNO_SHORTCUT_DESCRIPTION
        } else if crate::paths::uses_managed_location() {
            INSTALL_SHORTCUT_DESCRIPTION
        } else {
            title
        },
        args: &args,
        default_profile,
    };
    let mut result = Ok(());
    for folder in [FOLDERID_Desktop, FOLDERID_Programs] {
        let update = shortcut.write_in(&folder, winter, create);
        if update.is_err() {
            result = update;
        }
    }
    result
}

pub fn install_shortcut(exe: &Path) -> Result<()> {
    use chrono::Datelike;
    let _com = Apartment::start()?;
    let winter = matches!(chrono::Local::now().month(), 12 | 1 | 2);
    installation_link(exe, crate::paths::uses_inno_preview()).write_in(
        &FOLDERID_Desktop,
        winter,
        true,
    )
}

fn installation_link(exe: &Path, inno: bool) -> Shortcut<'_> {
    Shortcut {
        exe,
        title: INSTALL_SHORTCUT,
        description: if inno {
            INNO_SHORTCUT_DESCRIPTION
        } else {
            INSTALL_SHORTCUT_DESCRIPTION
        },
        args: if inno {
            crate::paths::INNO_PREVIEW_ARG
        } else {
            ""
        },
        default_profile: true,
    }
}

struct Shortcut<'a> {
    exe: &'a Path,
    title: &'a str,
    description: &'a str,
    args: &'a str,
    default_profile: bool,
}

impl Shortcut<'_> {
    fn write_in(&self, folder: &windows::core::GUID, winter: bool, create: bool) -> Result<()> {
        unsafe {
            let path = take_path(SHGetKnownFolderPath(folder, KF_FLAG_DEFAULT, None)?)?
                .join(format!("{}.lnk", self.title));
            if self.write(&path, winter, create)? {
                let text = crate::paths::wide(path.as_os_str());
                SHChangeNotify(
                    SHCNE_UPDATEITEM,
                    SHCNF_PATHW,
                    Some(text.as_ptr().cast()),
                    None,
                );
            }
        }
        Ok(())
    }

    fn write(&self, path: &Path, winter: bool, create: bool) -> Result<bool> {
        if !create && !path.is_file() {
            return Ok(false);
        }
        let icon_id = if winter { -2 } else { -1 };
        let canonical_exe = self.exe.canonicalize()?;
        let decode = |buffer: &[u16]| {
            let length = buffer
                .iter()
                .position(|&ch| ch == 0)
                .unwrap_or(buffer.len());
            OsString::from_wide(&buffer[..length])
        };
        unsafe {
            let text = crate::paths::wide(path.as_os_str());
            let exe_text = crate::paths::wide(self.exe.as_os_str());
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            let persist: IPersistFile = link.cast()?;
            if path.exists() {
                persist.Load(PCWSTR(text.as_ptr()), STGM_READ)?;
                let mut buffer = vec![0u16; 32768];
                link.GetPath(&mut buffer, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)?;
                let target = PathBuf::from(decode(&buffer));
                buffer.fill(0);
                link.GetArguments(&mut buffer)?;
                let previous_args = decode(&buffer);
                let same_args = previous_args == self.args;
                buffer.fill(0);
                link.GetDescription(&mut buffer)?;
                let description = decode(&buffer);
                let same_target = target
                    .canonicalize()
                    .is_ok_and(|path| path == canonical_exe);
                let managed = description == self.description;
                let old_preview = self.title == "LiWo Preview"
                    && description.is_empty()
                    && target
                        .file_name()
                        .is_some_and(|name| name.eq_ignore_ascii_case("LiWo-Preview.exe"));
                let adopt = create
                    && (managed || old_preview)
                    && (same_args || (self.default_profile && previous_args.is_empty()));
                if !(adopt || (same_args && same_target)) {
                    if !create {
                        return Ok(false);
                    }
                    anyhow::bail!(
                        "Ярлык {} ведёт к другому приложению или профилю",
                        path.display()
                    );
                }
                buffer.fill(0);
                let mut index = 0;
                link.GetIconLocation(&mut buffer, &mut index)?;
                let icon_path = PathBuf::from(decode(&buffer));
                if same_target
                    && same_args
                    && managed
                    && index == icon_id
                    && icon_path
                        .canonicalize()
                        .is_ok_and(|path| path == canonical_exe)
                {
                    return Ok(false);
                }
            } else {
                ensure!(create, "Ярлык не найден");
            }
            link.SetPath(PCWSTR(exe_text.as_ptr()))?;
            let folder = crate::paths::wide(self.exe.parent().context("Папка LiWo")?.as_os_str());
            link.SetWorkingDirectory(PCWSTR(folder.as_ptr()))?;
            link.SetArguments(PCWSTR(crate::paths::wide(self.args.as_ref()).as_ptr()))?;
            link.SetDescription(PCWSTR(
                crate::paths::wide(self.description.as_ref()).as_ptr(),
            ))?;
            link.SetIconLocation(PCWSTR(exe_text.as_ptr()), icon_id)?;
            persist.Save(PCWSTR(text.as_ptr()), true)?;
            Ok(true)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_shortcut_points_to_installed_updater_and_respects_name_collisions() {
        let _com = Apartment::start().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let installer = folder.path().join("LiWoUpdater.exe");
        let existing = folder.path().join("LiWo.exe");
        std::fs::write(&installer, b"updater").unwrap();
        std::fs::write(&existing, b"existing installation").unwrap();
        let proposed = installation_link(&installer, false);
        assert_eq!(proposed.title, "LiWo Launcher");
        assert!(proposed.args.is_empty());
        let path = folder.path().join(format!("{}.lnk", proposed.title));
        let standard = Shortcut {
            exe: &existing,
            title: "LiWo Launcher",
            description: "LiWo Launcher",
            args: "",
            default_profile: true,
        };
        standard.write(&path, false, true).unwrap();
        assert!(proposed.write(&path, true, true).is_err());
        assert!(!standard.write(&path, false, false).unwrap());
        let fresh = folder.path().join("fresh.lnk");
        assert!(proposed.write(&fresh, true, true).unwrap());
        assert!(!proposed.write(&fresh, true, false).unwrap());
    }
    use std::fs;
    #[test]
    fn windows_shortcut_uses_both_icon_ids_and_keeps_target() {
        let _com = Apartment::start().unwrap();
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("Isolated test LiWo.lnk");
        let exe = std::env::current_exe().unwrap();
        let shortcut = Shortcut {
            exe: &exe,
            title: "Isolated LiWo",
            description: "Isolated LiWo",
            args: "",
            default_profile: true,
        };
        assert!(shortcut.write(&path, true, true).unwrap());
        let read_index = || unsafe {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
            let persist: IPersistFile = link.cast().unwrap();
            let name = crate::paths::wide(path.as_os_str());
            persist.Load(PCWSTR(name.as_ptr()), STGM_READ).unwrap();
            let mut buffer = [0u16; 32768];
            let mut index = 0;
            link.GetIconLocation(&mut buffer, &mut index).unwrap();
            index
        };
        assert_eq!(read_index(), -2);
        assert!(shortcut.write(&path, false, false).unwrap());
        assert_eq!(read_index(), -1);
        assert!(!shortcut.write(&path, false, false).unwrap());
        let other_exe = temp.path().join("another.exe");
        fs::copy(&exe, &other_exe).unwrap();
        let other = Shortcut {
            exe: &other_exe,
            title: "Different launcher",
            description: "Different launcher",
            args: "",
            default_profile: true,
        };
        assert!(!other.write(&path, true, false).unwrap());
        assert!(other.write(&path, true, true).is_err());
        fs::remove_file(other_exe).unwrap();
    }
}
