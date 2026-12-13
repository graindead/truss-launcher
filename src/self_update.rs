//! Updating Truss Launcher itself from its GitHub releases (graindead/truss-launcher), the same
//! way Truss updates: check the latest release, download its truss-launcher.exe next to the
//! running one, check it against the release's SHA-256, swap it in and restart.
//!
//! Releases are built by GitHub Actions (.github/workflows/release.yml) when a version tag such as
//! `v0.2.0` is pushed. Each has `truss-launcher.exe` and `truss-launcher.exe.sha256`.

use futures::{SinkExt, Stream, channel::mpsc::Sender};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::time::Duration;

const LATEST: &str = "https://api.github.com/repos/graindead/truss-launcher/releases/latest";
const EXE_ASSET: &str = "truss-launcher.exe";
/// The exe is ~20 MB; anything far bigger isn't what was released.
const MAX_SIZE: u64 = 200 << 20;

/// This build's version. TRUSS_LAUNCHER_FAKE_VERSION pretends to be another (for testing updates).
pub fn current_version() -> String {
    std::env::var("TRUSS_LAUNCHER_FAKE_VERSION").unwrap_or_else(|_| env!("CARGO_PKG_VERSION").to_string())
}

#[derive(Debug, Clone)]
pub struct Release {
    pub version: String,
    pub page_url: String,
    exe_url: String,
    sha: Checksum,
    size: u64,
}

#[derive(Debug, Clone)]
enum Checksum {
    /// GitHub's own, from the release listing.
    Known(String),
    /// A `.sha256` file uploaded beside the exe.
    File(String),
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    html_url: String,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    prerelease: bool,
    assets: Vec<GhAsset>,
}

#[derive(Deserialize)]
struct GhAsset {
    name: String,
    browser_download_url: String,
    size: u64,
    /// "sha256:<hex>", worked out by GitHub.
    #[serde(default)]
    digest: Option<String>,
}

/// "v1.2.3" / "1.2.3" -> (1, 2, 3). Anything after a '-' or '+' is ignored.
fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let core = v.split(['-', '+']).next()?;
    let mut it = core.split('.').map(|p| p.parse::<u64>().ok());
    Some((it.next()??, it.next().flatten().unwrap_or(0), it.next().flatten().unwrap_or(0)))
}

fn is_newer(candidate: &str, current: &str) -> bool {
    matches!((parse_version(candidate), parse_version(current)), (Some(a), Some(b)) if a > b)
}

fn is_sha256(h: &str) -> bool {
    h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())
}

/// The latest release if it's newer than this build; None when up to date or there are none yet.
pub async fn check() -> Result<Option<Release>, String> {
    check_against(&current_version()).await
}

async fn check_against(current: &str) -> Result<Option<Release>, String> {
    let r = crate::releases::API
        .get(LATEST)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| format!("Couldn't reach GitHub: {e}"))?;
    if r.status() == reqwest::StatusCode::NOT_FOUND {
        return Ok(None); // no releases yet
    }
    if !r.status().is_success() {
        return Err(format!("GitHub returned {}", r.status()));
    }
    let rel: GhRelease = r.json().await.map_err(|e| format!("Unexpected answer from GitHub: {e}"))?;
    if rel.draft || rel.prerelease || !is_newer(&rel.tag_name, current) {
        return Ok(None);
    }
    release_of(&rel).map(Some)
}

fn release_of(rel: &GhRelease) -> Result<Release, String> {
    let asset = |n: &str| rel.assets.iter().find(|a| a.name.eq_ignore_ascii_case(n));
    let Some(exe) = asset(EXE_ASSET) else {
        return Err(format!("Release {} has no {EXE_ASSET} yet (it may still be building).", rel.tag_name));
    };
    // GitHub's own checksum, else the .sha256 beside it; with neither it isn't trusted.
    let known = exe.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).map(str::to_ascii_lowercase).filter(|h| is_sha256(h));
    let sha = match (known, asset(&format!("{EXE_ASSET}.sha256"))) {
        (Some(h), _) => Checksum::Known(h),
        (None, Some(s)) => Checksum::File(s.browser_download_url.clone()),
        (None, None) => return Err(format!("Release {} has no checksum, so it can't be checked.", rel.tag_name)),
    };
    Ok(Release {
        version: rel.tag_name.trim_start_matches(['v', 'V']).to_string(),
        page_url: rel.html_url.clone(),
        exe_url: exe.browser_download_url.clone(),
        sha,
        size: exe.size,
    })
}

async fn expected_sha(c: &Checksum) -> Result<String, String> {
    match c {
        Checksum::Known(h) => Ok(h.clone()),
        Checksum::File(url) => {
            let r = crate::releases::API.get(url).send().await.map_err(|e| format!("Couldn't get the checksum: {e}"))?;
            if !r.status().is_success() {
                return Err(format!("Couldn't get the checksum: GitHub returned {}", r.status()));
            }
            let t = r.text().await.map_err(|e| e.to_string())?;
            let h = t.split_whitespace().next().unwrap_or("").to_ascii_lowercase();
            if is_sha256(&h) { Ok(h) } else { Err("The release's checksum file is malformed.".into()) }
        }
    }
}

#[derive(Debug, Clone)]
pub enum Event {
    Progress(f32),
    /// The new version is in place; restarting runs it.
    Done(Result<(), String>),
}

/// Downloads and installs a release in place of the running exe.
pub fn install(rel: Release) -> impl Stream<Item = Event> {
    iced::stream::channel(16, async move |mut tx: Sender<Event>| {
        let r = install_inner(&rel, &mut tx).await;
        let _ = tx.send(Event::Done(r)).await;
    })
}

