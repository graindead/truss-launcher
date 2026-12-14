//! Copying Clone Hero's settings from one install to another.
//!
//! An install keeps its settings in its data folder: `PlayerData` inside a portable install,
//! `Documents\Clone Hero` for normal ones (all normal installs share it). What's copied:
//! `settings.ini`, `profiles.ini` (colour profile, highway, note speed, lefty flip...) and the
//! `Custom` folder (colour profiles, highways, backgrounds, icons). Keybinds aren't files: the game
//! keeps them in the registry, shared by every install already.
//!
//! `settings.ini` names folders by full path. The songs folders (`[directories]`) are kept as
//! they were unless asked for; the song cache file and custom content folders always are, so each
//! install keeps pointing at its own.
//!
//! Everything replaced is backed up first, and the last copy can be undone.
//!
//! It also reads and sets an install's songs folders (`[directories]` in settings.ini), and keeps
//! folders that are turned off in a list of its own so they can be turned back on.

use std::path::{Path, PathBuf};

const FILES: [&str; 2] = ["settings.ini", "profiles.ini"];
const CUSTOM: &str = "Custom";
const BACKUPS: &str = ".truss-launcher";
const BACKUP_PREFIX: &str = "settings-backup-";
/// Lists the files a copy added (new to the install), so undo can take them out again.
const ADDED: &str = "added.txt";

/// Where an install keeps its settings.
pub fn data_dir(install_dir: &Path, portable: bool) -> Option<PathBuf> {
    if portable {
        Some(install_dir.join("PlayerData"))
    } else {
        directories::UserDirs::new().and_then(|u| u.document_dir().map(|d| d.join("Clone Hero")))
    }
}

/// What a copy did, for the status line.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Copied {
    pub files: usize,
    pub custom: usize,
}

/// Copies the settings in data folder `from` into data folder `to`.
pub fn copy(from: &Path, to: &Path, songs_folders: bool) -> Result<Copied, String> {
    if crate::installs::key(from) == crate::installs::key(to) {
        return Err("Both installs keep their settings in the same folder.".into());
    }
    if !FILES.iter().any(|f| from.join(f).is_file()) {
        return Err(format!("There are no settings in {} yet. Start that install once first.", from.display()));
    }
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
    let backup = to.join(BACKUPS).join(format!("{BACKUP_PREFIX}{stamp}"));
    std::fs::create_dir_all(&backup).map_err(|e| format!("Couldn't make the backup folder: {e}"))?;
    let mut added: Vec<String> = Vec::new();
    let mut done = Copied::default();

    let mut write = |rel: &str, bytes: &[u8]| -> Result<(), String> {
        let dest = to.join(rel);
        if dest.is_file() {
            let keep = backup.join(rel);
            if let Some(p) = keep.parent() {
                std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
            }
            std::fs::copy(&dest, &keep).map_err(|e| format!("Couldn't back up {rel}: {e}"))?;
        } else {
            added.push(rel.to_string());
        }
        if let Some(p) = dest.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        std::fs::write(&dest, bytes).map_err(|e| format!("Couldn't write {rel}: {e}"))
    };

    for f in FILES {
        let Ok(src) = std::fs::read(from.join(f)) else { continue };
        let bytes = if f == "settings.ini" {
            let old = std::fs::read(to.join(f)).unwrap_or_default();
            merge_settings(&String::from_utf8_lossy(&src), &String::from_utf8_lossy(&old), songs_folders).into_bytes()
        } else {
            src
        };
        write(f, &bytes)?;
        done.files += 1;
    }

    let custom = from.join(CUSTOM);
    for rel in walk(&custom) {
        let src = custom.join(&rel);
        let rel = format!("{CUSTOM}/{}", rel.to_string_lossy().replace('\\', "/"));
        // Same file already there: nothing to do (and nothing to back up).
        let dest = to.join(&rel);
        if dest.is_file() && same_file(&src, &dest) {
            continue;
        }
        let bytes = std::fs::read(&src).map_err(|e| format!("Couldn't read {rel}: {e}"))?;
        write(&rel, &bytes)?;
        done.custom += 1;
    }

    std::fs::write(backup.join(ADDED), added.join("\n")).map_err(|e| e.to_string())?;
    Ok(done)
}

