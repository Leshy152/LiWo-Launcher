use crate::{common, install, pack, paths};
use anyhow::{bail, ensure, Context, Result};
use mc_launcher_core::{
    install::client::{fetch_vanilla_version, install_version_files, write_version_json},
    prelude::*,
    runtime,
};
#[cfg(windows)] use std::os::windows::process::CommandExt;
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub const VERSION_ID: &str = "neoforge-21.1.266";
pub const RUNTIME: &str = "java-runtime-delta";

pub fn installed_for_play(root: &Path) -> bool {
    let base = root.join("base");
    pack::current(root).is_some()
        && root.join("game/mods").is_dir()
        && base.join("versions/1.21.1/1.21.1.jar").is_file()
        && base.join("versions/1.21.1/1.21.1.json").is_file()
        && base
            .join(format!("versions/{VERSION_ID}/{VERSION_ID}.json"))
            .is_file()
        && runtime::get_executable_path(RUNTIME, &base).is_some_and(|java| java.is_file())
}

pub fn prepare_profile(
    profile: &Path,
    offer: Option<Result<serde_json::Value>>,
    cancelled: &AtomicBool,
    mut status: impl FnMut(&str, f32, bool),
) -> Result<()> {
    let _prep=crate::session::time(crate::session::Stage::Install);
    let root = paths::compatible_path(profile).context("Папка установки Minecraft")?;
    pack::recover(&root)?;
    let ready_before = installed_for_play(&root);
    let mut progress = |message: &str, fraction: f32| {
        ensure!(
            !cancelled.load(Ordering::Relaxed),
            "Подготовка Minecraft отменена"
        );
        status(message, fraction, ready_before);
        Ok(())
    };
    let result = (|| -> Result<()> {
        progress("Проверяю сборку Minecraft", 0.)?;
        let installed = pack::current(&root);
        let offered = match offer {
            Some(Ok(release)) => Some(release),
            Some(Err(error)) => {
                let _ = common::write(
                    &root.join("pack-check.log"),
                    format!("{error:#}").as_bytes(),
                );
                None
            }
            None => None,
        };
        let installed_release = installed.as_ref().map(|record| &record["release"]);
        let release_version = |release: &serde_json::Value| {
            release["version"]
                .as_str()
                .and_then(|s| common::version(s).ok())
        };
        let mut target = offered.filter(|release| {
            installed_release
                .is_none_or(|current| release_version(release) > release_version(current))
        });
        if target.is_none() && !root.join("game/mods").is_dir() {
            target = installed_release.cloned();
        }
        if target.is_none() && installed.is_none() {
            target = Some(serde_json::from_str(include_str!("../assets/pack-136.json"))?);
        }
        if let Some(manifest) = target {
            let limit = common::read(&root.join("settings.json"))
                .ok()
                .and_then(|prefs| prefs["download_mbps"].as_f64())
                .unwrap_or(0.)
                .clamp(0., 1024.);
            if !ready_before {
                return parallel_install(&root,&manifest,limit,cancelled,&mut progress);
            }
            if let Err(error) = pack::install(&root, &manifest, None, true, limit, &mut progress) {
                if !ready_before || !installed_for_play(&root) {
                    return Err(error.context("Не удалось установить сборку Minecraft"));
                }
                let _ = common::write(
                    &root.join("pack-update-error.log"),
                    format!("{error:#}").as_bytes(),
                );
            }
        }
        // Play verifies the complete runtime before launch. Only prepare it here when missing.
        if !ready_before {
            prepare_runtime(&root, false, &mut progress)
                .context("Не удалось подготовить Minecraft")?;
        }
        Ok(())
    })();
    if cancelled.load(Ordering::Relaxed) {
        if ready_before && installed_for_play(&root) {
            return Ok(());
        }
        bail!("Установка Minecraft отменена");
    }
    result
}

