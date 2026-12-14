//! Clone Hero versions to download, from the game's public GitHub releases
//! (github.com/clonehero-game/releases), and installing one into a folder of its own.
//!
//! Windows builds there are zips (`CloneHero-Win-x64.zip`, earlier `CloneHero-Win64-Standalone.zip`)
//! holding one folder ("Windows - Standalone") with the game in it; older ones are 7z
//! (`CloneHero-win64.7z`) and the oldest .rar (`CloneHero-win64.rar`), unpacked the same way.
//! Installers (.exe) aren't offered. A few of the oldest .rar files have no checksum on GitHub;
//! those are listed as unchecked.
//!
//! Versions the official launcher offers (`dl.clonehero.net/versions.json`) that GitHub has no
//! archive for, such as 1.0.0.4080, 1.0.0.4080-patch and new ones before they reach GitHub, are
//! installed file by file from Clone Hero's own server instead (official.rs). GitHub gives each file's
//! SHA-256, which every download is checked against before anything is unpacked. The newest
//! build sometimes reaches the official launcher before GitHub; `dl.clonehero.net/versions.json`
//! (public) lists those, so they can be shown as not downloadable here yet.
//!
//! Installing only ever writes into an empty folder the player picks: existing installs, songs
//! and settings are never touched.

use futures::{SinkExt, Stream};
use serde::Deserialize;
use sha2::Digest;
use std::io::{Read, Seek, Write};
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

const GITHUB: &str = "https://api.github.com/repos/clonehero-game/releases/releases";
const VERSIONS: &str = "https://dl.clonehero.net/versions.json";

fn client(total_timeout: bool) -> reqwest::Client {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    let b = reqwest::Client::builder().user_agent(concat!("truss-launcher/", env!("CARGO_PKG_VERSION"))).connect_timeout(Duration::from_secs(15));
    // A ~900 MB download can't have a total time limit, only one on silence.
    let b = if total_timeout { b.timeout(Duration::from_secs(30)) } else { b.read_timeout(Duration::from_secs(60)) };
    b.build().expect("HTTP client")
}

pub(crate) static API: LazyLock<reqwest::Client> = LazyLock::new(|| client(true));
pub(crate) static DOWNLOAD: LazyLock<reqwest::Client> = LazyLock::new(|| client(false));

#[derive(Debug, Clone)]
pub struct Release {
    pub version: String,
    /// The GitHub tag ("v1.1.0.6161-final"); also the release's id here.
    pub tag: String,
    pub ptb: bool,
    pub date: String,
    pub notes: String,
    /// The Windows zip or 7z, if this release has one.
    pub asset: Option<Asset>,
}

/// What kind of archive a download is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Zip,
    SevenZ,
    Rar,
    /// From Clone Hero's own server, file by file (official.rs); `Asset::url` is the version.
    Official,
    /// The game's Inno Setup installer from GitHub, run without admin into a hidden folder and
    /// copied out (installer.rs); checked against `Asset::manifest`.
    Installer,
}

