use crate::{
    auth,
    common::*,
    game_setup::{prepare_runtime as prepare, VERSION_ID},
    pack,
    repair::{self, Issue},
};
use anyhow::{ensure, Context, Result};
use mc_launcher_core::prelude::*;
#[cfg(test)] use mc_launcher_core::runtime;
#[cfg(test)] use crate::game_setup::RUNTIME;
#[cfg(windows)] use std::os::windows::process::CommandExt;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command, ExitStatus, Stdio},
    sync::atomic::{AtomicBool, Ordering},
    time::Duration,
};
use zeroize::Zeroizing;

pub fn launch_parts(
    root: &Path,
    java: PathBuf,
    nick: &str,
    ram: u32,
    server: &str,
    port: u16,
    receipt: &str,
) -> Result<(PathBuf, Vec<String>)> {
    let base = root.join("base");
    let launcher = Launcher::new(&base);
    let version = launcher.load_version(VERSION_ID)?;
    let main = version
        .main_class
        .as_deref()
        .context("Не найден главный класс NeoForge")?;
    let game = root.join("game");
    let options = LaunchOptions {
        account: Account::offline(nick),
        java_executable: Some(java),
        game_directory: Some(game.clone()),
        launcher_name: "StatesLauncher".into(),
        launcher_version: VERSION.into(),
        ..Default::default()
    };
    let mut command = launcher.build_launch_command_from_version(&version, options)?;
    let (host, target) = server.rsplit_once(':').context("Адрес сервера")?;
    let position = command
        .args
        .iter()
        .position(|s| s == main)
        .context("Команда NeoForge")?;
    let added = [
        format!("-Xms{}G", if ram >= 6 { 2 } else { 1 }),
        format!("-Xmx{ram}G"),
        "-XX:+UseG1GC".into(),
        format!(
            "-Dstates.launcher.authHost={}",
            host.trim_matches(['[', ']'])
        ),
        format!("-Dstates.launcher.authTargetPort={target}"),
        format!("-Dstates.launcher.authPort={port}"),
        format!("-Dstates.launcher.authReceipt={receipt}"),
    ];
    command.args.splice(0..0, added);
    let mut args = command.args;
    let game_start = position + 7 + 1;
    let mut clean = args.drain(..game_start).collect::<Vec<_>>();
    let mut rest = args.into_iter();
    while let Some(value) = rest.next() {
        if matches!(value.as_str(), "--quickPlayMultiplayer" | "--quickPlayPath") {
            let _ = rest.next();
        } else {
            clean.push(value);
        }
    }
    clean.extend([
        "--quickPlayMultiplayer".into(),
        server.into(),
        "--quickPlayPath".into(),
        game.join("quickPlay/states.json")
            .to_string_lossy()
            .into_owned(),
    ]);
    #[cfg(target_os="macos")] if !clean.iter().any(|a|a=="-XstartOnFirstThread"){clean.insert(0,"-XstartOnFirstThread".into());}
    Ok((command.executable, clean))
}
fn quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}
fn launch_arguments(args: &[String]) -> Result<String> {
    ensure!(
        args.iter()
            .all(|value| (cfg!(unix)||value.is_ascii()) && !value.contains(['\r', '\n'])),
        "В аргументах Java остался несовместимый путь. Проверь папку профиля LiWo"
    );
    Ok(args.iter().map(|s| quote(s)).collect::<Vec<_>>().join("\n"))
}
fn launch_failure(issue: Option<Issue>) -> &'static str {
    match issue {
        Some(Issue::Bootstrap) => "Java не загрузила BootstrapLauncher NeoForge",
        Some(Issue::MoreCulling) => "Конфликт MoreCulling с Sodium при загрузке Minecraft",
        _ => crate::report::EARLY_EXIT,
    }
}
fn is_ready(log: &str) -> bool {
    (log.contains("Game took ") && log.contains(" seconds to start"))
        || log
            .lines()
            .any(|line| line.contains("ConnectScreen") && line.contains("Connecting to"))
}
fn stop_child(child: &mut Child) -> Result<ExitStatus> {
    if child.try_wait()?.is_none() {
        if let Err(error) = child.kill() {
            if child.try_wait()?.is_none() {
                return Err(error.into());
            }
        }
    }
    Ok(child.wait()?)
}

pub const LOGIN_REJECTED: &str = "Сервер отклонил автовход. Проверь ник, пароль и раскладку при следующем запуске.";

