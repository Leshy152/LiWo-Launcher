use crate::{common::write, pack};
use anyhow::Result;
use std::{
    collections::HashSet,
    fs,
    io::Read,
    path::{Path, PathBuf},
};
use zip::ZipArchive;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Issue {
    Bootstrap,
    Runtime,
    Archive,
    Duplicate,
    Heap,
    NativeMemory,
    Window,
    Shader,
    MoreCulling,
}

pub fn detect(log: &str) -> Option<Issue> {
    let log = log.to_ascii_lowercase();
    let rules = [
        (Issue::MoreCulling, &["moreculling$modifydirections$sodium is decorated with an invalid selector: dynamic selector with id '@mixinsquared:handler' is not registered"][..]),
        (
            Issue::Bootstrap,
            &[
                "classnotfoundexception: cpw.mods.bootstraplauncher.bootstraplauncher",
                "could not find or load main class cpw.mods.bootstraplauncher.bootstraplauncher",
            ][..],
        ),
        (
            Issue::Runtime,
            &[
                "java.lang.module.findexception",
                "could not find java.dll",
                "could not find jvm.dll",
                "error loading: jvm.dll",
            ][..],
        ),
        (
            Issue::Archive,
            &[
                "zip end header not found",
                "invalid cen header",
                "invalid loc header",
                "invalid or corrupt jarfile",
                "error in opening zip file",
            ],
        ),
        (
            Issue::Duplicate,
            &["found duplicate mods", "duplicatemods", "duplicate mod ids"],
        ),
        (
            Issue::NativeMemory,
            &[
                "could not reserve enough space",
                "native memory allocation",
                "paging file is too small",
                "could not allocate compressed class space",
            ],
        ),
        (
            Issue::Heap,
            &[
                "outofmemoryerror: java heap space",
                "gc overhead limit exceeded",
            ],
        ),
        (
            Issue::Window,
            &[
                "failed to create early window",
                "failed to initialize early",
                "early display error",
                "failed to initialize earlydisplay",
            ],
        ),
        (
            Issue::Shader,
            &["shaderpackloadexception", "shadercompilationexception"],
        ),
    ];
    rules
        .into_iter()
        .find_map(|(issue, terms)| terms.iter().any(|term| log.contains(term)).then_some(issue))
}

pub(crate) const MORE_CULLING: &str = "mods/moreculling-neoforge-1.21.1-1.0.11.jar";
pub(crate) const SODIUM: &str = "mods/sodium-neoforge-0.8.13+mc1.21.1.jar";
const MORE_CULLING_SHA: &str = "fbde3e7f2d0489c465c6b9f1642e53b9ef9b07126b505ab0193fa8679f0466e1";
const SODIUM_SHA: &str = "575d187b15328d7bddd8a9b1bee64333c22c14735f5780ec49eac0cd5503c08d";

fn is_known_culling_pair(culling: Option<&str>, sodium: Option<&str>) -> bool {
    culling.is_some_and(|sha| sha.eq_ignore_ascii_case(MORE_CULLING_SHA))
        && sodium.is_some_and(|sha| sha.eq_ignore_ascii_case(SODIUM_SHA))
}

fn conflicting_mod_backup(root: &Path, expected: &str) -> PathBuf {
    root.join("startup-recovery")
        .join(expected.to_ascii_lowercase())
        .join(MORE_CULLING)
}

fn matches_hash(file: &Path, expected: &str) -> bool {
    crate::common::hash(file).is_ok_and(|actual| actual.eq_ignore_ascii_case(expected))
}