pub fn prepare_runtime(
    root: &Path,
    repair: bool,
    progress: &mut impl FnMut(&str, f32) -> Result<()>,
) -> Result<PathBuf> {
    let base = root.join("base");
    if !repair
        && base
            .join(format!("versions/{VERSION_ID}/{VERSION_ID}.json"))
            .is_file()
    {
        if let Some(java) = runtime::get_executable_path(RUNTIME, &base) {
            progress("Проверка Java, Minecraft и NeoForge", 0.)?;
            if install::verify_runtime(&base, VERSION_ID).unwrap_or(false) {
                return Ok(java);
            }
        }
    }
    let _runtime=crate::session::time(crate::session::Stage::Runtime);
    progress("Подготавливаю Java 21", 0.0)?;
    fs::create_dir_all(&base)?;
    let java = install::java(&base, progress)?;
    let launcher = Launcher::new(&base);
    progress("Устанавливаю Minecraft 1.21.1", 0.0)?;
    let vanilla = fetch_vanilla_version("1.21.1")?;
    write_version_json(&base, &vanilla)?;
    install::vanilla_assets(&base, &vanilla, progress)?;
    let mut ignore = |_| {};
    install_version_files(&vanilla, &base, &mut ignore)?;
    progress("Устанавливаю NeoForge 21.1.266", 0.0)?;
    let (jar, setup) = install::neoforge(&base, progress)?;
    let log = fs::File::create(root.join("neoforge-install.log"))?;
    let mut command=Command::new(&java);
    #[cfg(windows)] command.creation_flags(0x08000000);
    let mut child = command
        .args([
            "-Dsun.net.client.defaultConnectTimeout=20000",
            "-Dsun.net.client.defaultReadTimeout=35000",
            "-jar",
        ])
        .arg(&jar)
        .arg("--install-client")
        .arg(&base)
        .current_dir(&setup)
        
        .stdout(log.try_clone()?)
        .stderr(log)
        .spawn()?;
    let started = std::time::Instant::now();
    let mut next_status = started + Duration::from_secs(1);
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break status;
        }
        if started.elapsed() >= Duration::from_secs(600) {
            let _ = child.kill();
            let _ = child.wait();
            anyhow::bail!("Истекло время установки NeoForge. См. neoforge-install.log");
        }
        if Instant::now() >= next_status {
            if let Err(error) = progress("Устанавливаю NeoForge 21.1.266", 0.0) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
            next_status = Instant::now() + Duration::from_secs(1);
        }
        std::thread::sleep(Duration::from_millis(250));
    };
    ensure!(
        status.success(),
        "Ошибка установки NeoForge. См. neoforge-install.log"
    );
    let profile = launcher.load_version(VERSION_ID)?;
    install_version_files(&profile, &base, &mut ignore)?;
    install::record_generated(&base)?;
    Ok(java)
}

fn parallel_install(root:&Path,release:&serde_json::Value,limit:f64,cancel:&AtomicBool,progress:&mut impl FnMut(&str,f32)->Result<()>)->Result<()> {
    std::thread::scope(|scope|{
        let (tx,rx)=std::sync::mpsc::sync_channel::<(bool,String,f32)>(32);
        let pack_tx=tx.clone();
        let a=scope.spawn(move||pack::install(root,release,None,true,limit,&mut |s,f|{
            ensure!(!cancel.load(Ordering::Relaxed),"Установка отменена");
            pack_tx.send((true,s.to_owned(),f))?;
            Ok(())
        }));
        let b=scope.spawn(move||prepare_runtime(root,false,&mut |s,f|{
            ensure!(!cancel.load(Ordering::Relaxed),"Установка отменена");
            tx.send((false,s.to_owned(),f))?;
            Ok(())
        }));
        let mut last=None;
        for (pack,msg,f) in rx {
            if pack {last=Some(Instant::now());}
            if pack || last.is_none_or(|t|t.elapsed()>Duration::from_secs(1)) {
                progress(&msg,f)?;
            }
        }
        a.join().map_err(|_|anyhow::anyhow!("Ошибка потока сборки"))??;
        b.join().map_err(|_|anyhow::anyhow!("Ошибка потока Java"))??;
        Ok(())
    })
}

#[test]
fn offline_parallel_delta_install()->Result<()>{
    let Some(path)=std::env::var_os("LIWO_TEST_DELTA_PROFILE") else{return Ok(())};
    let root=PathBuf::from(path);
    ensure!(root.ends_with("fixture56") && root.join("delta/pack.json").is_file(),"Use isolated test profile");
    let r=common::read(&root.join("delta/pack.json"))?;
    let t=Instant::now();
    parallel_install(&root,&r,0.,&AtomicBool::new(false),&mut |_,_|Ok(()))?;
    ensure!(root.join("game/mods/fixture-test.jar").is_file(),"Missing test mod");
    ensure!(installed_for_play(&root),"Incomplete installation");
    eprintln!("Parallel fixture {:?}",t.elapsed());
    let t=Instant::now();
    pack::verify_game(&root,&mut |_,_|Ok(()))?;
    eprintln!("Verified pack {:?}",t.elapsed());
    Ok(())
}
