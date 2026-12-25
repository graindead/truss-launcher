//! Mods for an install. For now that's FST (Faster Scanning Thing,
//! github.com/graindead/faster-scanning-thing), from its GitHub releases.
//!
//! FST is one file, `winhttp.dll`, next to `Clone Hero.exe`: the game loads it in place of the
//! Windows library of that name. Each release is built for one game build, and its notes say
//! which ("For Clone Hero v1.1.0.6169" or "Only works with Clone Hero v1.1.0.6169"); the v1 releases before that note were for 1.1.0.6161.
//!
//! Every download is checked against GitHub's SHA-256 before it's written. A `winhttp.dll` that
//! isn't FST (another mod using the same name) is never touched. Turning FST off renames it to
//! `winhttp.dll.off`, so the game doesn't load it.

use crate::releases::{self, Asset, Event, Kind};
use futures::{SinkExt, Stream};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

pub const NAME: &str = "FST";
pub const PAGE: &str = "https://github.com/graindead/faster-scanning-thing";
const API: &str = "https://api.github.com/repos/graindead/faster-scanning-thing/releases";
pub const DLL: &str = "winhttp.dll";
const OFF: &str = "winhttp.dll.off";
/// The folder next to its dll that FST keeps its files in. Up to v2.3.0 they were next to the dll.
const FOLDER: &str = "FST";
/// The files FST writes there, except the play history, which stays when FST is removed.
const OWN_FILES: [&str; 3] = ["FST.log", "FST.status", "FST.midcheck"];

#[derive(Debug, Clone)]
pub struct ModRelease {
    pub tag: String,
    pub asset: Asset,
    /// The game build this release is for.
    pub game: String,
}

impl ModRelease {
    pub fn version(&self) -> &str {
        self.tag.trim_start_matches(['v', 'V'])
    }
}

/// FST's releases, newest first.
#[derive(Debug, Clone, Default)]
pub struct Catalog {
    pub releases: Vec<ModRelease>,
}