/// The songs folders an install's settings.ini lists (`[directories] path0`, `path1`...), in order.
pub fn songs_folders(data: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(data.join("settings.ini")) else { return Vec::new() };
    let mut in_dirs = false;
    let mut found: Vec<(u32, String)> = Vec::new();
    for line in text.lines() {
        if let Some(name) = section_name(line) {
            in_dirs = name.eq_ignore_ascii_case("directories");
            continue;
        }
        if !in_dirs {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else { continue };
        let (k, v) = (k.trim(), v.trim());
        if let Some(n) = k.strip_prefix("path").and_then(|n| n.parse::<u32>().ok()) {
            if !v.is_empty() {
                found.push((n, v.to_string()));
            }
        }
    }
    found.sort_by_key(|(n, _)| *n);
    found.into_iter().map(|(_, v)| v).collect()
}

/// Rewrites the `[directories]` section of an install's settings.ini to list `folders`, leaving
/// every other line as it was. The game has to have made its settings.ini first.
pub fn set_songs_folders(data: &Path, folders: &[String]) -> Result<(), String> {
    let path = data.join("settings.ini");
    let bytes = std::fs::read(&path).map_err(|_| "This install has no settings yet. Start it once, then pick its songs folders here.".to_string())?;
    let text = String::from_utf8(bytes).map_err(|_| "Its settings.ini isn't UTF-8, so it's left alone.".to_string())?;
    std::fs::write(&path, with_songs_folders(&text, folders)).map_err(|e| format!("Couldn't save settings.ini: {e}"))
}

fn with_songs_folders(text: &str, folders: &[String]) -> String {
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let body: Vec<String> = if folders.is_empty() {
        vec!["path0 = ".to_string()]
    } else {
        folders.iter().enumerate().map(|(i, f)| format!("path{i} = {f}")).collect()
    };
    let mut out: Vec<String> = Vec::new();
    let mut in_dirs = false;
    let mut seen = false;
    for line in text.lines() {
        if let Some(name) = section_name(line) {
            in_dirs = name.eq_ignore_ascii_case("directories") && !seen;
            out.push(line.to_string());
            if in_dirs {
                seen = true;
                out.extend(body.iter().cloned());
            }
            continue;
        }
        // The old folder lines go; blank lines and anything else in the section stay.
        if in_dirs && key_name(line).is_some_and(|k| k.len() > 4 && k[..4].eq_ignore_ascii_case("path") && k[4..].parse::<u32>().is_ok()) {
            continue;
        }
        out.push(line.to_string());
    }
    if !seen {
        while out.last().is_some_and(|l| l.trim().is_empty()) {
            out.pop();
        }
        if !out.is_empty() {
            out.push(String::new());
        }
        out.push("[directories]".into());
        out.extend(body);
    }
    let mut s = out.join(nl);
    s.push_str(nl);
    s
}

/// A songs folder in the launcher's list: on (in settings.ini, so the game scans it) or off.
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct SongsFolder {
    pub path: String,
    pub on: bool,
}

/// Where the launcher keeps the songs folders list with the ones that are off, next to the
/// settings (so normal installs, which share their settings, share it too). settings.ini only
/// lists the ones that are on.
fn songs_list_path(data: &Path) -> PathBuf {
    data.join(BACKUPS).join("songs-folders.json")
}

fn same_folder(a: &str, b: &str) -> bool {
    crate::installs::key(Path::new(a)) == crate::installs::key(Path::new(b))
}

/// The songs folders, on and off, in the order they were listed. What settings.ini says wins:
/// a folder the game lists is on (one added in the game is added at the end), and one the list
/// had on that the game no longer lists is dropped.
pub fn songs_list(data: &Path) -> Vec<SongsFolder> {
    let active = songs_folders(data);
    let stored: Vec<SongsFolder> = std::fs::read(songs_list_path(data)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
    let mut out: Vec<SongsFolder> = Vec::new();
    for s in stored {
        if out.iter().any(|o| same_folder(&o.path, &s.path)) {
            continue;
        }
        let listed = active.iter().any(|a| same_folder(a, &s.path));
        if listed || !s.on {
            out.push(SongsFolder { path: s.path, on: listed });
        }
    }
    for a in active {
        if !out.iter().any(|o| same_folder(&o.path, &a)) {
            out.push(SongsFolder { path: a, on: true });
        }
    }
    out
}

/// Saves the list: the folders that are on go into settings.ini, in order, and the whole list is
/// kept for the launcher (or its file removed when every folder is on).
pub fn set_songs_list(data: &Path, list: &[SongsFolder]) -> Result<(), String> {
    let on: Vec<String> = list.iter().filter(|f| f.on).map(|f| f.path.clone()).collect();
    set_songs_folders(data, &on)?;
    let p = songs_list_path(data);
    if list.iter().all(|f| f.on) {
        let _ = std::fs::remove_file(&p);
        let _ = std::fs::remove_dir(data.join(BACKUPS)); // only if empty
        return Ok(());
    }
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    std::fs::write(&p, serde_json::to_vec_pretty(list).unwrap_or_default()).map_err(|e| format!("Couldn't save the songs folders list: {e}"))
}

/// The newest copy's backup in a data folder, if there's one to undo.
pub fn last_backup(to: &Path) -> Option<PathBuf> {
    let mut all: Vec<PathBuf> = std::fs::read_dir(to.join(BACKUPS))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir() && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(BACKUP_PREFIX)))
        .collect();
    all.sort();
    all.pop()
}

