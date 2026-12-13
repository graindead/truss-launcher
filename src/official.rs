//! Installing a version the way the official launcher does: from Clone Hero's own download
//! server (dl.clonehero.net), file by file, as its manifest lists them. This is how versions that
//! aren't on GitHub as an archive are installed, such as 1.0.0.4080 (an installer there) and
//! 1.0.0.4080-patch (not on GitHub at all), and new versions before they reach GitHub.
//!
//! `versions.json` lists the public versions (stable and PTB; nightly builds are internal and
//! left out). Each has a manifest at `versions/<version>-win64.json`: every file's path, size,
//! BLAKE3 hash (base64url) and, for a few big ones, `"compression": "zstd"`. Each file is
//! downloaded, decompressed if it needs to be, and checked against its hash before it's put in
//! place; nothing unchecked is kept.
//!
//! An install that stops part-way can be carried on: installing again into the same folder keeps
//! every file that's already there and checks out.

use crate::releases::Event;
use futures::SinkExt;
use futures::channel::mpsc::Sender;
use serde::Deserialize;
use std::io::Write;
use std::path::{Component, Path, PathBuf};

pub const DL: &str = "https://dl.clonehero.net";

/// Marks a folder as an install of ours in progress, so installing again into it carries on.
const IN_PROGRESS: &str = ".truss-launcher-installing";

#[derive(Debug, Clone, Deserialize)]
pub struct File {
    pub path: String,
    pub size: u64,
    pub checksum: String,
    #[serde(default)]
    pub compression: Option<String>,
}

#[derive(Deserialize)]
struct Manifest {
    files: Vec<File>,
}

/// A version's manifest ("1.0.0.4080-patch" → versions/1.0.0.4080-patch-win64.json).
pub fn manifest_url(version: &str) -> String {
    format!("{DL}/versions/{version}-win64.json")
}

/// Where one of a version's files is stored.
pub fn file_url(version: &str, f: &File) -> String {
    let path: Vec<String> = f.path.split('/').map(encode).collect();
    format!("{DL}/versions/{version}-win64/{}", path.join("/"))
}

/// Percent-encodes a path segment (spaces in "Clone Hero_Data" and so on).
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// A manifest path as one inside the install, refusing anything that would leave it.
pub(crate) fn inside(p: &str) -> Option<PathBuf> {
    let p = PathBuf::from(p);
    (p.components().count() > 0 && p.components().all(|c| matches!(c, Component::Normal(_)))).then_some(p)
}

pub(crate) async fn manifest(version: &str) -> Result<Vec<File>, String> {
    let r = crate::releases::API.get(manifest_url(version)).send().await.map_err(|e| format!("Couldn't reach Clone Hero's download server: {e}"))?;
    if !r.status().is_success() {
        return Err(format!("Clone Hero's download server answered {} for {version}'s file list", r.status()));
    }
    let m: Manifest = r.json().await.map_err(|e| format!("{version}'s file list isn't in a form Truss Launcher knows: {e}"))?;
    if m.files.is_empty() {
        return Err(format!("{version}'s file list is empty"));
    }
    if let Some(bad) = m.files.iter().find(|f| inside(&f.path).is_none()) {
        return Err(format!("{version}'s file list has an unsafe path: {}", bad.path));
    }
    if let Some(odd) = m.files.iter().find(|f| f.compression.as_deref().is_some_and(|c| c != "zstd")) {
        return Err(format!("{} uses a compression Truss Launcher doesn't know ({})", odd.path, odd.compression.as_deref().unwrap_or("")));
    }
    Ok(m.files)
}

