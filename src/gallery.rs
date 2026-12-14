//! Clone Hero screenshots: finding them, and a small cached thumbnail for each.
//!
//! Screenshots are in each install's settings folder, `Screenshots` (PlayerData for portable
//! installs, `Documents\Clone Hero` for normal ones). Making a thumbnail means decoding the whole
//! PNG (about 20 ms for 1080p), so thumbnails are kept in Truss Launcher's cache, keyed by the
//! file's path, size and time, and each screenshot is only decoded once. Screenshots are read,
//! never changed.

use futures::{SinkExt, Stream};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// Thumbnails are this wide (and 16:9 tall for 16:9 screenshots).
const THUMB_WIDTH: u32 = 384;

#[derive(Debug, Clone, PartialEq)]
pub struct Shot {
    pub path: PathBuf,
    pub modified: SystemTime,
    pub size: u64,
}

impl Shot {
    pub fn file_name(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// The song, from the name Clone Hero gives a screenshot
    /// ("clonehero-Revolution-Deathsquad-20261213235755-1.png" → "Revolution Deathsquad").
    pub fn title(&self) -> String {
        song_from_name(&self.file_name())
    }

    /// When it was taken, from the file's time ("14 Dec 2026, 04:57").
    pub fn when(&self) -> String {
        chrono::DateTime::<chrono::Local>::from(self.modified).format("%-d %b %Y, %H:%M").to_string()
    }
}

fn song_from_name(file: &str) -> String {
    let stem = file.rsplit_once('.').map_or(file, |(s, _)| s);
    let mut parts: Vec<&str> = stem.split('-').collect();
    if parts.first().is_some_and(|p| p.eq_ignore_ascii_case("clonehero")) {
        parts.remove(0);
    }
    // A trailing count ("-1") and the 14-digit time ("-20261213235755").
    if parts.len() > 1 && parts.last().is_some_and(|p| p.len() <= 3 && p.chars().all(|c| c.is_ascii_digit())) {
        parts.pop();
    }
    if parts.len() > 1 && parts.last().is_some_and(|p| p.len() == 14 && p.chars().all(|c| c.is_ascii_digit())) {
        parts.pop();
    }
    let t = parts.join(" ");
    if t.trim().is_empty() { stem.to_string() } else { t }
}

/// Every .png in these folders, newest first.
pub fn list(folders: &[PathBuf]) -> Vec<Shot> {
    let mut out = Vec::new();
    for f in folders {
        let Ok(rd) = std::fs::read_dir(f) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("png")) {
                continue;
            }
            let Ok(m) = e.metadata() else { continue };
            if m.is_file() {
                out.push(Shot { path: p, modified: m.modified().unwrap_or(SystemTime::UNIX_EPOCH), size: m.len() });
            }
        }
    }
    out.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| b.path.cmp(&a.path)));
    out
}

/// A screenshot's cached thumbnail.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Info {
    pub thumb: PathBuf,
    pub width: u32,
    pub height: u32,
}

fn cache_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "Truss Launcher").map(|d| d.cache_dir().join("thumbnails"))
}

fn key(s: &Shot) -> String {
    let t = s.modified.duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let h = blake3::hash(format!("{}|{}|{t}", s.path.display(), s.size).as_bytes());
    h.to_hex()[..24].to_string()
}

/// The cached thumbnail, making it first if need be.
pub fn prepare(s: &Shot) -> Result<Info, String> {
    let dir = cache_dir().ok_or("No cache folder")?;
    let k = key(s);
    let (json, thumb) = (dir.join(format!("{k}.json")), dir.join(format!("{k}.png")));
    if thumb.is_file()
        && let Some(info) = std::fs::read(&json).ok().and_then(|b| serde_json::from_slice::<Info>(&b).ok())
    {
        return Ok(info);
    }
    let img = image::open(&s.path).map_err(|e| format!("Couldn't open {}: {e}", s.file_name()))?.to_rgb8();
    let (width, height) = img.dimensions();
    let th = (THUMB_WIDTH * height / width.max(1)).max(1);
    let small = image::imageops::thumbnail(&img, THUMB_WIDTH, th);
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    small.save(&thumb).map_err(|e| format!("Couldn't save a thumbnail: {e}"))?;
    let info = Info { thumb, width, height };
    let _ = std::fs::write(&json, serde_json::to_vec(&info).unwrap_or_default());
    Ok(info)
}

/// Prepares screenshots a few at a time on other threads, reporting each as it's done.
pub fn prepare_all(shots: Vec<Shot>) -> impl Stream<Item = (PathBuf, Result<Info, String>)> {
    iced::stream::channel(64, async move |mut tx: futures::channel::mpsc::Sender<(PathBuf, Result<Info, String>)>| {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(2, 8);
        for batch in shots.chunks(threads) {
            let batch = batch.to_vec();
            let done = tokio::task::spawn_blocking(move || {
                std::thread::scope(|sc| {
                    let handles: Vec<_> = batch.iter().map(|s| sc.spawn(move || (s.path.clone(), prepare(s)))).collect();
                    handles.into_iter().filter_map(|h| h.join().ok()).collect::<Vec<_>>()
                })
            })
            .await
            .unwrap_or_default();
            for d in done {
                if tx.send(d).await.is_err() {
                    return;
                }
            }
        }
    })
}

/// "820,798".
pub fn grouped(n: i32) -> String {
    let digits = n.unsigned_abs().to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 { format!("-{out}") } else { out }
}

/// Opens Explorer with the file selected.
pub fn show_in_folder(p: &Path) -> std::io::Result<()> {
    std::process::Command::new("explorer").arg(format!("/select,{}", p.display())).spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn songs_from_file_names() {
        assert_eq!(song_from_name("clonehero-Revolution-Deathsquad-20261213235755-1.png"), "Revolution Deathsquad");
        assert_eq!(song_from_name("clonehero-zesty-ahh-moo-20260330010243.png"), "zesty ahh moo");
        assert_eq!(song_from_name("clonehero-Song-(Remix)-Underchart-20260423182520.png"), "Song (Remix) Underchart");
        assert_eq!(song_from_name("my picture.png"), "my picture");
        assert_eq!(song_from_name("20261213235755.png"), "20261213235755");
    }

    #[test]
    fn numbers() {
        assert_eq!(grouped(820_798), "820,798");
        assert_eq!(grouped(5), "5");
        assert_eq!(grouped(-1_234_567), "-1,234,567");
    }

    #[test]
    fn lists_newest_first() {
        let d = std::env::temp_dir().join(format!("truss-launcher-shots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("a.png"), "x").unwrap();
        std::fs::write(d.join("notes.txt"), "x").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(d.join("b.PNG"), "x").unwrap();
        let names: Vec<String> = list(&[d.clone()]).iter().map(Shot::file_name).collect();
        assert_eq!(names, ["b.PNG", "a.png"]);
        std::fs::remove_dir_all(&d).unwrap();
    }
}
