//! Windows 11's frame around the window, as in Truss (its backdrop.rs): rounded corners (Windows
//! only rounds windows that use its own title bar unless asked), no border line, and dark mode
//! for a dark theme. Windows 10 ignores what it doesn't have.

/// Applies the frame to the window `hwnd`, for a theme with background `bg` and text `text`
/// (0-255 RGB).
#[cfg(windows)]
pub fn apply(hwnd: u64, bg: [u8; 3], text: [u8; 3]) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DWMWINDOWATTRIBUTE, DwmSetWindowAttribute,
    };

    let hwnd = HWND(hwnd as usize as *mut core::ffi::c_void);
    // COLORREF: 0x00BBGGRR.
    let colorref = |c: [u8; 3]| (c[2] as u32) << 16 | (c[1] as u32) << 8 | c[0] as u32;
    let dark = u32::from(bg.iter().map(|&v| u32::from(v)).sum::<u32>() < 3 * 128);
    let set = |attr: DWMWINDOWATTRIBUTE, v: u32| {
        // SAFETY: every attribute set here takes a 4-byte value, and `v` outlives the call.
        unsafe {
            // Fails harmlessly on Windows versions without the attribute.
            let _ = DwmSetWindowAttribute(hwnd, attr, &v as *const u32 as *const _, 4);
        }
    };
    set(DWMWA_USE_IMMERSIVE_DARK_MODE, dark);
    set(DWMWA_CAPTION_COLOR, colorref(bg));
    // No border line (DWMWA_COLOR_NONE): the window's shadow already marks its edge.
    set(DWMWA_BORDER_COLOR, 0xFFFF_FFFE);
    set(DWMWA_TEXT_COLOR, colorref(text));
    set(DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND.0 as u32);
}

#[cfg(not(windows))]
pub fn apply(_hwnd: u64, _bg: [u8; 3], _text: [u8; 3]) {}
