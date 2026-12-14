use crate::common::{read, save};
use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{fs, path::Path};

#[derive(Clone, Copy, PartialEq, Eq, Deserialize, Serialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Lights {
    #[default]
    Twinkle,
    Steady,
    Wave,
    Sequential,
    Combined,
    Fade,
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Snow {
    pub enabled: bool,
    pub intensity: f32,
    pub speed: f32,
}
impl Default for Snow {
    fn default() -> Self {
        Self {
            enabled: true,
            intensity: 100.,
            speed: 100.,
        }
    }
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Garland {
    pub enabled: bool,
    pub intensity: f32,
    pub speed: f32,
    pub brightness: f32,
    pub mode: Lights,
}
impl Default for Garland {
    fn default() -> Self {
        Self {
            enabled: true,
            intensity: 100.,
            speed: 100.,
            brightness: 80.,
            mode: Lights::Twinkle,
        }
    }
}

#[derive(Clone, PartialEq, Deserialize, Serialize)]
#[serde(default)]
pub struct Settings {
    pub nickname: String,
    pub remember: bool,
    pub ram: u32,
    pub high_priority: bool,
    pub anonymous_diagnostics: bool,
    pub fast_models: Option<bool>,
    pub performance_030: bool,
    pub download_mbps: f64,
    pub notify_launcher_updates: bool,
    pub notify_modpack_updates: bool,
    pub skin: String,
    pub season_override: i32,
    pub fireworks_seen_year: i64,
    pub snow: Snow,
    pub garland: Garland,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            nickname: String::new(),
            remember: false,
            ram: crate::desktop::physical_gib()
                .map(|gib| (gib / 2).clamp(3, 8))
                .unwrap_or(6),
            high_priority:true,
            anonymous_diagnostics: false,
            fast_models: None,
            performance_030: false,
            download_mbps: 0.,
            notify_launcher_updates: true,
            notify_modpack_updates: true,
            skin: String::new(),
            season_override: 0,
            fireworks_seen_year: 0,
            snow: Snow::default(),
            garland: Garland::default(),
        }
    }
}

impl Settings {
    pub fn winter_theme(&self, season_year: Option<i32>) -> Option<i32> {
        season_year.filter(|&year| self.skin != "modern" || self.season_override != year)
    }

    pub fn read(root: &Path) -> Self {
        let mut value = read(&root.join("settings.json")).unwrap_or_default();
        if let Some(object) = value.as_object_mut() {
            object.retain(|_, value| !value.is_null());
        }
        let mut prefs: Self = serde_json::from_value(value).unwrap_or_default();
        if prefs.fast_models.is_none() {
            if let Ok(config) = fs::read_to_string(root.join("game/config/modernfix-mixins.properties")) {
                prefs.fast_models = config.lines().rev().find_map(model_value).and_then(|v| v.parse().ok());
            }
        }
        prefs.ram = prefs.ram.max(2);
        prefs.download_mbps = prefs.download_mbps.clamp(0., 1024.);
        prefs
    }
    pub fn save(&self, root: &Path) -> Result<()> {
        let path = root.join("settings.json");
        let mut fields = read(&path)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        fields.extend(serde_json::to_value(self)?.as_object().unwrap().clone());
        save(&path, &Value::Object(fields))
    }
}

pub fn import(
    root: &Path,
    source: &Path,
    import_options: bool,
    import_shaders: bool,
) -> Result<()> {
    let source = source
        .canonicalize()
        .context("Папка Minecraft не найдена")?;
    let game = root.join("game");
    fs::create_dir_all(&game)?;
    ensure!(
        game.canonicalize()? != source,
        "Выбери другую папку Minecraft"
    );
    let mut copied = 0;
    // The game accepts this text file and ZIP shader packs. Keep source files in place.
    let options = source.join("options.txt");
    if import_options && options.is_file() {
        if game.join("options.txt").is_file() && !game.join("options.before-import.txt").exists() {
            fs::copy(
                game.join("options.txt"),
                game.join("options.before-import.txt"),
            )?;
        }
        fs::copy(options, game.join("options.txt"))?;
        copied += 1;
    }
    let shaders = source.join("shaderpacks");
    if import_shaders && shaders.is_dir() {
        let target = game.join("shaderpacks");
        fs::create_dir_all(&target)?;
        for entry in fs::read_dir(shaders)? {
            let entry = entry?;
            if entry.file_type()?.is_file()
                && entry
                    .path()
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("zip"))
            {
                let dest = target.join(entry.file_name());
                if !dest.exists() {
                    fs::copy(entry.path(), dest)?;
                    copied += 1;
                }
            }
        }
    }
    ensure!(copied > 0, "Не найдено настроек или новых ZIP-шейдеров");
    Ok(())
}