fn quarantine_culling(root: &Path, game: &Path, expected: &str) -> Result<bool> {
    let source = game.join(MORE_CULLING);
    for path in source.ancestors().take_while(|path| *path != game) {
        pack::ensure_plain(path)?;
    }
    if !matches_hash(&source, expected) {
        return Ok(false);
    }
    let backup = conflicting_mod_backup(root, expected);
    for path in backup.ancestors().take_while(|path| *path != root) {
        pack::ensure_plain(path)?;
    }
    fs::create_dir_all(backup.parent().unwrap())?;
    if matches_hash(&backup, expected) {
        fs::remove_file(&source)?;
    } else {
        if backup.exists() {
            fs::rename(
                &backup,
                backup.with_extension(format!("damaged-{}", uuid::Uuid::new_v4())),
            )?;
        }
        fs::rename(&source, &backup)?;
    }
    Ok(true)
}

pub fn exclude_known_culling_conflict(
    root: &Path,
    game: &Path,
    culling: Option<&str>,
    sodium: Option<&str>,
) -> Result<bool> {
    if !is_known_culling_pair(culling, sodium) || !game.join(MORE_CULLING).is_file() {
        return Ok(false);
    }
    if !matches_hash(&game.join(SODIUM), SODIUM_SHA) {
        return Ok(false);
    }
    quarantine_culling(root, game, MORE_CULLING_SHA)
}

pub fn disabled_optimization(root: &Path, name: &str, expected: &str) -> bool {
    name == MORE_CULLING
        && expected.len() == 64
        && expected.bytes().all(|byte| byte.is_ascii_hexdigit())
        && (matches_hash(&conflicting_mod_backup(root, expected), expected)
            || matches_hash(&root.join("startup-recovery").join(MORE_CULLING), expected))
}

pub fn disable_conflicting_culling(root: &Path) -> Result<bool> {
    let Some(state) = pack::current(root) else {
        return Ok(false);
    };
    let Some(approved) = state["files"][MORE_CULLING].as_str() else {
        return Ok(false);
    };
    if approved.len() != 64 || !approved.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Ok(false);
    }
    quarantine_culling(root, &root.join("game"), approved)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn startup_errors_identify_bootstrap_and_the_culling_conflict() {
        assert_eq!(
            detect("Error: Could not find or load main class cpw.mods.bootstraplauncher.BootstrapLauncher"),
            Some(Issue::Bootstrap)
        );
        assert_eq!(
            detect("moreculling$modifyDirections$Sodium is decorated with an invalid selector: Dynamic selector with id '@MixinSquared:Handler' is not registered."),
            Some(Issue::MoreCulling)
        );
        assert_eq!(detect("Unknown module: cpw.mods.securejarhandler"), None);
        assert!(is_known_culling_pair(
            Some(MORE_CULLING_SHA),
            Some(SODIUM_SHA)
        ));
        assert!(!is_known_culling_pair(
            Some(MORE_CULLING_SHA),
            Some(MORE_CULLING_SHA)
        ));
        assert!(!is_known_culling_pair(None, Some(SODIUM_SHA)));
    }
}

