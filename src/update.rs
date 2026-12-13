//! Updating an install in place, only after the player has seen what would change, and so it
//! can be undone.
//!
//! 1. Prepare (changes nothing): download the release's zip and check it (`releases::fetch_zip`),
//!    then compare each of its files with the install's: added, replaced or the same (by size,
//!    then CRC-32, which the zip stores). The result is a `Plan` to show.
//! 2. Apply, on a yes: unpack just the added and replaced files into a staging folder inside the
//!    install (the zip reader checks each file's CRC as it goes), then swap them in: each
//!    original is moved into a backup folder and the new file renamed into place. Both folders
//!    are on the install's own drive, so these are quick renames. If any step fails, everything
//!    done so far is put back.
//! 3. The backup (with a record of what was replaced and added) stays until the player deletes
//!    it, so the update can be undone.
//!
//! An update only writes the game's own files: the exe and libraries at the top, and
//! `Clone Hero_Data`. A zip with anything else (PlayerData, Songs, settings) is refused whole.
//! Files the old version had and the new one doesn't are left alone.

use crate::releases::{self, Event};
use futures::{SinkExt, Stream};
use serde::{Deserialize, Serialize};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Truss Launcher's own folder inside an install (staging and backups).
const OWN: &str = ".truss-launcher";
const RECORD: &str = "backup.json";
const BUILT_IN_SONGS: &str = "clone hero_data/streamingassets/songs/";

#[derive(Debug)]
pub struct Plan {
    pub zip: PathBuf,
    pub dir: PathBuf,
    pub from: Option<String>,
    pub to: String,
    /// Paths inside the install, '/'-separated.
    pub add: Vec<String>,
    pub replace: Vec<String>,
    pub same: usize,
    /// Size of what's added and replaced.
    pub bytes: u64,
    /// How many of those are the game's built-in songs.
    pub songs: usize,
    root: Option<String>,
}

/// Whether an update may write this path: the game's own files only.
fn allowed(rel: &str) -> bool {
    let l = rel.to_lowercase();
    if l.starts_with("clone hero_data/") {
        return true;
    }
    // Top-level files: the exe, its libraries and the readme-type files.
    !l.contains('/') && [".exe", ".dll", ".txt", ".pdf"].iter().any(|x| l.ends_with(x))
}

fn crc32_file(p: &Path) -> std::io::Result<u32> {
    let mut f = std::fs::File::open(p)?;
    let mut h = crc32fast::Hasher::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(h.finalize())
}

fn send(tx: &futures::channel::mpsc::Sender<Event>, e: Event) {
    let _ = futures::executor::block_on(tx.clone().send(e));
}

/// Download, check and compare; changes nothing in the install.
pub fn prepare(tag: String, asset: releases::Asset, dir: PathBuf, from: Option<String>, to: String) -> impl Stream<Item = Event> {
    iced::stream::channel(16, async move |mut tx: futures::channel::mpsc::Sender<Event>| {
        let end = match run_prepare(&tag, &asset, dir, from, to, &mut tx).await {
            Ok(plan) => Event::Planned(Arc::new(plan)),
            Err(e) => Event::Failed(e),
        };
        let _ = tx.send(end).await;
    })
}

async fn run_prepare(tag: &str, asset: &releases::Asset, dir: PathBuf, from: Option<String>, to: String, tx: &mut futures::channel::mpsc::Sender<Event>) -> Result<Plan, String> {
    if asset.kind != releases::Kind::Zip {
        return Err("Only versions that come as a zip can update an install in place.".into());
    }
    let zip = releases::fetch_zip(tag, asset, tx).await?;
    let progress = tx.clone();
    tokio::task::spawn_blocking(move || compare(zip, dir, from, to, &progress)).await.map_err(|e| e.to_string())?
}