fn auth_reply(log: &str, receipt: &str) -> Option<bool> {
    let prefix = format!("STATES_AUTH_RECEIPT_{receipt}_");
    if log.contains(&format!("{prefix}REJECTED")) {
        Some(false)
    } else if log.contains(&format!("{prefix}OK")) {
        Some(true)
    } else {
        None
    }
}

#[test]
fn login_reply_is_bound_to_attempt() {
    assert_eq!(auth_reply("STATES_AUTH_RECEIPT_old_OK", "new"), None);
    assert_eq!(auth_reply("STATES_AUTH_RECEIPT_new_REJECTED", "new"), Some(false));
    assert_eq!(auth_reply("STATES_AUTH_RECEIPT_new_OK", "new"), Some(true));
}

const HIGH_PRIORITY_CLASS:u32=0x80;
const NORMAL_PRIORITY_CLASS:u32=0x20;
const CREATE_NO_WINDOW:u32=0x08000000;
fn game_flags(high:bool)->u32 {
    CREATE_NO_WINDOW | if high {HIGH_PRIORITY_CLASS} else {NORMAL_PRIORITY_CLASS}
}
#[cfg(unix)] fn priority(_: &Child)->u32 {NORMAL_PRIORITY_CLASS}
#[cfg(windows)] fn priority(child:&std::process::Child)->u32 {
    use std::os::windows::io::AsRawHandle;
    #[link(name="kernel32")]
    extern "system" { fn GetPriorityClass(process:*mut std::ffi::c_void)->u32; }
    unsafe { GetPriorityClass(child.as_raw_handle()) }
}
fn priority_label(class:u32)->&'static str {
    match class {
        HIGH_PRIORITY_CLASS=>"Приоритет Minecraft · высокий",
        NORMAL_PRIORITY_CLASS=>"Приоритет Minecraft · обычный",
        0x8000=>"Приоритет Minecraft · выше обычного",
        0x4000=>"Приоритет Minecraft · ниже обычного",
        0x40=>"Приоритет Minecraft · низкий",
        0x100=>"Приоритет Minecraft · реального времени",
        _=>"Не удалось определить приоритет Minecraft",
    }
}

