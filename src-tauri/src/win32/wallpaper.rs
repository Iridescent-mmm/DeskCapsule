use crate::state::WallpaperInfo;
use crate::win32::desktop_layer::get_primary_monitor_rect;
use crate::win32::icon_extract::ICON_PROTOCOL_SCHEME;
use std::fs;
use std::path::Path;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

// Hard ceiling on wallpaper file reads to keep memory predictable even for 8K/uncompressed images
const MAX_WALLPAPER_BYTES: u64 = 24 * 1024 * 1024;
const MAX_PNG_LUMA_DIMENSION: u32 = 16_384;
pub const WALLPAPER_PROTOCOL_PATH: &str = "__wallpaper__";

struct CachedWallpaperMeta {
    source_path: String,
    mtime: Option<SystemTime>,
    len: u64,
    /// `Some(bool)` only when decoded from PNG pixels; `None` falls back live to Windows theme.
    png_is_dark: Option<bool>,
}

fn wallpaper_cache() -> &'static Mutex<Option<CachedWallpaperMeta>> {
    static CACHE: OnceLock<Mutex<Option<CachedWallpaperMeta>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(None))
}

fn guess_mime(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => "image/png",
        Some("webp") => "image/webp",
        Some("bmp") => "image/bmp",
        _ => "image/jpeg",
    }
}

fn wallpaper_protocol_url(version_stamp: &str) -> String {
    #[cfg(target_os = "windows")]
    {
        format!("http://{ICON_PROTOCOL_SCHEME}.localhost/{WALLPAPER_PROTOCOL_PATH}?v={version_stamp}")
    }
    #[cfg(not(target_os = "windows"))]
    {
        format!("{ICON_PROTOCOL_SCHEME}://localhost/{WALLPAPER_PROTOCOL_PATH}?v={version_stamp}")
    }
}

/// Streams a PNG wallpaper row-by-row (`reader.next_row()`) so luminance classification
/// allocates only ~16–64 KiB (1 scanline) instead of a full 32–128 MiB RGBA frame buffer.
fn estimate_is_dark_from_png_file(path: &Path) -> Option<bool> {
    let file = fs::File::open(path).ok()?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_limits(png::Limits {
        bytes: 4 * 1024 * 1024,
    });
    let mut reader = decoder.read_info().ok()?;
    let info = reader.info();
    let width = info.width;
    let height = info.height;
    if width == 0
        || height == 0
        || width > MAX_PNG_LUMA_DIMENSION
        || height > MAX_PNG_LUMA_DIMENSION
    {
        return None;
    }
    let bpp = match info.color_type {
        png::ColorType::Rgba => 4usize,
        png::ColorType::Rgb => 3usize,
        png::ColorType::Grayscale => 1usize,
        png::ColorType::GrayscaleAlpha => 2usize,
        png::ColorType::Indexed => return None,
    };
    if info.bit_depth != png::BitDepth::Eight {
        return None;
    }

    let row_stride = (height / 32).max(1) as usize;
    let col_stride = (width / 32).max(1) as usize;
    let mut sum = 0.0f64;
    let mut count = 0u64;
    let mut row_idx = 0usize;

    while let Ok(Some(row)) = reader.next_row() {
        if row_idx.is_multiple_of(row_stride) {
            let data = row.data();
            let mut x = 0usize;
            while x < width as usize {
                let offset = x * bpp;
                if offset + bpp <= data.len() {
                    let luma = if bpp >= 3 {
                        0.299 * data[offset] as f64
                            + 0.587 * data[offset + 1] as f64
                            + 0.114 * data[offset + 2] as f64
                    } else {
                        data[offset] as f64
                    };
                    sum += luma;
                    count += 1;
                }
                x += col_stride;
            }
        }
        row_idx += 1;
    }
    if count == 0 {
        return None;
    }
    Some((sum / count as f64) < 120.0)
}

