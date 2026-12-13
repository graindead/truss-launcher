//! Installing a version that GitHub only has as the game's own installer (1.0.0.4080 and
//! 1.0.0.4080-patch: `CloneHero-win64.exe`, an Inno Setup installer re-uploaded on 2025-10-10
//! with the patched build, Unity 2021.3.45f2).
//!
//! The installer is run hidden and without admin (Windows is told not to elevate it, and it runs
//! in Inno Setup's current-user mode) into a temporary folder. The game files are copied from
//! there into the folder the player picked, each checked against the version's official manifest
//! (dl.clonehero.net/versions/<version>-win64.json, BLAKE3), and the installer's own uninstaller
//! then removes what it set up. Found by testing on 2026-12-13, the installer also:
//! - writes `Documents\Clone Hero\Custom\README.txt` (the normal install's folder), which its
//!   uninstaller then deletes, and
//! - adds a Start menu shortcut `Clone Hero.lnk` and an uninstall entry for the current user.
//!
//! So those two files are backed up first and put back afterwards, folders it made there are
//! removed again if empty, and it isn't run at all if Clone Hero is already installed for this
//! Windows user by the same installer (removing the temporary copy would remove that entry too).

use crate::releases::{Asset, Event};
use futures::SinkExt;
use futures::channel::mpsc::Sender;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The installer's Inno Setup AppId, as its uninstall entry is named.
const UNINSTALL_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\{7AB59751-7472-4CE0-BF7A-463B21A45046}_is1";
/// The installer's own files, not the game's.
const SKIP: [&str; 3] = ["unins000.exe", "unins000.dat", ".fullInstall"];

pub async fn install(tag: &str, asset: &Asset, dest: &Path, portable: bool, tx: &mut Sender<Event>) -> Result<(), String> {
    if !cfg!(windows) {
        return Err("This version only comes as a Windows installer.".into());
    }
    if std::fs::read_dir(dest).is_ok_and(|mut d| d.next().is_some()) {
        return Err("Pick an empty folder (or a new one) to install into".into());
    }
    let version = asset.manifest.clone().ok_or("There's no official file list to check this installer against.")?;
    // Before downloading 300 MB: the list to check against, and whether it's safe to run.
    let files = crate::official::manifest(&version).await?;
    if installed_for_user() {
        return Err("Clone Hero is already installed for your Windows user by its own installer (it's in Apps & features). \
                    Truss Launcher won't run that installer alongside it, because tidying up afterwards would remove that install's entry."
            .into());
    }
    let exe = crate::releases::fetch_zip(tag, asset, tx).await?;
    let _ = tx.send(Event::RunningInstaller).await;
    let (e, d, progress) = (exe.clone(), dest.to_path_buf(), tx.clone());
    let result = tokio::task::spawn_blocking(move || run(&e, &d, &version, &files, portable, progress)).await.map_err(|e| e.to_string())?;
    if result.is_ok() {
        let _ = std::fs::remove_file(&exe);
    }
    result
}

