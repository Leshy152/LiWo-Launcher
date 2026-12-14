use serde::{Deserialize,Serialize};
use std::{path::Path,sync::{Mutex,OnceLock},time::Instant,io::{BufRead,Write},fs};
use chrono::Local;

const LOG:&str="liwo-sessions.jsonl";
const PARAM:&str="LIWO_TIMING_V1";
static BOOT:OnceLock<Instant>=OnceLock::new();
static LAUNCH:OnceLock<Session>=OnceLock::new();
static CLOCK:Mutex<Option<Session>>=Mutex::new(None);
pub fn begin(){BOOT.get_or_init(Instant::now);}
fn elapsed()->f64{BOOT.get_or_init(Instant::now).elapsed().as_secs_f64()}
#[derive(Clone,Debug,Serialize,Deserialize,Default)]
#[serde(default)]
pub struct Session {
    pub available:u32,pub mods:u32,pub signals:Vec<usize>,
    pub cpu:u32,pub ram:u32,pub heap:u32,pub gpu:String,pub error:String,
    pub prep:Option<f64>,pub spawn:Option<f64>,pub minecraft:Option<f64>,pub server:Option<f64>,
    pub world_total:Option<f64>,pub world_wall:Option<f64>,pub exit_code:Option<i32>,pub priority:Option<String>,
    pub events:Vec<(f64,String)>,
    pub id:String,pub at:String,pub phase:String,pub version:String,pub pack:String,
    pub resources:f64,pub before:f64,pub opening:f64,pub archive:f64,pub update:f64,pub runtime:f64,
    pub install:f64,pub play:Option<f64>,pub total:Option<f64>,pub wall:Option<f64>,
    pub attempts:usize,pub started:i64,pub ended:Option<i64>,
}
impl Session {
    fn new()->Self{
        Self{id:uuid::Uuid::new_v4().to_string(),at:Local::now().format("%d.%m.%Y %H:%M:%S").to_string(),version:crate::common::VERSION.into(),..Default::default()}
    }
    pub fn store(&self,root:&Path){
        let file=root.join(LOG);
        if crate::pack::ensure_plain(&file).is_err(){return;}
        if let (Ok(mut f),Ok(mut line))=(fs::OpenOptions::new().append(true).create(true).open(file),serde_json::to_vec(self)){
            line.push(b'\n');
            if f.write_all(&line).is_ok(){drop(f);let _=export(root);}
        }
    }
    pub fn playing()->Self{
        static FIRST:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(true);
        let mut s=if FIRST.swap(false,std::sync::atomic::Ordering::Relaxed){
            LAUNCH.get().cloned().unwrap_or_else(Self::new)
        }else{Self::new()};
        s.phase="Запуск".into();
        s.started=Local::now().timestamp_millis();
        s
    }
    pub fn finish_ready(&mut self,seconds:f64){
        self.phase="Игра готова".into();
        self.play=Some(seconds);
        self.total=Some(self.before+self.opening+seconds);
        self.wall=Some(if self.opening>0.0 {self.before+elapsed()}else{seconds});
    }
}
pub fn updater_start(){
    let mut s=Session::new();
    s.phase="Установка".into();
    *CLOCK.lock().unwrap()=Some(s);
}
pub fn updater_failed(root:&Path)->Option<Session>{
    if let Some(mut s)=CLOCK.lock().unwrap().clone(){
        s.before=elapsed();s.phase="Подготовка прервана".into();s.error="Updater".into();crate::telemetry::snapshot(root,&mut s,0);s.store(root);return Some(s);
    }
    None
}
pub fn handoff(command:&mut std::process::Command){
    command.env_remove(PARAM);
    if let Some(mut s)=CLOCK.lock().unwrap().clone(){
        s.before=elapsed();
        if let Ok(data)=serde_json::to_string(&s){command.env(PARAM,data);}
    }
}
pub fn opened(root:&Path){
    LAUNCH.get_or_init(||{
        let mut s=std::env::var(PARAM).ok().and_then(|v|serde_json::from_str::<Session>(&v).ok()).unwrap_or_else(Session::new);
        s.version=crate::common::VERSION.into();
        s.opening=elapsed();
        s.pack=crate::pack::current(root).and_then(|r|r["release"]["version"].as_str().map(str::to_owned)).unwrap_or_default();
        s.phase="Лаунчер открыт".into();
        s.store(root);
        s
    });
}
// Count overlapping transfers only once, including retries but excluding cache hits.
static NETWORK:Mutex<(usize,Option<Instant>)>=Mutex::new((0,None));
pub struct Network;
pub fn resource_transfer()->Network{
    let mut state=NETWORK.lock().unwrap();
    if state.0==0 {state.1=Some(Instant::now());}
    state.0+=1;
    Network
}
impl Drop for Network{
    fn drop(&mut self){
        let mut state=NETWORK.lock().unwrap();
        state.0-=1;
        if state.0==0 {
            let time=state.1.take().unwrap().elapsed().as_secs_f64();
            if let Some(s)=CLOCK.lock().unwrap().as_mut(){s.resources+=time;}
        }
    }
}
pub enum Stage {Pack,Launcher,Runtime,Install}
pub struct Timer(Stage,Instant);
pub fn time(stage:Stage)->Timer{Timer(stage,Instant::now())}
impl Drop for Timer{
    fn drop(&mut self){
        if let Some(s)=CLOCK.lock().unwrap().as_mut(){
            let t=self.1.elapsed().as_secs_f64();
            match self.0{Stage::Pack=>s.archive+=t,Stage::Launcher=>s.update+=t,Stage::Runtime=>s.runtime+=t,Stage::Install=>s.install+=t}
        }
    }
}

