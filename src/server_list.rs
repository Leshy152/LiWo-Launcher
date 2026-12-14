use crate::{common::write, pack::ensure_plain};
use anyhow::{ensure, Context, Result};
use fastnbt::{DeOpts, Value};
use std::{collections::HashMap, fs::File, io::Read, path::Path};

type Compound = HashMap<String, Value>;
const MAX_FILE_SIZE: u64 = 16 * 1024 * 1024;

fn read_list(path: &Path) -> Result<Option<Vec<u8>>> {
    ensure_plain(path)?;
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let mut data = Vec::new();
    file.take(MAX_FILE_SIZE + 1).read_to_end(&mut data)?;
    ensure!(
        data.len() as u64 <= MAX_FILE_SIZE,
        "Список серверов Minecraft слишком большой"
    );
    Ok(Some(data))
}

fn address_key(address: &str) -> &str {
    let address = address.trim();
    address.strip_suffix(":25565").unwrap_or(address)
}

fn matches_server(entry: &Value, address: &str) -> bool {
    matches!(
        entry,
        Value::Compound(fields)
            if matches!(fields.get("ip"), Some(Value::String(ip))
                if address_key(ip).eq_ignore_ascii_case(address_key(address)))
    )
}

fn hidden(entry: &Value) -> bool {
    matches!(entry, Value::Compound(fields)
        if matches!(fields.get("hidden"), Some(Value::Byte(flag)) if *flag != 0))
}

fn add_first(root: &mut Compound, address: &str) -> Result<bool> {
    let Value::List(entries) = root
        .entry("servers".into())
        .or_insert_with(|| Value::List(Vec::new()))
    else {
        anyhow::bail!("Не удалось прочитать список серверов Minecraft");
    };
    ensure!(
        entries
            .iter()
            .all(|entry| matches!(entry, Value::Compound(_))),
        "Список серверов Minecraft содержит записи неизвестного формата"
    );
    let mut migrated = false;
    let liwo = address_key(address).eq_ignore_ascii_case(address_key(crate::common::SERVER));
    let address = if liwo { address_key(crate::common::SERVER) } else { address };
    if liwo {
        for entry in entries.iter_mut() {
            if matches_server(entry, &crate::auth::legacy_identity()) || matches_server(entry, "109.172.36.236")
                || matches_server(entry, address) {
                let was_hidden = hidden(entry);
                if let Value::Compound(fields) = entry {
                    if fields.get("ip") != Some(&Value::String(address.into())) {
                        fields.insert("ip".into(), Value::String(address.into()));
                        migrated = true;
                    }
                    if was_hidden && matches!(fields.get("name"), Some(Value::String(n)) if n == "Сервер Minecraft" || n == "Minecraft Server") {
                        fields.insert("name".into(), Value::String("Light of the World".into()));
                        migrated = true;
                    }
                }
            }
        }
    }
    let preferred = entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| matches_server(entry, address))
        .min_by_key(|(_, entry)| hidden(entry))
        .map(|(index, _)| index);
    if !migrated && preferred == Some(0)
        && !hidden(&entries[0])
        && !entries[1..]
            .iter()
            .any(|entry| matches_server(entry, address))
    {
        return Ok(false);
    }
    let mut favorite = match preferred {
        Some(index) => entries.remove(index),
        None => Value::Compound(HashMap::from([
            ("name".into(), Value::String("Light of the World".into())),
            ("ip".into(), Value::String(address.into())),
        ])),
    };
    if hidden(&favorite) {
        if let Value::Compound(fields) = &mut favorite {
            fields.insert("hidden".into(), Value::Byte(0));
        }
    }
    entries.retain(|entry| !matches_server(entry, address));
    entries.insert(0, favorite);
    Ok(true)
}