impl Catalog {
    /// The release to install on a game version, or why there's none.
    pub fn for_game(&self, version: Option<&str>) -> Result<&ModRelease, String> {
        let v = version.unwrap_or("");
        self.releases.iter().find(|r| r.game == v).ok_or_else(|| {
            let builds: std::collections::BTreeSet<&str> = self.releases.iter().map(|r| r.game.as_str()).collect();
            format!("FST is only for Clone Hero {}.", builds.into_iter().collect::<Vec<_>>().join(" and "))
        })
    }
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

/// "For Clone Hero v1.1.0.6169", or "Only works with" it, in a release's notes.
fn game_build(tag: &str, body: &str) -> Option<String> {
    for before in ["For Clone Hero v", "Only works with Clone Hero v"] {
        let Some(i) = body.find(before) else { continue };
        let v: String = body[i + before.len()..].chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        let v = v.trim_end_matches('.');
        if v.split('.').count() == 4 {
            return Some(v.to_string());
        }
    }
    // Before v2 the notes didn't say: those were all for 6161.
    tag.trim_start_matches(['v', 'V']).starts_with("1.").then(|| "1.1.0.6161".to_string())
}

pub async fn catalog() -> Result<Catalog, String> {
    let r = releases::API.get(API).send().await.map_err(|e| format!("Couldn't reach GitHub: {e}"))?;
    if !r.status().is_success() {
        return Err(format!("GitHub answered {} for FST's releases", r.status()));
    }
    let list: Vec<GhRelease> = r.json().await.map_err(|e| format!("Couldn't read FST's releases: {e}"))?;
    let mut c = Catalog::default();
    for g in list.into_iter().filter(|g| !g.draft && !g.prerelease) {
        // Only releases with a checksum: nothing unchecked goes into a game folder.
        let Some(a) = g.assets.iter().find(|a| a.name.eq_ignore_ascii_case(DLL)) else { continue };
        let Some(sha) = a.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")) else { continue };
        let Some(game) = game_build(&g.tag_name, g.body.as_deref().unwrap_or("")) else { continue };
        let asset = Asset { kind: Kind::Zip, url: a.browser_download_url.clone(), size: a.size, sha256: Some(sha.to_ascii_lowercase()), manifest: None };
        c.releases.push(ModRelease { tag: g.tag_name, asset, game });
    }
    Ok(c)
}

// ---- What's in an install ----

#[derive(Debug, Clone, PartialEq)]
pub enum State {
    Missing,
    /// Installed; on (loaded by the game) or off. `version` unless its file doesn't say.
    Installed { on: bool, version: Option<String> },
    /// Another mod has the name `winhttp.dll`.
    Other,
}

/// A dll's SHA-256, whether it's FST and the version in it, remembered by path, size and time so the page doesn't
/// read the file every time it's drawn.
#[derive(Clone)]
struct Seen {
    sha256: String,
    fst: bool,
    version: Option<String>,
}

/// The version FST has in its dll: a "2.3.0" on its own between zero bytes. Every release from
/// v1.0.0 has exactly one; with none, or two that differ, there's no telling.
fn version_inside(bytes: &[u8]) -> Option<String> {
    let mut found = bytes.split(|&b| b == 0).filter(|s| {
        (5..=11).contains(&s.len()) && s.split(|&b| b == b'.').count() == 3 && s.split(|&b| b == b'.').all(|n| !n.is_empty() && n.iter().all(u8::is_ascii_digit))
    });
    let v = found.next()?;
    found.all(|o| o == v).then(|| String::from_utf8_lossy(v).into_owned())
}

static SEEN: LazyLock<Mutex<HashMap<(PathBuf, u64, std::time::SystemTime), Seen>>> = LazyLock::new(Default::default);

fn look(p: &Path) -> Option<Seen> {
    let m = std::fs::metadata(p).ok()?;
    let k = (p.to_path_buf(), m.len(), m.modified().ok()?);
    if let Some(s) = SEEN.lock().ok()?.get(&k) {
        return Some(s.clone());
    }
    let bytes = std::fs::read(p).ok()?;
    // FST names its log as a Windows (UTF-16) path; nothing else calls a file that.
    let marker: Vec<u8> = "FST.log".bytes().flat_map(|b| [b, 0]).collect();
    use sha2::Digest;
    let s = Seen {
        sha256: sha2::Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect(),
        fst: bytes.windows(marker.len()).any(|w| w == marker.as_slice()),
        version: version_inside(&bytes),
    };
    SEEN.lock().ok()?.insert(k, s.clone());
    Some(s)
}

pub fn state(dir: &Path, catalog: Option<&Catalog>) -> State {
    let (path, on) = if dir.join(DLL).is_file() {
        (dir.join(DLL), true)
    } else if dir.join(OFF).is_file() {
        (dir.join(OFF), false)
    } else {
        return State::Missing;
    };
    match look(&path) {
        Some(seen) if seen.fst => {
            // FST's release file is the dll itself. One that isn't a release's (built from source,
            // say) still has its version inside.
            let version = catalog.and_then(|c| c.releases.iter().find(|r| r.asset.sha256.as_deref() == Some(seen.sha256.as_str()))).map(|r| r.version().to_string()).or(seen.version);
            State::Installed { on, version }
        }
        _ => State::Other,
    }
}

// ---- Changing an install ----

/// Downloads `release`, checks it and puts it in the install at `dir`, replacing an older FST
/// (on or off; it ends up on).
pub fn install(dir: PathBuf, release: ModRelease) -> impl Stream<Item = Event> {
    iced::stream::channel(16, async move |mut tx: futures::channel::mpsc::Sender<Event>| {
        let end = match run_install(&dir, &release, &mut tx).await {
            Ok(()) => Event::Installed(dir),
            Err(e) => Event::Failed(e),
        };
        let _ = tx.send(end).await;
    })
}

async fn run_install(dir: &Path, r: &ModRelease, tx: &mut futures::channel::mpsc::Sender<Event>) -> Result<(), String> {
    if state(dir, None) == State::Other {
        return Err(format!("There's a {DLL} here that isn't FST, so it's left alone."));
    }
    let file = releases::fetch_file(&format!("fst-{}.dll", r.tag), &r.asset, tx).await?;
    let dir = dir.to_path_buf();
    tokio::task::spawn_blocking(move || place(&dir, &std::fs::read(&file).map_err(|e| format!("Couldn't read the download: {e}"))?))
        .await
        .map_err(|e| e.to_string())?
}

/// Writes the dll next to the game through a temporary file, so a failed write leaves the old one.
fn place(dir: &Path, bytes: &[u8]) -> Result<(), String> {
    let tmp = dir.join(format!("{DLL}.new"));
    std::fs::write(&tmp, bytes).map_err(|e| format!("Couldn't write {DLL}: {e}"))?;
    if let Err(e) = std::fs::rename(&tmp, dir.join(DLL)) {
        let _ = std::fs::remove_file(&tmp);
        return Err(format!("Couldn't replace {DLL} (is Clone Hero running?): {e}"));
    }
    let _ = std::fs::remove_file(dir.join(OFF));
    Ok(())
}

/// Turns FST on or off by renaming its dll.
pub fn set_on(dir: &Path, on: bool) -> Result<(), String> {
    if !matches!(state(dir, None), State::Installed { .. }) {
        return Err("FST isn't installed here.".into());
    }
    let (from, to) = if on { (OFF, DLL) } else { (DLL, OFF) };
    if dir.join(to).exists() {
        return Err(format!("There's already a {to} here."));
    }
    std::fs::rename(dir.join(from), dir.join(to)).map_err(|e| format!("Couldn't rename {from} (is Clone Hero running?): {e}"))
}

/// Takes FST out: its dll (on or off) and the files it writes, but not the play history.
pub fn remove(dir: &Path) -> Result<(), String> {
    if !matches!(state(dir, None), State::Installed { .. }) {
        return Err("FST isn't installed here.".into());
    }
    for f in [DLL, OFF] {
        let p = dir.join(f);
        if p.is_file() {
            std::fs::remove_file(&p).map_err(|e| format!("Couldn't delete {f} (is Clone Hero running?): {e}"))?;
        }
    }
    for f in OWN_FILES {
        let _ = std::fs::remove_file(dir.join(FOLDER).join(f));
        let _ = std::fs::remove_file(dir.join(f));
    }
    // Only goes if it's empty.
    let _ = std::fs::remove_dir(dir.join(FOLDER));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_game_build() {
        assert_eq!(game_build("v2.0.0", "## Changes\n\n**For Clone Hero v1.1.0.6169.** Every address"), Some("1.1.0.6169".into()));
        assert_eq!(game_build("v1.9.0", "## Changes\n\n**Full scans about 4 s faster.**"), Some("1.1.0.6161".into()));
        assert_eq!(game_build("v2.3.0", "delete it. Only works with Clone Hero v1.1.0.6169 (64-bit Windows)."), Some("1.1.0.6169".into()));
        assert_eq!(game_build("v3.0.0", "no build named"), None);
    }

    #[test]
    fn reads_the_version_inside() {
        assert_eq!(version_inside(b"MZ\0\0.chart\0\x002.3.0\0\0"), Some("2.3.0".into()));
        assert_eq!(version_inside(b"\x002.3.0\0x\x002.3.0\0"), Some("2.3.0".into()));
        assert_eq!(version_inside(b"\x002.3.0\0x\x001.0.0\0"), None);
        assert_eq!(version_inside(b"\0v2.3\x002.3.0 beta\x001.1.0.6169\0"), None);
    }

    /// FST's releases on GitHub, and what's in the install folder TL_TEST_DATA.
    #[test]
    #[ignore = "asks GitHub, reads a real install"]
    fn real_releases() {
        let c = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap().block_on(catalog()).unwrap();
        for r in &c.releases {
            println!("{} for {}", r.tag, r.game);
        }
        println!("{:?}", state(Path::new(&std::env::var("TL_TEST_DATA").expect("TL_TEST_DATA")), Some(&c)));
        println!("offered for 6169: {}", c.for_game(Some("1.1.0.6169")).unwrap().tag);
    }

    #[test]
    fn on_off_and_out() {
        let d = crate::test_util::scratch("fst");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let fst: Vec<u8> = b"MZ..".iter().copied().chain("FST.log".bytes().flat_map(|b| [b, 0])).collect();
        assert_eq!(state(&d, None), State::Missing);
        place(&d, &fst).unwrap();
        std::fs::write(d.join("FST.log"), "log").unwrap();
        std::fs::create_dir(d.join(FOLDER)).unwrap();
        std::fs::write(d.join(FOLDER).join("FST.status"), "{}").unwrap();
        assert_eq!(state(&d, None), State::Installed { on: true, version: None });
        set_on(&d, false).unwrap();
        assert!(!d.join(DLL).exists() && d.join(OFF).is_file());
        assert_eq!(state(&d, None), State::Installed { on: false, version: None });
        set_on(&d, true).unwrap();
        remove(&d).unwrap();
        assert_eq!(state(&d, None), State::Missing);
        assert!(!d.join("FST.log").exists() && !d.join(FOLDER).exists());

        // The play history stays.
        place(&d, &fst).unwrap();
        std::fs::create_dir(d.join(FOLDER)).unwrap();
        for f in ["FST.log", "FST.plays"] {
            std::fs::write(d.join(FOLDER).join(f), "x").unwrap();
        }
        remove(&d).unwrap();
        assert!(!d.join(FOLDER).join("FST.log").exists() && d.join(FOLDER).join("FST.plays").is_file());

        // Someone else's winhttp.dll: recognised as not FST and never touched.
        std::fs::write(d.join(DLL), b"MZ other mod").unwrap();
        assert_eq!(state(&d, None), State::Other);
        assert!(remove(&d).is_err() && set_on(&d, false).is_err());
        assert!(d.join(DLL).is_file());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
