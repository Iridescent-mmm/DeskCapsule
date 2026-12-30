use crate::state::PersistedConfig;
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use std::collections::HashSet;
use std::fs;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

static ICON_TMP_SEQ: AtomicU64 = AtomicU64::new(1);

pub const ICON_PROTOCOL_SCHEME: &str = "dcicon";

/// Deterministic cross-version 64-bit FNV-1a hash (stable across Rust toolchain upgrades).
pub fn hash_key(input: &str) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in input.as_bytes() {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

pub fn icon_file_name_for_target(target: &str) -> String {
    let norm = target
        .trim()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase();
    format!("{}.png", hash_key(&norm))
}

/// Writes cached PNG bytes via temp file + atomic replace so concurrent `dcicon://`
/// protocol reads never observe a truncated PNG and cache it under `immutable`.
fn atomic_write_png(cache_path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = cache_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = ICON_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = cache_path.with_extension(format!("png.{}.{stamp}.{seq}.tmp", std::process::id()));
    {
        let mut f = fs::File::create_new(&tmp)?;
        f.write_all(bytes)?;
    }
    #[cfg(windows)]
    {
        use std::ffi::OsStr;
        use std::os::windows::ffi::OsStrExt;
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVEFILE_REPLACE_EXISTING};
        let src_w: Vec<u16> = OsStr::new(&tmp)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        let dst_w: Vec<u16> = OsStr::new(cache_path)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        if let Err(e) = unsafe {
            MoveFileExW(
                PCWSTR(src_w.as_ptr()),
                PCWSTR(dst_w.as_ptr()),
                MOVEFILE_REPLACE_EXISTING,
            )
        } {
            let _ = fs::remove_file(&tmp);
            return Err(std::io::Error::other(e.to_string()));
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        if let Err(e) = fs::rename(&tmp, cache_path) {
            let _ = fs::remove_file(&tmp);
            return Err(e);
        }
        Ok(())
    }
}

/// Builds the WebView URL for a cached binary PNG icon served by DeskCapsule's
/// custom `dcicon` URI scheme handler (zero base64 JSON/IPC overhead).
pub fn icon_protocol_url(file_name: &str) -> String {
    #[cfg(target_os = "windows")]
    {
        format!("http://{ICON_PROTOCOL_SCHEME}.localhost/{file_name}")
    }
    #[cfg(not(target_os = "windows"))]
    {
        format!("{ICON_PROTOCOL_SCHEME}://localhost/{file_name}")
    }
}

/// Strictly validates a requested icon filename (`^[a-zA-Z0-9_-]+\.png$`, no path
/// separators or traversal sequences) from a custom-protocol URI path.
pub fn sanitize_icon_file_name(raw_path: &str) -> Option<&str> {
    let without_query = raw_path.split('?').next().unwrap_or(raw_path);
    let trimmed = without_query.trim_start_matches('/');
    if trimmed.is_empty() || trimmed.len() > 64 || !trimmed.ends_with(".png") {
        return None;
    }
    if trimmed.contains("..") || trimmed.contains('/') || trimmed.contains('\\') {
        return None;
    }
    let stem = trimmed.strip_suffix(".png")?;
    if stem.is_empty()
        || !stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return None;
    }
    Some(trimmed)
}

/// Extracts a validated icon cache filename from a persisted `dcicon` protocol URL.
pub fn extract_protocol_file_name(url: &str) -> Option<&str> {
    let rest = url
        .strip_prefix("http://dcicon.localhost/")
        .or_else(|| url.strip_prefix("https://dcicon.localhost/"))
        .or_else(|| url.strip_prefix("dcicon://localhost/"))?;
    sanitize_icon_file_name(rest)
}

fn opaque_content_bbox(rgba: &[u8], width: u32, height: u32) -> Option<(u32, u32, u32, u32)> {
    let expected = (width as usize)
        .checked_mul(height as usize)?
        .checked_mul(4)?;
    if width == 0 || height == 0 || rgba.len() < expected {
        return None;
    }
    // Ignore 4px outer edge so Explorer's 256x256 jumbo-icon glass border never fools the bbox.
    let margin = if width >= 64 && height >= 64 { 4 } else { 0 };
    let mut min_x = width;
    let mut min_y = height;
    let mut max_x = 0u32;
    let mut max_y = 0u32;
    let mut found = false;

    for y in margin..(height - margin) {
        for x in margin..(width - margin) {
            let idx = ((y * width + x) * 4) as usize;
            if rgba[idx + 3] >= 96 {
                if x < min_x {
                    min_x = x;
                }
                if y < min_y {
                    min_y = y;
                }
                if x > max_x {
                    max_x = x;
                }
                if y > max_y {
                    max_y = y;
                }
                found = true;
            }
        }
    }
    if found {
        Some((min_x, min_y, max_x, max_y))
    } else {
        None
    }
}

