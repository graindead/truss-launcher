//! Finding Clone Hero installs, and what Truss Launcher remembers about them.
//!
//! Installs come from three places: the official launcher's list (read only, never written),
//! the usual `Documents\Clone Hero` folder, and folders added by hand. Each is known by its
//! folder, so the same folder found twice shows once.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const EXE: &str = "Clone Hero.exe";

#[derive(Debug, Clone)]
pub struct Install {
    /// The folder, normalised (see `key`).
    pub key: String,
    pub dir: PathBuf,
    pub exe: PathBuf,
    /// "1.1.0.6169", from the game's own version file (else the official launcher's list).
    pub version: Option<String>,
    /// The build's tag after the version: "final", "ptb"...
    pub tag: Option<String>,
    /// "stable", "ptb"... as the official launcher files it.
    pub channel: Option<String>,
    pub official: bool,
    /// Seconds played through the official launcher, every version in this folder together.
    pub official_playtime: u64,
    pub official_last_played: Option<String>,
    /// The official launcher's file list for this version, if it saved one.
    pub manifest: Option<PathBuf>,
    pub exists: bool,
    /// Backups kept by in-place updates, newest first.
    pub backups: Vec<crate::update::Backup>,
    /// Keeps its settings, scores and songs folder inside itself (see `is_portable`).
    pub portable: bool,
    /// The name the user gave it in Truss Launcher.
    pub name: Option<String>,
}

/// Clone Hero runs portable (settings, scores and the songs folder kept inside the install,
/// shared with nothing) when a `GameData` or `PlayerData` folder is next to its exe; either one
/// is enough. Found by starting the game in a bare copy with each folder alone (2026-12-10):
/// both times it put its scores in `GameData` and its settings in `PlayerData`.
pub fn is_portable(dir: &Path) -> bool {
    dir.join("GameData").is_dir() || dir.join("PlayerData").is_dir()
}

/// Makes an install portable: creates the folders the game looks for. Changes nothing else.
pub fn make_portable(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir.join("GameData"))?;
    std::fs::create_dir_all(dir.join("PlayerData"))
}

impl Install {
    fn at(dir: PathBuf, exe: PathBuf) -> Install {
        let (version, tag) = read_version(&dir).unzip();
        Install {
            key: key(&dir),
            exists: exe.is_file(),
            backups: crate::update::backups(&dir),
            portable: is_portable(&dir),
            dir,
            exe,
            version,
            tag: tag.flatten(),
            channel: None,
            official: false,
            official_playtime: 0,
            official_last_played: None,
            manifest: None,
            name: None,
        }
    }

    pub fn title(&self) -> String {
        if let Some(n) = &self.name {
            return n.clone();
        }
        match &self.version {
            Some(v) => format!("Clone Hero {v}"),
            None => "Clone Hero (unknown version)".into(),
        }
    }

    /// What the install list calls it: its name, else its version.
    pub fn label(&self) -> String {
        self.name.clone().or_else(|| self.version.clone()).unwrap_or_else(|| "Unknown version".into())
    }

    /// The folder, with the user's own folder left off the front.
    pub fn short_dir(&self) -> String {
        let full = self.dir.display().to_string();
        directories::UserDirs::new()
            .and_then(|u| full.strip_prefix(&u.home_dir().display().to_string()).map(|s| s.trim_start_matches('\\').to_string()))
            .unwrap_or(full)
    }
}

/// How a folder is told apart from others: Windows paths ignore case and slash direction.
pub fn key(p: &Path) -> String {
    p.to_string_lossy().replace('\\', "/").trim_end_matches('/').to_lowercase()
}

/// The game's `Clone Hero_Data/version.json`: `"v1.1.0.6169-final"` → ("1.1.0.6169", "final").
fn read_version(dir: &Path) -> Option<(String, Option<String>)> {
    #[derive(Deserialize)]
    struct File {
        version: String,
    }
    let bytes = std::fs::read(dir.join("Clone Hero_Data").join("version.json")).ok()?;
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes);
    let f: File = serde_json::from_slice(bytes).ok()?;
    let v = f.version.trim().trim_start_matches(['v', 'V']);
    Some(match v.split_once('-') {
        Some((v, tag)) => (v.to_string(), Some(tag.to_string())),
        None => (v.to_string(), None),
    })
}

/// Versions compared by their numbers, so 1.1.0.10000 sorts after 1.1.0.6169.
pub fn version_order(v: &Option<String>) -> Vec<u64> {
    v.as_deref().map(|v| v.split('.').map(|n| n.parse().unwrap_or(0)).collect()).unwrap_or_default()
}

