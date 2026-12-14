use crate::{session::Session};
use std::{path::Path, time::Duration,io::{Read,BufRead,BufReader},fs};
use serde_json::{Value,json};
fn gpu(root:&Path)->&'static str{
 let Ok(f)=fs::File::open(root.join("game/logs/latest.log")) else{return "unknown"};
 for l in BufReader::new(f.take(8000000)).split(b'\n').map_while(Result::ok){
 let line=String::from_utf8_lossy(&l);
 if let Some((_,s))=line.split_once("OpenGL Renderer: "){
 let s=s.to_lowercase();
 for (tag,family) in [("rtx","RTX"),("gtx","GTX"),("nvidia","NVIDIA"),("radeon","Radeon"),("amd","AMD"),("intel","Intel"),("apple","Apple")]{if s.contains(tag){return family}}
 break;
 }
 }
 "unknown"
}
pub fn snapshot(root:&Path,s:&mut Session,heap:u32){
 s.available=((crate::repair::memory().1+(1<<29))>>30).min(4096) as u32;
 s.mods=fs::read_dir(root.join("game/mods")).into_iter().flatten().flatten().filter(|e|e.path().extension().is_some_and(|x|x.eq_ignore_ascii_case("jar"))).take(5000).count() as u32;
 s.cpu=std::thread::available_parallelism().map_or(0,|v|v.get().min(512) as u32);
 s.ram=((crate::repair::memory().0+(1<<29))>>30).min(4096) as u32;
 s.heap=heap.min(512);
 s.gpu=gpu(root).into();
}
fn ms(t:f64)->u64{if t.is_finite()&&t>0.{(t*1000.).round().clamp(1.,86400000.) as u64}else{0}}
fn version(v:&str)->String{
 if v.len()<=17&&v.split('.').count()==3&&v.split('.').all(|x|!x.is_empty()&&x.len()<=5&&x.bytes().all(|b|b.is_ascii_digit())){v.to_owned()}else{"0.0.0".into()}
}
pub fn payload(s:&Session)->Value{
 let at=chrono::NaiveDateTime::parse_from_str(&s.at,"%d.%m.%Y %H:%M:%S").map(|d|d.format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_default();
 let gpu=match s.gpu.as_str(){"RTX"|"GTX"|"NVIDIA"|"Radeon"|"AMD"|"Intel"|"Apple"=>s.gpu.as_str(),_=>"unknown"};
 let code=match s.error.as_str(){"Bootstrap"|"Runtime"|"Archive"|"Duplicate"|"Heap"|"NativeMemory"|"Window"|"Shader"|"MoreCulling"|"Updater"|"Launch"|"Game"|"Login"=>s.error.as_str(),_=>if s.phase=="Ошибка запуска"||s.phase=="Подготовка прервана"{"Launch"}else{"OK"}};
 let stage=if code=="Updater"{"update"}else if s.world_total.is_some(){"world"}else if s.play.is_some(){"connect"}else if s.spawn.is_some(){"start"}else{"prepare"};
 let mut body=json!({"schema":1,"at":at,"launcher":version(&s.version),"pack":version(&s.pack),"error":code,"stage":stage,"exit":s.exit_code,
 "cpu":s.cpu.min(512),"ram":s.ram.min(4096),"heap":s.heap.min(512),"gpu":gpu,"attempts":s.attempts.min(100),
 "ms":([s.update,s.archive,s.resources,s.runtime,s.install,s.before,s.opening,s.prep.unwrap_or_default(),s.spawn.unwrap_or_default(),s.minecraft.unwrap_or_default(),s.server.unwrap_or_default(),s.play.unwrap_or_default(),s.overall().unwrap_or_default()].map(ms))});
 if code!="OK"{body["details"]=details(s);}
 body
}
pub fn send(body:&Value)->bool{
 let Ok(client)=reqwest::blocking::Client::builder().https_only(true).min_tls_version(reqwest::tls::Version::TLS_1_2).redirect(reqwest::redirect::Policy::none()).timeout(Duration::from_secs(6)).build() else{return false};
 client.post("https://glg-studio.com/liwo-diagnostics.php").json(body).send().is_ok_and(|r|r.status().as_u16()==201)
}
#[cfg(test)]mod tests{
use super::*;
#[test]fn no_raw_data(){
 let secret="REDACTION_TEST_SENTINEL";
 let s=Session{at:"13.12.2026 13:15:05".into(),version:"1.4.62".into(),pack:secret.into(),gpu:secret.into(),id:secret.into(),phase:secret.into(),error:secret.into(),events:vec![(0.2,secret.into())],..Default::default()};
 let p=payload(&s);assert!(!p.to_string().contains(secret));assert_eq!(p["at"],"2026-12-13 13:15:05");assert_eq!(p["ms"].as_array().unwrap().len(),13);
}
}