fn run(exe: &Path, dest: &Path, version: &str, files: &[crate::official::File], portable: bool, progress: Sender<Event>) -> Result<(), String> {
    let cache = directories::ProjectDirs::from("", "", "Truss Launcher").ok_or("No folder for temporary files")?.cache_dir().to_path_buf();
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
    let staging = cache.join(format!("installer-{}-{stamp}", std::process::id()));
    std::fs::create_dir_all(&cache).map_err(|e| format!("Couldn't make {}: {e}", cache.display()))?;

    // What the installer touches outside its folder, as it was before.
    let docs = directories::UserDirs::new().and_then(|u| u.document_dir().map(Path::to_path_buf));
    let ch_docs = docs.map(|d| d.join("Clone Hero"));
    let mut kept: Vec<Kept> = Vec::new();
    if let Some(d) = &ch_docs {
        kept.push(Kept::file(d.join("Custom").join("README.txt")));
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        kept.push(Kept::file(PathBuf::from(appdata).join(r"Microsoft\Windows\Start Menu\Programs\Clone Hero.lnk")));
    }
    let made_dirs: Vec<PathBuf> = ch_docs.iter().flat_map(|d| [d.join("Custom"), d.clone()]).filter(|d| !d.exists()).collect();

    let installed = run_hidden(exe, &["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART", "/NOICONS", "/CURRENTUSER"], Some(&staging), Duration::from_secs(15 * 60));
    let copied = installed.and_then(|()| copy_checked(&staging, dest, version, files, &progress));

    // Always tidy up, whatever happened above.
    let uninstaller = staging.join("unins000.exe");
    if uninstaller.is_file() {
        let _ = run_hidden(&uninstaller, &["/VERYSILENT", "/SUPPRESSMSGBOXES", "/NORESTART"], None, Duration::from_secs(5 * 60));
        // The uninstaller hands over to a copy of itself and returns at once; wait for it to finish.
        let until = Instant::now() + Duration::from_secs(90);
        while uninstaller.exists() && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(500));
        }
    }
    let _ = std::fs::remove_dir_all(&staging);
    if installed_for_user() {
        // Ours (it wasn't there before): don't leave a dead entry in Apps & features.
        let _ = hidden(std::process::Command::new("reg").args(["delete", UNINSTALL_KEY, "/f"])).status();
    }
    for k in &kept {
        k.restore();
    }
    for d in &made_dirs {
        let _ = std::fs::remove_dir(d); // only if empty
    }

    if let Err(e) = copied {
        // The folder was empty or new: don't leave half an install in it.
        if let Ok(rd) = std::fs::read_dir(dest) {
            for e in rd.flatten() {
                let p = e.path();
                let _ = if p.is_dir() { std::fs::remove_dir_all(&p) } else { std::fs::remove_file(&p) };
            }
        }
        return Err(e);
    }
    if portable {
        crate::installs::make_portable(dest).map_err(|e| format!("Installed, but couldn't make it portable: {e}"))?;
    }
    Ok(())
}

/// Copies the installed game from `staging` to `dest`: every file except the installer's own,
/// with every file on the manifest checked (BLAKE3) and none of them missing.
fn copy_checked(staging: &Path, dest: &Path, version: &str, files: &[crate::official::File], progress: &Sender<Event>) -> Result<(), String> {
    let send = |e: Event| {
        let _ = futures::executor::block_on(progress.clone().send(e));
    };
    let mut all = Vec::new();
    walk(staging, staging, &mut all).map_err(|e| format!("Couldn't read what the installer made: {e}"))?;
    all.retain(|rel| !SKIP.iter().any(|s| rel.eq_ignore_ascii_case(s)));
    if !all.iter().any(|rel| rel.eq_ignore_ascii_case(crate::installs::EXE)) {
        return Err(format!("The installer finished, but there's no {} from it", crate::installs::EXE));
    }
    let want: std::collections::HashMap<&str, &str> = files.iter().map(|f| (f.path.as_str(), f.checksum.as_str())).collect();
    let mut matched = 0;
    for (i, rel) in all.iter().enumerate() {
        if i % 8 == 0 {
            send(Event::Unpacking(i, all.len()));
        }
        let Some(rel_path) = crate::official::inside(rel) else { continue };
        let (from, to) = (staging.join(&rel_path), dest.join(&rel_path));
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("Couldn't make {}: {e}", parent.display()))?;
        }
        std::fs::copy(&from, &to).map_err(|e| format!("Couldn't copy {rel}: {e}"))?;
        if let Some(sum) = want.get(rel.as_str()) {
            if crate::files::hash_file(&to).ok().as_deref() != Some(*sum) {
                return Err(format!("{rel} from GitHub's installer isn't the file Clone Hero lists for {version}, so it wasn't installed."));
            }
            matched += 1;
        }
    }
    if matched != files.len() {
        return Err(format!("GitHub's installer is missing {} of the files Clone Hero lists for {version}, so it wasn't installed.", files.len() - matched));
    }
    send(Event::Unpacking(all.len(), all.len()));
    Ok(())
}

/// Every file under `dir`, as paths relative to `root` with forward slashes.
fn walk(root: &Path, dir: &Path, out: &mut Vec<String>) -> std::io::Result<()> {
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        if p.is_dir() {
            walk(root, &p, out)?;
        } else if let Ok(rel) = p.strip_prefix(root) {
            out.push(rel.to_string_lossy().replace('\\', "/"));
        }
    }
    Ok(())
}

/// A file the installer may change or delete, with what it held before (None: it wasn't there).
struct Kept {
    path: PathBuf,
    before: Option<Vec<u8>>,
}