fn transcoded_wallpaper_path() -> Option<String> {
    let appdata = std::env::var("APPDATA").ok()?;
    let transcoded = Path::new(&appdata)
        .join("Microsoft")
        .join("Windows")
        .join("Themes")
        .join("TranscodedWallpaper");
    if let Ok(meta) = fs::metadata(&transcoded) {
        if meta.len() > 0 && meta.len() <= MAX_WALLPAPER_BYTES {
            return Some(transcoded.to_string_lossy().to_string());
        }
    }
    None
}

#[cfg(target_os = "windows")]
pub fn get_wallpaper_path() -> Option<String> {
    use windows::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETDESKWALLPAPER, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
    };

    let mut buf = [0u16; 520];
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETDESKWALLPAPER,
            buf.len() as u32,
            Some(buf.as_mut_ptr() as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
    };
    if ok {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let path = String::from_utf16_lossy(&buf[..len]).trim().to_string();
        if path.is_empty() {
            // Solid-color Windows desktop: do not fall back to a stale TranscodedWallpaper file.
            return None;
        }
        if let Ok(meta) = fs::metadata(&path) {
            if meta.len() > 0 && meta.len() <= MAX_WALLPAPER_BYTES {
                return Some(path);
            }
        }
    }
    // Fallback to TranscodedWallpaper whenever the original file was deleted, empty,
    // or exceeds MAX_WALLPAPER_BYTES (e.g. >24 MiB 8K PNG/BMP).
    transcoded_wallpaper_path()
}

pub type WallpaperFingerprint = (Option<(String, Option<SystemTime>, u64)>, String, bool);

/// Returns `(resolved_file_meta, wallpaper_style, windows_dark_theme)` so background
/// monitors detect wallpaper file changes, Spotlight/Slideshow in-place updates, solid-color
/// switches, WallpaperStyle changes (fill/fit/tile/center), and Windows theme flips.
pub fn get_wallpaper_fingerprint() -> WallpaperFingerprint {
    let file_fp = get_wallpaper_path().and_then(|path| {
        let meta = fs::metadata(&path).ok()?;
        Some((path, meta.modified().ok(), meta.len()))
    });
    (file_fp, read_wallpaper_style(), detect_windows_dark_theme())
}

#[cfg(not(target_os = "windows"))]
pub fn get_wallpaper_path() -> Option<String> {
    None
}

#[cfg(not(target_os = "windows"))]
pub type WallpaperFingerprint = (Option<(String, Option<SystemTime>, u64)>, String, bool);

#[cfg(not(target_os = "windows"))]
pub fn get_wallpaper_fingerprint() -> WallpaperFingerprint {
    (None, "fill".to_string(), false)
}

#[cfg(target_os = "windows")]
fn detect_windows_dark_theme() -> bool {
    use windows::core::w;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY_CURRENT_USER, KEY_READ,
    };
    unsafe {
        let mut hkey = Default::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }
        let mut val: u32 = 1;
        let mut size: u32 = std::mem::size_of::<u32>() as u32;
        let ok = RegQueryValueExW(
            hkey,
            w!("AppsUseLightTheme"),
            None,
            None,
            Some(&mut val as *mut u32 as *mut u8),
            Some(&mut size as *mut _),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        ok && val == 0
    }
}

#[cfg(not(target_os = "windows"))]
fn detect_windows_dark_theme() -> bool {
    false
}

#[cfg(target_os = "windows")]
pub fn is_system_taskbar_light() -> bool {
    use windows::core::w;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY_CURRENT_USER, KEY_READ,
    };
    unsafe {
        let mut hkey = Default::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return false;
        }
        let mut val: u32 = 0;
        let mut size: u32 = std::mem::size_of::<u32>() as u32;
        let ok = RegQueryValueExW(
            hkey,
            w!("SystemUsesLightTheme"),
            None,
            None,
            Some(&mut val as *mut u32 as *mut u8),
            Some(&mut size as *mut _),
        )
        .is_ok();
        let _ = RegCloseKey(hkey);
        ok && val != 0
    }
}

#[cfg(not(target_os = "windows"))]
pub fn is_system_taskbar_light() -> bool {
    false
}