impl Kind {
    pub fn ext(self) -> &'static str {
        match self {
            Kind::Zip => "zip",
            Kind::SevenZ => "7z",
            Kind::Rar => "rar",
            Kind::Official => "",
            Kind::Installer => "exe",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Asset {
    pub kind: Kind,
    pub url: String,
    pub size: u64,
    /// Lowercase hex, from GitHub's `digest`.
    pub sha256: Option<String>,
    /// For installers: the version whose official manifest the result is checked against.
    pub manifest: Option<String>,
}

/// What there is to download, and which official versions aren't on GitHub yet.
#[derive(Debug, Clone, Default)]
pub struct Catalog {
    /// Newest first.
    pub releases: Vec<Release>,
}

impl Catalog {
    /// The newest version of a channel that an install can be updated to in place (a zip).
    pub fn newest(&self, ptb: bool) -> Option<&Release> {
        self.releases.iter().filter(|r| r.ptb == ptb && r.asset.as_ref().is_some_and(|a| a.kind == Kind::Zip)).max_by_key(|r| crate::installs::version_order(&Some(r.version.clone())))
    }
}

#[derive(Deserialize)]
struct GhRelease {
    tag_name: String,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    published_at: Option<String>,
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

/// "v1.1.0.6161-final" → ("1.1.0.6161", "final"); `None` for tags that aren't a version.
fn parse_tag(tag: &str) -> Option<(String, String)> {
    let t = tag.trim_start_matches(['v', 'V']);
    let (v, suffix) = t.split_once('-').unwrap_or((t, ""));
    let parts: Vec<&str> = v.split('.').collect();
    (parts.len() >= 3 && parts.iter().all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))).then(|| (v.to_string(), suffix.to_lowercase()))
}

/// A version's numbers for sorting ("1.0.0.4080-patch" sorts with 1.0.0.4080).
fn number(v: &str) -> Vec<u64> {
    crate::installs::version_order(&Some(v.split('-').next().unwrap_or(v).to_string()))
}

/// The Windows 64-bit game installer among a release's files (`CloneHero-win64.exe`).
fn windows_installer(assets: &[GhAsset]) -> Option<&GhAsset> {
    assets.iter().find(|a| {
        let n = a.name.to_lowercase();
        n.ends_with(".exe") && n.contains("win64") && !n.contains("server") && !n.contains("launcher")
    })
}

/// The Windows 64-bit game archive among a release's files: the zip, else the 7z, else the rar.
fn windows_archive(assets: &[GhAsset]) -> Option<(&GhAsset, Kind)> {
    let find = |ext: &str| {
        assets.iter().find(|a| {
            let n = a.name.to_lowercase();
            n.ends_with(ext) && (n.contains("win-x64") || n.contains("win64")) && !n.contains("server")
        })
    };
    find(".zip").map(|a| (a, Kind::Zip)).or_else(|| find(".7z").map(|a| (a, Kind::SevenZ))).or_else(|| find(".rar").map(|a| (a, Kind::Rar)))
}

pub async fn catalog() -> Result<Catalog, String> {
    let mut releases = Vec::new();
    // GitHub's Windows installers (for versions with no archive there): (version, PTB, installer).
    let mut installers: Vec<(String, bool, Asset)> = Vec::new();
    for page in 1..=3 {
        let r = API
            .get(GITHUB)
            .query(&[("per_page", "100"), ("page", &page.to_string())])
            .header("Accept", "application/vnd.github+json")
            .send()
            .await
            .map_err(|e| format!("Couldn't reach GitHub: {e}"))?;
        if !r.status().is_success() {
            return Err(format!("GitHub answered {} for the release list", r.status()));
        }
        let list: Vec<GhRelease> = r.json().await.map_err(|e| format!("GitHub's release list wasn't readable: {e}"))?;
        let done = list.len() < 100;
        for g in list {
            let Some((version, suffix)) = parse_tag(&g.tag_name) else { continue };
            let asset = windows_archive(&g.assets).map(|(a, kind)| Asset {
                kind,
                url: a.browser_download_url.clone(),
                size: a.size,
                sha256: a.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).map(str::to_lowercase),
                manifest: None,
            });
            let ptb = g.prerelease || suffix.contains("ptb");
            if asset.is_none()
                && let Some(a) = windows_installer(&g.assets)
            {
                installers.push((version.clone(), ptb, Asset {
                    kind: Kind::Installer,
                    url: a.browser_download_url.clone(),
                    size: a.size,
                    sha256: a.digest.as_deref().and_then(|d| d.strip_prefix("sha256:")).map(str::to_lowercase),
                    manifest: None,
                }));
            }
            releases.push(Release {
                version,
                ptb,
                tag: g.tag_name,
                date: g.published_at.unwrap_or_default().get(..10).unwrap_or("").to_string(),
                notes: g.body.unwrap_or_default().replace("\r\n", "\n").trim().to_string(),
                asset,
            });
        }
        if done {
            break;
        }
    }