fn old_path(exe: &Path) -> PathBuf {
    exe.with_extension("exe.old")
}

fn new_path(exe: &Path) -> PathBuf {
    exe.with_extension("exe.new")
}

async fn install_inner(rel: &Release, tx: &mut Sender<Event>) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    // Next to the exe, so the swap is a rename on the same drive.
    let new = new_path(&exe);
    let want = expected_sha(&rel.sha).await?;

    let mut r = crate::releases::DOWNLOAD.get(&rel.exe_url).send().await.map_err(|e| format!("Download failed: {e}"))?;
    if !r.status().is_success() {
        return Err(format!("Download failed: GitHub returned {}", r.status()));
    }
    let total = r.content_length().unwrap_or(rel.size).max(1);
    let mut hasher = Sha256::new();
    let written: Result<(), String> = async {
        use std::io::Write;
        let file = std::fs::File::create(&new).map_err(|e| format!("Can't write next to {EXE_ASSET}: {e}"))?;
        let mut out = std::io::BufWriter::with_capacity(1 << 20, file);
        let mut done = 0u64;
        while let Some(chunk) = r.chunk().await.map_err(|e| format!("Connection lost: {e}"))? {
            done += chunk.len() as u64;
            if done > MAX_SIZE {
                return Err("The download is much bigger than expected, so it wasn't installed.".into());
            }
            hasher.update(&chunk);
            out.write_all(&chunk).map_err(|e| e.to_string())?;
            let _ = tx.try_send(Event::Progress(done as f32 / total as f32));
        }
        out.flush().map_err(|e| e.to_string())
    }
    .await;
    if let Err(e) = written {
        let _ = std::fs::remove_file(&new);
        return Err(e);
    }
    let got: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if got != want {
        let _ = std::fs::remove_file(&new);
        return Err("The download didn't match the release's checksum, so it wasn't installed.".into());
    }
    swap(&exe, &new)
}

/// Puts `new` in place of the running exe. Windows lets a running exe be renamed (not deleted),
/// so the old one is moved aside and deleted on the next start.
fn swap(exe: &Path, new: &Path) -> Result<(), String> {
    let old = old_path(exe);
    let _ = std::fs::remove_file(&old);
    std::fs::rename(exe, &old).map_err(|e| {
        let _ = std::fs::remove_file(new);
        format!("Couldn't replace {EXE_ASSET} (is it in a protected folder?): {e}")
    })?;
    if let Err(e) = std::fs::rename(new, exe) {
        let _ = std::fs::rename(&old, exe); // put the old version back
        let _ = std::fs::remove_file(new);
        return Err(format!("Couldn't install the update: {e}"));
    }
    Ok(())
}

/// Starts the (updated) exe and exits this one.
pub fn restart() -> ! {
    if let Ok(exe) = std::env::current_exe() {
        let _ = std::process::Command::new(exe).spawn();
    }
    std::process::exit(0)
}

/// Deletes what an earlier update left behind (the old exe may still be closing for a moment).
pub fn cleanup_old() {
    let Ok(exe) = std::env::current_exe() else { return };
    let (old, new) = (old_path(&exe), new_path(&exe));
    std::thread::spawn(move || {
        for _ in 0..20 {
            let _ = std::fs::remove_file(&new);
            if !old.exists() || std::fs::remove_file(&old).is_ok() {
                return;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_newer("v0.1.1", "0.1.0"));
        assert!(is_newer("v0.2.0", "0.1.9"));
        assert!(is_newer("1.0", "0.9.9"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("v0.0.9", "0.1.0"));
        assert!(!is_newer("nightly", "0.1.0"));
        assert_eq!(parse_version("v1.2.3-beta"), Some((1, 2, 3)));
    }

    #[test]
    fn picks_the_exe_and_its_checksum() {
        let a = |name: &str, digest: Option<&str>| GhAsset { name: name.into(), browser_download_url: format!("https://x/{name}"), size: 1, digest: digest.map(Into::into) };
        let hex = "ab".repeat(32);
        let rel = |assets| GhRelease { tag_name: "v0.2.0".into(), html_url: String::new(), draft: false, prerelease: false, assets };
        let r = release_of(&rel(vec![a("truss-launcher.exe", Some(&format!("sha256:{hex}")))])).unwrap();
        assert_eq!(r.version, "0.2.0");
        assert!(matches!(r.sha, Checksum::Known(h) if h == hex));
        let r = release_of(&rel(vec![a("truss-launcher.exe", None), a("truss-launcher.exe.sha256", None)])).unwrap();
        assert!(matches!(r.sha, Checksum::File(u) if u.ends_with(".sha256")));
        assert!(release_of(&rel(vec![a("truss-launcher.exe", None)])).is_err(), "no checksum, not trusted");
        assert!(release_of(&rel(vec![a("other.exe", Some(&format!("sha256:{hex}")))])).is_err());
    }

    #[test]
    fn swaps_and_keeps_old() {
        let dir = std::env::temp_dir().join(format!("truss-launcher-swap-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("truss-launcher.exe");
        let new = new_path(&exe);
        std::fs::write(&exe, "old").unwrap();
        std::fs::write(&new, "new").unwrap();
        swap(&exe, &new).unwrap();
        assert_eq!(std::fs::read_to_string(&exe).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(old_path(&exe)).unwrap(), "old");
        assert!(!new.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Network: checks GitHub as if this were 0.0.1 (needs a published release).
    #[test]
    #[ignore]
    fn live_check() {
        let r = tokio::runtime::Runtime::new().unwrap().block_on(check_against("0.0.1"));
        println!("{r:?}");
        assert!(r.unwrap().is_some());
    }
}
