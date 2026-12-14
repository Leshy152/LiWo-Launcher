use anyhow::{Result,ensure,Context};
use std::{path::PathBuf,process::Command};
pub fn chrome(_: &impl raw_window_handle::HasWindowHandle, _:eframe::egui::Color32){}
pub fn window_handle(_: &eframe::CreationContext<'_>){}
pub fn memory()->(u64,u64) {
 #[cfg(target_os="linux")] {
 let info=std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
 let bytes=|key:&str| info.lines().find_map(|s|s.strip_prefix(key)).and_then(|v|v.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(0)*1024;
 return (bytes("MemTotal:"), bytes("MemAvailable:"))
 }
 #[cfg(target_os="macos")] {
 let query=|cmd:&str,args:&[&str]|Command::new(cmd).args(args).output().ok().map(|o|String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default();
 let total=query("/usr/sbin/sysctl",&["-n","hw.memsize"]).trim().parse().unwrap_or(0);
 let vm=query("/usr/bin/vm_stat",&[]);
 let page=vm.lines().next().and_then(|s|s.split_once("page size of ")?.1.split_whitespace().next()?.parse::<u64>().ok()).unwrap_or(0);
 let free=vm.lines().filter(|s|s.starts_with("Pages free:")||s.starts_with("Pages inactive:")).filter_map(|s|s.split_once(':')?.1.trim().trim_end_matches('.').parse::<u64>().ok()).sum::<u64>();
 (total,free*page)
 }
}
pub fn physical_gib()->Option<u32>{let total=memory().0;(total>0).then_some(((total+(1<<29))>>30) as u32)}
pub fn choose_path(_:(),folder:bool,title:&str)->Result<Option<PathBuf>>{
 let output=if cfg!(target_os="macos"){
 let what=if folder{"folder"}else{"file"};
 Command::new("/usr/bin/osascript").args(["-e",&format!("on run argv\ntry\nreturn POSIX path of (choose {what} with prompt (item 1 of argv))\non error number -128\nreturn \"\"\nend try\nend run"), title]).output()?
 }else{
 let mut cmd=Command::new("zenity");
 cmd.args(["--file-selection","--title",title]);
 if folder{cmd.arg("--directory");}
 match cmd.output(){
 Err(e) if e.kind()==std::io::ErrorKind::NotFound=>Command::new("kdialog").args(["--title",title,if folder{"--getexistingdirectory"}else{"--getopenfilename"},"."]).output().context("Установите zenity или kdialog")?,
 o=>o?
 }
 };
 if output.status.code()==Some(1)&&!cfg!(target_os="macos"){return Ok(None)}
 ensure!(output.status.success(),"Не удалось открыть окно выбора");
 let path=String::from_utf8(output.stdout)?;
 let path=path.trim_end_matches('\n');
 Ok((!path.is_empty()).then(||PathBuf::from(path)))
}