/// Undoes the last copy into `to`: puts back what it replaced and takes out what it added.
pub fn undo(to: &Path) -> Result<(), String> {
    let backup = last_backup(to).ok_or("There's no copy to undo.")?;
    let added = std::fs::read_to_string(backup.join(ADDED)).unwrap_or_default();
    for rel in added.lines().filter(|l| !l.is_empty()) {
        if safe(rel) {
            let _ = std::fs::remove_file(to.join(rel));
        }
    }
    for rel in walk(&backup) {
        let r = rel.to_string_lossy().replace('\\', "/");
        if r == ADDED {
            continue;
        }
        let dest = to.join(&rel);
        if let Some(p) = dest.parent() {
            std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
        }
        std::fs::copy(backup.join(&rel), &dest).map_err(|e| format!("Couldn't put back {r}: {e}"))?;
    }
    std::fs::remove_dir_all(&backup).map_err(|e| e.to_string())?;
    let _ = std::fs::remove_dir(to.join(BACKUPS)); // only if empty
    Ok(())
}

/// A relative path that stays inside the folder.
fn safe(rel: &str) -> bool {
    let p = Path::new(rel);
    !p.is_absolute() && p.components().all(|c| matches!(c, std::path::Component::Normal(_)))
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(x), Ok(y)) if x.len() == y.len() => std::fs::read(a).ok() == std::fs::read(b).ok(),
        _ => false,
    }
}

/// Every file under `root`, relative to it.
fn walk(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![PathBuf::new()];
    while let Some(rel) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(root.join(&rel)) else { continue };
        for e in rd.flatten() {
            let r = rel.join(e.file_name());
            match e.file_type() {
                Ok(t) if t.is_dir() => stack.push(r),
                Ok(t) if t.is_file() => out.push(r),
                _ => {}
            }
        }
    }
    out.sort();
    out
}

