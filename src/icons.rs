//! App icons: the owning executable's shell icon as straight RGBA, cached per process name.

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use rune::{Color, El, Pixels, TextStyle, el, text};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, MAX_PATH};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits, ReleaseDC,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Shell::SHDefExtractIconW;
use windows::Win32::UI::WindowsAndMessaging::{
    DestroyIcon, EnumChildWindows, GetIconInfo, GetWindowThreadProcessId, HICON, ICONINFO,
};
use windows::core::{BOOL, PCWSTR, PWSTR};

/// An app icon: straight RGBA pixels, top row first.
///
/// A fallback tile has `letter` set so the view can draw it over the plain colour.
#[derive(Debug, PartialEq)]
pub struct Icon {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub letter: Option<char>,
}

/// Looks up app icons at one size and caches them by process name.
pub struct Icons {
    size: u32,
    cache: HashMap<String, Arc<Icon>>,
}

impl Icons {
    /// Creates a cache extracting icons `size` px square (at least 32).
    pub fn new(size: u32) -> Self {
        Self { size: size.max(32), cache: HashMap::new() }
    }

    /// Returns the icon for the app `process_name` whose window is `hwnd`, extracting it on a
    /// cache miss and falling back to a lettered tile if that fails.
    pub fn get(&mut self, hwnd: isize, process_name: &str) -> Arc<Icon> {
        let size = self.size;
        self.cache
            .entry(process_name.to_owned())
            .or_insert_with(|| {
                let icon = exe_path_of_window(hwnd).and_then(|p| extract_icon(&p, size));
                Arc::new(icon.unwrap_or_else(|e| {
                    tracing::debug!("icon for {process_name} failed: {e:#}");
                    fallback_tile(process_name, size)
                }))
            })
            .clone()
    }
}

/// Draws the fallback: a tile in a colour derived from the name, flagged with its first letter.
pub fn fallback_tile(name: &str, size: u32) -> Icon {
    let hash = name.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(b as u32));
    let rgb = [96 + (hash & 0x5f) as u8, 96 + (hash >> 8 & 0x5f) as u8, 96 + (hash >> 16 & 0x5f) as u8];
    let rgba = (0..size * size).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect();
    let letter = name.chars().next().map(|c| c.to_ascii_uppercase()).or(Some('?'));
    Icon { width: size, height: size, rgba, letter }
}

/// An app icon `side` points square keyed `key`: its `pixels`, with a fallback tile's `letter`
/// drawn on top so the tile reads as the app rather than a blank square.
pub fn tile(key: String, pixels: &Pixels, letter: Option<char>, side: f32) -> El {
    let tile = el().key(key.clone()).size(side, side).center().pixels(pixels);
    let Some(letter) = letter else { return tile };
    let white = Color { r: 1.0, g: 1.0, b: 1.0, a: 1.0 };
    tile.child(text(letter.to_string()).key(format!("letter:{key}")).font(TextStyle::new(side * 0.6, 700.0)).color(white))
}

/// Finds the executable behind a window, looking through `ApplicationFrameHost` to the hosted app.
fn exe_path_of_window(hwnd: isize) -> Result<String> {
    let hwnd = HWND(hwnd as *mut _);
    let mut pid = 0u32;
    // SAFETY: `pid` outlives the call; an invalid `hwnd` just yields thread id 0.
    if unsafe { GetWindowThreadProcessId(hwnd, Some(&mut pid)) } == 0 {
        bail!("no such window");
    }
    let mut path = exe_path_of_pid(pid)?;
    if path.rsplit('\\').next().is_some_and(|f| f.eq_ignore_ascii_case("ApplicationFrameHost.exe")) {
        let mut state = (pid, 0u32);
        // SAFETY: `state` outlives the synchronous enumeration and the callback only writes to it.
        unsafe {
            let _ = EnumChildWindows(Some(hwnd), Some(find_hosted), LPARAM(&mut state as *mut _ as isize));
        }
        if state.1 != 0 {
            path = exe_path_of_pid(state.1)?;
        }
    }
    Ok(path)
}