fn is_shrunken_in_canvas(rgba: &[u8], width: u32, height: u32) -> bool {
    let Some((min_x, min_y, max_x, max_y)) = opaque_content_bbox(rgba, width, height) else {
        return false;
    };
    let span = (max_x - min_x + 1).max(max_y - min_y + 1);
    let canvas = width.min(height).max(1);
    span * 100 < canvas * 68
}

/// Crops away oversized transparent margins and Windows Explorer's translucent jumbo frame
/// (`RGBA(255,255,255,~32)`) when an app only ships a 32x32/48x48/64x64 legacy icon.
fn crop_shrunken_rgba(rgba: &[u8], width: u32, height: u32) -> Option<(Vec<u8>, u32, u32)> {
    let (min_x, min_y, max_x, max_y) = opaque_content_bbox(rgba, width, height)?;
    let content_w = max_x - min_x + 1;
    let content_h = max_y - min_y + 1;
    let span = content_w.max(content_h);
    let canvas = width.min(height).max(1);
    if span * 100 >= canvas * 68 {
        return None;
    }

    // Detect if Explorer drew a translucent white jumbo box around the small icon
    let has_jumbo_frame = width >= 64
        && height >= 64
        && {
            let i = ((4 * width + 4) * 4) as usize;
            rgba[i + 3] > 0 && rgba[i + 3] < 80 && rgba[i] >= 220 && rgba[i + 1] >= 220 && rgba[i + 2] >= 220
        };

    let pad = ((span as f32) * 0.06).round() as u32;
    let side = (span + pad * 2).min(canvas).max(1);
    let cx = (min_x + max_x) / 2;
    let cy = (min_y + max_y) / 2;
    let start_x = cx.saturating_sub(side / 2).min(width.saturating_sub(side));
    let start_y = cy.saturating_sub(side / 2).min(height.saturating_sub(side));

    let mut cropped = vec![0u8; (side * side * 4) as usize];
    for dy in 0..side {
        let sy = start_y + dy;
        for dx in 0..side {
            let sx = start_x + dx;
            let src = ((sy * width + sx) * 4) as usize;
            let dst = ((dy * side + dx) * 4) as usize;
            let r = rgba[src];
            let g = rgba[src + 1];
            let b = rgba[src + 2];
            let a = rgba[src + 3];
            // Strip faint Explorer jumbo frame background inside the padding margin
            if has_jumbo_frame && a < 64 && r >= 220 && g >= 220 && b >= 220 {
                cropped[dst..dst + 4].copy_from_slice(&[0, 0, 0, 0]);
            } else {
                cropped[dst..dst + 4].copy_from_slice(&[r, g, b, a]);
            }
        }
    }
    Some((cropped, side, side))
}

const MAX_STORED_ICON_SIDE: u32 = 128;