fn compare(zip: PathBuf, dir: PathBuf, from: Option<String>, to: String, tx: &futures::channel::mpsc::Sender<Event>) -> Result<Plan, String> {
    let f = std::fs::File::open(&zip).map_err(|e| format!("Couldn't open the download: {e}"))?;
    let mut z = zip::ZipArchive::new(std::io::BufReader::new(f)).map_err(|e| format!("The download isn't a readable zip: {e}"))?;
    let root = releases::common_root(&z);
    let mut plan = Plan { zip: zip.clone(), dir: dir.clone(), from, to, add: Vec::new(), replace: Vec::new(), same: 0, bytes: 0, songs: 0, root: root.clone() };
    let total = z.len();
    for i in 0..total {
        if i % 8 == 0 {
            send(tx, Event::Comparing(i, total));
        }
        // Raw: sizes and CRCs without unpacking anything.
        let e = z.by_index_raw(i).map_err(|e| format!("Couldn't read the zip: {e}"))?;
        if e.is_dir() {
            continue;
        }
        let Some(name) = e.enclosed_name() else { return Err("The update has an unsafe path in it, so it wasn't used".into()) };
        let name = name.to_string_lossy().replace('\\', "/");
        let rel = match &root {
            Some(r) => name.strip_prefix(r.as_str()).unwrap_or(&name).to_string(),
            None => name,
        };
        if !allowed(&rel) {
            return Err(format!("The update has a file outside the game's own files ({rel}), so it wasn't used"));
        }
        let target = dir.join(&rel);
        let changed = match std::fs::metadata(&target) {
            Err(_) => {
                plan.add.push(rel.clone());
                true
            }
            Ok(m) if m.len() != e.size() || crc32_file(&target).ok() != Some(e.crc32()) => {
                plan.replace.push(rel.clone());
                true
            }
            Ok(_) => {
                plan.same += 1;
                false
            }
        };
        if changed {
            plan.bytes += e.size();
            plan.songs += rel.to_lowercase().starts_with(BUILT_IN_SONGS) as usize;
        }
    }
    send(tx, Event::Comparing(total, total));
    Ok(plan)
}

/// What an update replaced and added, kept with the replaced files.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Backup {
    pub from: Option<String>,
    pub to: String,
    pub replaced: Vec<String>,
    pub added: Vec<String>,
    /// Size of the replaced files kept.
    pub bytes: u64,
    pub made: String,
    #[serde(skip)]
    pub path: PathBuf,
}

/// An install's update backups, newest first.
pub fn backups(dir: &Path) -> Vec<Backup> {
    let Ok(rd) = std::fs::read_dir(dir.join(OWN)) else { return Vec::new() };
    let mut out: Vec<Backup> = rd
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("backup-")))
        .filter_map(|p| {
            let mut b: Backup = serde_json::from_slice(&std::fs::read(p.join(RECORD)).ok()?).ok()?;
            b.path = p;
            Some(b)
        })
        .collect();
    out.sort_by(|a, b| b.made.cmp(&a.made));
    out
}

/// Applies a plan: stage, then swap with a backup; on any failure, puts everything back.
pub fn apply(plan: Arc<Plan>) -> impl Stream<Item = Event> {
    iced::stream::channel(16, async move |mut tx: futures::channel::mpsc::Sender<Event>| {
        let progress = tx.clone();
        let p = plan.clone();
        let r = tokio::task::spawn_blocking(move || apply_blocking(&p, &progress)).await.map_err(|e| e.to_string()).and_then(|r| r);
        let end = match r {
            Ok(()) => {
                let _ = std::fs::remove_file(&plan.zip);
                Event::Updated
            }
            Err(e) => Event::Failed(e),
        };
        let _ = tx.send(end).await;
    })
}