    // Public versions the official launcher offers that GitHub has no archive for. If GitHub has
    // that version's installer, it's run without admin and the result checked against the
    // version's official manifest (1.0.0.4080 and 4080-patch: GitHub's installer is the patched
    // build); otherwise it would come from Clone Hero's own server. Nightly builds are internal.
    if let Ok(r) = API.get(VERSIONS).send().await
        && let Ok(v) = r.json::<serde_json::Value>().await
    {
        for (channel, ptb) in [("stable", false), ("ptb", true)] {
            for e in v.get(channel).and_then(|x| x.as_array()).into_iter().flatten() {
                let Some(full) = e.get("version").and_then(|x| x.as_str()).map(|s| s.trim().trim_start_matches(['v', 'V']).to_string()) else { continue };
                let win64 = e.get("platforms").and_then(|p| p.as_array()).is_some_and(|p| p.iter().any(|x| x.as_str() == Some("win64")));
                if !win64 || e.get("disabled").and_then(|x| x.as_bool()) == Some(true) {
                    continue;
                }
                let Some((num, suffix)) = parse_tag(&full) else { continue };
                // "-patch" and the like are builds of their own; "-ptb" is just the channel.
                let special = !suffix.is_empty() && suffix != "ptb";
                let route = match installers.iter().find(|(v, p, _)| *v == num && *p == ptb) {
                    Some((_, _, a)) => Asset { manifest: Some(full.clone()), ..a.clone() },
                    None => Asset { kind: Kind::Official, url: full.clone(), size: 0, sha256: None, manifest: None },
                };
                let official = Some(route);
                match releases.iter_mut().find(|r| !special && r.version == num && r.ptb == ptb) {
                    Some(r) if r.asset.is_some() => {} // GitHub has it
                    Some(r) => r.asset = official,
                    None => releases.push(Release {
                        version: if special { full.clone() } else { num },
                        tag: format!("official-{full}"),
                        ptb,
                        date: e.get("date").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                        notes: e.get("patchNotes").and_then(|x| x.as_str()).unwrap_or("").replace("\r\n", "\n").trim().to_string(),
                        asset: official,
                    }),
                }
            }
        }
    }
    releases.sort_by(|a, b| number(&b.version).cmp(&number(&a.version)).then_with(|| b.version.cmp(&a.version)));
    Ok(Catalog { releases })
}

// ---- Installing ----

#[derive(Debug, Clone)]
pub enum Event {
    Downloading(u64, u64),
    Checking,
    Unpacking(usize, usize),
    /// Running the game's own installer (hidden, no admin).
    RunningInstaller,
    Installed(PathBuf),
    /// Updating: comparing the zip with the install, files done of how many.
    Comparing(usize, usize),
    /// Updating: what would change, waiting for a yes.
    Planned(std::sync::Arc<crate::update::Plan>),
    /// Updating: files staged or swapped, of how many.
    Applying(usize, usize),
    Updated,
    Failed(String),
}

fn downloads_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "Truss Launcher").map(|d| d.cache_dir().join("downloads"))
}

/// Downloads `asset` (resuming a partial download), checks it, and unpacks the game into `dest`,
/// which must be empty or not exist yet.
pub fn install(tag: String, asset: Asset, dest: PathBuf, portable: bool) -> impl Stream<Item = Event> {
    iced::stream::channel(16, async move |mut tx: futures::channel::mpsc::Sender<Event>| {
        let end = match run_install(&tag, &asset, &dest, portable, &mut tx).await {
            Ok(()) => Event::Installed(dest),
            Err(e) => Event::Failed(e),
        };
        let _ = tx.send(end).await;
    })
}

async fn run_install(tag: &str, asset: &Asset, dest: &Path, portable: bool, tx: &mut futures::channel::mpsc::Sender<Event>) -> Result<(), String> {
    if asset.kind == Kind::Official {
        return crate::official::install(&asset.url, dest, portable, tx).await;
    }
    if asset.kind == Kind::Installer {
        return crate::installer::install(tag, asset, dest, portable, tx).await;
    }
    if std::fs::read_dir(dest).is_ok_and(|mut d| d.next().is_some()) {
        return Err("Pick an empty folder (or a new one) to install into".into());
    }
    let zip_path = fetch_zip(tag, asset, tx).await?;
    let (zp, d, progress) = (zip_path.clone(), dest.to_path_buf(), tx.clone());
    tokio::task::spawn_blocking(move || unpack(&zp, &d, progress)).await.map_err(|e| e.to_string())??;
    if !dest.join(crate::installs::EXE).is_file() {
        return Err(format!("Unpacked, but there's no {} in it", crate::installs::EXE));
    }
    if portable {
        crate::installs::make_portable(dest).map_err(|e| format!("Installed, but couldn't make it portable: {e}"))?;
    }
    // Installed and checked: the zip isn't needed any more.
    let _ = std::fs::remove_file(&zip_path);
    Ok(())
}