/// Whether this version can be signed in to: accounts came with 1.1. An unknown version might.
pub fn has_accounts(version: Option<&str>) -> bool {
    let v = version_order(&version.map(str::to_string));
    v.is_empty() || v >= vec![1, 1]
}

// ---- What Truss Launcher keeps ----

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Store {
    /// Folders added by hand.
    pub added: Vec<PathBuf>,
    /// Keys of found installs taken off the list.
    pub hidden: Vec<String>,
    /// The key of the install the header's Play button starts.
    pub default: Option<String>,
    /// By install key.
    pub installs: BTreeMap<String, Prefs>,
    /// New installs are normal rather than portable (portable is the default).
    pub install_normal: bool,
    /// The theme's name; none is the first (Rust).
    pub theme: Option<String>,
    /// Before Clone Hero 1.0.0.4080 starts, its song cache is made from the default install's.
    pub auto_song_cache: bool,
    /// Where the window was when Truss Launcher last closed.
    pub window: Option<WindowPlace>,
    /// The tab it was on ("installs", "download", "news", "gallery", "settings").
    pub page: Option<String>,
    /// The game started from here that's still running, so its time counts even if Truss Launcher
    /// is restarted meanwhile.
    pub playing: Option<Playing>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Playing {
    /// The install's key.
    pub install: String,
    pub pid: u32,
    /// Unix seconds.
    pub started: u64,
}

/// The window's size and place when not maximized (logical pixels), and whether it was maximized.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct WindowPlace {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub maximized: bool,
    /// `x` and `y` are known (it had been moved or placed), not just the size.
    #[serde(default)]
    pub positioned: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Passed to the game when it starts.
    pub args: String,
    /// Seconds played through Truss Launcher.
    pub playtime: u64,
    pub last_played: Option<String>,
    /// The version Truss Launcher installed here, for old builds that don't say (no version.json).
    pub installed_version: Option<String>,
    /// That version's channel ("stable" or "ptb").
    pub installed_channel: Option<String>,
    /// The user's own name for this install.
    pub name: Option<String>,
    /// The newest version whose update prompt was dismissed here; a newer one shows it again.
    pub dismissed_update: Option<String>,
}

fn store_path() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "Truss Launcher").map(|d| d.data_dir().join("launcher.json"))
}

impl Store {
    pub fn load() -> Store {
        store_path().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let path = store_path().ok_or("No folder to save settings in")?;
        let dir = path.parent().ok_or("No folder to save settings in")?;
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        let json = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        // Written beside it first, so a crash mid-write can't leave half a file.
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
    }

    pub fn prefs(&mut self, key: &str) -> &mut Prefs {
        self.installs.entry(key.to_string()).or_default()
    }
}

// ---- The official launcher's files (read only) ----

/// `%APPDATA%\net.clonehero\ch_launcher`.
pub fn official_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.config_dir().join("net.clonehero").join("ch_launcher"))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
struct OfficialInstall {
    id: String,
    directory_path: String,
    executable_path: String,
    version: String,
    manifest_version: String,
    last_played_date: Option<String>,
    added_date: Option<String>,
    total_playtime: u64,
    disabled: bool,
    release_channel: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct OfficialList {
    installs: Vec<OfficialInstall>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct IdMap {
    mappings: BTreeMap<String, String>,
}

fn read_json<T: for<'de> Deserialize<'de>>(p: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(p).ok()?).ok()
}

/// The official launcher's saved file list for a version, if it has one.
pub fn find_manifest(version: &str) -> Option<PathBuf> {
    let dir = official_dir()?.join("manifests_cache");
    let exact = dir.join(format!("{version}-win64.json"));
    if exact.is_file() {
        return Some(exact);
    }
    // Test builds are saved as "<version>-ptb-win64.json".
    let prefix = format!("{version}-");
    std::fs::read_dir(&dir)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(&prefix) && n.ends_with("-win64.json")))
}