fn apply_blocking(p: &Plan, tx: &futures::channel::mpsc::Sender<Event>) -> Result<(), String> {
    let own = p.dir.join(OWN);
    let staging = own.join("staging");
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging).map_err(|e| format!("Couldn't make {}: {e}", staging.display()))?;
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let backup_dir = own.join(format!("backup-{}-{stamp}", p.from.as_deref().unwrap_or("unknown")));
    let todo: Vec<&String> = p.replace.iter().chain(&p.add).collect();
    let total = todo.len() * 2;

    // 1. Unpack the new files beside the install; nothing in the game changes yet.
    let staged = (|| -> Result<(), String> {
        let f = std::fs::File::open(&p.zip).map_err(|e| format!("Couldn't open the download: {e}"))?;
        let mut z = zip::ZipArchive::new(std::io::BufReader::new(f)).map_err(|e| format!("The download isn't a readable zip: {e}"))?;
        for (i, rel) in todo.iter().enumerate() {
            if i % 8 == 0 {
                send(tx, Event::Applying(i, total));
            }
            let full = format!("{}{rel}", p.root.as_deref().unwrap_or(""));
            let mut e = z.by_name(&full).map_err(|e| format!("Couldn't find {rel} in the zip: {e}"))?;
            let out = staging.join(rel);
            if let Some(parent) = out.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("Couldn't make {}: {e}", parent.display()))?;
            }
            let mut w = std::fs::File::create(&out).map_err(|e| format!("Couldn't write {}: {e}", out.display()))?;
            // Reading to the end checks the file's CRC.
            std::io::copy(&mut e, &mut w).map_err(|e| format!("Couldn't unpack {rel}: {e}"))?;
        }
        Ok(())
    })();
    if let Err(e) = staged {
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("{e}. Nothing in the install was changed."));
    }

    // 2. Swap in, keeping each original; remember every step so it can be undone.
    let mut moved: Vec<&str> = Vec::new();
    let mut added: Vec<&str> = Vec::new();
    let mut failure = None;
    for (i, rel) in p.replace.iter().enumerate() {
        if i % 8 == 0 {
            send(tx, Event::Applying(todo.len() + i, total));
        }
        let (cur, bak) = (p.dir.join(rel), backup_dir.join(rel));
        let step = (|| -> std::io::Result<()> {
            std::fs::create_dir_all(bak.parent().unwrap_or(&backup_dir))?;
            std::fs::rename(&cur, &bak)
        })();
        if let Err(e) = step {
            failure = Some(format!("Couldn't move {rel} aside ({e}); is Clone Hero running?"));
            break;
        }
        moved.push(rel);
        if let Err(e) = std::fs::rename(staging.join(rel), &cur) {
            failure = Some(format!("Couldn't put the new {rel} in place: {e}"));
            break;
        }
    }
    if failure.is_none() {
        for rel in &p.add {
            let cur = p.dir.join(rel);
            let step = (|| -> std::io::Result<()> {
                if let Some(parent) = cur.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::rename(staging.join(rel), &cur)
            })();
            if let Err(e) = step {
                failure = Some(format!("Couldn't add {rel}: {e}"));
                break;
            }
            added.push(rel);
        }
    }
    if let Some(e) = failure {
        undo(&p.dir, &backup_dir, &moved, &added);
        let _ = std::fs::remove_dir_all(&staging);
        return Err(format!("{e}. Everything was put back as it was."));
    }

    let record = Backup {
        from: p.from.clone(),
        to: p.to.clone(),
        bytes: p.replace.iter().filter_map(|r| std::fs::metadata(backup_dir.join(r)).ok()).map(|m| m.len()).sum(),
        replaced: p.replace.clone(),
        added: p.add.clone(),
        made: chrono::Local::now().format("%Y-%m-%dT%H:%M:%S").to_string(),
        path: PathBuf::new(),
    };
    let _ = std::fs::create_dir_all(&backup_dir);
    let json = serde_json::to_vec_pretty(&record).map_err(|e| e.to_string())?;
    std::fs::write(backup_dir.join(RECORD), json).map_err(|e| format!("Updated, but the backup's record couldn't be saved: {e}"))?;
    let _ = std::fs::remove_dir_all(&staging);
    send(tx, Event::Applying(total, total));
    Ok(())
}

/// Takes back what an update did: removes files it added, returns the originals it replaced.
fn undo(dir: &Path, backup: &Path, replaced: &[&str], added: &[&str]) -> Vec<String> {
    let mut problems = Vec::new();
    for rel in added {
        if let Err(e) = std::fs::remove_file(dir.join(rel))
            && e.kind() != std::io::ErrorKind::NotFound
        {
            problems.push(format!("{rel}: {e}"));
        }
    }
    for rel in replaced.iter().rev() {
        let (cur, bak) = (dir.join(rel), backup.join(rel));
        if !bak.exists() {
            continue;
        }
        let _ = std::fs::remove_file(&cur);
        if let Err(e) = std::fs::rename(&bak, &cur) {
            problems.push(format!("{rel}: {e}"));
        }
    }
    if problems.is_empty() {
        let _ = std::fs::remove_dir_all(backup);
    }
    problems
}

/// Goes back to the version before an update. The backup is removed once everything is back.
pub async fn restore(b: Backup) -> Result<(), String> {
    tokio::task::spawn_blocking(move || {
        let dir = b.path.parent().and_then(Path::parent).ok_or("The backup isn't inside an install")?;
        let replaced: Vec<&str> = b.replaced.iter().map(String::as_str).collect();
        let added: Vec<&str> = b.added.iter().map(String::as_str).collect();
        let problems = undo(dir, &b.path, &replaced, &added);
        if problems.is_empty() {
            Ok(())
        } else {
            Err(format!("Some files couldn't be put back (is Clone Hero running?); the backup is kept: {}", problems.join("; ")))
        }
    })
    .await
    .map_err(|e| e.to_string())?
}