/// Downloads a release's archive into the cache (resuming a partial one) and checks it against
/// GitHub's SHA-256. Returns where it is.
pub async fn fetch_zip(tag: &str, asset: &Asset, tx: &mut futures::channel::mpsc::Sender<Event>) -> Result<PathBuf, String> {
    fetch_file(&format!("{tag}.{}", asset.kind.ext()), asset, tx).await
}

/// Downloads any GitHub release file into the cache as `name` (resuming a partial one) and checks
/// it against its SHA-256. Returns where it is.
pub async fn fetch_file(name: &str, asset: &Asset, tx: &mut futures::channel::mpsc::Sender<Event>) -> Result<PathBuf, String> {
    let dir = downloads_dir().ok_or("No folder to download into")?;
    std::fs::create_dir_all(&dir).map_err(|e| format!("Couldn't make the download folder: {e}"))?;
    let safe: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' { c } else { '_' }).collect();
    let zip_path = dir.join(&safe);
    let part = dir.join(format!("{safe}.part"));

    if !zip_path.is_file() {
        download(asset, &part, tx).await?;
        std::fs::rename(&part, &zip_path).map_err(|e| format!("Couldn't finish the download: {e}"))?;
    }

    let _ = tx.send(Event::Checking).await;
    let (zp, expected) = (zip_path.clone(), asset.sha256.clone());
    let ok = tokio::task::spawn_blocking(move || sha256_file(&zp)).await.map_err(|e| e.to_string())?.map_err(|e| format!("Couldn't read the download: {e}"))?;
    if let Some(want) = expected
        && ok != want
    {
        let _ = std::fs::remove_file(&zip_path);
        return Err("The download didn't match GitHub's checksum, so it was thrown away. Try again.".into());
    }
    Ok(zip_path)
}

async fn download(asset: &Asset, part: &Path, tx: &mut futures::channel::mpsc::Sender<Event>) -> Result<(), String> {
    let mut have = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    if have > asset.size {
        let _ = std::fs::remove_file(part);
        have = 0;
    }
    let mut req = DOWNLOAD.get(&asset.url);
    if have > 0 {
        req = req.header("Range", format!("bytes={have}-"));
    }
    let mut r = req.send().await.map_err(|e| format!("Couldn't start the download: {e}"))?;
    let status = r.status();
    if status == reqwest::StatusCode::RANGE_NOT_SATISFIABLE && have == asset.size {
        return Ok(());
    }
    if !status.is_success() {
        return Err(format!("GitHub answered {status} for the download"));
    }
    // A server that ignores the range sends the whole file again.
    let resumed = status == reqwest::StatusCode::PARTIAL_CONTENT;
    let mut f = std::fs::OpenOptions::new().create(true).append(resumed).write(true).truncate(!resumed).open(part).map_err(|e| format!("Couldn't save the download: {e}"))?;
    if !resumed {
        have = 0;
    }
    let mut last = 0u64;
    let _ = tx.send(Event::Downloading(have, asset.size)).await;
    while let Some(chunk) = r.chunk().await.map_err(|e| format!("The download stopped ({e}). Install again to carry on from where it got to."))? {
        f.write_all(&chunk).map_err(|e| format!("Couldn't save the download: {e}"))?;
        have += chunk.len() as u64;
        // About every 4 MB, so the screen isn't redrawn for every packet.
        if have - last >= 4 << 20 {
            last = have;
            let _ = tx.send(Event::Downloading(have, asset.size)).await;
        }
    }
    f.flush().map_err(|e| e.to_string())?;
    if have != asset.size {
        return Err(format!("The download ended early ({have} of {} bytes). Install again to carry on.", asset.size));
    }
    Ok(())
}

