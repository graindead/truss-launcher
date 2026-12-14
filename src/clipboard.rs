//! Putting a screenshot on the Windows clipboard, three ways at once, so it pastes anywhere:
//! - as the file (`CF_HDROP`): Discord and Explorer paste it as an upload or a copy of the file;
//! - as PNG bytes (the registered "PNG" format): browsers and most chat apps paste the picture;
//! - as a bitmap (`CF_DIB`): Paint, image editors and Office paste the picture.

use std::path::Path;

#[cfg(windows)]
pub fn copy_image(path: &Path) -> Result<(), String> {
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData};
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    use windows::core::w;

    const CF_DIB: u32 = 8;
    const CF_HDROP: u32 = 15;

    let png = std::fs::read(path).map_err(|e| format!("Couldn't read the screenshot: {e}"))?;
    let dib = dib(&png)?;
    let drop = drop_files(path);

    /// Moveable global memory holding `bytes`, as the clipboard wants it.
    fn global(bytes: &[u8]) -> Result<HGLOBAL, String> {
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len()).map_err(|e| e.to_string())?;
            let p = GlobalLock(h) as *mut u8;
            if p.is_null() {
                let _ = GlobalFree(Some(h));
                return Err("Couldn't get memory for the clipboard".into());
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len());
            let _ = GlobalUnlock(h);
            Ok(h)
        }
    }

    unsafe {
        // Another program may have the clipboard open for a moment.
        let mut opened = false;
        for _ in 0..10 {
            if OpenClipboard(None).is_ok() {
                opened = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
        if !opened {
            return Err("The clipboard is busy; try again.".into());
        }
        let result = (|| -> Result<(), String> {
            EmptyClipboard().map_err(|e| e.to_string())?;
            let png_format = RegisterClipboardFormatW(w!("PNG"));
            for (format, bytes) in [(CF_HDROP, &drop), (png_format, &png), (CF_DIB, &dib)] {
                if format == 0 {
                    continue;
                }
                let h = global(bytes)?;
                // On success the clipboard owns the memory; otherwise it's ours to free.
                if SetClipboardData(format, Some(HANDLE(h.0))).is_err() {
                    let _ = GlobalFree(Some(h));
                }
            }
            Ok(())
        })();
        let _ = CloseClipboard();
        result
    }
}

#[cfg(not(windows))]
pub fn copy_image(_path: &Path) -> Result<(), String> {
    Err("Copying pictures is only on Windows for now.".into())
}

/// The picture as a packed device-independent bitmap: a BITMAPINFOHEADER, then 32-bit BGRA rows
/// from the bottom up.
fn dib(png: &[u8]) -> Result<Vec<u8>, String> {
    let img = image::load_from_memory(png).map_err(|e| format!("Couldn't read the screenshot: {e}"))?.to_rgba8();
    let (w, h) = img.dimensions();
    let mut out = Vec::with_capacity(40 + (w * h * 4) as usize);
    out.extend_from_slice(&40u32.to_le_bytes()); // biSize
    out.extend_from_slice(&(w as i32).to_le_bytes());
    out.extend_from_slice(&(h as i32).to_le_bytes()); // positive: bottom-up
    out.extend_from_slice(&1u16.to_le_bytes()); // planes
    out.extend_from_slice(&32u16.to_le_bytes()); // bits a pixel
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&(w * h * 4).to_le_bytes());
    out.extend_from_slice(&[0; 16]); // resolution and colour counts
    for row in img.rows().rev() {
        for px in row {
            out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
        }
    }
    Ok(out)
}

/// A DROPFILES block naming one file (wide characters, double-null terminated).
fn drop_files(path: &Path) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&20u32.to_le_bytes()); // pFiles: the list starts after this 20-byte header
    out.extend_from_slice(&[0; 8]); // pt
    out.extend_from_slice(&0i32.to_le_bytes()); // fNC
    out.extend_from_slice(&1i32.to_le_bytes()); // fWide
    for u in path.as_os_str().to_string_lossy().encode_utf16().chain([0, 0]) {
        out.extend_from_slice(&u.to_le_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bitmap_and_file_list() {
        let mut png = Vec::new();
        let img = image::RgbaImage::from_fn(2, 2, |x, y| image::Rgba([x as u8 * 100, y as u8 * 100, 7, 255]));
        image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let d = dib(&png).unwrap();
        assert_eq!(d.len(), 40 + 2 * 2 * 4);
        assert_eq!(&d[4..12], &[2, 0, 0, 0, 2, 0, 0, 0]);
        // The bottom row (y = 1) comes first, as BGRA: pixel (0,1) is R0 G100 B7.
        assert_eq!(&d[40..44], &[7, 100, 0, 255]);

        let f = drop_files(Path::new("C:\\a.png"));
        assert_eq!(&f[..4], &20u32.to_le_bytes());
        assert_eq!(&f[16..20], &1i32.to_le_bytes());
        assert!(f.ends_with(&[0, 0, 0, 0]));
        assert_eq!(f.len(), 20 + ("C:\\a.png".len() + 2) * 2);
    }
}
