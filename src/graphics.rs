use anyhow::{ensure,Result};
use std::{fs,path::Path,io::{Read,BufRead,BufReader}};
use serde::{Deserialize,Serialize};
const KEYS:[&str;6]=["renderDistance","simulationDistance","graphicsMode","particles","entityShadows","biomeBlendRadius"];
pub const LABELS:[&str;6]=["Прорисовка, чанки","Симуляция, чанки","Графика","Частицы","Тени существ","Смешивание биомов"];
const BACKUP:&str="settings-backups/graphics-last.json";
#[derive(Serialize,Deserialize)]
struct Changes{old:Vec<Option<String>>,new:Vec<Option<String>>}
pub struct Plan{pub info:String,pub rows:Vec<(String,String)>,original:String,changes:Changes,pub undo:bool}
pub fn available(root:&Path)->bool{root.join(BACKUP).is_file()}
fn renderer(root:&Path)->String{
 let Ok(f)=fs::File::open(root.join("game/logs/latest.log")) else{return String::new()};
 BufReader::new(f.take(8000000)).split(b'\n').map_while(Result::ok).find_map(|line|{
 let s=String::from_utf8_lossy(&line);
 Some(s.split_once("OpenGL Renderer: ")?.1.split('/').next()?.trim().chars().filter(|c|!c.is_control()).take(46).collect())
 }).unwrap_or_default()
}
fn tier(cpu:usize,mem:u32,heap:u32,gpu:&str)->usize{
 let low=gpu.to_lowercase();
 let integrated=["intel(r) uhd","intel(r) hd","iris xe","radeon(tm) graphics","llvmpipe","microsoft basic"].iter().any(|k|low.contains(k));
 if cpu<=4||mem<=8||heap<=4||integrated {0}
 else if cpu<=8||mem<=12||heap<=6||gpu.is_empty(){1}
 else if cpu<=14||mem<=16||heap<10||!["rtx 40","rtx 50","rx 7","rx 9","rtx 308","rtx 309"].iter().any(|k|low.contains(k)){2}
 else{3}
}
fn options(root:&Path)->Result<String>{
 let game=root.join("game");let file=game.join("options.txt");
 for p in [&game,&file,&root.join("settings-backups"),&root.join(BACKUP)]{
 if let Ok(meta)=fs::symlink_metadata(p){
 #[cfg(windows)] {use std::os::windows::fs::MetadataExt;ensure!(meta.file_attributes()&0x400==0,"Обнаружена ссылка вместо файла или папки");}
 ensure!(!meta.is_symlink(),"Обнаружена ссылка");}}
 let s=match fs::read_to_string(file){Ok(v)=>v,Err(e) if e.kind()==std::io::ErrorKind::NotFound=>String::new(),Err(e)=>return Err(e.into())};
 ensure!(s.is_empty()||s.lines().any(|l|l=="version:3955"),"Сначала откройте и закройте Minecraft 1.21.1");
 Ok(s)
}
fn label(i:usize,val:&Option<String>)->String{
 let Some(v)=val else{return "По умолчанию".into()};
 match (i,v.as_str()){
 (2,"0")=>"Быстрая",(2,"1")=>"Детальная",(2,"2")=>"Максимум",(3,"0")=>"Все",(3,"1")=>"Меньше",(3,"2")=>"Минимум",(4,"true")=>"Вкл.",(4,"false")=>"Выкл.",_=>v
 }.chars().take(17).collect()
}
impl Plan{
 pub fn read(root:&Path,mem:u32,heap:u32,undo:bool)->Result<Self>{
 let original=options(root)?;
 let mut old=Vec::new();
 for key in KEYS{
 let mut vals=original.lines().filter_map(|s|s.strip_prefix(&format!("{key}:")));
 old.push(vals.next().map(String::from));
 ensure!(vals.next().is_none(),"Повторяется параметр {key}");
 }
 let (info,new)=if undo {
 let b:Changes=serde_json::from_slice(&fs::read(root.join(BACKUP))?)?;
 ensure!(b.new.len()==6&&b.old.len()==6&&b.old.iter().flatten().all(|v|v.len()<=32&&!v.contains(['\n','\r'])),"Ошибка резервной копии");
 ensure!(old==b.new,"Графика уже менялась вручную. Исходная копия сохранена в settings-backups/graphics-last.json");
 ("Вернутся только шесть параметров графики.".into(),b.old)
 } else {
 let cpu=std::thread::available_parallelism().map_or(4,|c|c.get());
 let gpu=renderer(root);let t=tier(cpu,mem,heap,&gpu);
 let profile=["Лёгкий","Умеренный","Баланс","Детальный"][t];
 let gpu=if gpu.is_empty(){"Видеокарта неизвестна"}else{&gpu};
 let values=[["5","4","0","2","false","0"],["7","5","0","1","false","1"],["10","6","0","1","false","2"],["12","8","1","1","true","3"]][t];
 (format!("{profile} · {cpu} логических процессоров · {mem} ГиБ ОЗУ\n{gpu} · для игры {heap} ГиБ"),values.iter().map(|v|Some(v.to_string())).collect())
 };
 let rows=old.iter().zip(&new).enumerate().map(|(i,(a,b))|(label(i,a),label(i,b))).collect();
 Ok(Self{info,rows,original,changes:Changes{old,new},undo})
 }
 pub fn changed(&self)->bool{self.changes.old!=self.changes.new}
 pub fn apply(self,root:&Path)->Result<()>{
 ensure!(options(root)?==self.original,"Настройки изменились. Откройте рекомендации заново");
 ensure!(self.changed(),"Значения уже совпадают");
 let mut lines:Vec<String>=self.original.lines().map(String::from).collect();
 if lines.is_empty(){lines.push("version:3955".into());}
 for (key,value) in KEYS.iter().zip(&self.changes.new){
 let prefix=format!("{key}:");
 let pos=lines.iter().position(|v|v.starts_with(&prefix));
 match (pos,value){
 (Some(i),Some(v))=>lines[i]=format!("{prefix}{v}"),
 (Some(i),None)=>{lines.remove(i);},
 (None,Some(v))=>lines.push(format!("{prefix}{v}")),
 _=>{}
 }
 }
 let sep=if self.original.contains("\r\n"){"\r\n"}else{"\n"};
 let text=lines.join(sep)+sep;
 if !self.undo{crate::common::save(&root.join(BACKUP),&serde_json::to_value(&self.changes)?)?;}
 crate::common::write(&root.join("game/options.txt"),text.as_bytes())?;
 if self.undo{fs::remove_file(root.join(BACKUP))?;}
 Ok(())
 }
}
#[cfg(test)]
mod tests{
use super::*;
#[test] fn hardware(){
assert_eq!(tier(4,32,12,"RTX 5070"),0);
assert_eq!(tier(16,32,12,"Intel(R) UHD 750"),0);
assert_eq!(tier(32,64,16,""),1);
assert_eq!(tier(8,16,6,"Radeon RX 7900"),1);
assert_eq!(tier(16,32,8,"NVIDIA RTX 4070"),2);
assert_eq!(tier(32,64,16,"NVIDIA RTX 5070"),3);
}
#[test] fn reversible()->Result<()>{
let dir=tempfile::tempdir()?;let p=dir.path();let f=p.join("game/options.txt");
let original="version:3955\r\nrenderDistance:23\r\nkey_key.jump:key.keyboard.space\r\nmaxFps:100\r\nenableVsync:true\r\n";
crate::common::write(&f,original.as_bytes())?;
let plan=Plan::read(p,8,4,false)?;
assert_eq!(fs::read_to_string(&f)?,original);
plan.apply(p)?;
assert!(fs::read_to_string(&f)?.contains("renderDistance:5"));
assert!(!Plan::read(p,8,4,false)?.changed());
let other=fs::read_to_string(&f)?.replace("maxFps:100","maxFps:90");
fs::write(&f,&other)?;
Plan::read(p,8,4,true)?.apply(p)?;
assert_eq!(fs::read_to_string(&f)?,original.replace("maxFps:100","maxFps:90"));
assert!(!available(p));Ok(())
}
#[test] fn stale_preview()->Result<()>{
let dir=tempfile::tempdir()?;let p=dir.path();let plan=Plan::read(p,16,6,false)?;
crate::common::write(&p.join("game/options.txt"),b"version:3955\nparticles:0\n")?;
assert!(plan.apply(p).is_err());assert!(!available(p));
Plan::read(p,16,6,false)?.apply(p)?;
fs::write(p.join("game/options.txt"),"version:3955\n")?;
assert!(Plan::read(p,16,6,true).is_err());Ok(())
}
}