/// The source's settings.ini, with the target's own folders kept: the song cache file and custom
/// content folders always, and the songs folders unless `songs_folders`. A folder setting the
/// target doesn't have yet is left out, so the game uses its default.
fn merge_settings(src: &str, old: &str, songs_folders: bool) -> String {
    let mut keep_sections = vec!["custom_content_directories"];
    if !songs_folders {
        keep_sections.push("directories");
    }
    let old_section = |name: &str| -> Option<Vec<&str>> {
        let mut lines = old.lines();
        lines.find(|l| section_name(l).is_some_and(|s| s.eq_ignore_ascii_case(name)))?;
        Some(lines.take_while(|l| section_name(l).is_none()).collect())
    };
    let old_value = |section: &str, key: &str| -> Option<String> {
        old_section(section)?.into_iter().find(|l| key_name(l).is_some_and(|k| k.eq_ignore_ascii_case(key))).map(str::to_string)
    };

    let mut out: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut skipping = false;
    for line in src.lines() {
        if let Some(name) = section_name(line) {
            current = name.to_ascii_lowercase();
            skipping = keep_sections.contains(&current.as_str());
            if skipping {
                if let Some(body) = old_section(&current) {
                    out.push(line.to_string());
                    out.extend(body.into_iter().map(str::to_string));
                } else {
                    // Drop the blank line before a section that's left out.
                    while out.last().is_some_and(|l| l.trim().is_empty()) {
                        out.pop();
                    }
                    out.push(String::new());
                }
            } else {
                out.push(line.to_string());
            }
            continue;
        }
        if skipping {
            continue;
        }
        if current == "game" && key_name(line).is_some_and(|k| k.eq_ignore_ascii_case("cache_file")) {
            if let Some(l) = old_value("game", "cache_file") {
                out.push(l);
            }
            continue;
        }
        out.push(line.to_string());
    }
    let mut s = out.join("\r\n");
    while s.ends_with("\r\n\r\n") {
        s.truncate(s.len() - 2);
    }
    if !s.ends_with("\r\n") {
        s.push_str("\r\n");
    }
    s
}

fn section_name(line: &str) -> Option<&str> {
    let t = line.trim();
    t.strip_prefix('[')?.strip_suffix(']')
}

