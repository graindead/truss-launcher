//! Closing a running game the way its own X button does, so it saves and shuts down by itself.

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
            let game = tokio::spawn(crate::play(exe, dir, args, pid.clone()));
            tokio::time::sleep(Duration::from_secs(12)).await;
            let id = pid.load(Ordering::SeqCst);
            assert!(id != 0, "no process id while running");
            assert!(super::ask_to_close(id), "no window to ask");
            let asked = Instant::now();
            let played = tokio::time::timeout(Duration::from_secs(15), game).await.expect("still running after 15 s").expect("task").expect("play");
            println!("closed after {:?}, {played} s played", asked.elapsed());
            assert_eq!(pid.load(Ordering::SeqCst), 0);
        });
    }
}