fn sniff_image_mime(bytes: &[u8], fallback_path: &Path) -> &'static str {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return "image/png";
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return "image/jpeg";
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return "image/webp";
    }
    if bytes.starts_with(b"BM") {
        return "image/bmp";
    }
    guess_mime(fallback_path)
}

fn read_bounded_wallpaper_file(path: &Path) -> Option<(Vec<u8>, &'static str)> {
    use std::io::Read;
    let file = fs::File::open(path).ok()?;
    let hint = file
        .metadata()
        .ok()
        .map(|m| m.len().min(MAX_WALLPAPER_BYTES) as usize)
        .unwrap_or(0);
    let mut bytes = Vec::with_capacity(hint);
    file.take(MAX_WALLPAPER_BYTES + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.is_empty() || (bytes.len() as u64) > MAX_WALLPAPER_BYTES {
        return None;
    }
    let mime = sniff_image_mime(&bytes, path);
    Some((bytes, mime))
}

/// Streams raw binary bytes of the active Windows desktop wallpaper directly for the
/// custom `dcicon` URI handler (`/__wallpaper__`), avoiding multi-megabyte Base64 IPC
/// payloads, avoiding doubling reallocations via exact pre-allocation, and falling back
/// cleanly to `TranscodedWallpaper` if the primary file grows past 24 MiB.
pub fn read_current_wallpaper_binary() -> Option<(Vec<u8>, &'static str)> {
    let source_path = get_wallpaper_path()?;
    if let Some(res) = read_bounded_wallpaper_file(Path::new(&source_path)) {
        return Some(res);
    }
    let fallback = transcoded_wallpaper_path()?;
    if fallback.eq_ignore_ascii_case(&source_path) {
        return None;
    }
    read_bounded_wallpaper_file(Path::new(&fallback))
}

#[cfg(target_os = "windows")]
fn read_wallpaper_style() -> String {
    use windows::core::w;
    use windows::Win32::System::Registry::{
        RegCloseKey, RegOpenKeyExW, RegQueryValueExW, HKEY_CURRENT_USER, KEY_READ, REG_SZ,
        REG_VALUE_TYPE,
    };

    unsafe fn read_sz(
        hkey: windows::Win32::System::Registry::HKEY,
        name: windows::core::PCWSTR,
    ) -> Option<String> {
        let mut bytes: u32 = 0;
        let mut kind = REG_VALUE_TYPE(0);
        if RegQueryValueExW(hkey, name, None, Some(&mut kind), None, Some(&mut bytes)).is_err()
            || kind != REG_SZ
            || bytes == 0
            || bytes > 2048
        {
            return None;
        }
        let mut buf = vec![0u16; (bytes as usize).div_ceil(2) + 1];
        if RegQueryValueExW(
            hkey,
            name,
            None,
            None,
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut bytes),
        )
        .is_err()
        {
            return None;
        }
        let nul = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..nul]).trim().to_string())
    }

    unsafe {
        let mut hkey = Default::default();
        if RegOpenKeyExW(
            HKEY_CURRENT_USER,
            w!("Control Panel\\Desktop"),
            0,
            KEY_READ,
            &mut hkey,
        )
        .is_err()
        {
            return "fill".to_string();
        }
        let style = read_sz(hkey, w!("WallpaperStyle")).unwrap_or_else(|| "10".to_string());
        let tile = read_sz(hkey, w!("TileWallpaper")).unwrap_or_else(|| "0".to_string());
        let _ = RegCloseKey(hkey);
        if tile == "1" {
            return "tile".to_string();
        }
        match style.as_str() {
            "6" => "fit",
            "2" => "stretch",
            "0" => "center",
            "22" => "span",
            _ => "fill",
        }
        .to_string()
    }
}

#[cfg(not(target_os = "windows"))]
fn read_wallpaper_style() -> String {
    "fill".to_string()
}

pub fn read_current_wallpaper() -> WallpaperInfo {
    read_current_wallpaper_for_mode(true)
}

