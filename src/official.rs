//! Store builds hand off to the user's installed launcher. No account tokens or offline game process.
use anyhow::{ensure,Context,Result};
use std::{path::{Path,PathBuf},process::Command};
use liwo::{pack,common::{write,SERVER}};

pub fn prepare(root:&Path,fast:Option<bool>,progress:&mut impl FnMut(&str,f32)->Result<()>)->Result<()>{
    let (catalog,_)=pack::prepare_launch(root,progress)?;
    let game=root.join("game");
    let mods=game.join("mods");
    for (trigger,name) in [("protection_pixel","liwo-client-performance.jar"),("creeperoverhaul","liwo-cosmetics-timeout-1.0.0.jar")] {
        if mods.read_dir()?.flatten().any(|e|e.file_name().to_string_lossy().to_lowercase().contains(trigger)){
            let data=liwo::components::load(root,name)?;
            if !mods.join(name).exists(){write(&mods.join(name),&data)?;}
        }
    }
    catalog.check_launch(root,false)?;
    crate::settings::graphics(root,false)?;
    crate::settings::apply_models(&game,fast)?;
    crate::server_list::save_favorite(&game,SERVER)?;
    progress("Сборка проверена. Выберите установку LiWo в Minecraft Launcher.",1.)
}
fn desktop_launcher()->Option<PathBuf>{
    ["ProgramFiles(x86)","ProgramFiles"].iter()
        .filter_map(std::env::var_os).map(PathBuf::from).filter(|p|p.is_absolute())
        .map(|p|p.join("Minecraft Launcher").join("MinecraftLauncher.exe"))
        .find(|p|p.is_file())
}
pub fn open()->Result<()>{
    ensure!(cfg!(windows),"Windows only");
    if let Some(exe)=desktop_launcher(){
        Command::new(exe).spawn().context("Не удалось открыть Minecraft Launcher")?;
        return Ok(())
    }
    let windows=PathBuf::from(std::env::var_os("SystemRoot").context("Windows folder missing")?);
    ensure!(windows.is_absolute(),"Windows folder invalid");
    let packages=std::env::var_os("LOCALAPPDATA").map(PathBuf::from).context("LocalAppData missing")?.join("Packages");
    let family="Microsoft.4297127D64EC6_8wekyb3d8bbwe";
    ensure!(packages.join(family).is_dir(),"Установите официальный Minecraft Launcher с minecraft.net и откройте его один раз.");
    Command::new(windows.join("explorer.exe")).arg(format!("shell:AppsFolder\\{family}!Minecraft")).spawn()?;
    Ok(())
}
#[cfg(test)]
mod tests{
    #[test]
    fn missing_profile_cannot_launch(){
        let temp=tempfile::tempdir().unwrap();
        assert!(super::prepare(temp.path(),None,&mut |_,_|Ok(())).is_err());
    }
    #[test]
    #[ignore="opens the installed Minecraft Launcher without starting the game"]
    fn installed_launcher(){super::open().unwrap()}
}