/// Installs `version` into `dest` (empty, new, or one we started installing into before).
pub async fn install(version: &str, dest: &Path, portable: bool, tx: &mut Sender<Event>) -> Result<(), String> {
    let ours = dest.join(IN_PROGRESS).is_file();
    if !ours && std::fs::read_dir(dest).is_ok_and(|mut d| d.next().is_some()) {
        return Err("Pick an empty folder (or a new one) to install into".into());
    }
    let files = manifest(version).await?;
    std::fs::create_dir_all(dest).map_err(|e| format!("Couldn't make {}: {e}", dest.display()))?;
    std::fs::write(dest.join(IN_PROGRESS), version).map_err(|e| format!("Couldn't write in {}: {e}", dest.display()))?;

    let total: u64 = files.iter().map(|f| f.size).sum();
    let mut done = 0u64;
    let _ = tx.send(Event::Downloading(0, total)).await;
    for f in &files {
        let rel = inside(&f.path).expect("checked in manifest()");
        let out = dest.join(&rel);
        // Already there from an earlier try, and right: keep it.
        if out.is_file() && std::fs::metadata(&out).is_ok_and(|m| m.len() == f.size) {
            let (o, want) = (out.clone(), f.checksum.clone());
            if tokio::task::spawn_blocking(move || crate::files::hash_file(&o).is_ok_and(|h| h == want)).await.unwrap_or(false) {
                done += f.size;
                continue;
            }
        }
        fetch_file(version, f, &out, done, total, tx).await?;
        done += f.size;
        let _ = tx.send(Event::Downloading(done, total)).await;
    }
    if !dest.join(crate::installs::EXE).is_file() {
        return Err(format!("Downloaded, but there's no {} in it", crate::installs::EXE));
    }
    if portable {
        crate::installs::make_portable(dest).map_err(|e| format!("Installed, but couldn't make it portable: {e}"))?;
    }
    let _ = std::fs::remove_file(dest.join(IN_PROGRESS));
    Ok(())
}

/// Downloads one file next to where it goes, decompresses it if needed, checks it, and only then
/// moves it into place.
async fn fetch_file(version: &str, f: &File, out: &Path, before: u64, total: u64, tx: &mut Sender<Event>) -> Result<(), String> {
    if let Some(parent) = out.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Couldn't make {}: {e}", parent.display()))?;
    }
    let part = out.with_file_name(format!("{}.part", out.file_name().unwrap_or_default().to_string_lossy()));
    let mut r = crate::releases::DOWNLOAD.get(file_url(version, f)).send().await.map_err(|e| format!("Couldn't download {}: {e}", f.path))?;
    if !r.status().is_success() {
        return Err(format!("Clone Hero's download server answered {} for {}", r.status(), f.path));
    }
    {
        let mut w = std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&part).map_err(|e| format!("Couldn't write {}: {e}", part.display()))?);
        let (mut got, mut last) = (0u64, 0u64);
        while let Some(chunk) = r.chunk().await.map_err(|e| format!("The download of {} stopped ({e}). Install again into the same folder to carry on.", f.path))? {
            w.write_all(&chunk).map_err(|e| format!("Couldn't write {}: {e}", part.display()))?;
            got += chunk.len() as u64;
            if got - last >= 4 << 20 {
                last = got;
                // Compressed files arrive smaller than they end up; close enough for a progress bar.
                let _ = tx.send(Event::Downloading(before + got.min(f.size), total)).await;
            }
        }
        w.flush().map_err(|e| e.to_string())?;
    }
    let (p, o, file) = (part.clone(), out.to_path_buf(), f.clone());
    let checked = tokio::task::spawn_blocking(move || finish(&p, &o, &file)).await.map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&part);
    checked
}

