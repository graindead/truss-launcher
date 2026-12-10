//! Checking an install's files against the official launcher's list for its version, and copying
//! a version's game files to a folder of their own. Both only read the install.
//!
//! The list (`manifests_cache/<version>-win64.json`) gives each file's path, size and BLAKE3 hash
//! in base64url. Files a mod adds aren't on it, so they're neither checked nor copied.

use base64::Engine;
use futures::Stream;
use serde::Deserialize;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

#[derive(Debug, Clone, Deserialize)]
pub struct ManifestFile {
    pub path: String,
    pub size: u64,
    pub checksum: String,
}

#[derive(Deserialize)]
struct Manifest {
    files: Vec<ManifestFile>,
}

pub fn read_manifest(p: &Path) -> Result<Vec<ManifestFile>, String> {
    let bytes = std::fs::read(p).map_err(|e| format!("Couldn't read the file list: {e}"))?;
    let m: Manifest = serde_json::from_slice(&bytes).map_err(|e| format!("The file list isn't in a form Truss Launcher knows: {e}"))?;
    if m.files.is_empty() {
        return Err("The file list is empty".into());
    }
    Ok(m.files)
}

/// A path from the list as one inside the install, refusing anything that would leave it.
fn inside(p: &str) -> Option<PathBuf> {
    let p = PathBuf::from(p);
    p.components().all(|c| matches!(c, Component::Normal(_))).then_some(p)
}

pub fn hash_file(p: &Path) -> std::io::Result<String> {
    let mut f = std::fs::File::open(p)?;
    let mut h = blake3::Hasher::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(base64::engine::general_purpose::URL_SAFE.encode(h.finalize().as_bytes()))
}

#[derive(Debug, Default)]
pub struct Report {
    pub good: usize,
    pub missing: Vec<String>,
    pub changed: Vec<String>,
}

impl Report {
    pub fn all_good(&self) -> bool {
        self.missing.is_empty() && self.changed.is_empty()
    }
}

#[derive(Debug, Clone)]
pub enum Event {
    /// Files done, of how many.
    Progress(usize, usize),
    Checked(Arc<Report>),
    Copied(PathBuf),
    Failed(String),
}

/// Runs `work` on its own thread, passing on its progress and then its result.
fn in_background(work: impl FnOnce(&dyn Fn(usize, usize)) -> Event + Send + 'static) -> impl Stream<Item = Event> {
    let (tx, rx) = futures::channel::mpsc::unbounded();
    std::thread::spawn(move || {
        let progress = |done, total| {
            let _ = tx.unbounded_send(Event::Progress(done, total));
        };
        let end = work(&progress);
        let _ = tx.unbounded_send(end);
    });
    rx
}

pub fn check(dir: PathBuf, manifest: PathBuf) -> impl Stream<Item = Event> {
    in_background(move |progress| {
        let files = match read_manifest(&manifest) {
            Ok(f) => f,
            Err(e) => return Event::Failed(e),
        };
        let total = files.len();
        let mut r = Report::default();
        for (n, f) in files.iter().enumerate() {
            progress(n, total);
            let Some(rel) = inside(&f.path) else {
                r.changed.push(f.path.clone());
                continue;
            };
            let p = dir.join(rel);
            match std::fs::metadata(&p) {
                Err(_) => r.missing.push(f.path.clone()),
                Ok(m) if m.len() != f.size => r.changed.push(f.path.clone()),
                Ok(_) => match hash_file(&p) {
                    Ok(h) if h == f.checksum => r.good += 1,
                    _ => r.changed.push(f.path.clone()),
                },
            }
        }
        progress(total, total);
        Event::Checked(Arc::new(r))
    })
}

/// Copies the listed game files from `src` into `dest`, which must be empty or not exist yet.
pub fn copy(src: PathBuf, dest: PathBuf, manifest: PathBuf) -> impl Stream<Item = Event> {
    in_background(move |progress| {
        let files = match read_manifest(&manifest) {
            Ok(f) => f,
            Err(e) => return Event::Failed(e),
        };
        if std::fs::read_dir(&dest).is_ok_and(|mut d| d.next().is_some()) {
            return Event::Failed("Pick an empty folder (or a new one) to copy into".into());
        }
        let total = files.len();
        for (n, f) in files.iter().enumerate() {
            progress(n, total);
            let Some(rel) = inside(&f.path) else {
                return Event::Failed(format!("The file list has a path outside the install: {}", f.path));
            };
            let (from, to) = (src.join(&rel), dest.join(&rel));
            if let Some(parent) = to.parent()
                && let Err(e) = std::fs::create_dir_all(parent)
            {
                return Event::Failed(format!("Couldn't make {}: {e}", parent.display()));
            }
            if let Err(e) = std::fs::copy(&from, &to) {
                return Event::Failed(format!("Stopped at {} ({e}). What was copied so far is in {}", f.path, dest.display()));
            }
        }
        progress(total, total);
        Event::Copied(dest)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside() {
        assert!(inside("Clone Hero_Data/version.json").is_some());
        assert!(inside("../evil.dll").is_none());
        assert!(inside("C:/Windows/evil.dll").is_none());
        assert!(inside("/abs").is_none());
    }

    /// Finds this PC's installs and checks each against its file list. Only reads.
    /// `cargo test -- --ignored --nocapture this_pc`
    #[test]
    #[ignore]
    fn this_pc() {
        use futures::StreamExt;
        for i in crate::installs::discover(&crate::installs::Store::default()) {
            println!("{} | {:?} | channel {:?} | official {} | played {}s | manifest {:?}", i.dir.display(), i.version, i.channel, i.official, i.official_playtime, i.manifest);
            if let Some(m) = i.manifest.clone() {
                let start = std::time::Instant::now();
                let events: Vec<Event> = futures::executor::block_on(check(i.dir.clone(), m).collect());
                if let Some(Event::Checked(r)) = events.last() {
                    println!("  {} good, missing {:?}, changed {:?} in {:?}", r.good, r.missing, r.changed, start.elapsed());
                } else {
                    println!("  {:?}", events.last());
                }
            }
        }
    }

    #[test]
    fn hashes_like_the_manifests() {
        // BLAKE3 of "abc", base64url with padding.
        let dir = std::env::temp_dir().join(format!("truss-launcher-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("abc.txt");
        std::fs::write(&p, b"abc").unwrap();
        let expected = base64::engine::general_purpose::URL_SAFE.encode(blake3::hash(b"abc").as_bytes());
        assert_eq!(hash_file(&p).unwrap(), expected);
        assert_eq!(expected.len(), 44);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