pub(crate) fn sha256_file(p: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(p)?;
    let mut h = sha2::Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// The folder every entry sits in, if they all share one ("Windows - Standalone/").
pub fn common_root<R: Read + Seek>(z: &zip::ZipArchive<R>) -> Option<String> {
    let mut root: Option<String> = None;
    for name in z.file_names() {
        let name = name.ok()?;
        let (first, _) = name.split_once('/')?;
        match &root {
            None => root = Some(first.to_string()),
            Some(r) if r == first => {}
            Some(_) => return None,
        }
    }
    root.map(|r| format!("{r}/"))
}

/// Unpacks a downloaded zip, 7z or rar (by its extension) into `dest`, without its top folder.
fn unpack(path: &Path, dest: &Path, progress: futures::channel::mpsc::Sender<Event>) -> Result<(), String> {
    match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("7z") => unpack_7z(path, dest, progress),
        Some("rar") => unpack_rar(path, dest, progress),
        _ => unpack_zip(path, dest, progress),
    }
}

fn unpack_rar(path: &Path, dest: &Path, progress: futures::channel::mpsc::Sender<Event>) -> Result<(), String> {
    let send = |e: Event| {
        let _ = futures::executor::block_on(progress.clone().send(e));
    };
    let bad = |e: unrar::error::UnrarError| format!("Couldn't unpack the rar: {e}");
    // First a listing: every path is checked before anything is written.
    let mut names = Vec::new();
    for h in unrar::Archive::new(path).open_for_listing().map_err(|e| format!("The download isn't a readable rar: {e}"))? {
        let h = h.map_err(bad)?;
        let name = h.filename.to_string_lossy().into_owned();
        if safe_rel(&name).is_none() {
            return Err(format!("The rar has an unsafe path: {name}"));
        }
        names.push((name, h.is_file()));
    }
    let root = shared_folder(names.iter().filter(|n| n.1).map(|n| n.0.as_str()));
    let total = names.iter().filter(|n| n.1).count();
    std::fs::create_dir_all(dest).map_err(|e| format!("Couldn't make {}: {e}", dest.display()))?;

    let mut archive = unrar::Archive::new(path).open_for_processing().map_err(|e| format!("The download isn't a readable rar: {e}"))?;
    let mut done = 0;
    while let Some(header) = archive.read_header().map_err(bad)? {
        let (is_file, name) = (header.entry().is_file(), header.entry().filename.to_string_lossy().into_owned());
        let Some(name) = safe_rel(&name) else { return Err(format!("The rar has an unsafe path: {name}")) };
        let rel = match &root {
            Some(r) => name.strip_prefix(r).map(Path::to_path_buf).unwrap_or(name),
            None => name,
        };
        if !is_file || rel.as_os_str().is_empty() {
            if !rel.as_os_str().is_empty() {
                std::fs::create_dir_all(dest.join(&rel)).map_err(|e| format!("Couldn't make {}: {e}", rel.display()))?;
            }
            archive = header.skip().map_err(bad)?;
            continue;
        }
        let out = dest.join(&rel);
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("Couldn't make {}: {e}", parent.display()))?;
        }
        archive = header.extract_to(&out).map_err(bad)?;
        done += 1;
        if done % 8 == 0 {
            send(Event::Unpacking(done, total));
        }
    }
    send(Event::Unpacking(total, total));
    Ok(())
}

/// An archive entry's name as a path inside the install, or None if it would land outside it
/// (absolute, a drive, or "..").
pub(crate) fn safe_rel(name: &str) -> Option<PathBuf> {
    let p = Path::new(name);
    p.components().all(|c| matches!(c, std::path::Component::Normal(_) | std::path::Component::CurDir)).then(|| p.to_path_buf())
}

/// The folder every name sits in, if they all share one.
fn shared_folder<'a>(names: impl Iterator<Item = &'a str>) -> Option<String> {
    let mut root: Option<String> = None;
    for name in names {
        let (first, _) = name.split_once(['/', '\\'])?;
        match &root {
            None => root = Some(first.to_string()),
            Some(r) if r == first => {}
            Some(_) => return None,
        }
    }
    root
}

