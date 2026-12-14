use anyhow::{ensure,Context,Result};
use std::{fs,env,os::windows::process::CommandExt,path::{Path,PathBuf},process::Command};

pub fn directory(root:&Path)->Result<PathBuf>{
    ensure!(crate::paths::uses_managed_location() && !crate::paths::uses_inno_preview(),"Откройте установленный LiWoUpdater");
    let path=liwo::location::Location::from_local_app_data()?.current()?.directory;
    let updater=crate::paths::updater_exe().context("Путь к LiWoUpdater")?;
    ensure!(path.is_absolute() && path.parent().is_some() && fs::canonicalize(root)?==fs::canonicalize(&path)? &&
        fs::canonicalize(updater)?==fs::canonicalize(path.join("LiWoUpdater.exe"))? &&
        crate::pack::current(&path).is_some(),"Не удалось подтвердить папку LiWo");
    Ok(path)
}

fn cleanup(path:&Path,personal:bool)->Result<Command>{
    let sys=env::var_os("SystemRoot").context("Windows")?;
    let mut cmd=Command::new(PathBuf::from(sys).join("System32/WindowsPowerShell/v1.0/powershell.exe"));
    cmd.args(["-NoLogo","-NoProfile","-NonInteractive","-WindowStyle","Hidden","-Command"])
        .arg(include_str!("uninstall.ps1"))
        .current_dir(env::temp_dir())
        .creation_flags(0x08000000)
        .env("LIWO_REMOVE_ROOT",path)
        .env("LIWO_REMOVE_PID",std::process::id().to_string())
        .env("LIWO_REMOVE_PERSONAL",if personal{"yes"}else{"no"})
        .env("LIWO_REMOVE_HASH",crate::common::hash(&path.join("LiWoUpdater.exe"))?)
        .env_remove("PSModulePath")
        .env_remove("LIWO_REMOVE_TEST");
    Ok(cmd)
}
pub fn start(root:&Path,shown:&Path,personal:bool)->Result<()> {
    let path=directory(root)?;
    ensure!(path==shown,"Папка LiWo изменилась");
    cleanup(&path,personal)?.spawn()?;
    Ok(())
}

#[test]
fn isolated_removal()->Result<()> {
    for mode in ["keep","all","foreign","mismatch","locked"]{
        let tmp=tempfile::tempdir()?;
        let root=tmp.path().join("Мой LiWo [test]");
        let control=tmp.path().join("LiWoUpdater");
        fs::create_dir_all(&control)?;
        fs::write(control.join("location.lock"),"")?;
        crate::common::save(&control.join("install-location.json"),&serde_json::json!({"directory":if mode=="mismatch"{tmp.path()}else{&root}}))?;
        for name in ["game/mods/a.jar","game/saves/test/level.dat","game/screenshots/pic.png","standalone-updater/updater.lock","standalone-updater/releases/test.exe","LiWoUpdater.exe","credentials/x","launcher.lock","downloads/archive.zip"] {
            let path=root.join(name);
            fs::create_dir_all(path.parent().unwrap())?;
            fs::write(path,"test")?;
        }
        crate::common::save(&root.join("installed.json"),&serde_json::json!({"files":{"mods/a.jar":"test"},"release":{"sha256":"a".repeat(64),"package":"states-client.zip"}}))?;
        if mode=="foreign"{fs::write(root.join("personal.txt"),"keep")?;}
        let _guard=if mode=="locked"{Some(liwo::profile_lock(&root)?)}else{None};
        let result=cleanup(&root,mode!="keep")?.env("LOCALAPPDATA",tmp.path()).env("LIWO_REMOVE_TEST","1").env("LIWO_REMOVE_PID","2147483646").output()?;
        if matches!(mode,"mismatch"|"locked"){
            assert!(!result.status.success() && root.join("game/mods/a.jar").exists());
            continue;
        }
        ensure!(result.status.success(),"{}",String::from_utf8_lossy(&result.stderr));
        assert!(!control.exists() && !root.join("LiWoUpdater.exe").exists() && !root.join("game/mods").exists());
        assert_eq!(root.join("game/saves/test/level.dat").exists(),mode=="keep");
        assert_eq!(root.join("game/screenshots/pic.png").exists(),mode=="keep");
        assert_eq!(root.join("personal.txt").exists(),mode=="foreign");
        if mode=="all"{assert!(!root.exists());}
    }
    Ok(())
}