fn key_name(line: &str) -> Option<&str> {
    let (k, _) = line.split_once('=')?;
    Some(k.trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = "[game]\r\nnote_speed = 9\r\ncache_file = src.bin\r\n\r\n[directories]\r\npath0 = C:\\src\\Songs\r\n\r\n[video]\r\nfps = 240\r\n\r\n[custom_content_directories]\r\npath0 = C:\\src\\Custom\r\n";

    #[test]
    fn keeps_the_targets_folders() {
        let old = "[game]\r\ncache_file = mine.bin\r\n\r\n[directories]\r\npath0 = D:\\Tourney\r\n";
        let m = merge_settings(SRC, old, false);
        assert!(m.contains("note_speed = 9") && m.contains("fps = 240"));
        assert!(m.contains("cache_file = mine.bin") && !m.contains("src.bin"));
        assert!(m.contains("path0 = D:\\Tourney") && !m.contains("C:\\src\\Songs"));
        // The target had no custom content folders: left out, so the game uses its default.
        assert!(!m.contains("custom_content_directories") && !m.contains("C:\\src\\Custom"));

        let m = merge_settings(SRC, old, true);
        assert!(m.contains("C:\\src\\Songs") && !m.contains("D:\\Tourney"));

        // A fresh install: no folders of its own, so none are copied.
        let m = merge_settings(SRC, "", false);
        assert!(!m.contains("[directories]") && !m.contains("cache_file") && m.contains("[video]"));
    }

    #[test]
    fn songs_folders_round_trip() {
        let ini = "[game]\r\nnote_speed = 9\r\n\r\n[directories]\r\npath1 = D:\\B\r\npath0 = C:\\A\r\npath2 = \r\n\r\n[video]\r\nfps = 240\r\n";
        let dir = std::env::temp_dir().join(format!("truss-launcher-songs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(set_songs_folders(&dir, &["X".into()]).is_err(), "no settings.ini: left alone");
        std::fs::write(dir.join("settings.ini"), ini).unwrap();
        assert_eq!(songs_folders(&dir), ["C:\\A", "D:\\B"]);

        set_songs_folders(&dir, &["C:\\A".into(), "E:\\New".into(), "D:\\B".into()]).unwrap();
        let s = std::fs::read_to_string(dir.join("settings.ini")).unwrap();
        assert_eq!(s, "[game]\r\nnote_speed = 9\r\n\r\n[directories]\r\npath0 = C:\\A\r\npath1 = E:\\New\r\npath2 = D:\\B\r\n\r\n[video]\r\nfps = 240\r\n");
        assert_eq!(songs_folders(&dir), ["C:\\A", "E:\\New", "D:\\B"]);

        set_songs_folders(&dir, &[]).unwrap();
        assert!(songs_folders(&dir).is_empty());
        assert!(std::fs::read_to_string(dir.join("settings.ini")).unwrap().contains("[directories]\r\npath0 = \r\n"));

        // No [directories] section yet: one is added at the end.
        assert_eq!(with_songs_folders("[game]\r\nx = 1\r\n\r\n", &["F:\\S".into()]), "[game]\r\nx = 1\r\n\r\n[directories]\r\npath0 = F:\\S\r\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn songs_folders_on_and_off() {
        let dir = std::env::temp_dir().join(format!("truss-launcher-songs-off-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("settings.ini"), "[directories]\r\npath0 = C:\\A\r\npath1 = D:\\B\r\npath2 = E:\\C\r\n").unwrap();
        let f = |p: &str, on: bool| SongsFolder { path: p.into(), on };
        assert_eq!(songs_list(&dir), [f("C:\\A", true), f("D:\\B", true), f("E:\\C", true)]);

        // B off: out of settings.ini, still in its place in the list.
        set_songs_list(&dir, &[f("C:\\A", true), f("D:\\B", false), f("E:\\C", true)]).unwrap();
        assert_eq!(songs_folders(&dir), ["C:\\A", "E:\\C"]);
        assert_eq!(songs_list(&dir), [f("C:\\A", true), f("D:\\B", false), f("E:\\C", true)]);

        // The game dropped C and added F: the list follows it, B stays off.
        set_songs_folders(&dir, &["C:\\A".into(), "F:\\New".into()]).unwrap();
        assert_eq!(songs_list(&dir), [f("C:\\A", true), f("D:\\B", false), f("F:\\New", true)]);

        // All back on: the launcher's file goes.
        set_songs_list(&dir, &[f("C:\\A", true), f("D:\\B", true), f("F:\\New", true)]).unwrap();
        assert_eq!(songs_folders(&dir), ["C:\\A", "D:\\B", "F:\\New"]);
        assert!(!songs_list_path(&dir).exists() && !dir.join(BACKUPS).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn copies_and_undoes() {
        let base = std::env::temp_dir().join(format!("truss-launcher-settings-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (from, to) = (base.join("from"), base.join("to"));
        std::fs::create_dir_all(from.join("Custom/Colors")).unwrap();
        std::fs::create_dir_all(to.join("Custom/Colors")).unwrap();
        std::fs::write(from.join("settings.ini"), SRC).unwrap();
        std::fs::write(from.join("profiles.ini"), "[profile0]\r\nlefty_flip = 1\r\n").unwrap();
        std::fs::write(from.join("Custom/Colors/Mine.ini"), "new").unwrap();
        std::fs::write(from.join("Custom/Colors/Same.ini"), "same").unwrap();
        std::fs::write(to.join("settings.ini"), "[game]\r\ncache_file = mine.bin\r\n").unwrap();
        std::fs::write(to.join("Custom/Colors/Mine.ini"), "old").unwrap();
        std::fs::write(to.join("Custom/Colors/Same.ini"), "same").unwrap();
        std::fs::write(to.join("Custom/Colors/Theirs.ini"), "keep").unwrap();

        assert!(copy(&from, &from, false).is_err());
        let done = copy(&from, &to, false).unwrap();
        assert_eq!(done, Copied { files: 2, custom: 1 });
        assert_eq!(std::fs::read_to_string(to.join("Custom/Colors/Mine.ini")).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(to.join("Custom/Colors/Theirs.ini")).unwrap(), "keep");
        assert!(std::fs::read_to_string(to.join("settings.ini")).unwrap().contains("note_speed = 9"));
        assert!(to.join("profiles.ini").is_file());

        undo(&to).unwrap();
        assert_eq!(std::fs::read_to_string(to.join("settings.ini")).unwrap(), "[game]\r\ncache_file = mine.bin\r\n");
        assert_eq!(std::fs::read_to_string(to.join("Custom/Colors/Mine.ini")).unwrap(), "old");
        assert!(!to.join("profiles.ini").exists());
        assert!(last_backup(&to).is_none() && !to.join(BACKUPS).exists());
        std::fs::remove_dir_all(&base).unwrap();
    }
}
