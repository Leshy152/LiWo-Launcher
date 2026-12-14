use std::{env,fs,io,path::{Path,PathBuf},os::unix::fs::{PermissionsExt,symlink}};
use anyhow::{Result,Context,ensure};
use crate::common::{relative,hash,save};
pub fn data_home()->Result<PathBuf>{
 let home=PathBuf::from(env::var_os("HOME").context("Недоступен домашний каталог")?);
 ensure!(home.is_absolute(),"Проверьте HOME");
 if cfg!(target_os="macos"){Ok(home.join("Library/Application Support"))}
 else {Ok(env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p|p.is_absolute()).unwrap_or_else(||home.join(".local/share")))}
}
pub fn compatible_path(p:&Path)->io::Result<PathBuf>{fs::canonicalize(p)}
pub fn uses_managed_location()->bool{false}
pub fn updater_exe()->Option<PathBuf>{None}
pub fn inno_program_installation(_:&Path)->bool{false}
pub fn uses_inno_preview()->bool{false}
pub fn msix_profile(_:&Path)->io::Result<PathBuf>{Err(io::ErrorKind::Unsupported.into())}
pub fn after_pid()->Option<u32>{env::args_os().skip_while(|a|a!="--after").nth(1)?.to_str()?.parse().ok()}
pub fn wait_for_exit(pid:u32){
 if pid==0||pid>i32::MAX as u32{return}
 extern "C" {fn kill(pid:i32,sig:i32)->i32;}
 for _ in 0..200{if unsafe{kill(pid as i32,0)}!=0{break}std::thread::sleep(std::time::Duration::from_millis(50));}
}
pub fn finish_runtime(root:&Path,entries:&serde_json::Value)->Result<()>{
 let root=root.canonicalize()?;
 for(name,entry) in entries["files"].as_object().context("Манифест Java")?{
  let dest=root.join(relative(name)?);
  if entry["type"]=="file" && entry["executable"]==true{
   ensure!(dest.canonicalize()?.starts_with(&root)&&fs::symlink_metadata(&dest)?.is_file(),"Некорректный файл Java");
   fs::set_permissions(&dest,fs::Permissions::from_mode(0o755))?;
  }
  if entry["type"]=="link"{
   let target=Path::new(entry["target"].as_str().context("Ссылка Java")?);
   let parent=dest.parent().unwrap().canonicalize()?;
   ensure!(parent.starts_with(&root)&&target.is_relative()&&parent.join(target).canonicalize()?.starts_with(&root),"Ссылка Java вне среды выполнения");
   if dest.is_symlink()&&fs::read_link(&dest)?==target{continue}
   symlink(target,dest)?;
  }
 }
 Ok(())
}
// A previous Java edition caches the published archive. Reuse it only after SHA-256 verification.
pub fn import_legacy(root:&Path)->Result<()>{
 if root.join("installed.json").exists(){return Ok(())}
 let dir=root.join("downloads");
 let digest="3a613d37c40188e85bfeead8c0a54857424800eb2b398632ba9fe07f6c65a67d";
 let old=dir.join("pack-1.3.6.zip");
 let cached=dir.join(format!("{digest}.zip"));
 if !old.is_file() || old.is_symlink() || !root.join("game").join(format!(".pack-{digest}")).is_file(){return Ok(())}
 if !cached.exists() && hash(&old)?==digest{fs::hard_link(&old,&cached).or_else(|_|fs::copy(&old,&cached).map(|_|()))?;}
 let settings=root.join("settings.json");
 if !settings.exists(){
  if let Ok(text)=fs::read_to_string(root.join("settings.txt")){
   let mut lines=text.lines();
   let nick=lines.next().unwrap_or("");
   let ram=lines.next().and_then(|v|v.parse::<u32>().ok()).unwrap_or(4).clamp(4,12);
   if (3..=16).contains(&nick.len()) && nick.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_'){
    save(&settings,&serde_json::json!({"nickname":nick,"ram":ram,"remember":false}))?;
   }
  }
 }
 Ok(())
}