pub fn jar_ids(jar: &Path) -> Option<HashSet<String>> {
    let mut archive = ZipArchive::new(fs::File::open(jar).ok()?).ok()?;
    let name = ["META-INF/neoforge.mods.toml", "META-INF/mods.toml"]
        .into_iter()
        .find(|name| archive.file_names().any(|entry| entry.is_ok_and(|path| path == *name)))?;
    let mut text = String::new();
    archive
        .by_name(name)
        .ok()?
        .take(128 * 1024)
        .read_to_string(&mut text)
        .ok()?;
    let mut ids = HashSet::new();
    let mut mods = false;
    for raw in text.lines().map(str::trim) {
        if raw.starts_with('[') {
            mods = raw == "[[mods]]";
        }
        if !mods {
            continue;
        }
        if let Some((key, value)) = raw.split_once('=') {
            if key.trim() == "modId" {
                let value = value
                    .trim()
                    .split('#')
                    .next()?
                    .trim()
                    .trim_matches(['"', '\'']);
                if !value.is_empty()
                    && value
                        .bytes()
                        .all(|c| c.is_ascii_alphanumeric() || c == b'_')
                {
                    ids.insert(value.into());
                }
            }
        }
    }
    Some(ids)
}
pub fn quarantine(root: &Path, duplicate: bool, corrupt: bool) -> Result<usize> {
    let dir = root.join("game/mods");
    let Some(record) = pack::current(root) else {
        return Ok(0);
    };
    let managed = record["files"].as_object().unwrap();
    let mods = fs::read_dir(&dir)?
        .filter_map(Result::ok)
        .filter(|e| {
            e.file_type().is_ok_and(|ty| ty.is_file())
                && e.path()
                    .extension()
                    .is_some_and(|p| p.eq_ignore_ascii_case("jar"))
        })
        .collect::<Vec<_>>();
    let protected = |path: &Path| {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .to_ascii_lowercase();
        [
            "states-launcher-auth.jar",
            "liwo-client-performance.jar",
            "liwo-cosmetics-timeout-1.0.0.jar",
        ]
        .contains(&name.as_str())
            || managed.contains_key(&format!("mods/{name}"))
            || (cfg!(unix) && path.strip_prefix(root.join("game")).ok().and_then(Path::to_str).is_some_and(|s|managed.contains_key(s)))
    };
    let ids = if duplicate {
        mods.iter()
            .filter(|e| protected(&e.path()))
            .filter_map(|e| jar_ids(&e.path()))
            .flatten()
            .collect()
    } else {
        HashSet::new()
    };
    let mut candidates: Vec<PathBuf> = Vec::new();
    for entry in mods {
        let path = entry.path();
        if protected(&path) {
            continue;
        }
        if (duplicate && jar_ids(&path).is_some_and(|other| !other.is_disjoint(&ids)))
            || (corrupt
                && fs::File::open(&path)
                    .ok()
                    .is_some_and(|f| ZipArchive::new(f).is_err()))
        {
            candidates.push(path);
        }
    }
    if candidates.is_empty() {
        return Ok(0);
    }
    let destination = root
        .join("startup-recovery")
        .join(uuid::Uuid::new_v4().to_string());
    fs::create_dir_all(&destination)?;
    for path in &candidates {
        fs::rename(path, destination.join(path.file_name().unwrap()))?;
    }
    Ok(candidates.len())
}
pub fn disable_option(root: &Path, name: &str, key: &str) -> Result<bool> {
    let path = root.join("game").join(name);
    let Ok(data) = fs::read_to_string(&path) else {
        return Ok(false);
    };
    if fs::symlink_metadata(&path)?.file_type().is_symlink() {
        return Ok(false);
    }
    let set = data
        .lines()
        .filter(|line| {
            line.split_once('=')
                .is_some_and(|(k, v)| k.trim() == key && v.trim() == "true")
        })
        .count();
    if set != 1 {
        return Ok(false);
    }
    let backup = path.with_file_name(format!(
        "{}.before-liwo-repair",
        path.file_name().unwrap().to_string_lossy()
    ));
    if !backup.exists() {
        fs::copy(&path, backup)?;
    }
    let result = data
        .lines()
        .map(|line| match line.split_once('=') {
            Some((k, v)) if k.trim() == key && v.trim() == "true" => format!("{k}=false"),
            _ => line.to_string(),
        })
        .collect::<Vec<_>>()
        .join("\n")
        + "\n";
    write(&path, result.as_bytes())?;
    Ok(true)
}

#[cfg(unix)] pub fn memory()->(u64,u64){crate::desktop::memory()}
#[cfg(windows)] pub fn memory() -> (u64, u64) {
    #[repr(C)]
    struct Memory {
        len: u32,
        load: u32,
        total: u64,
        available: u64,
        others: [u64; 5],
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalMemoryStatusEx(memory: *mut Memory) -> i32;
    }
    let mut m = Memory {
        len: std::mem::size_of::<Memory>() as u32,
        load: 0,
        total: 0,
        available: 0,
        others: [0; 5],
    };
    if unsafe { GlobalMemoryStatusEx(&mut m) } == 0 {
        (0, 0)
    } else {
        (m.total, m.available)
    }
}
