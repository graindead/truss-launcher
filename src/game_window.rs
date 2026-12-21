//! Finding running games, whoever started them, and closing one the way its own X button does, so
//! it saves and shuts down by itself.

use std::path::PathBuf;

/// How often running games are looked for.
const LOOK_EVERY: std::time::Duration = std::time::Duration::from_secs(2);

/// A running Clone Hero.
#[derive(Debug, Clone, PartialEq)]
pub struct Game {
    pub pid: u32,
    pub exe: PathBuf,
    /// When it started (Unix seconds).
    pub started: u64,
}

/// The running games: at once, then whenever they change.
pub fn watch() -> impl futures::Stream<Item = Vec<Game>> {
    iced::stream::channel(4, async move |mut tx: futures::channel::mpsc::Sender<Vec<Game>>| {
        use futures::SinkExt;
        let mut last: Option<Vec<Game>> = None;
        loop {
            if let Ok(now) = tokio::task::spawn_blocking(running_games).await
                && last.as_ref() != Some(&now)
            {
                if tx.send(now.clone()).await.is_err() {
                    return;
                }
                last = Some(now);
            }
            tokio::time::sleep(LOOK_EVERY).await;
        }
    })
}

/// Every process running a `Clone Hero.exe`, by process id.
#[cfg(windows)]
pub fn running_games() -> Vec<Game> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Diagnostics::ToolHelp::{CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS};

    let mut games = Vec::new();
    // SAFETY: the entry's size is set as the calls need, and the snapshot is closed once.
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return games };
        let mut e = PROCESSENTRY32W { dwSize: size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut more = Process32FirstW(snap, &mut e).is_ok();
        while more {
            let len = e.szExeFile.iter().position(|&c| c == 0).unwrap_or(e.szExeFile.len());
            if String::from_utf16_lossy(&e.szExeFile[..len]).eq_ignore_ascii_case(crate::installs::EXE) {
                games.extend(look(e.th32ProcessID));
            }
            more = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    games.sort_by_key(|g| g.pid);
    games
}

/// Where a process's exe is and when it started.
#[cfg(windows)]
fn look(pid: u32) -> Option<Game> {
    use windows::Win32::Foundation::{CloseHandle, FILETIME};
    use windows::Win32::System::Threading::{GetProcessTimes, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    use windows::core::PWSTR;

    let mut path = vec![0u16; 32768];
    let mut len = path.len() as u32;
    let mut created = FILETIME::default();
    let (mut exited, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
    // SAFETY: every pointer is to a local that outlives the calls; `len` is the buffer's length.
    let ok = unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len).is_ok()
            && GetProcessTimes(process, &mut created, &mut exited, &mut kernel, &mut user).is_ok();
        let _ = CloseHandle(process);
        ok
    };
    // FILETIME counts 100 ns steps from 1601.
    let ticks = u64::from(created.dwHighDateTime) << 32 | u64::from(created.dwLowDateTime);
    ok.then(|| Game { pid, exe: PathBuf::from(String::from_utf16_lossy(&path[..len as usize])), started: (ticks / 10_000_000).saturating_sub(11_644_473_600) })
}

#[cfg(not(windows))]
pub fn running_games() -> Vec<Game> {
    Vec::new()
}

/// Asks the process's windows to close. False when it has none yet (still starting) or none
/// that took the request.
#[cfg(windows)]
pub fn ask_to_close(pid: u32) -> bool {
    use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowThreadProcessId, IsWindowVisible, PostMessageW, WM_CLOSE};
    use windows::core::BOOL;

    struct Ask {
        pid: u32,
        sent: bool,
    }

    unsafe extern "system" fn each(hwnd: HWND, ask: LPARAM) -> BOOL {
        // SAFETY: `ask` is the `Ask` below, which outlives EnumWindows; nothing else touches it.
        unsafe {
            let ask = &mut *(ask.0 as *mut Ask);
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            if pid == ask.pid && IsWindowVisible(hwnd).as_bool() {
                ask.sent |= PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0)).is_ok();
            }
        }
        true.into()
    }

    let mut ask = Ask { pid, sent: false };
    // SAFETY: EnumWindows calls `each` only before it returns, while `ask` is alive.
    unsafe {
        let _ = EnumWindows(Some(each), LPARAM(&mut ask as *mut Ask as isize));
    }
    ask.sent
}

#[cfg(not(windows))]
pub fn ask_to_close(_pid: u32) -> bool {
    false
}

#[cfg(all(test, windows))]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};

    /// Plays the game in TL_TEST_GAME (an exe), asks it to close, and waits for it to end.
    #[test]
    #[ignore = "starts a real game"]
    fn closes_a_game() {
        let exe = std::path::PathBuf::from(std::env::var("TL_TEST_GAME").expect("TL_TEST_GAME"));
        let dir = exe.parent().expect("folder").to_path_buf();
        let args = ["-screen-fullscreen", "0", "-screen-width", "640", "-screen-height", "360"].map(String::from).to_vec();
        let pid = Arc::new(AtomicU32::new(0));
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("runtime");
        rt.block_on(async {
            let game = tokio::spawn(crate::play(exe.clone(), dir, args, pid.clone()));
            tokio::time::sleep(Duration::from_secs(12)).await;
            let id = pid.load(Ordering::SeqCst);
            assert!(id != 0, "no process id while running");
            let found = super::running_games().into_iter().find(|g| g.pid == id).expect("not found running");
            assert_eq!(found.exe.canonicalize().expect("exe"), exe.canonicalize().expect("exe"));
            let age = std::time::UNIX_EPOCH.elapsed().expect("clock").as_secs() - found.started;
            assert!((11..=13).contains(&age), "started {age} s ago");
            assert!(super::ask_to_close(id), "no window to ask");
            let asked = Instant::now();
            let played = tokio::time::timeout(Duration::from_secs(15), game).await.expect("still running after 15 s").expect("task").expect("play");
            println!("closed after {:?}, {played} s played", asked.elapsed());
            assert_eq!(pid.load(Ordering::SeqCst), 0);
            assert!(super::running_games().iter().all(|g| g.pid != id));
        });
    }
}