/// Reads current Windows wallpaper metadata along with exact primary monitor bounds and
/// Windows `WallpaperStyle` so the frontend optical frosted-glass layer aligns 1:1 with
/// the real Explorer desktop wallpaper. Always returns a compact `dcicon` local-resource
/// URL (~60 bytes, zero Base64 IPC bloat).
pub fn read_current_wallpaper_for_mode(include_image_data: bool) -> WallpaperInfo {
    let source_path = get_wallpaper_path();
    let theme_dark = detect_windows_dark_theme();
    let wallpaper_style = read_wallpaper_style();
    let mon = get_primary_monitor_rect();

    if !include_image_data {
        return WallpaperInfo {
            data_url: None,
            is_dark: theme_dark,
            source_path,
            wallpaper_style,
            monitor_left: mon.left,
            monitor_top: mon.top,
            monitor_width: mon.width,
            monitor_height: mon.height,
        };
    }

    if let Some(ref p_str) = source_path {
        let path = Path::new(p_str);
        if let Ok(meta) = fs::metadata(path) {
            let len = meta.len();
            let mtime = meta.modified().ok();
            let nanos = mtime
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let version_stamp = format!("{nanos}_{len}");

            if len > 0 && len <= MAX_WALLPAPER_BYTES {
                let cached_png_dark = {
                    let guard = wallpaper_cache().lock().unwrap_or_else(|e| e.into_inner());
                    guard
                        .as_ref()
                        .filter(|c| c.source_path == *p_str && c.len == len && c.mtime == mtime)
                        .map(|c| c.png_is_dark)
                };
                let png_is_dark = if let Some(cached) = cached_png_dark {
                    cached
                } else {
                    let computed = if guess_mime(path) == "image/png" {
                        estimate_is_dark_from_png_file(path)
                    } else {
                        None
                    };
                    let mut guard = wallpaper_cache().lock().unwrap_or_else(|e| e.into_inner());
                    *guard = Some(CachedWallpaperMeta {
                        source_path: p_str.clone(),
                        mtime,
                        len,
                        png_is_dark: computed,
                    });
                    computed
                };
                let is_dark = png_is_dark.unwrap_or(theme_dark);
                return WallpaperInfo {
                    data_url: Some(wallpaper_protocol_url(&version_stamp)),
                    is_dark,
                    source_path,
                    wallpaper_style,
                    monitor_left: mon.left,
                    monitor_top: mon.top,
                    monitor_width: mon.width,
                    monitor_height: mon.height,
                };
            }
        }
    }

    WallpaperInfo {
        data_url: None,
        is_dark: theme_dark,
        source_path,
        wallpaper_style,
        monitor_left: mon.left,
        monitor_top: mon.top,
        monitor_width: mon.width,
        monitor_height: mon.height,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streaming_png_luma_detects_dark_and_light_without_full_frame_alloc() {
        let tmp = std::env::temp_dir().join(format!(
            "deskcapsule_wp_luma_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).unwrap();

        let write_solid = |name: &str, rgb: [u8; 3]| -> std::path::PathBuf {
            let p = tmp.join(name);
            let mut out = Vec::new();
            {
                let mut enc = png::Encoder::new(&mut out, 64, 64);
                enc.set_color(png::ColorType::Rgb);
                enc.set_depth(png::BitDepth::Eight);
                let mut w = enc.write_header().unwrap();
                let pixels: Vec<u8> = rgb.iter().copied().cycle().take(64 * 64 * 3).collect();
                w.write_image_data(&pixels).unwrap();
            }
            fs::write(&p, out).unwrap();
            p
        };

        let dark_png = write_solid("dark.png", [20, 28, 42]);
        let light_png = write_solid("light.png", [225, 232, 245]);

        assert_eq!(estimate_is_dark_from_png_file(&dark_png), Some(true));
        assert_eq!(estimate_is_dark_from_png_file(&light_png), Some(false));

        let empty = tmp.join("empty.png");
        fs::write(&empty, []).unwrap();
        assert!(read_bounded_wallpaper_file(&empty).is_none());
        let (loaded, mime) = read_bounded_wallpaper_file(&dark_png).expect("valid png bytes");
        assert_eq!(mime, "image/png");
        assert!(!loaded.is_empty());

        let _ = fs::remove_dir_all(&tmp);
    }
}
