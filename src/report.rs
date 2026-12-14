use crate::{
    common::{read, save, VERSION},
    pack,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    time::Instant,
};

const FILE: &str = "liwo-launch-report.json";
const HISTORY: &str = "liwo-launch-history.json";
pub const EARLY_EXIT: &str = "Minecraft завершился до готовности или с ошибкой";

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Attempt {
    pub ram: u32,
    #[serde(default)]
    pub steps: Vec<(f64, String)>,
    pub reason: Option<String>,
    pub exit: Option<i32>,
    pub ready_after: Option<f64>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(default)]
pub struct Report {
    pub pack: String,
    pub attempts: Vec<Attempt>,
}
impl Report {
    pub fn read(root: &Path) -> Self {
        let value = read(&root.join(FILE)).unwrap_or_default();
        if value.get("attempts").is_none() && value.get("exit").is_some() {
            return Self {
                pack: pack_version(root),
                attempts: vec![Attempt {
                    exit: value["exit"].as_i64().map(|n| n as i32),
                    reason: (value["ready"] != true || value["exit"] != 0)
                        .then(|| EARLY_EXIT.into()),
                    ..Attempt::default()
                }],
            };
        }
        serde_json::from_value(value).unwrap_or_default()
    }
    pub fn clipboard(&self) -> String {
        let version = if self.pack.is_empty() {
            "—"
        } else {
            &self.pack
        };
        let mut lines = vec![
            format!("LiWo {VERSION} · сборка {version}"),
            "Minecraft 1.21.1 · NeoForge 21.1.266".into(),
        ];
        for (i, attempt) in self.attempts.iter().enumerate() {
            let ram = if attempt.ram == 0 {
                "—".to_owned()
            } else {
                format!("{} ГБ", attempt.ram)
            };
            lines.push(String::new());
            lines.push(format!("Попытка {} · память Java {ram}", i + 1));
            lines.extend(
                attempt
                    .steps
                    .iter()
                    .map(|(seconds, label)| format!("{seconds:.1} с · {label}")),
            );
            if let Some(reason) = &attempt.reason {
                lines.push(format!("Причина: {reason}"));
            }
            if let Some(code) = attempt.exit {
                lines.push(format!("Код выхода: {code}"));
            }
        }
        lines.join("\n")
    }
}
fn pack_version(root: &Path) -> String {
    pack::current(root)
        .and_then(|r| r["release"]["version"].as_str().map(str::to_owned))
        .unwrap_or_default()
}
pub struct Recorder {
    root: PathBuf,
    start: Instant,
    report: Report,
    pub(crate) session:liwo::session::Session,
    clicked:Instant,
    spawned:Option<Instant>,
    connected:Option<Instant>,
}
impl Recorder {
    pub fn new(root: &Path, ram: u32) -> Self {
        let mut recorder = Self {
            root: root.into(),
            start: Instant::now(),
            session:liwo::session::Session::playing(),
            clicked:Instant::now(),spawned:None,connected:None,
            report: Report {
                pack: pack_version(root),
                attempts: vec![],
            },
        };
        recorder.attempt(ram);
        recorder
    }
    pub fn attempt(&mut self, ram: u32) {
        self.start = Instant::now();
        self.session.pack=self.report.pack.clone(); self.session.error.clear(); liwo::telemetry::snapshot(&self.root,&mut self.session,ram);
        self.spawned=None; self.connected=None;
        self.session.prep=None;self.session.spawn=None;self.session.minecraft=None;self.session.server=None;
        self.session.exit_code=None;self.session.priority=None;
        self.session.attempts+=1;
        self.session.phase="Запуск".into();
        self.session.ended=None;
        self.session.store(&self.root);
        self.report.attempts.push(Attempt {
            ram,
            ..Default::default()
        });
        self.persist();
    }
    fn current(&mut self) -> &mut Attempt {
        self.report.attempts.last_mut().unwrap()
    }
    pub fn step(&mut self, label: &str) {
        let elapsed = self.start.elapsed().as_secs_f64();
        self.session.events.push((self.clicked.elapsed().as_secs_f64(),label.into()));
        if label.contains("риоритет Minecraft"){self.session.priority=Some(label.into());}
        self.current().steps.push((elapsed, label.into()));
        self.persist();
    }
    pub fn spawned(&mut self,process:f64){
        self.spawned=Some(Instant::now());
        self.session.prep=Some((self.clicked.elapsed().as_secs_f64()-process).max(0.));
        self.session.spawn=Some(process);
        self.step("Процесс Java создан");
        self.session.store(&self.root);
    }
    pub fn observe(&mut self,tail:&str){
        if self.session.server.is_some(){return;}
        if self.connected.is_none() && tail.lines().any(|l|l.contains("ConnectScreen")&&l.contains("Connecting to")&&!l.contains("[CHAT]")){
            self.connected=Some(Instant::now()); self.step("Подключение к серверу");self.session.store(&self.root);
        }
        let Some(_connect)=self.connected else{return};
        let Some(seconds)=tail.lines().filter(|l|l.contains("ModernFix")&&!l.contains("[CHAT]"))
           .find_map(|l|l.split_once("Time from main menu to in-game was ")?.1.split_once(" seconds")?.0.parse::<f64>().ok())
           .filter(|s|s.is_finite()&&*s>0.&&*s<86400.) else{return};
        self.session.server=Some(seconds);
        let since=self.clicked.elapsed().as_secs_f64();
        self.session.world_total=Some(self.session.before+self.session.opening+since);
        self.session.world_wall=Some(self.session.wall.unwrap_or_default()+since-self.session.play.unwrap_or_default());
        self.session.phase="Мир загружен".into();
        self.step("Мир загружен");
        self.session.store(&self.root);
    }
    pub fn ready(&mut self) {
        let elapsed = self.start.elapsed().as_secs_f64();
        self.current().ready_after = Some(elapsed);
        self.session.minecraft=self.spawned.map(|s|s.elapsed().as_secs_f64());
        self.session.finish_ready(self.clicked.elapsed().as_secs_f64());
        self.step("Minecraft готов");
        self.session.store(&self.root);
        let file = self.root.join(HISTORY);
        let mut records = read(&file)
            .ok()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default();
        records.insert(
            0,
            json!({"startup_seconds":elapsed,"pack":self.report.pack}),
        );
        // Keep the first two starts as well as the most recent samples for the median.
        if records.len() > 22 {
            records.remove(20);
        }
        let _ = save(&file, &Value::Array(records));
    }
    pub fn exit(&mut self, code: Option<i32>, reason: Option<&str>) {
        self.session.ended=Some(chrono::Local::now().timestamp_millis());
        self.session.exit_code=code;
        self.session.phase=if reason.is_some() || code!=Some(0) {"Остановлено"}else if self.session.play.is_some(){"Завершено"}else{"Не запущено"}.into();
        self.session.store(&self.root);
        let current = self.current();
        current.exit = code;
        current.reason = reason.map(str::to_owned);
        self.persist();
    }
    pub fn classify(&mut self,issue:Option<crate::repair::Issue>){
        self.session.error=issue.map(|v|format!("{v:?}")).unwrap_or_else(|| if self.session.play.is_some(){"Game".into()}else{"Launch".into()});
    }
    pub fn failure(&mut self, reason: &str) {
        if self.session.error.is_empty(){self.session.error=if reason.contains("отклонил автовход"){"Login"}else{"Launch"}.into();}

        self.session.phase="Ошибка запуска".into();
        self.session.ended=Some(chrono::Local::now().timestamp_millis());
        self.session.store(&self.root);
        let current = self.current();
        if current.reason.is_none() {
            current.reason = Some(reason.into());
        }
        self.persist();
    }
    fn persist(&self) {
        if let Ok(value) = serde_json::to_value(&self.report) {
            let _ = save(&self.root.join(FILE), &value);
        }
    }
}
pub fn timings(root: &Path) -> [Option<f64>; 3] {
    let pack = pack_version(root);
    let history = read(&root.join(HISTORY))
        .ok()
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    let values = history
        .iter()
        .filter(|v| v["pack"] == pack)
        .filter_map(|v| v["startup_seconds"].as_f64())
        .collect::<Vec<_>>();
    let mut recent = values.iter().copied().take(12).collect::<Vec<_>>();
    recent.sort_by(f64::total_cmp);
    let mid = recent.len() / 2;
    let median = recent.get(mid).map(|&m| {
        if recent.len() % 2 == 0 {
            (recent[mid - 1] + m) / 2.
        } else {
            m
        }
    });
    [
        values.last().copied(),
        values.iter().rev().nth(1).copied(),
        median,
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn clipboard_uses_users_requested_timeline_format() {
        let model = Report {
            pack: "1.3.5".into(),
            attempts: vec![Attempt {
                ram: 8,
                steps: vec![
                    (0., "Проверка файлов сборки".into()),
                    (0.8, "Проверка Java, Minecraft и NeoForge".into()),
                ],
                reason: Some(EARLY_EXIT.into()),
                exit: Some(1),
                ..Default::default()
            }],
        };
        let text = model.clipboard();
        assert!(text.starts_with(&format!("LiWo {VERSION} · сборка 1.3.5")));
        assert!(text.contains("\nПопытка 1 · память Java 8 ГБ\n0.0 с · Проверка файлов сборки\n0.8 с · Проверка Java, Minecraft и NeoForge"));
        assert!(text.ends_with("Код выхода: 1"));
    }
}