pub fn history(root:&Path)->Vec<Session>{
    let Ok(f)=fs::File::open(root.join(LOG)) else{return vec![]};
    let mut rows:Vec<Session>=Vec::new();
    let mut positions=std::collections::HashMap::<String,usize>::new();
    for line in std::io::BufReader::new(f).lines().map_while(Result::ok){
        let Ok(s)=serde_json::from_str::<Session>(&line) else { continue };
        if s.id.is_empty(){continue;}
        if let Some(&i)=positions.get(&s.id){rows[i]=s;}else{positions.insert(s.id.clone(),rows.len());rows.push(s);}
    }
    rows.reverse();rows
}
pub fn stamp(root:&Path)->u64{fs::metadata(root.join(LOG)).map_or(0,|m|m.len())}
pub fn duration(t:f64)->String{
    if t<=0.0 {return "—".into();}
    if t<0.01 {return "<0,01 с".into();}
    let centis=(t*100.).round() as u64;
    format!("{:02}:{:02},{:02}",centis/6000,centis/100%60,centis%100)
}
#[test]
fn keep_all_sessions_and_merge_attempts(){
    let dir=tempfile::tempdir().unwrap();
    let root=dir.path();
    for _ in 0..55{
        let mut s=Session::new();s.store(root);
        s.before=3.;s.opening=1.5;s.archive=2.;s.runtime=2.5;
        s.finish_ready(10.);s.store(root);
    }
    let h=history(root);
    assert_eq!(h.len(),55);
    assert_eq!(h[0].total,Some(14.5));
    assert_eq!(duration(72.31),"01:12,31");
    assert_eq!(duration(0.),"—");
}

#[test]
fn transfer_handoff() {
    updater_start();
    {
        let _t=time(Stage::Install);
        let _p=time(Stage::Pack);
        let _l=time(Stage::Launcher);
        let _r=time(Stage::Runtime);
        let _first=resource_transfer();
        let _second=resource_transfer();
        std::thread::sleep(std::time::Duration::from_millis(12));
    }
    let mut cmd=std::process::Command::new("LiWo");
    handoff(&mut cmd);
    let s:Session=serde_json::from_str(cmd.get_envs().find(|(k,_)|*k==PARAM).unwrap().1.unwrap().to_str().unwrap()).unwrap();
    assert!(s.install>0. && s.archive>0. && s.update>0. && s.resources>0. && s.resources<=s.runtime);
    *CLOCK.lock().unwrap()=None;
}