pub struct Login {
    pub high_priority:bool,
    pub fast_models: Option<bool>,
    pub performance_030: bool,
    pub nick: String,
    pub password: Zeroizing<Vec<u8>>,
    pub remember: bool,
    pub ram: u32,
    pub server: String,
}
pub fn play(
    completed:impl FnOnce(&liwo::session::Session),
    root: &Path,
    login: Login,
    progress: impl FnMut(&str, f32) -> Result<()>,
    stop: &AtomicBool,
) -> Result<()> {
    anyhow::ensure!(!liwo::common::MSIX_BUILD, "Use Minecraft Launcher");
    let mut report = crate::report::Recorder::new(root, login.ram);
    let result = crate::performance::restore(root).and_then(|_| {
        let run = play_inner(root, login, progress, &mut report, stop);
        crate::performance::restore(root).context("Не удалось вернуть обычный набор модов")?;
        run
    });
    if let Err(error) = &result {
        liwo::telemetry::detect(&mut report.session,&format!("{error:?}"));
        if report.session.spawn.is_some(){
            use std::io::{Read,Seek,SeekFrom};
            if let Ok(mut f)=std::fs::File::open(root.join("minecraft-launch.log")){
                let n=f.metadata().map_or(0,|m|m.len().saturating_sub(262144));
                let mut bytes=Vec::new();
                if f.seek(SeekFrom::Start(n)).is_ok() && f.take(262144).read_to_end(&mut bytes).is_ok(){
                    liwo::telemetry::detect(&mut report.session,&String::from_utf8_lossy(&bytes));
                }
            }
        }
        report.failure(&error.to_string());
    }
    completed(&report.session);
    result
}
fn play_inner(
    root: &Path,
    login: Login,
    mut progress: impl FnMut(&str, f32) -> Result<()>,
    report: &mut crate::report::Recorder,
    stop: &AtomicBool,
) -> Result<()> {
    ensure!(
        (3..=16).contains(&login.nick.len())
            && login
                .nick
                .bytes()
                .all(|x| x.is_ascii_alphanumeric() || x == b'_'),
        "Проверь ник Minecraft"
    );
    ensure!((1..=256).contains(&login.password.len()), "Введи пароль");
    let java_root = crate::paths::compatible_path(root)
        .context("Не удалось подготовить совместимый путь для запуска Java")?;
    let root = java_root.as_path();
    report.step("Проверка файлов сборки");
    let (catalog,excluded)=pack::prepare_launch(root,&mut progress)?;
    if excluded {
        report.step("Конфликтующий MoreCulling отключён до запуска");
    }
    let game = root.join("game");
    crate::settings::graphics(root, false)?;
    if let Err(error) = crate::server_list::save_favorite(&game, &login.server) {
        report.step("Не удалось обновить список серверов Minecraft");
        let _ = write(
            &root.join("liwo-servers-error.log"),
            format!("{error:#}").as_bytes(),
        );
    }
    write(
        &game.join("mods/states-launcher-auth.jar"),
        &liwo::components::load(root,"states-launcher-auth.jar")?,
    )?;
    let mods = game.join("mods");
    if mods.read_dir()?.flatten().any(|e| {
        e.file_name()
            .to_string_lossy()
            .to_lowercase()
            .contains("protection_pixel")
    }) {
        write(
            &mods.join("liwo-client-performance.jar"),
            &liwo::components::load(root,"liwo-client-performance.jar")?,
        )?;
    }
    if mods.read_dir()?.flatten().any(|e| {
        e.file_name()
            .to_string_lossy()
            .to_lowercase()
            .contains("creeperoverhaul")
    }) {
        write(
            &mods.join("liwo-cosmetics-timeout-1.0.0.jar"),
            &liwo::components::load(root,"liwo-cosmetics-timeout-1.0.0.jar")?,
        )?;
    }
    if repair::quarantine(root, true, true)? > 0 {
        progress(
            "Повреждённые или дублирующиеся моды перенесены в startup-recovery",
            0.,
        )?;
    }
    crate::settings::apply_models(&game, login.fast_models)
        .context("Не удалось изменить загрузку моделей ModernFix")?;
    if login.fast_models == Some(true) { report.step("Быстрая загрузка моделей ModernFix"); }
    report.step("Проверка Java, Minecraft и NeoForge");
    let mut java = prepare(root, false, &mut progress)?;
    let runtime = tokio::runtime::Runtime::new()?;
    if login.server == crate::common::SERVER {
        if let Ok(s) = crate::server::studio_status() {
            ensure!(s["state"]!="maintenance","Техработы. {}",s["reason"].as_str().unwrap_or("Вход временно закрыт"));
        }
    }
    report.step("Проверка защищённого подключения");
    progress("Проверяю защищённое подключение к LiWo", 0.0)?;
    let tunnel = runtime.block_on(auth::tunnel(&login.server))?;
    let receipt = uuid::Uuid::new_v4().simple().to_string();
    let mut ram = login.ram;
    let mut small_heap = false;
    for retry in [false, true] {
        let (exe, mut args) = launch_parts(
            root,
            java.clone(),
            &login.nick,
            ram,
            &login.server,
            tunnel.port,
            &receipt,
        )?;
        if small_heap {
            args[0] = "-Xms1G".into();
        }
        let path = root.join("base/states-launch.args");
        write(&path, launch_arguments(&args)?.as_bytes())?;
        if login.performance_030 && !retry {
            crate::performance::activate(root)?;
            report.step("LiWo Performance 0.3.0 включён");
        }
        progress("Проверяю подписи модов LiWo",0.)?;
        catalog.check_launch(root,login.performance_030)?;
        report.step("Подписи модов LiWo проверены");
        report.step("Minecraft запускается");
        let spawn_start=std::time::Instant::now();
        let log_path = root.join("minecraft-launch.log");
        let log = fs::File::create(&log_path)?;
        let mut command=Command::new(exe);
        #[cfg(windows)] command.creation_flags(game_flags(login.high_priority));
        let mut child = command
            .arg(format!("@{}", path.display()))
            .current_dir(&game)
            .stdout(log.try_clone()?)
            .stderr(log)
            .stdin(Stdio::piped())
            .spawn()?;
        report.spawned(spawn_start.elapsed().as_secs_f64());
        let initial_priority=priority(&child);
        report.step(priority_label(initial_priority));
        if let Err(error) = auth::send_secret(
            child.stdin.take().context("Поток входа недоступен")?,
            &login.password,
        ) {
            if !error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::BrokenPipe)
            {
                let _ = child.kill();
                let _ = child.wait();
                return Err(error);
            }
        }
        progress("Minecraft запускается", 0.0)?;
        let mut reader = fs::File::open(&log_path)?;
        let mut reply = None;
        let mut checked_password = false;
        let mut ready = false;
        let mut issue = None;
        let mut tail = String::new();
        let status = loop {
            if stop.load(Ordering::Relaxed) {
                let status = stop_child(&mut child)?;
                report.exit(status.code(), Some("Minecraft остановлен пользователем"));
                return Ok(());
            }
            let mut buf = [0u8; 65536];
            let size = reader.read(&mut buf)?;
            if size != 0 {
                tail.push_str(&String::from_utf8_lossy(&buf[..size]));
                if !ready && is_ready(&tail) {
                    ready = true;
                    let actual=priority(&child);
                    if actual!=initial_priority { report.step(priority_label(actual)); }
                    report.ready();
                    progress("Minecraft запущен", 1.0)?;
                }
                if ready { report.observe(&tail); }
                if reply.is_none() {
                    reply = auth_reply(&tail, &receipt);
                    match reply {
                        Some(false) => {
                            progress(LOGIN_REJECTED, 1.0)?;
                        }
                        Some(true) if login.remember => {
                            if auth::remember(root, &login.nick, &login.server, &login.password).is_ok() {
                                progress("Пароль сохранён на 30 дней", 1.0)?;
                            }
                        }
                        _ => {}
                    }
                }
                // The mod emits the receipt before the localized chat line.
                if reply == Some(false) && !checked_password
                    && (tail.contains("Incorrect password") || tail.contains("Contraseña incorrecta"))
                {
                    checked_password = true;
                    if auth::remembered(root, &login.nick, &login.server).as_deref() == Some(&*login.password) {
                        let _ = auth::forget(root, &login.nick, &login.server);
                    }
                }
                issue = repair::detect(&tail).or(issue);
                if tail.len() > 4096 {
                    let offset = tail.ceil_char_boundary(tail.len() - 2048);
                    tail.drain(..offset);
                }
            }
            if let Some(code) = child.try_wait()? {
                if size == 0 {
                    break code;
                }
            }
            std::thread::sleep(Duration::from_millis(250));
        };
        let failure = (!status.success() || !ready).then(|| launch_failure(issue));
        if failure.is_some(){report.classify(issue);}
        report.exit(status.code(), failure);
        if !retry && !ready {
            let recover = match issue {
                Some(Issue::Bootstrap | Issue::Runtime | Issue::Archive) => {
                    progress("Восстанавливаю Java, Minecraft и NeoForge", 0.)?;
                    java = prepare(root, true, &mut progress)?;
                    true
                }
                Some(Issue::Duplicate) => repair::quarantine(root, true, false)? > 0,
                Some(Issue::Window) => {
                    repair::disable_option(root, "config/fml.toml", "earlyWindowControl")?
                }
                Some(Issue::Shader) => {
                    repair::disable_option(root, "config/iris.properties", "enableShaders")?
                }
                Some(Issue::MoreCulling) => repair::disable_conflicting_culling(root)?,
                Some(Issue::Heap | Issue::NativeMemory) => {
                    let (total, available) = repair::memory();
                    let cap = ((total * 7 / 10).min(available.saturating_sub(2 << 30)) >> 30)
                        .min(32) as u32;
                    if issue == Some(Issue::Heap) && cap > ram {
                        ram = (ram + 2).min(cap);
                        true
                    } else if issue == Some(Issue::NativeMemory) && cap >= 2 && cap < ram {
                        ram = cap;
                        small_heap = true;
                        true
                    } else {
                        false
                    }
                }
                None => false,
            };
            if recover {
                fs::copy(&log_path, root.join("minecraft-launch.previous.log"))?;
                report.attempt(ram);
                report.step("Повторный запуск после исправления");
                progress("Повторный запуск после исправления", 0.)?;
                continue;
            }
        }
        if let Some(reason) = failure {
            anyhow::bail!("{reason}. См. minecraft-launch.log");
        }
        if reply == Some(false) { anyhow::bail!("{LOGIN_REJECTED}"); }
        break;
    }
    Ok(())
}
pub fn repair(root: &Path, mut progress: impl FnMut(&str, f32) -> Result<()>) -> Result<()> {
    let java_root = crate::paths::compatible_path(root)
        .context("Не удалось подготовить совместимый путь для запуска Java")?;
    let root = java_root.as_path();
    pack::verify_game(root, &mut progress)?;
    prepare(root, true, &mut progress)?;
    Ok(())
}