/// `EnumChildWindows` callback: records the first child owned by a process other than the host.
unsafe extern "system" fn find_hosted(child: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` is the `&mut (u32, u32)` passed by `exe_path_of_window`, still alive.
    let state = unsafe { &mut *(lparam.0 as *mut (u32, u32)) };
    let mut pid = 0u32;
    // SAFETY: `pid` outlives the call.
    unsafe { GetWindowThreadProcessId(child, Some(&mut pid)) };
    if pid != 0 && pid != state.0 {
        state.1 = pid;
        return BOOL(0);
    }
    BOOL(1)
}

/// Returns the full image path of process `pid`.
fn exe_path_of_pid(pid: u32) -> Result<String> {
    // SAFETY: plain Win32 calls; the handle is closed below and `buf`/`len` outlive the query.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).context("open process")?;
        let mut buf = [0u16; MAX_PATH as usize * 2];
        let mut len = buf.len() as u32;
        let res = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        res.context("query image name")?;
        Ok(String::from_utf16_lossy(&buf[..len as usize]))
    }
}

/// Extracts the shell icon of the file at `path` as `size` px square straight RGBA.
pub fn extract_icon(path: &str, size: u32) -> Result<Icon> {
    let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let mut hicon = HICON::default();
    // SAFETY: `wide` is NUL-terminated and `hicon` outlives the call; the icon is destroyed below.
    unsafe { SHDefExtractIconW(PCWSTR(wide.as_ptr()), 0, 0, Some(&mut hicon), None, size) }.ok().context("extract icon")?;
    // `S_FALSE` passes `.ok()` but leaves no icon: the file has none.
    if hicon.is_invalid() {
        bail!("no icon in {path}");
    }
    let res = icon_pixels(hicon, size);
    // SAFETY: `hicon` was created above and is not used afterwards.
    let _ = unsafe { DestroyIcon(hicon) };
    res
}

/// Reads an icon's colour bitmap into straight RGBA.
fn icon_pixels(hicon: HICON, size: u32) -> Result<Icon> {
    let mut info = ICONINFO::default();
    // SAFETY: `info` outlives the call; its bitmaps are deleted below.
    unsafe { GetIconInfo(hicon, &mut info) }.context("icon info")?;
    let mut bgra = vec![0u8; (size * size * 4) as usize];
    let mut bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size as i32,
            biHeight: -(size as i32), // Negative: top-down rows.
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: `bgra` holds `size * size` 32-bit pixels as `bmi` declares; the DC and bitmaps are
    // released right after and not used again.
    let lines = unsafe {
        let dc = GetDC(None);
        let lines = GetDIBits(dc, info.hbmColor, 0, size, Some(bgra.as_mut_ptr().cast()), &mut bmi, DIB_RGB_COLORS);
        ReleaseDC(None, dc);
        let _ = DeleteObject(info.hbmColor.into());
        let _ = DeleteObject(info.hbmMask.into());
        lines
    };
    if lines == 0 {
        bail!("no colour bitmap");
    }
    // Icons without an alpha channel store 0 there; treat them as opaque.
    let opaque = bgra.chunks_exact(4).all(|p| p[3] == 0);
    for p in bgra.chunks_exact_mut(4) {
        p.swap(0, 2);
        if opaque {
            p[3] = 255;
        }
    }
    Ok(Icon { width: size, height: size, rgba: bgra, letter: None })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explorer_icon_has_requested_size() {
        let icon = extract_icon(r"C:\Windows\explorer.exe", 48).unwrap();
        assert_eq!((icon.width, icon.height), (48, 48));
        assert_eq!(icon.rgba.len(), 48 * 48 * 4);
        assert!(icon.rgba.chunks_exact(4).any(|p| p[3] > 0));
    }

    #[test]
    fn unknown_handle_gives_fallback_and_is_cached() {
        let mut icons = Icons::new(32);
        let a = icons.get(0, "chrome");
        assert_eq!(a.letter, Some('C'));
        assert_eq!(a.rgba.len(), 32 * 32 * 4);
        assert!(Arc::ptr_eq(&a, &icons.get(0, "chrome")));
    }
}