fn unpack_7z(path: &Path, dest: &Path, progress: futures::channel::mpsc::Sender<Event>) -> Result<(), String> {
    let send = |e: Event| {
        let _ = futures::executor::block_on(progress.clone().send(e));
    };
    let mut reader = sevenz_rust2::ArchiveReader::open(path, sevenz_rust2::Password::empty()).map_err(|e| format!("The download isn't a readable 7z: {e}"))?;
    let files = &reader.archive().files;
    // Every path is checked before anything is written.
    if let Some(bad) = files.iter().find(|f| safe_rel(f.name()).is_none()) {
        return Err(format!("The 7z has an unsafe path: {}", bad.name()));
    }
    // Folders listed on their own don't count towards the shared top folder.
    let root = shared_folder(files.iter().filter(|f| !f.is_directory()).map(|f| f.name()));
    let total = files.iter().filter(|f| !f.is_directory()).count();
    std::fs::create_dir_all(dest).map_err(|e| format!("Couldn't make {}: {e}", dest.display()))?;
    let mut done = 0;
    let mut err = None;
    reader
        .for_each_entries(|entry, data| {
            let Some(name) = safe_rel(entry.name()) else { return Ok(true) };
            let rel = match &root {
                Some(r) => name.strip_prefix(r).map(Path::to_path_buf).unwrap_or(name),
                None => name,
            };
            if rel.as_os_str().is_empty() {
                return Ok(true);
            }
            let out = dest.join(&rel);
            let written = if entry.is_directory() {
                std::fs::create_dir_all(&out).map_err(|e| format!("Couldn't make {}: {e}", out.display()))
            } else {
                done += 1;
                if done % 8 == 0 {
                    send(Event::Unpacking(done, total));
                }
                (|| {
                    if let Some(parent) = out.parent() {
                        std::fs::create_dir_all(parent).map_err(|e| format!("Couldn't make {}: {e}", parent.display()))?;
                    }
                    let mut w = std::fs::File::create(&out).map_err(|e| format!("Couldn't write {}: {e}", out.display()))?;
                    std::io::copy(data, &mut w).map(|_| ()).map_err(|e| format!("Couldn't unpack {}: {e}", rel.display()))
                })()
            };
            match written {
                Ok(()) => Ok(true),
                Err(e) => {
                    err = Some(e);
                    Ok(false)
                }
            }
        })
        .map_err(|e| format!("Couldn't unpack the 7z: {e}"))?;
    if let Some(e) = err {
        return Err(e);
    }
    send(Event::Unpacking(total, total));
    Ok(())
}