pub async fn delete_backup(path: PathBuf) -> Result<(), String> {
    tokio::task::spawn_blocking(move || std::fs::remove_dir_all(&path).map_err(|e| format!("Couldn't delete the backup: {e}"))).await.map_err(|e| e.to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn only_game_files() {
        assert!(allowed("Clone Hero.exe"));
        assert!(allowed("GameAssembly.dll"));
        assert!(allowed("Clone Hero_Data/StreamingAssets/songs/Biology.srb"));
        assert!(!allowed("PlayerData/Songs/x/notes.chart"));
        assert!(!allowed("Songs/x.chart"));
        assert!(!allowed("settings.ini"));
        assert!(!allowed("Custom/thing.png"));
        assert!(!allowed(".truss-launcher/x"));
    }

    fn zip_of(path: &Path, files: &[(&str, &[u8])]) {
        let mut w = zip::ZipWriter::new(std::fs::File::create(path).unwrap());
        let o = zip::write::SimpleFileOptions::default();
        for (n, b) in files {
            w.start_file(format!("Windows - Standalone/{n}"), o).unwrap();
            w.write_all(b).unwrap();
        }
        w.finish().unwrap();
    }

    fn setup(name: &str) -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("truss-launcher-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let game = base.join("game");
        std::fs::create_dir_all(game.join("Clone Hero_Data")).unwrap();
        std::fs::create_dir_all(game.join("PlayerData")).unwrap();
        std::fs::write(game.join("Clone Hero.exe"), b"old exe").unwrap();
        std::fs::write(game.join("Clone Hero_Data").join("same.assets"), b"same").unwrap();
        std::fs::write(game.join("Clone Hero_Data").join("gone.assets"), b"only in old").unwrap();
        std::fs::write(game.join("PlayerData").join("settings.ini"), b"mine").unwrap();
        (base, game)
    }

    fn plan_for(base: &Path, game: &Path, files: &[(&str, &[u8])]) -> Plan {
        let zp = base.join("u.zip");
        zip_of(&zp, files);
        let (tx, _rx) = futures::channel::mpsc::channel(1024);
        compare(zp, game.to_path_buf(), Some("1.0".into()), "2.0".into(), &tx).unwrap()
    }

    #[test]
    fn update_then_restore() {
        let (base, game) = setup("ok");
        let plan = plan_for(
            &base,
            &game,
            &[("Clone Hero.exe", b"new exe"), ("Clone Hero_Data/same.assets", b"same"), ("Clone Hero_Data/StreamingAssets/songs/New.srb", b"song")],
        );
        assert_eq!(plan.replace, ["Clone Hero.exe"]);
        assert_eq!(plan.add, ["Clone Hero_Data/StreamingAssets/songs/New.srb"]);
        assert_eq!((plan.same, plan.songs), (1, 1));

        let (tx, _rx) = futures::channel::mpsc::channel(1024);
        apply_blocking(&plan, &tx).unwrap();
        assert_eq!(std::fs::read(game.join("Clone Hero.exe")).unwrap(), b"new exe");
        assert!(game.join("Clone Hero_Data/StreamingAssets/songs/New.srb").is_file());
        // Untouched: files not in the update, and the player's own.
        assert_eq!(std::fs::read(game.join("Clone Hero_Data/gone.assets")).unwrap(), b"only in old");
        assert_eq!(std::fs::read(game.join("PlayerData/settings.ini")).unwrap(), b"mine");
        assert!(!game.join(OWN).join("staging").exists());

        let b = backups(&game);
        assert_eq!(b.len(), 1);
        assert_eq!((b[0].from.as_deref(), b[0].to.as_str(), b[0].bytes), (Some("1.0"), "2.0", 7));
        tokio::runtime::Runtime::new().unwrap().block_on(restore(b[0].clone())).unwrap();
        assert_eq!(std::fs::read(game.join("Clone Hero.exe")).unwrap(), b"old exe");
        assert!(!game.join("Clone Hero_Data/StreamingAssets/songs/New.srb").exists());
        assert!(backups(&game).is_empty());
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn refuses_player_files() {
        let (base, game) = setup("refuse");
        let zp = base.join("u.zip");
        zip_of(&zp, &[("Clone Hero.exe", b"new"), ("PlayerData/settings.ini", b"theirs")]);
        let (tx, _rx) = futures::channel::mpsc::channel(1024);
        assert!(compare(zp, game.clone(), None, "2.0".into(), &tx).is_err());
        assert_eq!(std::fs::read(game.join("PlayerData/settings.ini")).unwrap(), b"mine");
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn puts_everything_back_when_a_swap_fails() {
        let (base, game) = setup("fail");
        let plan = plan_for(&base, &game, &[("Clone Hero.exe", b"new exe"), ("Clone Hero_Data/same.assets", b"changed")]);
        assert_eq!(plan.replace.len(), 2);
        // Hold one file open without sharing, as a running game would, so moving it fails.
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let _lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(game.join("Clone Hero_Data/same.assets")).unwrap();
            let (tx, _rx) = futures::channel::mpsc::channel(1024);
            let err = apply_blocking(&plan, &tx).unwrap_err();
            assert!(err.contains("put back"), "{err}");
            assert_eq!(std::fs::read(game.join("Clone Hero.exe")).unwrap(), b"old exe");
        }
        assert_eq!(std::fs::read(game.join("Clone Hero_Data/same.assets")).unwrap(), b"same");
        assert!(backups(&game).is_empty());
        std::fs::remove_dir_all(&base).unwrap();
    }
}