#[cfg(all(test,windows))]
mod tests {
    use super::*;
    #[test]
    #[ignore="Needs verified 1.3.6 ZIP and Modrinth cache"]
    fn signed_mods_full_profile()->Result<()> {
        let source=PathBuf::from(std::env::var_os("LIWO_SIGN_TEST").context("LIWO_SIGN_TEST")?);
        let zip=source.join("download63.zip");
        let tmp=tempfile::tempdir()?;
        let root=tmp.path();
        let cache=root.join("downloads");
        fs::create_dir_all(&cache)?;
        for item in fs::read_dir(source.join("linked63"))? {
            let file=item?;
            let name=file.file_name().into_string().unwrap();
            if name.ends_with(".jar"){fs::copy(file.path(),cache.join(format!("modrinth-{name}")))?;}
        }
        let mut release:serde_json::Value=serde_json::from_str(include_str!("../assets/pack-136.json"))?;
        release.as_object_mut().unwrap().remove("signature");
        let mut progress=|_:&str,_:f32| Ok(());
        let t=std::time::Instant::now();
        pack::install(root,&release,Some(&zip),true,0.,&mut progress)?;
        println!("Full installation {:?}",t.elapsed());
        let dir=root.join("game/mods");
        let (catalog,_)=pack::prepare_launch(root,&mut progress)?;
        for name in ["states-launcher-auth.jar","liwo-client-performance.jar","liwo-cosmetics-timeout-1.0.0.jar"] {
            write(&dir.join(name),&liwo::components::load(root,name)?)?;
        }
        let t=std::time::Instant::now();
        catalog.check_launch(root,false)?;
        println!("Launch verification {:?}",t.elapsed());
        crate::performance::activate(root)?;
        catalog.check_launch(root,true)?;
        crate::performance::restore(root)?;
        for name in ["test.JAR","folder/extra.jar","liwo-performance-0.3.0.jar","states-launcher-auth.jar"]{
            let f=dir.join(name);
            fs::create_dir_all(f.parent().unwrap())?;
            let old=fs::read(&f).ok();
            fs::write(&f,b"test")?;
            assert!(pack::prepare_launch(root,&mut progress).is_err());
            assert_eq!(fs::read(&f)?,b"test");
            if let Some(data)=old {fs::write(f,data)?}else{fs::remove_file(f)?}
        }
        for name in ["liwo-create-perf-0.1.0.jar","craftedcore-5.8.3.jar"]{
            let f=dir.join(name);
            let original=fs::read(&f)?;
            let mut altered=original.clone();
            altered[10]^=1;
            fs::write(&f,&altered)?;
            let mut state=pack::current(root).unwrap();
            state["files"][format!("mods/{name}")]=serde_json::json!(hash(&f)?);
            save(&root.join("installed.json"),&state)?;
            assert!(catalog.check_launch(root,false).is_err());
            fs::write(&f,original)?;
            fs::rename(&f,f.with_extension("absent"))?;
            assert!(catalog.check_launch(root,false).is_err());
            fs::rename(f.with_extension("absent"),&f)?;
        }
        catalog.check_launch(root,false)?;
        println!("Official, Modrinth, embedded, experimental, extra, altered, missing and forged state checks passed");
        Ok(())
    }
    #[test]
    fn verify_windows_game_priority(){
        for high in [true,false]{
            let mut child=Command::new("powershell.exe")
                .args(["-NoProfile","-NonInteractive","-Command","Start-Sleep -Seconds 10"])
                .creation_flags(game_flags(high))
                .stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
            let class=priority(&child);
            stop_child(&mut child).unwrap();
            assert_eq!(class,if high {HIGH_PRIORITY_CLASS}else{NORMAL_PRIORITY_CLASS});
        }
    }
    #[test]
    fn forced_stop_targets_only_launched_child() {
        let fixture = || {
            Command::new("powershell.exe")
                .args([
                    "-NoProfile",
                    "-NonInteractive",
                    "-Command",
                    "Start-Sleep -Seconds 25",
                ])
                .creation_flags(0x08000000)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .unwrap()
        };
        let mut minecraft = fixture();
        let mut other = fixture();
        let selected = stop_child(&mut minecraft);
        let survived = other.try_wait().unwrap().is_none();
        stop_child(&mut other).unwrap();
        assert!(selected.is_ok() && survived);
    }
    #[test]
    fn clean_install() {
        let Some(path) = std::env::var_os("LIWO_TEST_CLEAN") else {
            return;
        };
        let path = PathBuf::from(path);
        fs::create_dir_all(&path).unwrap();
        let path = crate::paths::compatible_path(&path).unwrap();
        let r: serde_json::Value =
            serde_json::from_str(include_str!("../assets/pack-136.json")).unwrap();
        let mut last = std::time::Instant::now() - Duration::from_secs(10);
        let mut progress = |s: &str, f: f32| {
            if last.elapsed() > Duration::from_secs(5) || f == 0. {
                eprintln!("{s} {f:.1}");
                last = std::time::Instant::now();
            }
            Ok(())
        };
        let java = prepare(&path, false, &mut progress).unwrap();
        pack::install(&path, &r, None, true, 0., &mut progress).unwrap();
        assert!(java.is_file() && path.join("game/mods").is_dir());
        let (exe, args) = launch_parts(&path, java, "LiWoCheck", 2, SERVER, 12345, "test").unwrap();
        let argfile = path.join("java-check.args");
        fs::write(
            &argfile,
            format!(
                "--dry-run\n{}",
                args.iter().map(|s| quote(s)).collect::<Vec<_>>().join("\n")
            ),
        )
        .unwrap();
        let output = Command::new(exe)
            .arg(format!("@{}", argfile.display()))
            .current_dir(path.join("game"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    #[test]
    fn existing_installation_dry_run() {
        let Ok(root) = std::env::var("LIWO_TEST_PROFILE") else {
            return;
        };
        let root = crate::paths::compatible_path(Path::new(&root)).unwrap();
        let java = runtime::get_executable_path(RUNTIME, root.join("base")).unwrap();
        let (exe, args) = launch_parts(&root, java, "LiWoCheck", 2, SERVER, 12345, "test").unwrap();
        let temp = tempfile::tempdir().unwrap();
        let path = crate::paths::compatible_path(temp.path())
            .unwrap()
            .join("launch.args");
        fs::write(
            &path,
            format!("--dry-run\n{}", launch_arguments(&args).unwrap()),
        )
        .unwrap();
        let output = Command::new(exe)
            .arg(format!("@{}", path.display()))
            .current_dir(root.join("game"))
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    #[test]
    fn fresh_client_reaches_minecraft_menu() {
        let Some(path) = std::env::var_os("LIWO_TEST_MENU") else {
            return;
        };
        let root = crate::paths::compatible_path(Path::new(&path)).unwrap();
        let game = root.join("game");
        let java = runtime::get_executable_path(RUNTIME, root.join("base")).unwrap();
        let (exe, mut args) =
            launch_parts(&root, java, "LiWoCheck", 4, SERVER, 12345, "test").unwrap();
        for key in ["--quickPlayMultiplayer", "--quickPlayPath"] {
            if let Some(index) = args.iter().position(|v| v == key) {
                args.drain(index..=index + 1);
            }
        }
        let path = root.join("menu-check.args");
        fs::write(&path, launch_arguments(&args).unwrap()).unwrap();
        let log = root.join("menu-check.log");
        for attempt in 0..2 {
            let stream = fs::File::create(&log).unwrap();
            let mut process = Command::new(&exe)
                .arg(format!("@{}", path.display()))
                .current_dir(&game)
                .creation_flags(game_flags(std::env::var_os("LIWO_TEST_MENU_HIGH").is_some()))
                .stdout(stream.try_clone().unwrap())
                .stderr(stream)
                .stdin(Stdio::null())
                .spawn()
                .unwrap();
            let start = std::time::Instant::now();
            let ready = loop {
                let buf = fs::read(&log).unwrap_or_default();
                if is_ready(&String::from_utf8_lossy(&buf)) {
                    break true;
                }
                if start.elapsed() > Duration::from_secs(180)
                    || process.try_wait().unwrap().is_some()
                {
                    break false;
                }
                std::thread::sleep(Duration::from_millis(500));
            };
            eprintln!("Menu priority {}",priority(&process));
            let _ = process.kill();
            let _ = process.wait();
            if ready {
                return;
            }
            let content = String::from_utf8_lossy(&fs::read(&log).unwrap()).into_owned();
            if attempt == 0
                && repair::detect(&content) == Some(Issue::MoreCulling)
                && repair::disable_conflicting_culling(&root).unwrap()
            {
                fs::copy(&log, root.join("menu-check-culling.log")).unwrap();
                pack::verify_game(&root, &mut |_, _| Ok(())).unwrap();
                continue;
            }
            panic!("Minecraft did not finish startup. See {}", log.display());
        }
    }
}