pub fn save_favorite(game: &Path, address: &str) -> Result<()> {
    ensure!(
        (1..=256).contains(&address.len()) && address.is_ascii(),
        "Адрес сервера"
    );
    ensure_plain(game)?;
    let path = game.join("servers.dat");
    let original = read_list(&path)?;
    let minecraft_backup = if original.is_none() {
        read_list(&game.join("servers.dat_old"))?
    } else {
        None
    };
    let mut document = match original.as_deref().or(minecraft_backup.as_deref()) {
        Some(bytes) => fastnbt::from_bytes_with_opts(bytes, DeOpts::new().max_seq_len(16_384))
            .context("Не удалось прочитать servers.dat")?,
        None => Compound::new(),
    };
    if !add_first(&mut document, address)? && original.is_some() {
        return Ok(());
    }

    let updated = fastnbt::to_bytes(&document)?;
    if let Some(bytes) = original {
        let snapshot = game.join("servers.dat.before-liwo");
        if !snapshot.exists() {
            write(&snapshot, &bytes)?;
        }
    }
    write(&path, &updated)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn entry(name: &str, address: &str) -> Value {
        Value::Compound(Compound::from([
            ("name".into(), Value::String(name.into())),
            ("ip".into(), Value::String(address.into())),
            ("acceptTextures".into(), Value::Byte(1)),
            (
                "icon".into(),
                Value::ByteArray(fastnbt::ByteArray::new(vec![1, 2, 3])),
            ),
        ]))
    }

    fn load(game: &Path) -> Compound {
        fastnbt::from_bytes(&fs::read(game.join("servers.dat")).unwrap()).unwrap()
    }

    #[test]
    fn migrate_old_host_and_preserve_preferences() {
        let address = crate::common::SERVER;
        let mut root = Compound::from([("servers".into(), Value::List(vec![
            entry("Мой LiWo", &format!("{}:25565",crate::auth::legacy_identity())),
            entry("LiWo", "109.172.36.236"),
            entry("Другой", "other.example"),
        ]))]);
        assert!(add_first(&mut root, address).unwrap());
        assert_eq!(root["servers"], Value::List(vec![entry("Мой LiWo", "liwo.glg-studio.com"), entry("Другой","other.example")]));
        assert!(!add_first(&mut root, address).unwrap());
    }

    #[test]
    fn hidden_old_liwo_becomes_visible_domain() {
        let Value::Compound(mut old) = entry("Сервер Minecraft", &format!("{}:25565",crate::auth::legacy_identity())) else { panic!() };
        old.insert("hidden".into(), Value::Byte(1));
        let mut root = Compound::from([("servers".into(), Value::List(vec![Value::Compound(old)]))]);
        assert!(add_first(&mut root, crate::common::SERVER).unwrap());
        let Value::List(entries) = &root["servers"] else { panic!() };
        assert!(!hidden(&entries[0]));
        let Value::Compound(fields) = &entries[0] else { panic!() };
        assert_eq!(fields["ip"], Value::String("liwo.glg-studio.com".into()));
        assert_eq!(fields["name"], Value::String("Light of the World".into()));
        assert!(!add_first(&mut root, crate::common::SERVER).unwrap());
    }

    #[test]
    fn first_play_seeds_minecrafts_server_list() {
        let game = tempfile::tempdir().unwrap();
        let address = "server.example:25565";
        save_favorite(game.path(), address).unwrap();
        let root = load(game.path());
        let Value::List(entries) = &root["servers"] else {
            panic!()
        };
        assert_eq!(entries.len(), 1);
        assert!(matches_server(&entries[0], address));
        assert!(!hidden(&entries[0]));
    }

    #[test]
    fn moves_existing_entry_first_without_losing_settings_or_duplicating_it() {
        let game = tempfile::tempdir().unwrap();
        let address = "server.example:25565";
        let friends = entry("Друзья", "friends.example");
        let liwo = entry("LiWo 🎄", "SERVER.EXAMPLE");
        let other = entry("Skyblock", "skyblock.example");
        let root = Compound::from([
            (
                "servers".into(),
                Value::List(vec![
                    friends.clone(),
                    liwo.clone(),
                    other.clone(),
                    entry("Duplicate", address),
                ]),
            ),
            ("ModSettings".into(), Value::Long(42)),
        ]);
        let original = fastnbt::to_bytes(&root).unwrap();
        let path = game.path().join("servers.dat");
        fs::write(&path, &original).unwrap();

        save_favorite(game.path(), address).unwrap();
        let changed = load(game.path());
        assert_eq!(changed["servers"], Value::List(vec![liwo, friends, other]));
        assert_eq!(changed["ModSettings"], Value::Long(42));
        assert_eq!(
            fs::read(game.path().join("servers.dat.before-liwo")).unwrap(),
            original
        );
        let saved = fs::read(&path).unwrap();
        save_favorite(game.path(), address).unwrap();
        assert_eq!(fs::read(&path).unwrap(), saved);
    }

    #[test]
    fn restores_hidden_entry_from_minecrafts_backup_and_preserves_malformed_input() {
        let game = tempfile::tempdir().unwrap();
        let address = "server.example:25565";
        let Value::Compound(mut fields) = entry("LiWo", address) else {
            panic!()
        };
        fields.insert("hidden".into(), Value::Byte(1));
        let previous =
            Compound::from([("servers".into(), Value::List(vec![Value::Compound(fields)]))]);
        let backup = fastnbt::to_bytes(&previous).unwrap();
        fs::write(game.path().join("servers.dat_old"), &backup).unwrap();
        save_favorite(game.path(), address).unwrap();
        let root = load(game.path());
        let Value::List(entries) = &root["servers"] else {
            panic!()
        };
        assert!(matches_server(&entries[0], address));
        assert!(!hidden(&entries[0]));
        assert_eq!(
            fs::read(game.path().join("servers.dat_old")).unwrap(),
            backup
        );

        let path = game.path().join("servers.dat");
        let damaged = b"not NBT";
        fs::write(&path, damaged).unwrap();
        assert!(save_favorite(game.path(), address).is_err());
        assert_eq!(fs::read(&path).unwrap(), damaged);
    }
}