impl Kept {
    fn file(path: PathBuf) -> Kept {
        let before = std::fs::read(&path).ok();
        Kept { path, before }
    }

    /// Puts it back as it was: rewritten if it changed or went, removed if it wasn't there.
    fn restore(&self) {
        match &self.before {
            Some(bytes) if std::fs::read(&self.path).ok().as_ref() != Some(bytes) => {
                if let Some(parent) = self.path.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::write(&self.path, bytes);
            }
            Some(_) => {}
            None => {
                let _ = std::fs::remove_file(&self.path);
            }
        }
    }
}

/// Whether the installer's uninstall entry exists for this Windows user.
fn installed_for_user() -> bool {
    hidden(std::process::Command::new("reg").args(["query", UNINSTALL_KEY])).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success())
}

/// No console window flashing up for helper programs.
fn hidden(c: &mut std::process::Command) -> &mut std::process::Command {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

/// Runs an installer or uninstaller without admin and waits for it (up to `limit`). `dir` is
/// passed as `/DIR="..."`.
fn run_hidden(exe: &Path, args: &[&str], dir: Option<&Path>, limit: Duration) -> Result<(), String> {
    let mut c = std::process::Command::new(exe);
    // Run as the user, not elevated: no admin prompt; the installer then installs for this user.
    c.env("__COMPAT_LAYER", "RunAsInvoker").args(args);
    if let Some(d) = dir {
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            c.raw_arg(format!("/DIR=\"{}\"", d.display()));
        }
        #[cfg(not(windows))]
        c.arg(format!("/DIR={}", d.display()));
    }
    let mut child = hidden(&mut c).spawn().map_err(|e| format!("Couldn't start {}: {e}", exe.display()))?;
    let until = Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(s)) if s.success() => return Ok(()),
            Ok(Some(s)) => return Err(format!("Clone Hero's installer stopped with code {}", s.code().unwrap_or(-1))),
            Ok(None) if Instant::now() > until => {
                let _ = child.kill();
                return Err("Clone Hero's installer took too long and was stopped".into());
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(300)),
            Err(e) => return Err(e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kept_files_go_back() {
        let dir = std::env::temp_dir().join(format!("truss-launcher-kept-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (had, new) = (dir.join("README.txt"), dir.join("Clone Hero.lnk"));
        std::fs::write(&had, "mine").unwrap();
        let (k1, k2) = (Kept::file(had.clone()), Kept::file(new.clone()));
        std::fs::remove_file(&had).unwrap(); // the uninstaller deletes it
        std::fs::write(&new, "installer's").unwrap(); // the installer makes one
        k1.restore();
        k2.restore();
        assert_eq!(std::fs::read_to_string(&had).unwrap(), "mine");
        assert!(!new.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// Live: installs 1.0.0.4080-patch through GitHub's installer into a temp folder (no admin),
    /// checked against the official manifest, then checks nothing was left behind. Cleans up.
    /// `cargo test --release -- --ignored --nocapture live_installer`
    #[test]
    #[ignore]
    fn live_installer() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        rt.block_on(async {
            let c = crate::releases::catalog().await.unwrap();
            let r = c.releases.iter().find(|r| r.version == "1.0.0.4080-patch").expect("4080-patch listed");
            let asset = r.asset.clone().unwrap();
            println!("{} via {:?}, checked against {:?}", r.version, asset.kind, asset.manifest);
            let dest = std::env::temp_dir().join(format!("truss-launcher-installer-live-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dest);
            let (mut tx, _rx) = futures::channel::mpsc::channel(1 << 16);
            let t = Instant::now();
            let res = install(&r.tag, &asset, &dest, true, &mut tx).await;
            println!("install: {res:?} in {:?}", t.elapsed());
            println!("left for this user: uninstall entry {}, start menu shortcut {}", installed_for_user(), PathBuf::from(std::env::var_os("APPDATA").unwrap()).join(r"Microsoft\Windows\Start Menu\Programs\Clone Hero.lnk").exists());
            for e in std::fs::read_dir(&dest).into_iter().flatten().flatten() {
                println!("  {}", e.file_name().to_string_lossy());
            }
            let _ = std::fs::remove_dir_all(&dest);
            res.unwrap();
        });
    }
}
