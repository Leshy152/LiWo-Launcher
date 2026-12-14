//! Public links, cached site icons and Twitch channel status.
use crate::common::{client, read, save, write};
use anyhow::{ensure, Context, Result};
use image::{DynamicImage, ImageReader, Limits};
use reqwest::Url;
use serde_json::json;
use std::{
    io::{Cursor, Read},
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub const SITES: [(&str, &str, &str); 3] = [
    (
        "Discord",
        "https://discord.gg/SRnPZ3AAre",
        "https://discord.com/",
    ),
    (
        "Telegram",
        "https://t.me/Light_of_the_World_LiWo",
        "https://t.me/",
    ),
    (
        "Наш сайт",
        "https://glg-studio.com/launcher",
        "https://glg-studio.com/",
    ),
];
pub const STREAMERS: [&str; 2] = ["parenbag", "leshy_52"];
const MONTH: u64 = 30 * 86400;
const MAX_ICON: u64 = 2 * 1024 * 1024;

fn bytes(url: &str, max: u64) -> Result<(Url, Vec<u8>)> {
    let response = client()?
        .get(url)
        .timeout(Duration::from_secs(8))
        .send()?
        .error_for_status()?;
    let location = response.url().clone();
    let mut bytes = Vec::new();
    response.take(max + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= max, "Ответ слишком большой");
    Ok((location, bytes))
}

fn icon(data: &[u8]) -> Result<DynamicImage> {
    let mut reader = ImageReader::new(Cursor::new(data)).with_guessed_format()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(2048);
    limits.max_image_height = Some(2048);
    limits.max_alloc = Some(24 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader.decode()?.thumbnail(64, 64))
}
pub fn load_icon(path: &Path) -> Option<DynamicImage> {
    icon(&std::fs::read(path).ok()?).ok()
}

fn attr(tag: &str, key: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let pat = format!("{key}={quote}");
        if let Some((_, rest)) = tag.split_once(&pat) {
            return Some(rest.split(quote).next()?.replace("&amp;", "&"));
        }
    }
    None
}
fn favicon(origin: &str) -> Result<Vec<u8>> {
    let fallback = Url::parse(origin)?.join("favicon.ico")?;
    let head = bytes(origin, 512 * 1024).ok();
    let mut candidates = vec![];
    if let Some((page, bytes)) = head {
        let html = String::from_utf8_lossy(&bytes);
        for tag in html
            .split('<')
            .filter_map(|s| s.split_once('>').map(|(tag, _)| tag))
            .filter(|tag| tag.to_ascii_lowercase().starts_with("link "))
        {
            let Some(relation) = attr(tag, "rel") else {
                continue;
            };
            if !relation
                .split_ascii_whitespace()
                .any(|x| matches!(x, "icon" | "apple-touch-icon"))
            {
                continue;
            }
            if let Some(url) = attr(tag, "href").and_then(|href| page.join(&href).ok()) {
                if url.scheme() == "https" && url.username().is_empty() && url.port().is_none() {
                    candidates.push(url);
                }
            }
            if candidates.len() >= 4 {
                break;
            }
        }
    }
    candidates.push(fallback);
    for url in candidates {
        if let Ok((_, buf)) = bytes(url.as_str(), MAX_ICON) {
            if icon(&buf).is_ok() {
                return Ok(buf);
            }
        }
    }
    anyhow::bail!("Сайт не отдал изображение фавикона")
}
pub fn refresh_sites(root: &Path) {
    let dir = root.join("favicons/liwo");
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    for (index, (_, _, origin)) in SITES.iter().enumerate() {
        let meta = dir.join(format!("site-{index}.json"));
        let file = dir.join(format!("site-{index}.image"));
        let last = read(&meta)
            .ok()
            .and_then(|v| v["checked"].as_u64())
            .unwrap_or(0);
        if last > 0 && now.saturating_sub(last) < MONTH && file.is_file() {
            continue;
        }
        if let Ok(image) = favicon(origin) {
            if write(&file, &image).is_ok() {
                let _ = save(&meta, &json!({"checked":now}));
            }
        }
    }
}
fn live_status(raw: &str) -> Result<bool> {
    let status = raw.trim().to_ascii_lowercase();
    if status.ends_with(" is offline") {
        return Ok(false);
    }
    let mut words = status
        .split(|c: char| c.is_ascii_whitespace() || c == ',')
        .filter(|s| !s.is_empty());
    let units = [
        "second", "seconds", "minute", "minutes", "hour", "hours", "day", "days",
    ];
    if words
        .next()
        .is_some_and(|word| word.bytes().all(|ch| ch.is_ascii_digit()))
        && words.next().is_some_and(|unit| units.contains(&unit))
    {
        return Ok(true);
    }
    anyhow::bail!("Не удалось проверить статус Twitch")
}
pub fn streamer(root: &Path, name: &str, previous: Option<bool>) -> Result<bool> {
    ensure!(STREAMERS.contains(&name), "Неизвестный стример");
    let (_, raw) = bytes(&format!("https://decapi.me/twitch/uptime/{name}"), 1024)?;
    let online = live_status(std::str::from_utf8(&raw)?)?;
    let avatar = root.join("favicons/liwo").join(format!("{name}.image"));
    let retry = avatar.with_extension("waiting-for-avatar");
    if !avatar.is_file() || online && (previous != Some(true) || retry.is_file()) {
        if refresh_avatar(&avatar, name).is_ok() {
            if retry.is_file() {
                let _ = std::fs::remove_file(retry);
            }
        } else {
            let _ = write(&retry, b"pending");
        }
    }
    Ok(online)
}
fn refresh_avatar(avatar: &Path, name: &str) -> Result<()> {
    let (_, url) = bytes(&format!("https://decapi.me/twitch/avatar/{name}"), 2048)?;
    let url = Url::parse(String::from_utf8(url)?.trim())?;
    let host = url.host_str().context("Хост аватара Twitch")?;
    ensure!(
        url.scheme() == "https"
            && url.username().is_empty()
            && [".jtvnw.net", ".twitchcdn.net", ".twitch.tv"]
                .iter()
                .any(|suffix| host.ends_with(suffix)),
        "Неизвестный хост Twitch"
    );
    let (_, image) = bytes(url.as_str(), MAX_ICON)?;
    icon(&image)?;
    write(avatar, &image)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn distinguishes_streams_from_invalid_responses() {
        assert!(live_status(" 2 hours, 5 minutes, 12 seconds\r\n").unwrap());
        assert!(live_status("1 second").unwrap());
        assert!(!live_status("parenbag is offline\r\n").unwrap());
        assert!(live_status("503 Service Unavailable").is_err());
    }

    #[test]
    fn current_twitch_statuses() {
        if std::env::var_os("LIWO_TEST_STREAMERS").is_none() {
            return;
        }
        let cache = tempfile::tempdir().unwrap();
        for name in STREAMERS {
            let result = streamer(cache.path(), name, None).unwrap();
            eprintln!("{name}: {}", if result { "online" } else { "offline" });
        }
    }
}