fn unpack_zip(zip_path: &Path, dest: &Path, progress: futures::channel::mpsc::Sender<Event>) -> Result<(), String> {
    let send = |e: Event| {
        let _ = futures::executor::block_on(progress.clone().send(e));
    };
    let f = std::fs::File::open(zip_path).map_err(|e| format!("Couldn't open the download: {e}"))?;
    let mut z = zip::ZipArchive::new(std::io::BufReader::new(f)).map_err(|e| format!("The download isn't a readable zip: {e}"))?;
    let root = common_root(&z);
    let total = z.len();
    std::fs::create_dir_all(dest).map_err(|e| format!("Couldn't make {}: {e}", dest.display()))?;
    for i in 0..total {
        if i % 8 == 0 {
            send(Event::Unpacking(i, total));
        }
        let mut entry = z.by_index(i).map_err(|e| format!("Couldn't read the zip: {e}"))?;
        // `enclosed_name` refuses paths that would land outside the folder.
        let Some(name) = entry.enclosed_name() else {
            return Err(format!("The zip has an unsafe path: {}", entry.name().map(|n| n.to_string()).unwrap_or_default()));
        };
        let rel = match &root {
            Some(r) => match name.strip_prefix(r.trim_end_matches('/')) {
                Ok(p) => p.to_path_buf(),
                Err(_) => name,
            },
            None => name,
        };
        if rel.as_os_str().is_empty() {
            continue;
        }
        let out = dest.join(&rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out).map_err(|e| format!("Couldn't make {}: {e}", out.display()))?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("Couldn't make {}: {e}", parent.display()))?;
        }
        let mut w = std::fs::File::create(&out).map_err(|e| format!("Couldn't write {}: {e}", out.display()))?;
        std::io::copy(&mut entry, &mut w).map_err(|e| format!("Couldn't unpack {}: {e}", rel.display()))?;
    }
    send(Event::Unpacking(total, total));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Live: the real catalog, then the 68 MB standalone-server zip of 1.1.0.6161 downloaded in
    /// two goes (1 MB, then a resume), checked against GitHub's SHA-256 and unpacked. Cleans up.
    /// `cargo test --release -- --ignored --nocapture live_download`
    #[test]
    #[ignore]
    fn live_download() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let c = catalog().await.unwrap();
            let zips = c.releases.iter().filter(|r| r.asset.is_some()).count();
            println!("releases {} (with something to install {})", c.releases.len(), zips);
            println!("newest stable {:?}, newest ptb {:?}", c.newest(false).map(|r| &r.version), c.newest(true).map(|r| &r.version));
            assert!(c.releases.iter().all(|r| r.asset.as_ref().is_none_or(|a| a.sha256.is_some())), "a zip without a checksum");

            let r: serde_json::Value = API.get(format!("{GITHUB}/tags/v1.1.0.6161-final")).send().await.unwrap().json().await.unwrap();
            let a = r["assets"].as_array().unwrap().iter().find(|a| a["name"] == "CloneHero-StandaloneServer.zip").unwrap();
            let asset = Asset {
                manifest: None,
                kind: Kind::Zip,
                url: a["browser_download_url"].as_str().unwrap().into(),
                size: a["size"].as_u64().unwrap(),
                sha256: a["digest"].as_str().and_then(|d| d.strip_prefix("sha256:")).map(str::to_string),
            };
            let dir = std::env::temp_dir().join(format!("truss-launcher-live-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let part = dir.join("server.zip.part");
            let first = DOWNLOAD.get(&asset.url).header("Range", "bytes=0-1048575").send().await.unwrap().bytes().await.unwrap();
            std::fs::write(&part, &first).unwrap();
            let (mut tx, _rx) = futures::channel::mpsc::channel(1024);
            let t = std::time::Instant::now();
            download(&asset, &part, &mut tx).await.unwrap();
            let got = sha256_file(&part).unwrap();
            println!("downloaded {} MB in {:?} (resumed after 1 MB); sha256 matches: {}", asset.size >> 20, t.elapsed(), Some(&got) == asset.sha256.as_ref());
            assert_eq!(Some(got), asset.sha256);
            let out = dir.join("unpacked");
            unpack(&part, &out, tx).unwrap();
            let files = std::fs::read_dir(&out).unwrap().count();
            println!("unpacked: {files} entries at the top");
            std::fs::remove_dir_all(&dir).unwrap();
        });
    }

    /// Live: installs the 7z of an old version (0.21.6, ~54 MB) into a temp folder through the
    /// same path as the Download tab, then shows what's in it. Cleans up.
    /// `cargo test --release -- --ignored --nocapture live_7z`
    #[test]
    #[ignore]
    fn live_7z() {
        live_old("V0.21.6.0", Kind::SevenZ);
    }

    /// Live: the same for a .rar version (0.20, ~47 MB).
    /// `cargo test --release -- --ignored --nocapture live_rar`
    #[test]
    #[ignore]
    fn live_rar() {
        live_old("V0.20.0.0", Kind::Rar);
    }

    fn live_old(tag: &str, kind: Kind) {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let c = catalog().await.unwrap();
            let of_kind: Vec<(&str, bool)> = c.releases.iter().filter_map(|r| r.asset.as_ref().filter(|a| a.kind == kind).map(|a| (r.tag.as_str(), a.sha256.is_some()))).collect();
            println!("{kind:?} releases (tag, has checksum): {of_kind:?}");
            let r = c.releases.iter().find(|r| r.tag == tag).expect("listed");
            let asset = r.asset.clone().unwrap();
            assert_eq!(asset.kind, kind);
            assert!(asset.sha256.is_some());
            let dest = std::env::temp_dir().join(format!("truss-launcher-7z-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dest);
            let (mut tx, _rx) = futures::channel::mpsc::channel(4096);
            let t = std::time::Instant::now();
            let res = run_install(&r.tag, &asset, &dest, true, &mut tx).await;
            println!("install: {res:?} in {:?}", t.elapsed());
            for e in std::fs::read_dir(&dest).unwrap().flatten() {
                println!("  {}", e.file_name().to_string_lossy());
            }
            println!("version.json: {:?}", std::fs::read_to_string(dest.join("Clone Hero_Data/version.json")).ok());
            std::fs::remove_dir_all(&dest).unwrap();
            res.unwrap();
        });
    }

    #[test]
    fn tags() {
        assert_eq!(parse_tag("v1.1.0.6161-final"), Some(("1.1.0.6161".into(), "final".into())));
        assert_eq!(parse_tag("v1.1.0.5977-PTB"), Some(("1.1.0.5977".into(), "ptb".into())));
        assert_eq!(parse_tag("V1.0.0.4080"), Some(("1.0.0.4080".into(), "".into())));
        assert_eq!(parse_tag("CloneHeroLauncher"), None);
    }

    #[test]
    fn picks_the_windows_archive() {
        let a = |n: &str| GhAsset { name: n.into(), browser_download_url: String::new(), size: 0, digest: None };
        let pick = |list: &[GhAsset]| windows_archive(list).map(|(a, k)| (a.name.clone(), k));
        let list = [a("CloneHero-StandaloneServer.zip"), a("CloneHero.v1.dmg"), a("CloneHero-Win-x64.zip")];
        assert_eq!(pick(&list), Some(("CloneHero-Win-x64.zip".into(), Kind::Zip)));
        assert_eq!(pick(&[a("CloneHero-Win64-Standalone.zip")]), Some(("CloneHero-Win64-Standalone.zip".into(), Kind::Zip)));
        assert_eq!(pick(&[a("CloneHero-win32.7z"), a("clonehero-win64.7z")]), Some(("clonehero-win64.7z".into(), Kind::SevenZ)));
        assert_eq!(pick(&[a("CloneHero-win64.7z"), a("CloneHero-Win-x64.zip")]).unwrap().1, Kind::Zip, "a zip wins");
        assert_eq!(pick(&[a("CloneHero-win32.rar"), a("CloneHero-win64.rar")]), Some(("CloneHero-win64.rar".into(), Kind::Rar)));
        assert_eq!(pick(&[a("CloneHero-win64.exe"), a("CloneHero-linux.7z"), a("CloneHero-linux.rar")]), None);
    }

    #[test]
    fn refuses_unsafe_paths() {
        assert!(safe_rel("Clone Hero_Data/version.json").is_some());
        assert!(safe_rel("../evil.dll").is_none());
        assert!(safe_rel("a/../../evil.dll").is_none());
        assert!(safe_rel("/abs.dll").is_none());
        assert!(safe_rel("C:/Windows/evil.dll").is_none());
        assert_eq!(shared_folder(["CloneHero-win64/Clone Hero.exe", "CloneHero-win64/Clone Hero_Data/a"].into_iter()), Some("CloneHero-win64".into()));
        assert_eq!(shared_folder(["Clone Hero.exe", "Clone Hero_Data/a"].into_iter()), None);
    }

    #[test]
    fn unpacks_without_the_top_folder() {
        let dir = std::env::temp_dir().join(format!("truss-launcher-unzip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let zp = dir.join("t.zip");
        {
            let mut w = zip::ZipWriter::new(std::fs::File::create(&zp).unwrap());
            let o = zip::write::SimpleFileOptions::default();
            w.add_directory("Windows - Standalone/", o).unwrap();
            w.start_file("Windows - Standalone/Clone Hero.exe", o).unwrap();
            w.write_all(b"exe").unwrap();
            w.start_file("Windows - Standalone/Clone Hero_Data/version.json", o).unwrap();
            w.write_all(b"{}").unwrap();
            w.finish().unwrap();
        }
        let (tx, _rx) = futures::channel::mpsc::channel(64);
        let out = dir.join("game");
        unpack(&zp, &out, tx).unwrap();
        assert_eq!(std::fs::read(out.join("Clone Hero.exe")).unwrap(), b"exe");
        assert!(out.join("Clone Hero_Data").join("version.json").is_file());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