pub const PRIVACY:&str="Передача по HTTPS с шифрованием TLS. Сайт получит дату и местное время начала до секунды, версии LiWo и сборки, длительность этапов, число попыток, этап и результат, код выхода, число потоков CPU, объём ОЗУ, лимит Java и семейство видеокарты.";
pub const EXCLUDED:&str="Не отправляем ник, пароль, токены, чат, адрес игрового сервера, пути, файлы, миры, скриншоты, полные логи, текст ошибки и идентификаторы устройства или сеанса.";
pub const RETENTION:&str="Отчёты видны администраторам glg-studio.com до 30 дней. Сайт видит IP при подключении, но не записывает его в таблицу. По времени и параметрам ПК можно сопоставить отчёт со входом.";
pub fn eligible(s:&Session)->bool{
 s.phase=="Завершено" && s.exit_code==Some(0) && s.error.is_empty() && s.play.is_some() && s.attempts==1
}

#[test]
fn normal_reports_exclude_errors_and_retries(){
 let mut s=Session{phase:"Завершено".into(),exit_code:Some(0),attempts:1,play:Some(1.),..Default::default()};
 assert!(eligible(&s));s.error="Login".into();assert!(!eligible(&s));
 s.error.clear();s.attempts=2;assert!(!eligible(&s));
 s.attempts=1;s.exit_code=Some(-1);assert!(!eligible(&s));
}

const SIGNS:[&str;52]=["OutOfMemoryError","Java heap space","GC overhead limit exceeded","unable to create native thread","EXCEPTION_ACCESS_VIOLATION","NoClassDefFoundError","ClassNotFoundException","NoSuchMethodError","UnsupportedClassVersionError","NullPointerException","IllegalStateException","IllegalArgumentException","ClassCastException","StackOverflowError","MixinApplyError","MixinTransformerError","InvalidMixinException","InjectionError","ModLoadingException","UnsatisfiedLinkError","GLFW error","OpenGL error","Shader compilation failed","ZipException","AccessDeniedException","FileNotFoundException","No space left","Connection refused","UnknownHostException","ConnectException","SocketTimeoutException","SSLHandshakeException","TimeoutException","com.simibubi.create.","dev.engine_room.flywheel.","net.caffeinemc.mods.sodium.","org.embeddedt.modernfix.","net.irisshaders.","net.neoforged.","mezz.jei.","liwo.join.","PermissionDenied","TimedOut","NotFound","InvalidData","certificate","checksum","hash mismatch","распаков","подпись","контрольная сумма","свободного места"];
const STEPS:[&str;18]=["Проверка файлов сборки","Конфликтующий MoreCulling отключён до запуска","Не удалось обновить список серверов Minecraft","Быстрая загрузка моделей ModernFix","Проверка Java, Minecraft и NeoForge","Проверка защищённого подключения","Minecraft запускается","Процесс Java создан","Подключение к серверу","Мир загружен","Minecraft готов","Повторный запуск после исправления","Приоритет Minecraft · высокий","Приоритет Minecraft · обычный","Приоритет Minecraft · выше обычного","Приоритет Minecraft · ниже обычного","Приоритет Minecraft · низкий","Приоритет Minecraft · реального времени"];
pub fn detect(s:&mut Session,tail:&str){
 for line in tail.lines().filter(|l|!l.contains("[CHAT]") && !l.contains("/login") && !l.contains("/register")){
    for (i,key) in SIGNS.iter().enumerate(){
        if !s.signals.contains(&i)&&line.contains(key){s.signals.push(i);}
    }
 }
}
fn details(s:&Session)->Value{
 let events=s.events.iter().filter_map(|(t,k)|STEPS.iter().position(|v|*v==k).map(|i|[i as u64,ms(*t)])).take(32).collect::<Vec<_>>();
 let mut signs=s.signals.iter().copied().filter(|i|*i<SIGNS.len()).collect::<Vec<_>>();signs.sort_unstable();signs.dedup();
 json!({"available":s.available.min(4096),"mods":s.mods.min(5000),"events":events,"signals":signs})
}
pub fn summary(p:&Value)->String{
 let d=&p["details"];
 let tags=d["signals"].as_array().into_iter().flatten().filter_map(|i|SIGNS.get(i.as_u64()? as usize).copied()).collect::<Vec<_>>();
 let steps=d["events"].as_array().into_iter().flatten().filter_map(|e|Some(format!("{} мс · {}",e[1],STEPS.get(e[0].as_u64()? as usize)?))).collect::<Vec<_>>();
 format!("Доступно ОЗУ {} ГиБ · Модов {}\n{}\n{}",d["available"],d["mods"],tags.join(", "),steps.join("\n"))
}
pub const EXTRA:&str="При сбое добавляем доступную ОЗУ, число модов, этапы с временем, приоритет, режим загрузки моделей и совпадения со списком известных ошибок и модулей. Без строк журнала.";
#[test]
fn allowlist_enforced(){
 let mut s=Session{error:"Game".into(),events:vec![(0.1,"secret".into()),(0.5,STEPS[0].into())],..Default::default()};
 detect(&mut s,"[CHAT] OutOfMemoryError\njava.lang.NullPointerException secret");
 let p=payload(&s);assert_eq!(p["details"]["signals"],json!([9]));assert_eq!(p["details"]["events"],json!([[0,500]]));
 assert!(!p.to_string().contains("secret"));assert!(!summary(&p).contains("secret"));
 s.error.clear();assert!(payload(&s).get("details").is_none());
}