/// Premultiplied-alpha area-average downscaler so 256x256 icons shrink cleanly to 128x128
/// (still >2.5x retina resolution for 44px capsule tiles) with ~4x smaller PNG/JSON size.
fn downscale_rgba_if_oversized(
    rgba: &[u8],
    width: u32,
    height: u32,
    max_side: u32,
) -> Option<(Vec<u8>, u32, u32)> {
    if width <= max_side && height <= max_side {
        return None;
    }
    let scale = (max_side as f64) / (width.max(height) as f64);
    let dst_w = ((width as f64 * scale).round() as u32).max(1);
    let dst_h = ((height as f64 * scale).round() as u32).max(1);
    let mut out = vec![0u8; (dst_w * dst_h * 4) as usize];

    for dy in 0..dst_h {
        let sy0 = ((dy as f64) * (height as f64) / (dst_h as f64)).floor() as u32;
        let sy1 = (((dy + 1) as f64) * (height as f64) / (dst_h as f64))
            .ceil()
            .min(height as f64) as u32;
        let sy1 = sy1.max(sy0 + 1).min(height);

        for dx in 0..dst_w {
            let sx0 = ((dx as f64) * (width as f64) / (dst_w as f64)).floor() as u32;
            let sx1 = (((dx + 1) as f64) * (width as f64) / (dst_w as f64))
                .ceil()
                .min(width as f64) as u32;
            let sx1 = sx1.max(sx0 + 1).min(width);

            let mut sum_r = 0.0f64;
            let mut sum_g = 0.0f64;
            let mut sum_b = 0.0f64;
            let mut sum_a = 0.0f64;
            let mut count = 0.0f64;

            for sy in sy0..sy1 {
                for sx in sx0..sx1 {
                    let i = ((sy * width + sx) * 4) as usize;
                    let a = rgba[i + 3] as f64 / 255.0;
                    sum_r += rgba[i] as f64 * a;
                    sum_g += rgba[i + 1] as f64 * a;
                    sum_b += rgba[i + 2] as f64 * a;
                    sum_a += a;
                    count += 1.0;
                }
            }

            let dst = ((dy * dst_w + dx) * 4) as usize;
            let avg_a = if count > 0.0 { sum_a / count } else { 0.0 };
            if sum_a > 1e-6 {
                out[dst] = (sum_r / sum_a).round().clamp(0.0, 255.0) as u8;
                out[dst + 1] = (sum_g / sum_a).round().clamp(0.0, 255.0) as u8;
                out[dst + 2] = (sum_b / sum_a).round().clamp(0.0, 255.0) as u8;
                out[dst + 3] = (avg_a * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }

    Some((out, dst_w, dst_h))
}

fn encode_rgba_png(rgba: &[u8], width: u32, height: u32) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(rgba).ok()?;
    }
    Some(out)
}

#[cfg(target_os = "windows")]
mod imp {
    use super::{
        crop_shrunken_rgba, downscale_rgba_if_oversized, encode_rgba_png, is_shrunken_in_canvas,
        MAX_STORED_ICON_SIDE,
    };
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{SIZE, S_FALSE, S_OK};
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HGDIOBJ,
    };
    use windows::Win32::System::Com::{CoInitializeEx, CoTaskMemFree, CoUninitialize, COINIT_APARTMENTTHREADED};
    use windows::Win32::UI::Shell::{
        IShellItemImageFactory, SHCreateItemFromIDList, SHParseDisplayName, SIIGBF_BIGGERSIZEOK,
        SIIGBF_ICONONLY, SIIGBF_RESIZETOFIT,
    };

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    unsafe fn hbitmap_to_rgba(hbmp: HBITMAP) -> Option<(Vec<u8>, u32, u32)> {
        let mut bmp = BITMAP::default();
        if GetObjectW(
            HGDIOBJ::from(hbmp),
            std::mem::size_of::<BITMAP>() as i32,
            Some(&mut bmp as *mut BITMAP as *mut _),
        ) == 0
        {
            return None;
        }
        let width = bmp.bmWidth.max(1) as u32;
        let height = bmp.bmHeight.abs().max(1) as u32;
        if width > 4096 || height > 4096 {
            return None;
        }

        let hdc = CreateCompatibleDC(None);
        if hdc.0.is_null() {
            return None;
        }

        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32), // top-down
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bgra = vec![0u8; (width * height * 4) as usize];
        let lines = GetDIBits(
            hdc,
            hbmp,
            0,
            height,
            Some(bgra.as_mut_ptr() as *mut _),
            &mut bi,
            DIB_RGB_COLORS,
        );
        let _ = DeleteDC(hdc);
        if lines == 0 {
            return None;
        }

        // Convert BGRA -> RGBA and check if alpha channel is entirely 0
        let mut has_alpha = false;
        for px in bgra.as_chunks_mut::<4>().0 {
            px.swap(0, 2);
            if px[3] != 0 {
                has_alpha = true;
            }
        }
        if !has_alpha {
            for px in bgra.as_chunks_mut::<4>().0 {
                if px[0] != 0 || px[1] != 0 || px[2] != 0 {
                    px[3] = 255;
                }
            }
        }

        Some((bgra, width, height))
    }

    unsafe fn fetch_icon_rgba(factory: &IShellItemImageFactory, px: i32) -> Option<(Vec<u8>, u32, u32)> {
        let size = SIZE { cx: px, cy: px };
        let hbmp = factory
            .GetImage(size, SIIGBF_BIGGERSIZEOK | SIIGBF_ICONONLY)
            .or_else(|_| factory.GetImage(size, SIIGBF_RESIZETOFIT))
            .ok()?;
        let res = hbitmap_to_rgba(hbmp);
        let _ = DeleteObject(HGDIOBJ::from(hbmp));
        res
    }

    pub fn extract_shell_icon_png(target: &str) -> Option<Vec<u8>> {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let need_uninit = hr == S_OK || hr == S_FALSE;
            let wide = to_wide(target);
            let mut pidl = std::ptr::null_mut();
            let mut sfgao = 0u32;
            let parse_res = SHParseDisplayName(
                PCWSTR(wide.as_ptr()),
                None,
                &mut pidl,
                0,
                Some(&mut sfgao as *mut _),
            );
            let png_bytes = if parse_res.is_ok() && !pidl.is_null() {
                let item_res: windows::core::Result<IShellItemImageFactory> =
                    SHCreateItemFromIDList(pidl);
                CoTaskMemFree(Some(pidl as *const _));

                if let Ok(factory) = item_res {
                    if let Some((rgba, w, h)) = fetch_icon_rgba(&factory, MAX_STORED_ICON_SIDE as i32) {
                        if is_shrunken_in_canvas(&rgba, w, h) {
                            // Legacy icon without high-res resource: try native 64px (no Explorer jumbo frame)
                            if let Some((small_rgba, sw, sh)) = fetch_icon_rgba(&factory, 64) {
                                if let Some((cropped, cw, ch)) = crop_shrunken_rgba(&small_rgba, sw, sh) {
                                    encode_rgba_png(&cropped, cw, ch)
                                } else {
                                    encode_rgba_png(&small_rgba, sw, sh)
                                }
                            } else if let Some((cropped, cw, ch)) = crop_shrunken_rgba(&rgba, w, h) {
                                encode_rgba_png(&cropped, cw, ch)
                            } else {
                                encode_rgba_png(&rgba, w, h)
                            }
                        } else if let Some((scaled, sw, sh)) =
                            downscale_rgba_if_oversized(&rgba, w, h, MAX_STORED_ICON_SIDE)
                        {
                            encode_rgba_png(&scaled, sw, sh)
                        } else {
                            encode_rgba_png(&rgba, w, h)
                        }
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            };

            if need_uninit {
                CoUninitialize();
            }
            png_bytes
        }
    }

    unsafe fn draw_icon_to_bgra(
        hicon: windows::Win32::UI::WindowsAndMessaging::HICON,
        size: u32,
        fill_byte: u8,
    ) -> Option<Vec<u8>> {
        use windows::Win32::Graphics::Gdi::{CreateDIBSection, SelectObject};
        use windows::Win32::UI::WindowsAndMessaging::{DrawIconEx, DI_NORMAL};

        let hdc = CreateCompatibleDC(None);
        if hdc.0.is_null() {
            return None;
        }

        let bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size as i32,
                biHeight: -(size as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };

        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(hdc, &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok();
        let Some(hbmp) = dib else {
            let _ = DeleteDC(hdc);
            return None;
        };
        if bits.is_null() {
            let _ = DeleteObject(HGDIOBJ::from(hbmp));
            let _ = DeleteDC(hdc);
            return None;
        }

        let len = (size * size * 4) as usize;
        let slice = std::slice::from_raw_parts_mut(bits as *mut u8, len);
        slice.fill(fill_byte);

        let old = SelectObject(hdc, HGDIOBJ::from(hbmp));
        let ok = DrawIconEx(hdc, 0, 0, hicon, size as i32, size as i32, 0, None, DI_NORMAL).is_ok();
        let out = if ok { Some(slice.to_vec()) } else { None };
        let _ = SelectObject(hdc, old);
        let _ = DeleteObject(HGDIOBJ::from(hbmp));
        let _ = DeleteDC(hdc);
        out
    }

    unsafe fn hicon_to_rgba(
        hicon: windows::Win32::UI::WindowsAndMessaging::HICON,
        size: u32,
    ) -> Option<(Vec<u8>, u32, u32)> {
        use windows::Win32::UI::WindowsAndMessaging::{GetIconInfo, ICONINFO};

        // Fast path: 32-bit ARGB color bitmap read directly without GDI premultiply artifacts
        let mut info = ICONINFO::default();
        if GetIconInfo(hicon, &mut info).is_ok() {
            let color_bmp = info.hbmColor;
            let mask_bmp = info.hbmMask;
            let direct = if !color_bmp.0.is_null() {
                let mut bmp = BITMAP::default();
                if GetObjectW(
                    HGDIOBJ::from(color_bmp),
                    std::mem::size_of::<BITMAP>() as i32,
                    Some(&mut bmp as *mut BITMAP as *mut _),
                ) != 0
                    && bmp.bmBitsPixel == 32
                {
                    let w = bmp.bmWidth.max(1) as u32;
                    let h = bmp.bmHeight.abs().max(1) as u32;
                    let buf_len = (w <= 4096 && h <= 4096)
                        .then(|| (w as usize).checked_mul(h as usize)?.checked_mul(4))
                        .flatten();
                    let hdc = if buf_len.is_some() {
                        CreateCompatibleDC(None)
                    } else {
                        Default::default()
                    };
                    let mut out_opt = None;
                    if let (Some(len), false) = (buf_len, hdc.0.is_null()) {
                        let mut bi = BITMAPINFO {
                            bmiHeader: BITMAPINFOHEADER {
                                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                                biWidth: w as i32,
                                biHeight: -(h as i32),
                                biPlanes: 1,
                                biBitCount: 32,
                                biCompression: BI_RGB.0,
                                ..Default::default()
                            },
                            ..Default::default()
                        };
                        let mut buf = vec![0u8; len];
                        if GetDIBits(
                            hdc,
                            color_bmp,
                            0,
                            h,
                            Some(buf.as_mut_ptr() as *mut _),
                            &mut bi,
                            DIB_RGB_COLORS,
                        ) > 0
                        {
                            let mut has_alpha = false;
                            for px in buf.as_chunks_mut::<4>().0 {
                                px.swap(0, 2);
                                if px[3] != 0 {
                                    has_alpha = true;
                                }
                            }
                            if has_alpha {
                                out_opt = Some((buf, w, h));
                            }
                        }
                        let _ = DeleteDC(hdc);
                    }
                    out_opt
                } else {
                    None
                }
            } else {
                None
            };
            if !color_bmp.0.is_null() {
                let _ = DeleteObject(HGDIOBJ::from(color_bmp));
            }
            if !mask_bmp.0.is_null() {
                let _ = DeleteObject(HGDIOBJ::from(mask_bmp));
            }
            if let Some(res) = direct {
                return Some(res);
            }
        }

        // Universal fallback for 24-bit/indexed/monochrome icons: dual-background matting
        let black = draw_icon_to_bgra(hicon, size, 0)?;
        let white = draw_icon_to_bgra(hicon, size, 255)?;
        let mut rgba = vec![0u8; (size * size * 4) as usize];
        for i in (0..rgba.len()).step_by(4) {
            let db = white[i].saturating_sub(black[i]);
            let dg = white[i + 1].saturating_sub(black[i + 1]);
            let dr = white[i + 2].saturating_sub(black[i + 2]);
            let a = 255u8.saturating_sub(db.max(dg).max(dr));
            if a > 0 {
                let af = a as f32 / 255.0;
                rgba[i] = ((black[i + 2] as f32 / af).round()).clamp(0.0, 255.0) as u8;
                rgba[i + 1] = ((black[i + 1] as f32 / af).round()).clamp(0.0, 255.0) as u8;
                rgba[i + 2] = ((black[i] as f32 / af).round()).clamp(0.0, 255.0) as u8;
                rgba[i + 3] = a;
            }
        }
        Some((rgba, size, size))
    }

    /// Extracts a crisp 32x32 PNG icon from a DLL/EXE/ICO resource specification
    /// (`file_path`, optional positive index or negative resource ID).
    pub fn extract_resource_icon_png(file_path: &str, icon_index: i32) -> Option<Vec<u8>> {
        use windows::Win32::UI::WindowsAndMessaging::{DestroyIcon, PrivateExtractIconsW, HICON};

        let p = std::path::Path::new(file_path);
        if !p.exists() {
            return None;
        }
        if file_path.to_ascii_lowercase().ends_with(".png") {
            let meta = std::fs::metadata(p).ok()?;
            if meta.len() == 0 || meta.len() > 2 * 1024 * 1024 {
                return None;
            }
            let bytes = std::fs::read(p).ok()?;
            return (bytes.starts_with(b"\x89PNG\r\n\x1a\n")).then_some(bytes);
        }

        let wide = to_wide(file_path);
        if wide.len() > 260 {
            return extract_shell_icon_png(file_path);
        }
        let mut path_buf = [0u16; 260];
        path_buf[..wide.len()].copy_from_slice(&wide);
        unsafe {
            let mut hicons = [HICON::default()];
            let extracted = PrivateExtractIconsW(
                &path_buf,
                icon_index,
                32,
                32,
                Some(&mut hicons),
                None,
                0,
            );
            let hicon = hicons[0];
            if extracted == 0 || hicon.0.is_null() {
                // Fallback to Shell's image factory if PrivateExtractIconsW couldn't parse
                return extract_shell_icon_png(file_path);
            }
            let res = hicon_to_rgba(hicon, 32).and_then(|(rgba, w, h)| {
                if let Some((scaled, sw, sh)) = downscale_rgba_if_oversized(&rgba, w, h, 48) {
                    encode_rgba_png(&scaled, sw, sh)
                } else {
                    encode_rgba_png(&rgba, w, h)
                }
            });
            let _ = DestroyIcon(hicon);
            res
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    pub fn extract_shell_icon_png(_target: &str) -> Option<Vec<u8>> {
        None
    }

    pub fn extract_resource_icon_png(_file_path: &str, _icon_index: i32) -> Option<Vec<u8>> {
        None
    }
}

fn normalize_png_bytes(target_path: &str, bytes: &[u8]) -> Option<Vec<u8>> {
    const MAX_DECODE_ICON_SIDE: u32 = 2048;
    let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    let mut reader = decoder.read_info().ok()?;
    if reader.info().color_type != png::ColorType::Rgba
        || reader.info().bit_depth != png::BitDepth::Eight
    {
        return None;
    }
    let header_w = reader.info().width;
    let header_h = reader.info().height;
    if header_w == 0
        || header_h == 0
        || header_w > MAX_DECODE_ICON_SIDE
        || header_h > MAX_DECODE_ICON_SIDE
    {
        return None;
    }
    let out_len = reader.output_buffer_size();
    if out_len > (MAX_DECODE_ICON_SIDE as usize) * (MAX_DECODE_ICON_SIDE as usize) * 4 {
        return None;
    }
    let oversized = header_w > MAX_STORED_ICON_SIDE || header_h > MAX_STORED_ICON_SIDE;

    let mut buf = vec![0u8; out_len];
    let info = reader.next_frame(&mut buf).ok()?;
    let rgba = &buf[..info.buffer_size()];
    let shrunken = is_shrunken_in_canvas(rgba, info.width, info.height);
    if !shrunken && !oversized {
        return None;
    }

    if shrunken {
        // Prefer re-extracting natively at 64px if the file exists, else tightly crop the existing PNG
        if !target_path.is_empty() && Path::new(target_path).exists() {
            imp::extract_shell_icon_png(target_path)
        } else {
            None
        }
        .or_else(|| {
            let (cropped, cw, ch) = crop_shrunken_rgba(rgba, info.width, info.height)?;
            if let Some((scaled, sw, sh)) =
                downscale_rgba_if_oversized(&cropped, cw, ch, MAX_STORED_ICON_SIDE)
            {
                encode_rgba_png(&scaled, sw, sh)
            } else {
                encode_rgba_png(&cropped, cw, ch)
            }
        })
    } else {
        let (scaled, sw, sh) =
            downscale_rgba_if_oversized(rgba, info.width, info.height, MAX_STORED_ICON_SIDE)?;
        encode_rgba_png(&scaled, sw, sh)
    }
}

/// Migrates a legacy inline `data:image/png;base64,...` icon into the local binary PNG
/// icon cache and returns its compact `dcicon` protocol URL (~40 bytes instead of ~20 KB).
pub fn migrate_inline_icon_to_protocol(
    target_path: &str,
    fallback_id: &str,
    data_url: &str,
    cache_dir: &Path,
) -> Option<String> {
    let b64 = data_url.strip_prefix("data:image/png;base64,")?;
    let raw_bytes = B64.decode(b64).ok()?;
    if raw_bytes.is_empty() {
        return None;
    }
    let final_bytes = normalize_png_bytes(target_path, &raw_bytes).unwrap_or(raw_bytes);
    let key_seed = if !target_path.trim().is_empty() {
        target_path
    } else {
        fallback_id
    };
    let file_name = icon_file_name_for_target(key_seed);
    let cache_path = cache_dir.join(&file_name);
    atomic_write_png(&cache_path, &final_bytes).ok()?;
    if fs::metadata(&cache_path).map(|m| m.len() > 0).unwrap_or(false) {
        Some(icon_protocol_url(&file_name))
    } else {
        None
    }
}

/// Converts any legacy embedded base64 icon data URLs in `config` to compact `dcicon`
/// protocol URLs backed by `cache_dir`, shrinking `deskcapsule_layout.json` by ~50x and
/// eliminating megabyte-scale boot IPC / disk writes.
pub fn migrate_config_icons_to_protocol(config: &mut PersistedConfig, cache_dir: &Path) -> usize {
    let mut migrated = 0usize;
    let _ = fs::create_dir_all(cache_dir);

    for folder in &mut config.folders {
        for app in &mut folder.apps {
            if let Some(ref url) = app.icon_data_url {
                if url.starts_with("data:image/png;base64,") {
                    if let Some(proto_url) =
                        migrate_inline_icon_to_protocol(&app.path, &app.id, url, cache_dir)
                    {
                        app.icon_data_url = Some(proto_url);
                        migrated += 1;
                    }
                }
            }
        }
    }
    for app in &mut config.desktop_apps {
        if let Some(ref url) = app.icon_data_url {
            if url.starts_with("data:image/png;base64,") {
                if let Some(proto_url) =
                    migrate_inline_icon_to_protocol(&app.path, &app.id, url, cache_dir)
                {
                    app.icon_data_url = Some(proto_url);
                    migrated += 1;
                }
            }
        }
    }
    migrated
}

/// Reads raw binary PNG bytes for the `dcicon` URI scheme handler, self-healing by
/// re-extracting from `fallback_target_path` if the cached PNG was cleared or moved.
pub fn read_or_rebuild_cached_icon_bytes(
    file_name: &str,
    cache_dir: &Path,
    fallback_target_path: Option<&str>,
) -> Option<Vec<u8>> {
    let safe_name = sanitize_icon_file_name(file_name)?;
    let cache_path = cache_dir.join(safe_name);
    if let Ok(bytes) = fs::read(&cache_path) {
        if !bytes.is_empty() {
            return Some(bytes);
        }
    }
    let target = fallback_target_path?;
    if target.trim().is_empty() || target.starts_with("demo://") {
        return None;
    }
    let png_bytes = imp::extract_shell_icon_png(target)?;
    let _ = atomic_write_png(&cache_path, &png_bytes);
    Some(png_bytes)
}

/// Removes orphaned `.png` files from `cache_dir` that are no longer referenced by any
/// capsule or desktop entry in `config`.
pub fn prune_unused_icon_cache(config: &PersistedConfig, cache_dir: &Path) -> usize {
    let mut keep = HashSet::new();
    let mut record = |app: &crate::state::AppEntry| {
        if let Some(ref url) = app.icon_data_url {
            if let Some(fname) = extract_protocol_file_name(url) {
                keep.insert(fname.to_ascii_lowercase());
            }
        }
        if !app.path.trim().is_empty() {
            keep.insert(icon_file_name_for_target(&app.path).to_ascii_lowercase());
        }
        if !app.id.trim().is_empty() {
            keep.insert(icon_file_name_for_target(&app.id).to_ascii_lowercase());
        }
    };
    for f in &config.folders {
        for app in &f.apps {
            record(app);
        }
    }
    for app in &config.desktop_apps {
        record(app);
    }

    let Ok(entries) = fs::read_dir(cache_dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let p = entry.path();
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        // Keep cached Windows 11 shell extension menu icons (`ext_*.png`) across restarts
        if lower.ends_with(".png")
            && !lower.starts_with("ext_")
            && !keep.contains(&lower)
            && fs::remove_file(&p).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

/// Parses an `IExplorerCommand::GetIcon` resource string such as
/// `"C:\\ProgramData\\...\\Ext.dll,-107"`, `"D:\\VS Code\\Code.exe"`, or
/// `"%SystemRoot%\\system32\\ntshrui.dll,-123"` into `(expanded_windows_path, icon_index)`.
pub fn parse_icon_resource_spec(raw: &str) -> Option<(String, i32)> {
    let mut s = raw.trim();
    if s.is_empty() {
        return None;
    }
    if let Some(rest) = s.strip_prefix('@') {
        s = rest.trim();
    }
    let (path_part, index) = match s.rsplit_once(',') {
        Some((lhs, rhs)) => match rhs.trim().parse::<i32>() {
            Ok(idx) => (lhs.trim(), idx),
            Err(_) => (s, 0),
        },
        None => (s, 0),
    };
    let unquoted = path_part.trim_matches('"').trim();
    if unquoted.is_empty() {
        return None;
    }
    let expanded = crate::win32::desktop_scanner::expand_env_vars(unquoted).replace('/', "\\");
    Some((expanded, index))
}

/// Extracts and caches a Windows 11 shell extension icon (`ext_<hash>.png`) and returns its
/// fast `dcicon` protocol URL. Subsequent queries hit disk in <0.1ms.
pub fn get_or_extract_resource_icon_url(icon_spec: &str, cache_dir: &Path) -> Option<String> {
    let (file_path, index) = parse_icon_resource_spec(icon_spec)?;
    let key = format!("{}|{}", file_path.to_ascii_lowercase(), index);
    let file_name = format!("ext_{}.png", hash_key(&key));
    let cache_path = cache_dir.join(&file_name);
    if fs::metadata(&cache_path).map(|m| m.len() > 0).unwrap_or(false) {
        return Some(icon_protocol_url(&file_name));
    }

    let png_bytes = imp::extract_resource_icon_png(&file_path, index)?;
    atomic_write_png(&cache_path, &png_bytes).ok()?;
    Some(icon_protocol_url(&file_name))
}

pub fn get_or_extract_icon_data_url(target: &str, cache_dir: &Path) -> Option<String> {
    let file_name = icon_file_name_for_target(target);
    let cache_path = cache_dir.join(&file_name);
    if fs::metadata(&cache_path).map(|m| m.len() > 0).unwrap_or(false) {
        return Some(icon_protocol_url(&file_name));
    }

    let png_bytes = imp::extract_shell_icon_png(target)?;
    atomic_write_png(&cache_path, &png_bytes).ok()?;
    Some(icon_protocol_url(&file_name))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{AppEntry, FolderCapsule};

    #[test]
    fn downscales_256_icon_to_128_preserving_opaque_color() {
        let mut rgba = vec![0u8; 256 * 256 * 4];
        for px in rgba.as_chunks_mut::<4>().0 {
            px[0] = 30;
            px[1] = 120;
            px[2] = 240;
            px[3] = 255;
        }
        let (out, w, h) = downscale_rgba_if_oversized(&rgba, 256, 256, 128).expect("should scale");
        assert_eq!((w, h), (128, 128));
        assert_eq!(&out[0..4], &[30, 120, 240, 255]);
        assert!(downscale_rgba_if_oversized(&out, 128, 128, 128).is_none());
    }

    #[test]
    fn sanitize_icon_file_name_blocks_traversal_and_accepts_valid_names() {
        assert_eq!(
            sanitize_icon_file_name("/0123456789abcdef.png"),
            Some("0123456789abcdef.png")
        );
        assert_eq!(
            sanitize_icon_file_name("/ic_abc-123.png?v=2"),
            Some("ic_abc-123.png")
        );
        assert_eq!(sanitize_icon_file_name("/../secret.png"), None);
        assert_eq!(sanitize_icon_file_name("/sub/a.png"), None);
        assert_eq!(sanitize_icon_file_name("/a\\b.png"), None);
        assert_eq!(sanitize_icon_file_name("/notes.txt"), None);
        assert_eq!(sanitize_icon_file_name("/.png"), None);
    }

    #[test]
    fn migrates_inline_icon_to_protocol_and_prunes_stale_cache() {
        let tmp = std::env::temp_dir().join(format!(
            "deskcapsule_icon_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).expect("create temp dir");

        let mut rgba = vec![0u8; 256 * 256 * 4];
        for px in rgba.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&[80, 150, 250, 255]);
        }
        let png_bytes = encode_rgba_png(&rgba, 256, 256).expect("encode png");
        let data_url = format!("data:image/png;base64,{}", B64.encode(&png_bytes));

        let mut cfg = PersistedConfig {
            folders: vec![FolderCapsule {
                id: "f1".to_string(),
                title: "AI".to_string(),
                col: 1,
                row: 2,
                apps: vec![AppEntry {
                    id: "a1".to_string(),
                    name: "Demo".to_string(),
                    path: "C:\\vault\\Demo.lnk".to_string(),
                    color: "#2563eb".to_string(),
                    glyph: "bolt".to_string(),
                    icon_data_url: Some(data_url),
                    is_system: false,
                    vaulted: true,
                    original_desktop_path: None,
                    col: None,
                    row: None,
                    slot: Some(0),
                }],
            }],
            ..PersistedConfig::default()
        };

        // Write an orphaned icon file that should be pruned
        let orphan = tmp.join("deadbeef00000000.png");
        fs::write(&orphan, b"orphan").expect("write orphan");

        let migrated = migrate_config_icons_to_protocol(&mut cfg, &tmp);
        assert_eq!(migrated, 1);
        let url = cfg.folders[0].apps[0]
            .icon_data_url
            .as_deref()
            .expect("protocol url");
        let fname = extract_protocol_file_name(url).expect("valid protocol filename");
        let cached_bytes =
            read_or_rebuild_cached_icon_bytes(fname, &tmp, None).expect("cached bytes");
        // Verify downscaled to 128x128 on migration
        let dec = png::Decoder::new(std::io::Cursor::new(&cached_bytes));
        let reader = dec.read_info().expect("valid png");
        assert_eq!((reader.info().width, reader.info().height), (128, 128));

        let removed = prune_unused_icon_cache(&cfg, &tmp);
        assert_eq!(removed, 1);
        assert!(!orphan.exists());
        assert!(tmp.join(fname).exists());

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn parses_icon_resource_specs_with_negative_ids_slashes_and_quotes() {
        assert_eq!(
            parse_icon_resource_spec(r#""C:\Program Files\Tencent\QQNT\extension\qq.dll",-600"#),
            Some((r"C:\Program Files\Tencent\QQNT\extension\qq.dll".to_string(), -600))
        );
        assert_eq!(
            parse_icon_resource_spec(r"D:\Microsoft VS Code\Code.exe"),
            Some((r"D:\Microsoft VS Code\Code.exe".to_string(), 0))
        );
        assert_eq!(
            parse_icon_resource_spec(r"@C:/WindowsApps/Notepad/Notepad.exe,-2"),
            Some((r"C:\WindowsApps\Notepad\Notepad.exe".to_string(), -2))
        );
        assert_eq!(parse_icon_resource_spec("   "), None);
    }
}