/// Every install, newest version first.
pub fn discover(store: &Store) -> Vec<Install> {
    let mut found: BTreeMap<String, Install> = BTreeMap::new();

    if let Some(off) = official_dir() {
        let list: OfficialList = read_json(&off.join("game_installs.json")).unwrap_or_default();
        let ids: IdMap = read_json(&off.join("install_id_map.json")).unwrap_or_default();
        let ids: BTreeMap<String, String> = ids.mappings.into_iter().map(|(dir, id)| (key(Path::new(&dir)), id)).collect();

        // The official launcher keeps an entry per version it put in a folder; one is current.
        let mut by_dir: BTreeMap<String, Vec<&OfficialInstall>> = BTreeMap::new();
        for e in list.installs.iter().filter(|e| !e.directory_path.is_empty()) {
            by_dir.entry(key(Path::new(&e.directory_path))).or_default().push(e);
        }
        for (k, entries) in by_dir {
            let current = ids
                .get(&k)
                .and_then(|id| entries.iter().find(|e| &e.id == id))
                .or_else(|| entries.iter().find(|e| !e.disabled))
                .or_else(|| entries.iter().max_by(|a, b| a.added_date.cmp(&b.added_date)));
            let Some(current) = current else { continue };
            let dir = PathBuf::from(&current.directory_path);
            let exe = if current.executable_path.is_empty() { dir.join(EXE) } else { PathBuf::from(&current.executable_path) };
            let mut i = Install::at(dir, exe);
            if i.version.is_none() && !current.version.is_empty() {
                i.version = Some(current.version.clone());
            }
            i.channel = current.release_channel.clone().filter(|c| !c.is_empty());
            i.official = true;
            i.official_playtime = entries.iter().map(|e| e.total_playtime).sum();
            i.official_last_played = entries.iter().filter_map(|e| e.last_played_date.clone()).max();
            if i.version.as_deref() == Some(current.version.as_str()) && !current.manifest_version.is_empty() {
                i.manifest = Some(off.join("manifests_cache").join(&current.manifest_version)).filter(|p| p.is_file());
            }
            found.insert(i.key.clone(), i);
        }
    }

    let usual = directories::UserDirs::new().and_then(|u| u.document_dir().map(|d| d.join("Clone Hero")));
    for dir in usual.into_iter().filter(|d| d.join(EXE).is_file()).chain(store.added.iter().cloned()) {
        let k = key(&dir);
        if !found.contains_key(&k) {
            let exe = dir.join(EXE);
            found.insert(k, Install::at(dir, exe));
        }
    }

    let mut out: Vec<Install> = found.into_values().filter(|i| !store.hidden.contains(&i.key)).collect();
    for i in &mut out {
        if let Some(p) = store.installs.get(&i.key) {
            i.name = p.name.clone().filter(|n| !n.trim().is_empty());
            if i.version.is_none() {
                i.version = p.installed_version.clone();
            }
            if i.channel.is_none() {
                i.channel = p.installed_channel.clone();
            }
        }
        if i.manifest.is_none() {
            i.manifest = i.version.as_deref().and_then(find_manifest);
        }
    }
    out.sort_by(|a, b| version_order(&b.version).cmp(&version_order(&a.version)).then_with(|| a.key.cmp(&b.key)));
    out
}

/// Launch options split like a command line: spaces separate, quotes keep spaces in.
pub fn split_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let (mut quoted, mut any) = (false, false);
    for c in s.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accounts_came_with_1_1() {
        assert!(!has_accounts(Some("1.0.0.4080")));
        assert!(!has_accounts(Some("0.23.2.2")));
        assert!(has_accounts(Some("1.1.0.6169")));
        assert!(has_accounts(None));
    }

    #[test]
    fn args() {
        assert_eq!(split_args(r#"-screen-fullscreen 0  -logFile "C:\a b\log.txt""#), ["-screen-fullscreen", "0", "-logFile", r"C:\a b\log.txt"]);
        assert!(split_args("   ").is_empty());
        assert_eq!(split_args(r#""""#), [""]);
    }

    #[test]
    fn keys() {
        assert_eq!(key(Path::new(r"C:\Users\Me\Documents\Clone Hero\")), "c:/users/me/documents/clone hero");
        assert_eq!(key(Path::new("C:/Users/me/Documents/Clone Hero")), "c:/users/me/documents/clone hero");
    }

    #[test]
    fn portable_by_either_folder() {
        let base = crate::test_util::scratch("portable");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        assert!(!is_portable(&base));
        std::fs::create_dir(base.join("PlayerData")).unwrap();
        assert!(is_portable(&base));
        std::fs::remove_dir(base.join("PlayerData")).unwrap();
        std::fs::create_dir(base.join("GameData")).unwrap();
        assert!(is_portable(&base));
        make_portable(&base).unwrap();
        assert!(base.join("GameData").is_dir() && base.join("PlayerData").is_dir());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn version_sorting() {
        assert!(version_order(&Some("1.1.0.10000".into())) > version_order(&Some("1.1.0.6169".into())));
    }
}