pub const CSV:&str="liwo-sessions.csv";
fn seconds(n:f64)->String{
 if n<0.01{return "<0,01 с".into()}
 format!("{:.2}",n).trim_end_matches('0').trim_end_matches('.').replace('.',",")+" с"
}
impl Session {
 pub fn stages(&self)->Vec<(&'static str,f64)>{
  [("Скачивание обновления LiWo",self.update),("Скачивание сборки",self.archive),
   ("Ресурсы игры",self.resources),("Установка Minecraft и Java",self.runtime),
   ("Подготовка профиля",self.install),("Обновлятор целиком",self.before),("Открытие LiWo",self.opening),
   ("Подготовка до старта Java",self.prep.unwrap_or_default()),
   ("Запуск процесса Java",self.spawn.unwrap_or_default()),
   ("Загрузка Minecraft",self.minecraft.unwrap_or_default()),
   ("Подключение и загрузка мира",self.server.unwrap_or_default())].into_iter().filter(|(_,n)|*n>0.&&n.is_finite()).collect()
 }
 pub fn overall(&self)->Option<f64>{self.world_total.or(self.total)}
 pub fn copy_text(&self)->String{
  let mut v=vec![format!("{} · LiWo {} · Сборка {} · {}",self.at,self.version,self.pack,self.phase)];
  for(i,(key,n))in self.stages().iter().enumerate(){v.push(format!("{}. {key} — {}",i+1,seconds(*n)));}
  if let Some(s)=self.play {v.push(format!("От «Играть» до готовности Minecraft — {}",seconds(s)));}
  if let Some(s)=self.overall(){v.push(format!("{} — {}",self.total_label(),seconds(s)));}
  if let Some(w)=self.world_wall.or(self.wall){v.push(format!("С ожиданием — {}",seconds(w)));}
  if self.attempts>0{v.push(format!("Попыток запуска — {}",self.attempts));}
  if let Some(code)=self.exit_code{v.push(format!("Код выхода — {code}"));}
  if let Some(s)=&self.priority{v.push(s.clone());}
  if !self.events.is_empty(){v.push("Отметки от нажатия «Играть»".into());v.extend(self.events.iter().map(|(n,s)|format!("{} · {s}",seconds(*n))));}
  v.push("Параллельные этапы могут пересекаться. Время до мира не включает ручной вход по паролю.".into());
  v.join("\r\n")
 }
 pub fn total_label(&self)->&'static str{if self.world_total.is_some(){"Итого до мира"}else{"Итого до готовности Minecraft"}}
}
fn cell(s:&str)->String{
 let safe=s.replace(['\n','\r','\t']," ").replace('"',"\"\"");
 let prefix=if safe.trim_start().starts_with(['=','+','-','@']){"'"}else{""};
 format!("\"{prefix}{safe}\"")
}
pub fn export(root:&Path)->anyhow::Result<()>{
 let path=root.join(CSV);crate::pack::ensure_plain(&path)?;
 let mut out=String::from("\u{feff}Сеанс;Дата;Статус;LiWo;Сборка;Попытки;Обновление с;Сборка с;Ресурсы с;Minecraft и Java с;Профиль с;Обновлятор с;Открытие LiWo с;Подготовка с;Старт Java с;Minecraft с;Сервер с;Играть до готовности с;Всего до готовности с;Итого до мира с;С ожиданием с;Код выхода;Приоритет;Ошибка;Потоки CPU;ОЗУ ГиБ;Java ГиБ;GPU;События\r\n");
 for s in history(root){
 let mut cols=vec![cell(&s.id),cell(&s.at),cell(&s.phase),cell(&s.version),cell(&s.pack),s.attempts.to_string()];
 for value in [Some(s.update),Some(s.archive),Some(s.resources),Some(s.runtime),Some(s.install),Some(s.before),Some(s.opening),s.prep,s.spawn,s.minecraft,s.server,s.play,s.total,s.world_total,s.world_wall.or(s.wall)]{
 cols.push(value.filter(|v|*v>0.&&v.is_finite()).map(|v|format!("{v:.3}").replace('.',",")).unwrap_or_default());
 }
 cols.push(s.exit_code.map(|v|v.to_string()).unwrap_or_default());
 cols.push(cell(s.priority.as_deref().unwrap_or("")));
 cols.extend([cell(&s.error),s.cpu.to_string(),s.ram.to_string(),s.heap.to_string(),cell(&s.gpu)]);
 cols.push(cell(&s.events.iter().map(|(v,label)|format!("{} · {label}",seconds(*v))).collect::<Vec<_>>().join(" | ")));
 out.push_str(&cols.join(";"));out.push_str("\r\n");
 }
 crate::common::write(&path,out.as_bytes())
}