pub fn graphics(root: &Path, preset: bool) -> Result<()> {
    let file = root.join("game/options.txt");
    if fs::symlink_metadata(&file).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Ok(());
    }
    let previous = fs::read_to_string(&file).unwrap_or_default();
    if !previous.is_empty() && !previous.lines().any(|line| line == "version:3955") {
        ensure!(
            !preset,
            "Открой и закрой Minecraft 1.21.1, чтобы он обновил формат настроек"
        );
        return Ok(());
    }
    let overrides = [
        ("version", "3955"),
        ("graphicsMode", "0"),
        ("renderDistance", "10"),
        ("simulationDistance", "8"),
        ("entityDistanceScaling", "0.75"),
        ("biomeBlendRadius", "1"),
        ("enableVsync", "false"),
        ("maxFps", "260"),
        ("renderClouds", "\"false\""),
        ("entityShadows", "false"),
        ("particles", "2"),
    ];
    let mut result = previous.lines().map(str::to_owned).collect::<Vec<_>>();
    for (key, value) in overrides {
        match result
            .iter_mut()
            .find(|line| line.split_once(':').is_some_and(|(name, _)| name == key))
        {
            Some(line) if preset => {
                let old = line.split_once(':').map(|(_, old)| old).unwrap_or_default();
                let preserve = [
                    "renderDistance",
                    "simulationDistance",
                    "biomeBlendRadius",
                    "entityDistanceScaling",
                ]
                .contains(&key)
                    && old
                        .parse::<f64>()
                        .ok()
                        .zip(value.parse::<f64>().ok())
                        .is_some_and(|(old, new)| old >= 0. && old < new);
                if !preserve {
                    *line = format!("{key}:{value}");
                }
            }
            Some(_) => {}
            None => result.push(format!("{key}:{value}")),
        }
    }
    let output = result.join("\n") + "\n";
    if output != previous {
        crate::common::write(&file, output.as_bytes())?;
    }
    Ok(())
}

pub fn factory_reset(root: &Path) -> Result<Settings> {
    let file = root.join("settings.json");
    let mut defaults = Settings::default();
    // The annual fireworks receipt is launch history, independent of the theme defaults.
    defaults.fireworks_seen_year = Settings::read(root).fireworks_seen_year;
    if file.is_file() {
        let destination = root
            .join("settings-backups")
            .join(format!("{}.json", uuid::Uuid::new_v4()));
        crate::common::write(&destination, &fs::read(&file)?)?;
    }
    save(&file, &serde_json::to_value(&defaults)?)?;
    Ok(defaults)
}