/// Writes `part` (decompressing it if the manifest says so) to `out`, checking size and BLAKE3
/// on the way; `out` only appears if it's right.
fn finish(part: &Path, out: &Path, f: &File) -> Result<(), String> {
    let tmp = out.with_file_name(format!("{}.tmp", out.file_name().unwrap_or_default().to_string_lossy()));
    let result = (|| {
        let input = std::io::BufReader::new(std::fs::File::open(part).map_err(|e| e.to_string())?);
        let mut w = Hashing { inner: std::io::BufWriter::with_capacity(1 << 20, std::fs::File::create(&tmp).map_err(|e| e.to_string())?), hash: blake3::Hasher::new(), len: 0 };
        match f.compression.as_deref() {
            Some("zstd") => zstd::stream::copy_decode(input, &mut w).map_err(|e| format!("Couldn't decompress {}: {e}", f.path))?,
            _ => {
                let mut input = input;
                std::io::copy(&mut input, &mut w).map_err(|e| e.to_string())?;
            }
        }
        w.inner.flush().map_err(|e| e.to_string())?;
        let got = {
            use base64::Engine;
            base64::engine::general_purpose::URL_SAFE.encode(w.hash.finalize().as_bytes())
        };
        if w.len != f.size || got != f.checksum {
            return Err(format!("{} didn't match its checksum, so it wasn't kept. Install again into the same folder to retry.", f.path));
        }
        drop(w);
        std::fs::rename(&tmp, out).map_err(|e| format!("Couldn't put {} in place: {e}", f.path))
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// A writer that hashes and counts what goes through it.
struct Hashing<W: Write> {
    inner: W,
    hash: blake3::Hasher,
    len: u64,
}

impl<W: Write> Write for Hashing<W> {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        let n = self.inner.write(buf)?;
        self.hash.update(&buf[..n]);
        self.len += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> std::io::Result<()> {
        self.inner.flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Live: installs `OFFICIAL_VERSION` (default 1.0.0.4080-patch, ~335 MB) into a temp folder
    /// from Clone Hero's server, then checks every file against the manifest. Cleans up.
    /// `cargo test --release -- --ignored --nocapture live_official`
    #[test]
    #[ignore]
    fn live_official() {
        let version = std::env::var("OFFICIAL_VERSION").unwrap_or_else(|_| "1.0.0.4080-patch".into());
        let dest = std::env::temp_dir().join(format!("truss-launcher-official-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dest);
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (mut tx, _rx) = futures::channel::mpsc::channel(1 << 16);
        let t = std::time::Instant::now();
        let r = rt.block_on(install(&version, &dest, true, &mut tx));
        println!("install {version}: {r:?} in {:?}", t.elapsed());
        if r.is_ok() {
            let files = rt.block_on(manifest(&version)).unwrap();
            let bad: Vec<&str> = files.iter().filter(|f| crate::files::hash_file(&dest.join(&f.path)).ok().as_deref() != Some(f.checksum.as_str())).map(|f| f.path.as_str()).collect();
            println!("{} files, {} not matching: {bad:?}", files.len(), bad.len());
            println!("version.json: {:?}", std::fs::read_to_string(dest.join("Clone Hero_Data/version.json")).ok());
            assert!(bad.is_empty());
        }
        let _ = std::fs::remove_dir_all(&dest);
        r.unwrap();
    }

    /// Checks a folder against a manifest file: `CHECK_DIR=... CHECK_MANIFEST=... cargo test
    /// -- --ignored --nocapture check_dir`.
    #[test]
    #[ignore]
    fn check_dir() {
        let dir = PathBuf::from(std::env::var("CHECK_DIR").unwrap());
        let files = crate::files::read_manifest(Path::new(&std::env::var("CHECK_MANIFEST").unwrap())).unwrap();
        let mut bad = Vec::new();
        for f in &files {
            if crate::files::hash_file(&dir.join(&f.path)).ok().as_deref() != Some(f.checksum.as_str()) {
                bad.push(f.path.clone());
            }
        }
        println!("{} files checked, {} not matching: {bad:?}", files.len(), bad.len());
    }

    #[test]
    fn urls() {
        assert_eq!(manifest_url("1.0.0.4080-patch"), "https://dl.clonehero.net/versions/1.0.0.4080-patch-win64.json");
        let f = File { path: "Clone Hero_Data/app.info".into(), size: 0, checksum: String::new(), compression: None };
        assert!(file_url("1.0.0.4080", &f).ends_with("/Clone%20Hero_Data/app.info"));
    }

    #[test]
    fn refuses_paths_outside() {
        assert!(inside("Clone Hero_Data/app.info").is_some());
        assert!(inside("../x.dll").is_none());
        assert!(inside("/x.dll").is_none());
        assert!(inside("C:/x.dll").is_none());
        assert!(inside("").is_none());
    }

    #[test]
    fn checks_and_decompresses() {
        use base64::Engine;
        let dir = std::env::temp_dir().join(format!("truss-launcher-official-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let data = b"Clone Hero game data ".repeat(1000);
        let sum = base64::engine::general_purpose::URL_SAFE.encode(blake3::hash(&data).as_bytes());
        let f = |compression: Option<&str>, checksum: &str| File { path: "a.assets".into(), size: data.len() as u64, checksum: checksum.into(), compression: compression.map(Into::into) };

        // Compressed, right.
        let part = dir.join("a.assets.part");
        std::fs::write(&part, zstd::encode_all(&data[..], 3).unwrap()).unwrap();
        finish(&part, &dir.join("a.assets"), &f(Some("zstd"), &sum)).unwrap();
        assert_eq!(std::fs::read(dir.join("a.assets")).unwrap(), data);

        // Plain, wrong checksum: nothing is left behind.
        std::fs::write(&part, &data).unwrap();
        assert!(finish(&part, &dir.join("b.assets"), &f(None, "wrong")).is_err());
        assert!(!dir.join("b.assets").exists() && !dir.join("b.assets.tmp").exists());

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