pub fn diagnostics(root: &Path, ram: u32) -> String {
    use std::io::Read;
    let game = root.join("game");
    let options = fs::read_to_string(game.join("options.txt")).unwrap_or_default();
    let value = |key: &str| {
        options
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(k, _)| *k == key)
            .map(|(_, v)| v.trim())
            .unwrap_or("нет данных")
    };
    let shaders = fs::read_to_string(game.join("config/iris.properties")).unwrap_or_default();
    let shaders = shaders
        .lines()
        .filter_map(|line| line.split_once('='))
        .find(|(key, value)| {
            key.trim() == "enableShaders" && matches!(value.trim(), "true" | "false")
        })
        .map(|(_, v)| v.trim())
        .unwrap_or("нет данных");
    let mut log = Vec::new();
    if let Ok(file) = fs::File::open(game.join("logs/latest.log")) {
        let _ = file.take(4 * 1024 * 1024).read_to_end(&mut log);
    }
    let text = String::from_utf8_lossy(&log);
    let gpu = text
        .lines()
        .find_map(|line| {
            line.split_once("OpenGL Renderer: ")
                .map(|(_, value)| value.trim())
        })
        .unwrap_or("нет данных")
        .chars()
        .take(140)
        .collect::<String>();
    let fps = match value("maxFps") {
        "260" => "без лимита",
        other => other,
    };
    format!("LiWo {}\nВидеокарта: {gpu}\nПамять Java: {ram} ГБ\nШейдеры Iris: {shaders}\nFPS: {fps}, VSync: {}\nДальность: {}, симуляция: {} чанков",
        crate::common::VERSION,value("enableVsync"),value("renderDistance"),value("simulationDistance"))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reset_keeps_user_files_and_makes_backup() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path();
        let old = Settings {
            nickname: "Example".into(),
            ram: 12,
            fireworks_seen_year: 2026,
            ..Settings::default()
        };
        old.save(path).unwrap();
        fs::create_dir_all(path.join("game/saves")).unwrap();
        fs::write(path.join("game/saves/test-world"), b"fixture").unwrap();
        let next = factory_reset(path).unwrap();
        assert!(next.nickname.is_empty() && next.fireworks_seen_year == 2026);
        assert_eq!(
            fs::read(path.join("game/saves/test-world")).unwrap(),
            b"fixture"
        );
        let backup = fs::read_dir(path.join("settings-backups"))
            .unwrap()
            .next()
            .unwrap()
            .unwrap()
            .path();
        assert_eq!(read(&backup).unwrap()["ram"], 12);
    }
}

#[test]
fn priority_defaults_and_persists(){
    let tmp=tempfile::tempdir().unwrap();
    let path=tmp.path();
    assert!(Settings::default().high_priority);
    save(&path.join("settings.json"),&serde_json::json!({"ram":4})).unwrap();
    let mut prefs=Settings::read(path);
    assert!(prefs.high_priority);
    prefs.high_priority=false;
    prefs.save(path).unwrap();
    assert!(!Settings::read(path).high_priority);
}

const MODEL_KEY: &str = "mixin.perf.dynamic_resources";

fn model_value(line: &str) -> Option<&str> {
    let tail = line.trim_start().strip_prefix(MODEL_KEY)?;
    if !tail.starts_with(['=', ':', ' ', '\t']) { return None; }
    Some(tail.trim_start().trim_start_matches(['=', ':']).trim())
}

pub fn apply_models(game: &Path, choice: Option<bool>) -> Result<()> {
    let Some(enabled) = choice else { return Ok(()) };
    let dir = game.join("config");
    let file = dir.join("modernfix-mixins.properties");
    for path in [game, &dir, &file] { crate::pack::ensure_plain(path)?; }
    let old = match fs::read_to_string(&file) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e.into()),
    };
    let mut next = String::new();
    for line in old.split_inclusive('\n') {
        if model_value(line).is_none() { next.push_str(line); }
    }
    if enabled || old.lines().any(|l| model_value(l).is_some()) {
        let newline = if old.contains("\r\n") { "\r\n" } else { "\n" };
        if !next.is_empty() && !next.ends_with('\n') { next.push_str(newline); }
        next.push_str(&format!("{MODEL_KEY}={enabled}{newline}"));
    }
    if old != next { crate::common::write(&file, next.as_bytes())?; }
    Ok(())
}

#[test]
fn models_preserve_other_settings() {
    let tmp = tempfile::tempdir().unwrap();
    let game = tmp.path().join("game");
    let file = game.join("config/modernfix-mixins.properties");
    apply_models(&game, None).unwrap();
    assert!(!file.exists());
    let prefix = "# mixin.perf.dynamic_resources=true\r\nother=false\r\n";
    crate::common::write(&file, prefix.as_bytes()).unwrap();
    assert_eq!(Settings::read(tmp.path()).fast_models, None);
    for value in [true, true, false] {
        apply_models(&game, Some(value)).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), format!("{prefix}{MODEL_KEY}={value}\r\n"));
        assert_eq!(Settings::read(tmp.path()).fast_models, Some(value));
    }
}
