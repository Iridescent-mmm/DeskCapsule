use crate::state::{AppEntry, PersistedConfig, PrunedItemsPayload};
use crate::win32::icon_extract::get_or_extract_icon_data_url;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

fn classify_visual(path: &str, is_dir: bool, is_system: bool) -> (&'static str, &'static str) {
    if is_system {
        if path.contains("645FF040") {
            return ("#475569", "trash");
        }
        return ("#2563eb", "pc");
    }
    if is_dir {
        return ("#4f46e5", "folder");
    }
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "lnk" | "exe" | "bat" | "cmd" => ("#2563eb", "bolt"),
        "url" | "html" | "htm" => ("#0284c7", "globe"),
        "txt" | "md" | "doc" | "docx" | "pdf" | "rtf" => ("#059669", "doc"),
        "ppt" | "pptx" => ("#ea580c", "doc"),
        "png" | "jpg" | "jpeg" | "webp" | "svg" | "gif" => ("#d97706", "image"),
        "mp3" | "wav" | "flac" | "m4a" | "mp4" | "mkv" | "mov" => ("#db2777", "music"),
        "py" | "rs" | "ts" | "tsx" | "js" | "json" | "c" | "cpp" | "h" => ("#0891b2", "code"),
        "xlsx" | "xls" | "csv" => ("#16a34a", "grid"),
        "zip" | "rar" | "7z" | "tar" | "gz" => ("#6366f1", "folder"),
        _ => ("#334155", "doc"),
    }
}

#[cfg(target_os = "windows")]
pub(crate) fn known_desktop_dirs() -> Vec<PathBuf> {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{
        FOLDERID_Desktop, FOLDERID_PublicDesktop, SHGetKnownFolderPath, KNOWN_FOLDER_FLAG,
    };

    let mut dirs = Vec::new();
    for folder_id in [&FOLDERID_Desktop, &FOLDERID_PublicDesktop] {
        unsafe {
            if let Ok(pwstr) = SHGetKnownFolderPath(folder_id, KNOWN_FOLDER_FLAG(0), None) {
                if let Ok(s) = pwstr.to_string() {
                    let p = PathBuf::from(s);
                    if p.exists() && !dirs.contains(&p) {
                        dirs.push(p);
                    }
                }
                CoTaskMemFree(Some(pwstr.0 as *const _));
            }
        }
    }
    dirs
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn known_desktop_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Ok(home) = std::env::var("HOME") {
        let p = PathBuf::from(home).join("Desktop");
        if p.exists() {
            dirs.push(p);
        }
    }
    dirs
}

pub fn scan_desktop_items(cache_dir: &Path) -> Vec<AppEntry> {
    let mut results = Vec::new();
    let mut seen_paths = HashSet::new();

    // Virtual Windows desktop system items (This PC & Recycle Bin)
    #[cfg(target_os = "windows")]
    {
        let system_items = [
            (
                "sys_this_pc",
                "此电脑",
                "shell:::{20D04FE0-3AEA-1069-A2D8-08002B30309D}",
            ),
            (
                "sys_recycle_bin",
                "回收站",
                "shell:::{645FF040-5081-101B-9F08-00AA002F954E}",
            ),
        ];
        for (id, name, clsid) in system_items {
            let (color, glyph) = classify_visual(clsid, false, true);
            let icon_data_url = get_or_extract_icon_data_url(clsid, cache_dir);
            results.push(AppEntry {
                id: id.to_string(),
                name: name.to_string(),
                path: clsid.to_string(),
                color: color.to_string(),
                glyph: glyph.to_string(),
                icon_data_url,
                is_system: true,
                vaulted: false,
                original_desktop_path: None,
                col: None,
                row: None,
                slot: None,
            });
        }
    }

    for dir in known_desktop_dirs() {
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let file_name = match path.file_name().and_then(|n| n.to_str()) {
                Some(n) => n.to_string(),
                None => continue,
            };

            let lower = file_name.to_ascii_lowercase();
            if lower == "desktop.ini" || lower == "thumbs.db" || file_name.starts_with('.') {
                continue;
            }

            // Hide Windows hidden/system files
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::fs::MetadataExt;
                if let Ok(meta) = entry.metadata() {
                    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
                    if meta.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0 {
                        continue;
                    }
                }
            }

            let full_path = path.to_string_lossy().to_string();
            if !seen_paths.insert(full_path.to_ascii_lowercase()) {
                continue;
            }

            let is_dir = path.is_dir();
            let display_name = if !is_dir && (lower.ends_with(".lnk") || lower.ends_with(".url")) {
                path.file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&file_name)
                    .to_string()
            } else {
                file_name
            };

            let (color, glyph) = classify_visual(&full_path, is_dir, false);
            let icon_data_url = get_or_extract_icon_data_url(&full_path, cache_dir);

            results.push(AppEntry {
                id: format!("item_{}", full_path.to_ascii_lowercase()),
                name: display_name,
                path: full_path,
                color: color.to_string(),
                glyph: glyph.to_string(),
                icon_data_url,
                is_system: false,
                vaulted: false,
                original_desktop_path: None,
                col: None,
                row: None,
                slot: None,
            });
        }
    }

    results
}

#[cfg(target_os = "windows")]
fn notify_shell_item_event(event_id: windows::Win32::UI::Shell::SHCNE_ID, path: &Path) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::UI::Shell::{SHChangeNotify, SHCNF_PATHW};
    let wide: Vec<u16> = OsStr::new(path)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        SHChangeNotify(event_id, SHCNF_PATHW, Some(wide.as_ptr() as *const _), None);
    }
}

#[cfg(target_os = "windows")]
fn notify_shell_desktop_change(dir_path: &Path) {
    use windows::Win32::UI::Shell::SHCNE_UPDATEDIR;
    notify_shell_item_event(SHCNE_UPDATEDIR, dir_path);
}

#[cfg(not(target_os = "windows"))]
fn notify_shell_desktop_change(_dir_path: &Path) {}

fn copy_dir_recursive(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let file_type = entry.file_type()?;
        let dst_path = dst.join(entry.file_name());
        reject_link(&entry.path())?;
        if file_type.is_dir() {
            copy_dir_recursive(&entry.path(), &dst_path)?;
        } else {
            copy_exclusive(&entry.path(), &dst_path)?;
        }
    }
    Ok(())
}

fn drive_letter(path: &Path) -> Option<char> {
    let s = path.to_string_lossy();
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        Some((bytes[0] as char).to_ascii_uppercase())
    } else {
        None
    }
}

fn is_same_volume(a: &Path, b: &Path) -> bool {
    match (drive_letter(a), drive_letter(b)) {
        (Some(da), Some(db)) => da == db,
        _ => false,
    }
}

#[cfg(windows)]
#[path = "folder_attributes.rs"]
pub(crate) mod folder_attributes;
#[cfg(windows)]
pub use folder_attributes::{cloak_desktop_folder, uncloak_desktop_folder};

#[cfg(not(target_os = "windows"))]
pub fn cloak_desktop_folder(_dir: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub fn uncloak_desktop_folder(_dir: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(target_os = "windows")]
fn mark_dir_hidden(dir: &Path) {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        GetFileAttributesW, SetFileAttributesW, FILE_ATTRIBUTE_HIDDEN, INVALID_FILE_ATTRIBUTES,
    };
    let wide: Vec<u16> = OsStr::new(dir)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        let attrs = GetFileAttributesW(PCWSTR(wide.as_ptr()));
        if attrs != INVALID_FILE_ATTRIBUTES && (attrs & FILE_ATTRIBUTE_HIDDEN.0) == 0 {
            let _ = SetFileAttributesW(
                PCWSTR(wide.as_ptr()),
                windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES(
                    attrs | FILE_ATTRIBUTE_HIDDEN.0,
                ),
            );
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn mark_dir_hidden(_dir: &Path) {}

fn same_volume_vault_candidate(desktop_dir: &Path) -> Option<PathBuf> {
    // Never create `.DeskCapsuleVault` inside a OneDrive sync tree (e.g. `OneDrive\Desktop`),
    // which would upload hidden vault metadata & churn cloud sync state.
    let inside_onedrive = desktop_dir.components().any(|c| {
        c.as_os_str()
            .to_string_lossy()
            .to_ascii_lowercase()
            .starts_with("onedrive")
    });
    if inside_onedrive {
        return None;
    }
    let parent = desktop_dir.parent()?;
    Some(parent.join(".DeskCapsuleVault"))
}

/// Returns all vault directories in use: the default AppData `vault/` plus any existing
/// hidden same-volume `.DeskCapsuleVault` sibling directories used for instant O(1)
/// zero-copy vaulting of desktop folders & documents located on another drive (e.g. `D:`).
pub fn all_vault_dirs(default_vault_dir: &Path) -> Vec<PathBuf> {
    let mut dirs = vec![default_vault_dir.to_path_buf()];
    for desktop_dir in known_desktop_dirs() {
        if !is_same_volume(&desktop_dir, default_vault_dir) {
            if let Some(cand) = same_volume_vault_candidate(&desktop_dir) {
                if cand.exists() && !dirs.contains(&cand) {
                    dirs.push(cand);
                }
            }
        }
    }
    dirs
}

/// Chooses the optimal vault directory for `src`:
/// - Tiny `.lnk`/`.url` shortcuts or items already on the AppData drive go to `default_vault_dir`.
/// - Desktop folders & real documents (`.docx`, `.pdf`, `.xlsx`, media, archives, etc.) on a
///   different drive (e.g. `D:\Desktop` while AppData is on `C:`) go into a hidden sibling
///   `.DeskCapsuleVault` on that same volume so moving in/out is an instant <1ms NTFS rename
///   with zero cross-drive copy and zero `C:` drive bloat.
fn resolve_vault_dir_for_source(src: &Path, default_vault_dir: &Path) -> PathBuf {
    let is_shortcut = !src.is_dir()
        && src
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| {
                let l = e.to_ascii_lowercase();
                l == "lnk" || l == "url"
            })
            .unwrap_or(false);

    if !is_shortcut && !is_same_volume(src, default_vault_dir) {
        if let Some(desktop_dir) = src.parent() {
            if let Some(cand) = same_volume_vault_candidate(desktop_dir) {
                if fs::create_dir_all(&cand).is_ok() {
                    mark_dir_hidden(&cand);
                    return cand;
                }
            }
        }
    }
    default_vault_dir.to_path_buf()
}

/// Recursively checks whether every file inside `dir` can be opened with exclusive
/// `DELETE` access (without modifying or deleting anything) before starting a cross-volume
/// move. Catches files locked by Word, Excel, SQLite, IDEs, etc. BEFORE any bytes are
/// copied or removed, preventing partial-delete data loss.
#[cfg(target_os = "windows")]
fn preflight_check_dir_unlocked(dir: &Path) -> Result<(), String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_NONE, OPEN_EXISTING,
    };

    const DELETE_ACCESS: u32 = 0x0001_0000;

    let entries =
        fs::read_dir(dir).map_err(|e| format!("Cannot read folder '{}': {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Failed reading folder entry: {e}"))?;
        let p = entry.path();
        let ft = entry
            .file_type()
            .map_err(|e| format!("Failed reading file type: {e}"))?;
        reject_link(&p).map_err(|e| e.to_string())?;
        if ft.is_dir() {
            preflight_check_dir_unlocked(&p)?;
        } else if ft.is_file() {
            let wide: Vec<u16> = OsStr::new(&p)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let handle = unsafe {
                CreateFileW(
                    PCWSTR(wide.as_ptr()),
                    DELETE_ACCESS,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAGS_AND_ATTRIBUTES(0),
                    None,
                )
            };
            match handle {
                Ok(h) => unsafe {
                    let _ = CloseHandle(h);
                },
                Err(e) => {
                    return Err(format!(
                        "File '{}' is currently open or locked by another program ({e})",
                        p.file_name().and_then(|n| n.to_str()).unwrap_or("unknown")
                    ));
                }
            }
        }
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn preflight_check_dir_unlocked(_dir: &Path) -> Result<(), String> {
    Ok(())
}

/// Verifies that every file copied from `src` to `dst` exists with matching byte length
/// before `src` is eligible for cleanup.
fn verify_dir_copy(src: &Path, dst: &Path) -> Result<(usize, u64), String> {
    let mut files = 0usize;
    let mut bytes = 0u64;
    let entries = fs::read_dir(src)
        .map_err(|e| format!("Verify failed reading source '{}': {e}", src.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("Verify entry error: {e}"))?;
        let ft = entry
            .file_type()
            .map_err(|e| format!("Verify type error: {e}"))?;
        let sp = entry.path();
        let dp = dst.join(entry.file_name());
        if ft.is_dir() {
            if !dp.is_dir() {
                return Err(format!(
                    "Verify failed: missing copied directory '{}'",
                    dp.display()
                ));
            }
            let (cf, cb) = verify_dir_copy(&sp, &dp)?;
            files += cf;
            bytes += cb;
        } else if ft.is_file() {
            let sm = fs::metadata(&sp).map_err(|e| format!("Verify src metadata failed: {e}"))?;
            let dm = fs::metadata(&dp)
                .map_err(|e| format!("Verify dst file missing '{}': {e}", dp.display()))?;
            if sm.len() != dm.len() {
                return Err(format!(
                    "Verify size mismatch on '{}' ({} != {})",
                    dp.display(),
                    sm.len(),
                    dm.len()
                ));
            }
            compare_files(&mut fs::File::open(&sp).map_err(|e| e.to_string())?, &dp)
                .map_err(|e| format!("Verify {}: {e}", dp.display()))?;
            files += 1;
            bytes += sm.len();
        }
    }
    Ok((files, bytes))
}

#[path = "safe_move.rs"]
pub(crate) mod safe_move;
#[cfg(test)]
use safe_move::move_path_cross_volume;
use safe_move::{compare_files, copy_exclusive, move_unique, reject_link};

pub(crate) fn is_on_desktop(path: &Path) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    let parent_norm = parent
        .to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase();
    known_desktop_dirs().iter().any(|d| {
        d.to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_ascii_lowercase()
            == parent_norm
    })
}

/// Returns `true` iff any capsule holds an unvaulted file whose parent directory is
/// one of the Windows Desktop directories (e.g. an unmovable Public Desktop shortcut).
pub fn has_unvaulted_desktop_entry(config: &PersistedConfig) -> bool {
    let desktop_dirs_norm: Vec<String> = known_desktop_dirs()
        .iter()
        .map(|d| {
            d.to_string_lossy()
                .trim_end_matches(['\\', '/'])
                .to_ascii_lowercase()
        })
        .collect();
    if desktop_dirs_norm.is_empty() {
        return false;
    }
    config.folders.iter().any(|f| {
        f.apps.iter().any(|a| {
            if a.vaulted
                || a.original_desktop_path.is_some()
                || a.path.is_empty()
                || a.path.starts_with("demo://")
            {
                return false;
            }
            Path::new(&a.path)
                .parent()
                .map(|p| {
                    let norm = p
                        .to_string_lossy()
                        .trim_end_matches(['\\', '/'])
                        .to_ascii_lowercase();
                    desktop_dirs_norm.contains(&norm)
                })
                .unwrap_or(false)
        })
    })
}

fn unique_dest_path(dir: &Path, file_name: &str, is_dir: bool) -> PathBuf {
    let candidate = dir.join(file_name);
    if fs::symlink_metadata(&candidate).is_err() {
        return candidate;
    }
    let p = Path::new(file_name);
    let stem = if is_dir {
        file_name
    } else {
        p.file_stem().and_then(|s| s.to_str()).unwrap_or(file_name)
    };
    let ext = if is_dir {
        None
    } else {
        p.extension().and_then(|e| e.to_str())
    };
    for i in 1..1000 {
        let next_name = match ext {
            Some(ex) => format!("{stem} ({i}).{ex}"),
            None => format!("{stem} ({i})"),
        };
        let next = dir.join(next_name);
        if fs::symlink_metadata(&next).is_err() {
            return next;
        }
    }
    dir.join(format!(
        "{}_{}",
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0),
        file_name
    ))
}

pub fn entries_from_paths(paths: &[PathBuf], cache_dir: &Path, vault_dir: &Path) -> Vec<AppEntry> {
    let mut results = Vec::new();
    let mut touched_dirs: Vec<PathBuf> = Vec::new();

    for path in paths {
        let full_path = path.to_string_lossy().to_string();
        if full_path.trim().is_empty() || fs::symlink_metadata(path).is_err() {
            continue;
        }
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&full_path)
            .to_string();
        let lower = file_name.to_ascii_lowercase();
        let is_dir = path.is_dir();
        let display_name = if !is_dir && (lower.ends_with(".lnk") || lower.ends_with(".url")) {
            path.file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(&file_name)
                .to_string()
        } else {
            file_name.clone()
        };
        let (color, glyph) = classify_visual(&full_path, is_dir, false);

        // If the dropped item lives on Windows Desktop, move it into DeskCapsule's
        // vault directory (same-volume hidden `.DeskCapsuleVault` for folders/documents
        // on another drive for instant O(1) zero-copy moves!) so the original icon
        // disappears cleanly from the desktop!
        let mut final_path = full_path.clone();
        let mut vaulted = false;
        let mut original_desktop_path = None;

        if path.exists() && is_on_desktop(path) {
            if is_dir {
                // Pre-extract crisp folder icon before setting `HIDDEN | SYSTEM` attributes
                let _ = get_or_extract_icon_data_url(&full_path, cache_dir);
                // Keep desktop FOLDERS in place at their exact original Desktop path and
                // cloak only the top-level directory entry (`HIDDEN | SYSTEM`). Every file
                // inside stays 100% normal & untouched so AI tools (Antigravity, Codex,
                // Claude), IDEs, Git, and recent file links NEVER break with "File not found"!
                if let Err(e) = cloak_desktop_folder(path) {
                    if let Some(log) = crate::persistence::default_diag_log_dir() {
                        crate::persistence::append_diag_log_to_dir(
                            &log,
                            &format!("WARN: cloak desktop folder failed: {e}"),
                        );
                    }
                    continue;
                }
                final_path = full_path.clone();
                vaulted = true;
                original_desktop_path = Some(full_path.clone());
                #[cfg(target_os = "windows")]
                {
                    notify_shell_item_event(windows::Win32::UI::Shell::SHCNE_ATTRIBUTES, path);
                    notify_shell_item_event(windows::Win32::UI::Shell::SHCNE_RMDIR, path);
                }
                if let Some(p) = path.parent() {
                    let pb = p.to_path_buf();
                    if !touched_dirs.contains(&pb) {
                        touched_dirs.push(pb);
                    }
                }
            } else {
                let target_vault = resolve_vault_dir_for_source(path, vault_dir);
                let movement = safe_move::move_for_layout(
                    path,
                    &target_vault,
                    &file_name,
                    safe_move::Commit::Absorb,
                );
                if let Err(e) = &movement {
                    if let Some(log) = crate::persistence::default_diag_log_dir() {
                        crate::persistence::append_diag_log_to_dir(
                            &log,
                            &format!("WARN: move failed: {e}"),
                        );
                    }
                    continue;
                }
                if let Ok(dest) = movement {
                    final_path = dest.to_string_lossy().to_string();
                    vaulted = true;
                    original_desktop_path = Some(full_path.clone());
                    #[cfg(target_os = "windows")]
                    {
                        notify_shell_item_event(windows::Win32::UI::Shell::SHCNE_DELETE, path);
                    }
                    if let Some(p) = path.parent() {
                        let pb = p.to_path_buf();
                        if !touched_dirs.contains(&pb) {
                            touched_dirs.push(pb);
                        }
                    }
                }
            }
        }

        // Extract icon from final_path so the cached filename matches `app.path` 1:1
        let icon_data_url = get_or_extract_icon_data_url(&final_path, cache_dir)
            .or_else(|| get_or_extract_icon_data_url(&full_path, cache_dir));

        results.push(AppEntry {
            id: format!("item_{}", final_path.to_ascii_lowercase()),
            name: display_name,
            path: final_path,
            color: color.to_string(),
            glyph: glyph.to_string(),
            icon_data_url,
            is_system: false,
            vaulted,
            original_desktop_path,
            col: None,
            row: None,
            slot: None,
        });
    }

    for dir in touched_dirs {
        notify_shell_desktop_change(&dir);
    }

    results
}

pub fn restore_vaulted_file(
    vault_path: &str,
    original_desktop_path: Option<&str>,
    drop_x: Option<i32>,
    drop_y: Option<i32>,
    capsule_cells: &[(u32, u32)],
) -> Result<String, String> {
    let src = Path::new(vault_path);
    match fs::metadata(src) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(format!(
                "Cannot confirm identity of missing vaulted item: {vault_path}"
            ));
        }
        Err(e) => {
            return Err(format!("Cannot access vaulted file '{}': {e}", vault_path));
        }
    }

    // Fast path: in-place cloaked desktop folder — simply strip `HIDDEN | SYSTEM` without
    // moving a single byte, keeping its original Desktop path 100% intact!
    if src.is_dir() && is_on_desktop(src) {
        uncloak_desktop_folder(src)?;
        #[cfg(target_os = "windows")]
        {
            notify_shell_item_event(windows::Win32::UI::Shell::SHCNE_ATTRIBUTES, src);
            notify_shell_item_event(windows::Win32::UI::Shell::SHCNE_MKDIR, src);
        }
        if let Some(parent) = src.parent() {
            notify_shell_desktop_change(parent);
        }
        if let (Some(px), Some(py)) = (drop_x, drop_y) {
            if let Some(dest_name) = src
                .file_name()
                .and_then(|n| n.to_str())
                .map(|s| s.to_string())
            {
                let reserved_capsules = capsule_cells.to_vec();
                std::thread::spawn(move || {
                    for _ in 0..24 {
                        std::thread::sleep(std::time::Duration::from_millis(85));
                        if crate::win32::native_icons::position_desktop_icon(
                            &dest_name,
                            px,
                            py,
                            &reserved_capsules,
                        ) {
                            break;
                        }
                    }
                });
            }
        }
        return Ok(vault_path.to_string());
    }

    #[cfg(not(test))]
    {
        let root = crate::persistence::default_diag_log_dir()
            .ok_or("Cannot locate vault")?
            .join("vault");
        let src_parent_norm = src
            .parent()
            .map(|p| {
                p.to_string_lossy()
                    .replace('/', "\\")
                    .trim_end_matches('\\')
                    .to_ascii_lowercase()
            })
            .unwrap_or_default();
        if !all_vault_dirs(&root).iter().any(|d| {
            d.to_string_lossy()
                .replace('/', "\\")
                .trim_end_matches('\\')
                .to_ascii_lowercase()
                == src_parent_norm
        }) {
            return Err("Unrecognized vault directory".into());
        }
    }

    let desktop_dir = known_desktop_dirs()
        .into_iter()
        .next()
        .ok_or_else(|| "Desktop directory not found".to_string())?;

    let desktop_norms: Vec<String> = known_desktop_dirs()
        .iter()
        .map(|d| {
            d.to_string_lossy()
                .replace('/', "\\")
                .trim_end_matches('\\')
                .to_ascii_lowercase()
        })
        .collect();
    let target_parent = original_desktop_path
        .and_then(|p| Path::new(p).parent().map(|d| d.to_path_buf()))
        .filter(|d| {
            let norm = d
                .to_string_lossy()
                .replace('/', "\\")
                .trim_end_matches('\\')
                .to_ascii_lowercase();
            desktop_norms.contains(&norm)
        })
        .unwrap_or_else(|| desktop_dir.clone());

    let file_name = original_desktop_path
        .and_then(|p| Path::new(p).file_name())
        .or_else(|| src.file_name())
        .and_then(|n| n.to_str())
        .ok_or_else(|| "Invalid file name".to_string())?
        .to_string();

    let is_dir = src.is_dir();
    let mut actual_parent = target_parent.clone();
    let commit = if original_desktop_path.is_some() {
        safe_move::Commit::Restore
    } else {
        safe_move::Commit::Independent
    };
    let dest = match safe_move::move_for_layout(src, &actual_parent, &file_name, commit) {
        Ok(path) => path,
        Err(first) if actual_parent != desktop_dir && src.exists() && !src.is_dir() => {
            actual_parent = desktop_dir;
            safe_move::move_for_layout(src, &actual_parent, &file_name, commit)
                .map_err(|e| format!("Restore failed: {first}; fallback: {e}"))?
        }
        Err(e) => return Err(e),
    };
    if !dest.exists() {
        return Err(format!(
            "Restore verification failed: destination '{}' does not exist",
            dest.display()
        ));
    }
    #[cfg(target_os = "windows")]
    {
        let evt = if is_dir {
            windows::Win32::UI::Shell::SHCNE_MKDIR
        } else {
            windows::Win32::UI::Shell::SHCNE_CREATE
        };
        notify_shell_item_event(evt, &dest);
    }
    notify_shell_desktop_change(&actual_parent);

    // Once Explorer inserts the restored icon into SysListView32, move it directly to
    // the exact drop cell (avoiding both native icons and capsules) and save via SaveViewState.
    if let (Some(px), Some(py)) = (drop_x, drop_y) {
        let dest_name = dest
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&file_name)
            .to_string();
        let reserved_capsules = capsule_cells.to_vec();
        std::thread::spawn(move || {
            for _ in 0..24 {
                std::thread::sleep(std::time::Duration::from_millis(85));
                if crate::win32::native_icons::position_desktop_icon(
                    &dest_name,
                    px,
                    py,
                    &reserved_capsules,
                ) {
                    break;
                }
            }
        });
    }

    Ok(dest.to_string_lossy().to_string())
}

fn drive_root_is_available(path_str: &str) -> bool {
    let trimmed = path_str.trim();
    if trimmed.is_empty() {
        return false;
    }
    // Never prune offline UNC network shares or WSL paths
    if trimmed.starts_with("\\\\") || trimmed.starts_with("//") {
        return false;
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = (bytes[0] as char).to_ascii_uppercase();
        return Path::new(&format!("{drive}:\\")).exists();
    }
    true
}

pub(crate) fn expand_env_vars(input: &str) -> String {
    if !input.contains('%') {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len());
    let chars: Vec<char> = input.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '%' {
            if let Some(rel_end) = chars[i + 1..].iter().position(|&c| c == '%') {
                let end = i + 1 + rel_end;
                if end > i + 1 {
                    let var_name: String = chars[i + 1..end].iter().collect();
                    let resolved = std::env::var(&var_name).ok().or_else(|| {
                        let lower = var_name.to_ascii_lowercase();
                        std::env::vars()
                            .find(|(k, _)| k.to_ascii_lowercase() == lower)
                            .map(|(_, v)| v)
                    });
                    if let Some(val) = resolved {
                        out.push_str(&val);
                        i = end + 1;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Returns `true` ONLY when the filesystem definitively reports `ErrorKind::NotFound`.
/// Transient `PermissionDenied`, sharing violations, or AV locks return `false` so
/// protected executables (e.g. under `WindowsApps` / `Program Files`) are never treated as dead.
fn path_is_definitely_missing(path: &Path) -> bool {
    matches!(
        fs::symlink_metadata(path),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound
    )
}

/// Checks whether a `.lnk` shortcut's target application/folder has been uninstalled or
/// deleted. Safely ignores:
/// - MSI advertised shortcuts (`SLDF_HAS_DARWINID`)
/// - Shortcuts on temporarily unmounted drives or UNC network paths
/// - Non-AppsFolder virtual shell PIDLs (Control Panel, Network, etc.)
///
/// For MSIX/UWP shortcuts (empty `GetPath`, `AppsFolder` AUMID PIDL), verifies whether
/// `shell:AppsFolder\<AUMID>` still resolves in Windows.
#[cfg(target_os = "windows")]
pub fn is_lnk_target_dead(lnk_path: &str) -> bool {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{Interface, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{S_FALSE, S_OK};
    use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ,
    };
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{
        IShellLinkDataList, IShellLinkW, SHGetNameFromIDList, SHParseDisplayName, ShellLink,
        SIGDN_DESKTOPABSOLUTEPARSING, SLDF_HAS_DARWINID,
    };

    if !lnk_path.to_ascii_lowercase().ends_with(".lnk") {
        return false;
    }

    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let need_uninit = hr == S_OK || hr == S_FALSE;

        let result = (|| -> bool {
            let Ok(link): Result<IShellLinkW, _> =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)
            else {
                return false;
            };
            let Ok(pf) = link.cast::<IPersistFile>() else {
                return false;
            };
            let wide: Vec<u16> = OsStr::new(lnk_path)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            if pf.Load(PCWSTR(wide.as_ptr()), STGM_READ).is_err() {
                return false;
            }

            // Never prune MSI advertised shortcuts (e.g. Office Darwin shortcuts)
            if let Ok(dl) = link.cast::<IShellLinkDataList>() {
                if let Ok(flags) = dl.GetFlags() {
                    if (flags & SLDF_HAS_DARWINID.0 as u32) != 0 {
                        return false;
                    }
                }
            }

            let mut path_buf = [0u16; 1024];
            let mut find_data = WIN32_FIND_DATAW::default();
            if link.GetPath(&mut path_buf, &mut find_data, 0).is_ok() {
                let nul = path_buf
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(path_buf.len());
                let raw_target = String::from_utf16_lossy(&path_buf[..nul])
                    .trim()
                    .to_string();
                if !raw_target.is_empty() {
                    let expanded = expand_env_vars(&raw_target);
                    if !Path::new(&expanded).is_absolute() || !drive_root_is_available(&expanded) {
                        return false;
                    }
                    if !path_is_definitely_missing(Path::new(&expanded)) {
                        return false;
                    }
                    if raw_target != expanded && !path_is_definitely_missing(Path::new(&raw_target))
                    {
                        return false;
                    }
                    return true;
                }
            }

            // Empty GetPath: check if this is an MSIX/UWP AppsFolder shortcut via PIDL
            let Ok(pidl) = link.GetIDList() else {
                return false;
            };
            if pidl.is_null() {
                return false;
            }
            let name_res: Result<PWSTR, _> =
                SHGetNameFromIDList(pidl, SIGDN_DESKTOPABSOLUTEPARSING);
            CoTaskMemFree(Some(pidl as *const _));

            let Ok(pwstr) = name_res else {
                return false;
            };
            let parsing_name = pwstr.to_string().unwrap_or_default();
            CoTaskMemFree(Some(pwstr.0 as *const _));

            let trimmed = parsing_name.trim();
            let aumid = if trimmed
                .to_ascii_lowercase()
                .contains("{4234d49b-0245-4df3-b780-3893943456e1}\\")
            {
                trimmed.rsplit('\\').next().map(|s| s.to_string())
            } else if !trimmed.is_empty()
                && !trimmed.contains('\\')
                && !trimmed.contains(':')
                && trimmed.contains('!')
            {
                Some(trimmed.to_string())
            } else {
                None
            };

            let Some(aumid) = aumid else {
                return false;
            };

            let query = format!("shell:AppsFolder\\{aumid}");
            let q_wide: Vec<u16> = OsStr::new(&query)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let mut out_pidl: *mut ITEMIDLIST = std::ptr::null_mut();
            let mut sfgao = 0u32;
            let resolved = SHParseDisplayName(
                PCWSTR(q_wide.as_ptr()),
                None,
                &mut out_pidl,
                0,
                Some(&mut sfgao as *mut _),
            )
            .is_ok()
                && !out_pidl.is_null();
            if !out_pidl.is_null() {
                CoTaskMemFree(Some(out_pidl as *const _));
            }
            !resolved
        })();

        if need_uninit {
            CoUninitialize();
        }
        result
    }
}

#[cfg(not(target_os = "windows"))]
pub fn is_lnk_target_dead(_lnk_path: &str) -> bool {
    false
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeadReason {
    /// The shortcut/file itself was deleted (e.g. right-click Delete inside capsule).
    /// Safe to prune immediately.
    FileMissing,
    /// The `.lnk` still exists, but its target `.exe`/folder/UWP package is missing.
    /// May be a transient in-place auto-update (e.g. Antigravity, VS Code, Electron apps),
    /// so it must remain continuously absent across the grace window before pruning.
    TargetMissing,
}

const MISSING_TARGET_GRACE_SECS: u64 = 60;
const MISSING_TARGET_MIN_CHECKS: u32 = 3;
const MISSING_TARGET_MIN_STEP_SECS: u64 = 3;
const MISSING_VAULT_FILE_GRACE_SECS: u64 = 2;
const MISSING_VAULT_FILE_MIN_CHECKS: u32 = 2;

#[derive(Debug, Clone, Copy)]
struct MissingObservation {
    first_seen: Instant,
    last_counted: Instant,
    checks: u32,
}

#[derive(Default)]
struct MissingTargetTracker {
    entries: HashMap<String, MissingObservation>,
}

impl MissingTargetTracker {
    fn clear(&mut self, key: &str) {
        self.entries.remove(key);
    }

    fn observe_missing_with(
        &mut self,
        key: &str,
        now: Instant,
        min_step_secs: u64,
        min_checks: u32,
        grace_secs: u64,
    ) -> bool {
        let obs = self
            .entries
            .entry(key.to_string())
            .or_insert(MissingObservation {
                first_seen: now,
                last_counted: now,
                checks: 1,
            });
        if now.duration_since(obs.last_counted) >= Duration::from_secs(min_step_secs) {
            obs.checks = obs.checks.saturating_add(1);
            obs.last_counted = now;
        }
        obs.checks >= min_checks
            && now.duration_since(obs.first_seen) >= Duration::from_secs(grace_secs)
    }

    fn retain_active(&mut self, active: &HashSet<String>) {
        self.entries.retain(|k, _| active.contains(k));
    }

    fn observe_missing(&mut self, key: &str, now: Instant) -> bool {
        self.observe_missing_with(
            key,
            now,
            MISSING_TARGET_MIN_STEP_SECS,
            MISSING_TARGET_MIN_CHECKS,
            MISSING_TARGET_GRACE_SECS,
        )
    }
}

fn missing_target_tracker() -> &'static Mutex<MissingTargetTracker> {
    static TRACKER: OnceLock<Mutex<MissingTargetTracker>> = OnceLock::new();
    TRACKER.get_or_init(|| Mutex::new(MissingTargetTracker::default()))
}

fn missing_vault_file_tracker() -> &'static Mutex<MissingTargetTracker> {
    static TRACKER: OnceLock<Mutex<MissingTargetTracker>> = OnceLock::new();
    TRACKER.get_or_init(|| Mutex::new(MissingTargetTracker::default()))
}

/// Classifies whether a file/shortcut path has been deleted (`FileMissing`) or whether
/// a `.lnk`'s target application/folder is currently missing (`TargetMissing`).
pub fn classify_path_dead(path_str: &str) -> Option<DeadReason> {
    let trimmed = path_str.trim();
    if trimmed.is_empty() {
        return None;
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("demo://") || lower.starts_with("shell:") {
        return None;
    }
    if !drive_root_is_available(trimmed) {
        return None;
    }
    let p = Path::new(trimmed);
    // Use symlink_metadata so a symlink whose target drive is temporarily offline is NOT
    // misclassified as FileMissing (only genuine ErrorKind::NotFound on the entry itself).
    match fs::symlink_metadata(p) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Some(DeadReason::FileMissing);
        }
        Err(_) => return None,
    }
    if lower.ends_with(".lnk") && is_lnk_target_dead(trimmed) {
        return Some(DeadReason::TargetMissing);
    }
    None
}

fn normalize_scanner_path(p: &str) -> String {
    p.trim()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

fn should_prune_app_entry(
    app: &AppEntry,
    allow_target_missing_prune: bool,
    confirm_target_norm: Option<&str>,
) -> bool {
    if app.is_system {
        return false;
    }
    let key = normalize_scanner_path(&app.path);
    match classify_path_dead(&app.path) {
        None => {
            missing_target_tracker()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear(&key);
            missing_vault_file_tracker()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear(&key);
            false
        }
        Some(DeadReason::FileMissing) if app.vaulted => {
            // Only prune a missing vaulted item when its parent vault directory itself is
            // online and readable (never prune on unmounted drives or missing vault roots),
            // AND either an explicit user shell action targeted this exact path or 2 spaced
            // checks confirm the file was genuinely Cut+Pasted out / uninstalled / deleted.
            let parent_online = Path::new(&app.path)
                .parent()
                .map(|d| d.is_dir())
                .unwrap_or(false);
            if !parent_online {
                return false;
            }
            let mut vtracker = missing_vault_file_tracker()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if confirm_target_norm.is_some_and(|t| t == key) {
                vtracker.clear(&key);
                return true;
            }
            let confirmed = vtracker.observe_missing_with(
                &key,
                Instant::now(),
                1,
                MISSING_VAULT_FILE_MIN_CHECKS,
                MISSING_VAULT_FILE_GRACE_SECS,
            );
            if confirmed {
                vtracker.clear(&key);
            }
            confirmed
        }
        Some(DeadReason::FileMissing) => {
            missing_target_tracker()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear(&key);
            true
        }
        Some(DeadReason::TargetMissing) => {
            missing_vault_file_tracker()
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .clear(&key);
            let mut tracker = missing_target_tracker()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            let expired = tracker.observe_missing(&key, Instant::now());
            if allow_target_missing_prune && expired {
                tracker.clear(&key);
                true
            } else {
                false
            }
        }
    }
}

fn trim_vault_trash(trash_dir: &Path) {
    const MAX_VAULT_TRASH_FILES: usize = 60;
    let Ok(entries) = fs::read_dir(trash_dir) else {
        return;
    };
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = entries
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            let m = fs::metadata(&p).ok()?;
            if !m.is_file() {
                return None;
            }
            Some((m.modified().unwrap_or(std::time::UNIX_EPOCH), p))
        })
        .collect();
    if files.len() > MAX_VAULT_TRASH_FILES {
        files.sort_by_key(|a| std::cmp::Reverse(a.0));
        for (_, old) in files.into_iter().skip(MAX_VAULT_TRASH_FILES) {
            let _ = fs::remove_file(old);
        }
    }
}

fn archive_or_remove_dead_vault_lnk(path: &Path, vault_dir: &Path) {
    if !path.exists() {
        return;
    }
    if let Some(parent) = vault_dir.parent() {
        let trash_dir = parent.join("vault_trash");
        if fs::create_dir_all(&trash_dir).is_ok() {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                if move_unique(path, &trash_dir, name).is_ok() {
                    trim_vault_trash(&trash_dir);
                    return;
                }
            }
        }
    }
    // Never hard-delete on archive failure: preserve the file safely and record diagnostic log.
    if let Some(log_dir) = crate::persistence::default_diag_log_dir() {
        crate::persistence::append_diag_log_to_dir(
            &log_dir,
            &format!(
                "WARN: failed to archive dead shortcut '{}' to vault_trash; preserved file on disk",
                path.display()
            ),
        );
    }
}

/// Archives dead `.lnk` files into `vault_trash/` ONLY AFTER `commit_pruned_items` has
/// durably committed the updated layout config, ensuring a failed save or concurrent exit
/// can never leave a vault file missing while the saved layout still expects it.
pub fn archive_committed_dead_vault_lnks(removed_paths: &[String], vault_dir: &Path) {
    let vault_prefixes: Vec<String> = all_vault_dirs(vault_dir)
        .into_iter()
        .map(|d| normalize_scanner_path(&d.to_string_lossy()))
        .filter(|s| !s.is_empty())
        .collect();

    for raw in removed_paths {
        let norm = normalize_scanner_path(raw);
        if !norm.ends_with(".lnk") {
            continue;
        }
        let in_vault = Path::new(raw)
            .parent()
            .map(|p| normalize_scanner_path(&p.to_string_lossy()))
            .is_some_and(|pn| vault_prefixes.contains(&pn));
        if in_vault {
            let p = Path::new(raw);
            if classify_path_dead(raw) == Some(DeadReason::TargetMissing) {
                archive_or_remove_dead_vault_lnk(p, vault_dir);
            }
        }
    }
}

/// Removes deleted or permanently uninstalled entries from all capsules and desktop shortcuts.
/// - Pure config scan: NEVER moves or deletes vault files on disk (call
///   `archive_committed_dead_vault_lnks` only after `save_config` succeeds).
/// - `confirm_target_path`: optional single path targeted by an explicit user shell action
///   (e.g. Delete in native context menu) that may skip the 2-second missing-vault grace.
pub fn prune_dead_entries_in_config(
    config: &mut PersistedConfig,
    vault_dir: &Path,
    allow_target_missing_prune: bool,
) -> PrunedItemsPayload {
    prune_dead_entries_in_config_with_mode(config, vault_dir, allow_target_missing_prune, None)
}

pub fn prune_dead_entries_in_config_with_mode(
    config: &mut PersistedConfig,
    _vault_dir: &Path,
    allow_target_missing_prune: bool,
    confirm_target_path: Option<&str>,
) -> PrunedItemsPayload {
    let mut removed_ids = Vec::new();
    let mut removed_paths = Vec::new();
    let confirm_norm = confirm_target_path.map(normalize_scanner_path);

    for folder in &mut config.folders {
        folder.apps.retain(|app| {
            if should_prune_app_entry(app, allow_target_missing_prune, confirm_norm.as_deref()) {
                removed_ids.push(app.id.clone());
                removed_paths.push(app.path.clone());
                false
            } else {
                true
            }
        });
    }

    config.desktop_apps.retain(|app| {
        if should_prune_app_entry(app, allow_target_missing_prune, confirm_norm.as_deref()) {
            removed_ids.push(app.id.clone());
            removed_paths.push(app.path.clone());
            false
        } else {
            true
        }
    });

    // Prune stale keys from in-memory trackers so deleted/renamed items never accumulate
    let active_keys: HashSet<String> = config
        .folders
        .iter()
        .flat_map(|f| f.apps.iter())
        .chain(config.desktop_apps.iter())
        .map(|a| normalize_scanner_path(&a.path))
        .collect();
    missing_target_tracker()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain_active(&active_keys);
    missing_vault_file_tracker()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain_active(&active_keys);

    PrunedItemsPayload {
        removed_ids,
        removed_paths,
    }
}

/// Startup safety guard: if any file exists in any DeskCapsule vault directory that is
/// not referenced by `config` (e.g. if the JSON config was deleted or reset), restore it
/// back to Desktop so no user icon, document, or folder can ever be lost. Dead `.lnk`
/// orphans pointing to already-uninstalled apps are moved to `vault_trash` instead.
pub fn boot_orphans(vault_dir: &Path, config: &PersistedConfig) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let mut tracked = HashSet::new();
    for f in &config.folders {
        for a in &f.apps {
            tracked.insert(normalize_scanner_path(&a.path));
        }
    }
    for a in &config.desktop_apps {
        tracked.insert(normalize_scanner_path(&a.path));
    }
    for v_dir in all_vault_dirs(vault_dir) {
        let Ok(entries) = fs::read_dir(&v_dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if let Some(fname) = p.file_name().and_then(|n| n.to_str()) {
                let fl = fname.to_ascii_lowercase();
                if fl == "desktop.ini" || fl == "thumbs.db" || fl.starts_with(".dc_removing_") {
                    continue;
                }
            }
            let raw = p.to_string_lossy().to_string();
            let norm = normalize_scanner_path(&raw);
            if !tracked.contains(&norm) {
                candidates.push(p);
            }
        }
    }
    candidates
}

// Never sweep a live vault against an old config snapshot: a user can drop a file
// immediately after the window appears and before deferred startup work executes.
pub fn recover_orphaned_vault_files(
    vault_dir: &Path,
    candidates: Vec<PathBuf>,
    exiting: &std::sync::atomic::AtomicBool,
) {
    for p in candidates {
        if exiting.load(std::sync::atomic::Ordering::Acquire) {
            break;
        }
        let raw = p.to_string_lossy().to_string();
        let norm = raw.to_ascii_lowercase();
        if norm.ends_with(".lnk") && is_lnk_target_dead(&raw) {
            if let Some(log_dir) = crate::persistence::default_diag_log_dir() {
                crate::persistence::append_diag_log_to_dir(
                    &log_dir,
                    &format!(
                        "INFO: archiving orphaned dead shortcut '{}' to vault_trash",
                        p.display()
                    ),
                );
            }
            archive_or_remove_dead_vault_lnk(&p, vault_dir);
        } else if let Err(e) = restore_vaulted_file(&raw, None, None, None, &[]) {
            if let Some(log_dir) = crate::persistence::default_diag_log_dir() {
                crate::persistence::append_diag_log_to_dir(
                    &log_dir,
                    &format!(
                        "WARN: failed to recover orphaned vault item '{}': {e}",
                        p.display()
                    ),
                );
            }
        }
    }
}

/// Transparently migrates legacy vaulted desktop FOLDERS out of `.DeskCapsuleVault` /
/// `vault/` back to their original Desktop path (`Desktop\<folder>`) and cloaks them in
/// place with `HIDDEN | SYSTEM`. Restores full path continuity for AI workspaces (e.g.
/// Antigravity, Codex, VS Code), Git repos, and recent file links automatically on boot.
pub fn migrate_vaulted_desktop_folders_to_in_place(
    config: &mut PersistedConfig,
    default_vault_dir: &Path,
    cache_dir: &Path,
) -> usize {
    use crate::win32::icon_extract::{icon_file_name_for_target, icon_protocol_url};

    let vault_norms: Vec<String> = all_vault_dirs(default_vault_dir)
        .iter()
        .map(|d| {
            d.to_string_lossy()
                .replace('/', "\\")
                .trim_end_matches('\\')
                .to_ascii_lowercase()
        })
        .collect();
    let desktop_dirs = known_desktop_dirs();
    let Some(primary_desktop) = desktop_dirs.first().cloned() else {
        return 0;
    };
    let desktop_norms: Vec<String> = desktop_dirs
        .iter()
        .map(|d| {
            d.to_string_lossy()
                .replace('/', "\\")
                .trim_end_matches('\\')
                .to_ascii_lowercase()
        })
        .collect();

    let mut migrated = 0usize;
    let mut touched_desktops: Vec<PathBuf> = Vec::new();

    for folder in &mut config.folders {
        for app in &mut folder.apps {
            if !app.vaulted {
                continue;
            }
            let src = Path::new(&app.path);
            if !src.is_dir() || is_on_desktop(src) {
                continue;
            }
            let parent_norm = src
                .parent()
                .map(|p| {
                    p.to_string_lossy()
                        .replace('/', "\\")
                        .trim_end_matches('\\')
                        .to_ascii_lowercase()
                })
                .unwrap_or_default();
            if !vault_norms.contains(&parent_norm) {
                continue;
            }

            let target = app
                .original_desktop_path
                .as_deref()
                .map(PathBuf::from)
                .filter(|p| {
                    p.parent()
                        .map(|d| {
                            desktop_norms.contains(
                                &d.to_string_lossy()
                                    .replace('/', "\\")
                                    .trim_end_matches('\\')
                                    .to_ascii_lowercase(),
                            )
                        })
                        .unwrap_or(false)
                })
                .or_else(|| src.file_name().map(|n| primary_desktop.join(n)));

            let Some(dst) = target else {
                continue;
            };
            // Never overwrite an existing Desktop folder; skip safely if a collision exists
            if dst.try_exists().unwrap_or(true) {
                continue;
            }

            if let Err(e) = safe_move::migrate_folder(src, &dst) {
                if let Some(log) = crate::persistence::default_diag_log_dir() {
                    crate::persistence::append_diag_log_to_dir(
                        &log,
                        &format!(
                            "WARN: deferred in-place folder migration for '{}': {e}",
                            src.display()
                        ),
                    );
                }
                continue;
            }

            let cloaked_ok = match cloak_desktop_folder(&dst) {
                Ok(()) => true,
                Err(e) => {
                    if let Some(log) = crate::persistence::default_diag_log_dir() {
                        crate::persistence::append_diag_log_to_dir(
                            &log,
                            &format!(
                                "WARN: failed to cloak migrated folder '{}': {e}",
                                dst.display()
                            ),
                        );
                    }
                    false
                }
            };

            let old_path = app.path.clone();
            let new_path = dst.to_string_lossy().to_string();
            let old_icon = cache_dir.join(icon_file_name_for_target(&old_path));
            let new_icon_name = icon_file_name_for_target(&new_path);
            let new_icon = cache_dir.join(&new_icon_name);
            if new_icon.exists() || (old_icon.exists() && fs::copy(&old_icon, &new_icon).is_ok()) {
                app.icon_data_url = Some(icon_protocol_url(&new_icon_name));
            }
            app.path = new_path.clone();
            if cloaked_ok {
                app.original_desktop_path = Some(new_path);
            } else {
                // Keep folder unvaulted if cloaking failed so restore/exit is never wedged,
                // and clear its pending-move receipt so boot orphan recovery isn't blocked.
                safe_move::reconcile_superseded_receipt(&new_path, None);
                app.vaulted = false;
                app.original_desktop_path = None;
            }

            #[cfg(target_os = "windows")]
            {
                notify_shell_item_event(windows::Win32::UI::Shell::SHCNE_ATTRIBUTES, &dst);
                if cloaked_ok {
                    notify_shell_item_event(windows::Win32::UI::Shell::SHCNE_RMDIR, &dst);
                } else {
                    notify_shell_item_event(windows::Win32::UI::Shell::SHCNE_MKDIR, &dst);
                }
            }
            if let Some(p) = dst.parent() {
                if !touched_desktops.contains(&p.to_path_buf()) {
                    touched_desktops.push(p.to_path_buf());
                }
            }
            migrated += 1;
        }
    }

    for dir in touched_desktops {
        notify_shell_desktop_change(&dir);
    }

    migrated
}

#[derive(Debug, Default, Clone)]
pub struct RestoreAllReport {
    pub restored: usize,
    pub failed: Vec<(String, String)>,
}

/// Moves every vaulted icon, document, and folder inside all capsules back onto the
/// Windows Desktop so the user can uninstall or permanently stop DeskCapsule with zero
/// missing items. Reports every succeeded count and failed item cleanly without silently
/// clearing records for items that could not be restored.
pub fn restore_all_vaulted_items(config: &mut PersistedConfig) -> RestoreAllReport {
    let mut report = RestoreAllReport::default();
    let mut restore_one = |app: &mut AppEntry| {
        if app.vaulted {
            match restore_vaulted_file(
                &app.path,
                app.original_desktop_path.as_deref(),
                None,
                None,
                &[],
            ) {
                Ok(restored_path) => {
                    app.path = restored_path;
                    app.vaulted = false;
                    app.original_desktop_path = None;
                    report.restored += 1;
                }
                Err(err) => {
                    report.failed.push((app.name.clone(), err));
                }
            }
        }
    };
    for folder in &mut config.folders {
        for app in &mut folder.apps {
            restore_one(app);
        }
    }
    for app in &mut config.desktop_apps {
        restore_one(app);
    }
    report
}

#[cfg(target_os = "windows")]
fn normalize_explorer_folder_arg(target: &str) -> Result<String, String> {
    let clean = target.trim().replace('"', "");
    if clean.is_empty() {
        return Err("Empty folder path".to_string());
    }
    // Keep bare drive roots like `D:\` intact; trim trailing slashes on subdirs so
    // Windows argv quoting never encounters an escaped `\"` sequence.
    let bytes = clean.as_bytes();
    if bytes.len() == 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && (bytes[2] == b'\\' || bytes[2] == b'/') {
        return Ok(format!("{}:\\", bytes[0] as char));
    }
    let trimmed = clean.trim_end_matches(['\\', '/']);
    if trimmed.len() == 2 && trimmed.as_bytes()[0].is_ascii_alphabetic() && trimmed.as_bytes()[1] == b':' {
        return Ok(format!("{trimmed}\\"));
    }
    Ok(trimmed.to_string())
}

#[cfg(target_os = "windows")]
fn spawn_explorer_folder(target: &str) -> Result<(), String> {
    use std::process::Command;

    let clean = normalize_explorer_folder_arg(target)?;
    Command::new("explorer.exe")
        .arg(&clean)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("Failed to launch explorer.exe for folder: {e}"))
}

#[cfg(target_os = "windows")]
fn resolve_lnk_directory_target(lnk_path: &str) -> Option<String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::{Interface, PCWSTR};
    use windows::Win32::Foundation::{S_FALSE, S_OK};
    use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, IPersistFile, CLSCTX_INPROC_SERVER,
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, STGM_READ,
    };
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};

    if !lnk_path.to_ascii_lowercase().ends_with(".lnk") {
        return None;
    }
    unsafe {
        let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
        let need_uninit = hr == S_OK || hr == S_FALSE;
        let out = (|| -> Option<String> {
            let link: IShellLinkW =
                CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
            let pf = link.cast::<IPersistFile>().ok()?;
            let wide: Vec<u16> = OsStr::new(lnk_path)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            pf.Load(PCWSTR(wide.as_ptr()), STGM_READ).ok()?;
            let mut path_buf = [0u16; 1024];
            let mut find_data = WIN32_FIND_DATAW::default();
            link.GetPath(&mut path_buf, &mut find_data, 0).ok()?;
            let nul = path_buf
                .iter()
                .position(|&c| c == 0)
                .unwrap_or(path_buf.len());
            let raw = String::from_utf16_lossy(&path_buf[..nul])
                .trim()
                .to_string();
            if raw.is_empty() {
                return None;
            }
            let expanded = expand_env_vars(&raw);
            if Path::new(&expanded).is_dir() {
                Some(expanded)
            } else {
                None
            }
        })();
        if need_uninit {
            CoUninitialize();
        }
        out
    }
}

#[cfg(target_os = "windows")]
pub fn launch_shell_item(target: &str) -> Result<(), String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{S_FALSE, S_OK};
    use windows::Win32::System::Com::{
        CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows::Win32::UI::Shell::{
        ShellExecuteExW, SEE_MASK_FLAG_NO_UI, SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC,
        SHELLEXECUTEINFOW,
    };
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

    let trimmed = target.trim();
    if trimmed.is_empty() {
        return Err("Empty launch path".to_string());
    }

    // Directories, virtual `shell:` CLSIDs, and folder `.lnk` shortcuts bypass ShellExecuteEx's
    // out-of-process Explorer DelegateExecute COM RPC (which can stall and pop up
    // `RPC_S_CALL_FAILED` / "远程过程调用失败" when invoked from desktop-layer WebView apps).
    let lower = trimmed.to_ascii_lowercase();
    if lower.starts_with("shell:") || Path::new(trimmed).is_dir() {
        return spawn_explorer_folder(trimmed);
    }
    if lower.ends_with(".lnk") {
        if let Some(dir_target) = resolve_lnk_directory_target(trimmed) {
            return spawn_explorer_folder(&dir_target);
        }
    }

    // Run ShellExecuteExW on a dedicated freshly initialized STA thread with
    // `COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE` and `SEE_MASK_NOASYNC` so COM/DDE
    // activation never deadlocks WebView2's UI thread or prematurely tears down async RPC calls.
    let owned_target = trimmed.to_string();
    std::thread::spawn(move || -> Result<(), String> {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let need_uninit = hr == S_OK || hr == S_FALSE;

            let wide_path: Vec<u16> = OsStr::new(&owned_target)
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            let wide_dir: Option<Vec<u16>> = Path::new(&owned_target)
                .parent()
                .filter(|p| p.exists())
                .map(|p| {
                    p.as_os_str()
                        .encode_wide()
                        .chain(std::iter::once(0))
                        .collect()
                });
            let dir_ptr = wide_dir
                .as_ref()
                .map(|w| PCWSTR(w.as_ptr()))
                .unwrap_or(PCWSTR::null());

            let run_exec = |mask: u32| -> windows::core::Result<()> {
                let mut sei = SHELLEXECUTEINFOW {
                    cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
                    fMask: mask,
                    lpVerb: PCWSTR::null(),
                    lpFile: PCWSTR(wide_path.as_ptr()),
                    lpDirectory: dir_ptr,
                    nShow: SW_SHOWNORMAL.0,
                    ..Default::default()
                };
                ShellExecuteExW(&mut sei)
            };

            let base_mask = SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
            let res = run_exec(base_mask)
                .or_else(|_| run_exec(SEE_MASK_INVOKEIDLIST | base_mask))
                .map_err(|e| format!("ShellExecuteExW failed: {e}"));

            if need_uninit {
                CoUninitialize();
            }
            res
        }
    })
    .join()
    .map_err(|_| "launch_shell_item worker panicked".to_string())?
}

#[cfg(not(target_os = "windows"))]
pub fn launch_shell_item(_target: &str) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_target_tracker_survives_in_place_updates_and_prunes_after_grace() {
        let mut tracker = MissingTargetTracker::default();
        let t0 = Instant::now();
        let key = "c:\\vault\\antigravity.lnk";

        // During a ~15s in-place update, target disappears briefly: must NOT prune
        assert!(!tracker.observe_missing(key, t0));
        assert!(!tracker.observe_missing(key, t0 + Duration::from_secs(6)));
        assert!(!tracker.observe_missing(key, t0 + Duration::from_secs(12)));

        // Update completes -> target reappears -> tracker clears
        tracker.clear(key);

        // Later genuine uninstall: stays missing across >=3 spaced checks AND >=60s grace
        let t1 = t0 + Duration::from_secs(100);
        assert!(!tracker.observe_missing(key, t1));
        assert!(!tracker.observe_missing(key, t1 + Duration::from_secs(20)));
        assert!(!tracker.observe_missing(key, t1 + Duration::from_secs(59)));
        assert!(tracker.observe_missing(key, t1 + Duration::from_secs(60)));
    }

    #[test]
    fn same_volume_helpers_distinguish_drives_and_compute_sibling_vault() {
        let d_desktop = Path::new(r"D:\example-user\Desktop");
        let d_doc = Path::new(r"D:\example-user\Desktop\report.docx");
        let c_vault = Path::new(r"C:\Users\example-user\AppData\Roaming\com.deskcapsule.desktop\vault");

        assert_eq!(drive_letter(d_doc), Some('D'));
        assert_eq!(drive_letter(c_vault), Some('C'));
        assert!(is_same_volume(d_desktop, d_doc));
        assert!(!is_same_volume(d_doc, c_vault));
        assert_eq!(
            same_volume_vault_candidate(d_desktop),
            Some(PathBuf::from(r"D:\example-user\.DeskCapsuleVault"))
        );
        // Never create .DeskCapsuleVault inside a OneDrive sync tree
        assert_eq!(
            same_volume_vault_candidate(Path::new(r"D:\Users\u\OneDrive\Desktop")),
            None
        );
        assert_eq!(
            same_volume_vault_candidate(Path::new(r"D:\Users\u\OneDrive - Company\Desktop")),
            None
        );
        #[cfg(target_os = "windows")]
        {
            assert_eq!(normalize_explorer_folder_arg(r"D:\").unwrap(), r"D:\");
            assert_eq!(normalize_explorer_folder_arg(r"D:\foo\bar\").unwrap(), r"D:\foo\bar");
        }
    }

    #[test]
    fn document_and_folder_move_and_visual_classification_work() {
        let base = std::env::temp_dir().join(format!(
            "deskcapsule_doc_folder_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let src_dir = base.join("src");
        let dst_dir = base.join("vault");
        fs::create_dir_all(&src_dir).unwrap();
        fs::create_dir_all(&dst_dir).unwrap();

        // Document move & collision-free naming
        let doc_src = src_dir.join("report.docx");
        fs::write(&doc_src, b"hello document").unwrap();
        let doc_dst = unique_dest_path(&dst_dir, "report.docx", false);
        move_path_cross_volume(&doc_src, &doc_dst).unwrap();
        assert!(!doc_src.exists());
        assert_eq!(fs::read(&doc_dst).unwrap(), b"hello document");
        assert_eq!(
            unique_dest_path(&dst_dir, "report.docx", false),
            dst_dir.join("report (1).docx")
        );

        // Dotted folder collision must preserve full folder name (never split on last dot!)
        let dotted_dir = dst_dir.join("release.v1.2");
        fs::create_dir_all(&dotted_dir).unwrap();
        assert_eq!(
            unique_dest_path(&dst_dir, "release.v1.2", true),
            dst_dir.join("release.v1.2 (1)")
        );

        // Nested folder move & restore roundtrip
        let folder_src = src_dir.join("project_notes");
        fs::create_dir_all(folder_src.join("sub")).unwrap();
        fs::write(folder_src.join("sub").join("a.md"), b"# notes").unwrap();
        let folder_dst = unique_dest_path(&dst_dir, "project_notes", true);
        move_path_cross_volume(&folder_src, &folder_dst).unwrap();
        assert!(!folder_src.exists());
        assert_eq!(
            fs::read(folder_dst.join("sub").join("a.md")).unwrap(),
            b"# notes"
        );
        move_path_cross_volume(&folder_dst, &folder_src).unwrap();
        assert!(!folder_dst.exists());
        assert_eq!(
            fs::read(folder_src.join("sub").join("a.md")).unwrap(),
            b"# notes"
        );

        // Visual classification for folders & common document formats
        assert_eq!(
            classify_visual(r"D:\Desktop\notes", true, false),
            ("#4f46e5", "folder")
        );
        assert_eq!(
            classify_visual(r"D:\Desktop\a.docx", false, false),
            ("#059669", "doc")
        );
        assert_eq!(
            classify_visual(r"D:\Desktop\a.pdf", false, false),
            ("#059669", "doc")
        );
        assert_eq!(
            classify_visual(r"D:\Desktop\a.pptx", false, false),
            ("#ea580c", "doc")
        );
        assert_eq!(
            classify_visual(r"D:\Desktop\a.xlsx", false, false),
            ("#16a34a", "grid")
        );
        assert_eq!(
            classify_visual(r"D:\Desktop\a.zip", false, false),
            ("#6366f1", "folder")
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn preflight_detects_locked_file_and_verify_catches_incomplete_copy() {
        let base = std::env::temp_dir().join(format!(
            "deskcapsule_locked_folder_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let src = base.join("课程设计");
        let dst = base.join("vault_copy");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("源代码.cpp"), b"int main() { return 0; }").unwrap();
        fs::write(src.join("实验报告.docx"), b"report bytes").unwrap();
        fs::write(src.join("设计图.png"), b"png bytes").unwrap();
        fs::write(src.join("数据库.db"), b"sqlite-payload").unwrap();

        // Hold an active open file handle on `数据库.db` (reproduces audit P0 #2 scenario)
        let lock_handle = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(src.join("数据库.db"))
            .unwrap();
        #[cfg(target_os = "windows")]
        {
            let err = preflight_check_dir_unlocked(&src);
            assert!(
                err.is_err(),
                "locked file inside folder must be caught before any move"
            );
            // All 4 original files remain 100% untouched
            assert!(src.join("源代码.cpp").exists());
            assert!(src.join("实验报告.docx").exists());
            assert!(src.join("设计图.png").exists());
            assert!(src.join("数据库.db").exists());
        }
        drop(lock_handle);

        // Once unlocked, preflight succeeds and copy verification detects mismatches cleanly
        preflight_check_dir_unlocked(&src).unwrap();
        copy_dir_recursive(&src, &dst).unwrap();
        let (file_count, _) = verify_dir_copy(&src, &dst).unwrap();
        assert_eq!(file_count, 4);

        fs::write(dst.join("数据库.db"), b"SQLITE-PAYLOAD").unwrap();
        assert!(verify_dir_copy(&src, &dst).is_err());
        // Tamper destination file length -> verify_dir_copy must reject
        fs::write(dst.join("数据库.db"), b"short").unwrap();
        assert!(verify_dir_copy(&src, &dst).is_err());

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn restore_rejects_missing_file_and_reports_partial_failures() {
        let base = std::env::temp_dir().join(format!(
            "deskcapsule_restore_safety_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();

        let missing_vault = base.join("missing_in_vault.docx");
        let missing_desktop = base.join("not_on_desktop.docx");

        // P0 #3: missing vault file + missing desktop file MUST return Err (never fake Ok!)
        let err = restore_vaulted_file(
            &missing_vault.to_string_lossy(),
            Some(&missing_desktop.to_string_lossy()),
            None,
            None,
            &[],
        );
        assert!(err.is_err());

        // A same-name replacement is not evidence of a completed restore.
        fs::write(&missing_desktop, b"already restored").unwrap();
        let ok = restore_vaulted_file(
            &missing_vault.to_string_lossy(),
            Some(&missing_desktop.to_string_lossy()),
            None,
            None,
            &[],
        );
        assert!(ok.is_err());

        // P0 #4: restore_all_vaulted_items reports failed items and keeps `vaulted = true`
        let mut cfg = PersistedConfig {
            folders: vec![crate::state::FolderCapsule {
                id: "f1".to_string(),
                title: "Docs".to_string(),
                col: 0,
                row: 0,
                apps: vec![AppEntry {
                    id: "a1".to_string(),
                    name: "MissingDoc".to_string(),
                    path: base.join("gone.docx").to_string_lossy().to_string(),
                    color: "#059669".to_string(),
                    glyph: "doc".to_string(),
                    icon_data_url: None,
                    is_system: false,
                    vaulted: true,
                    original_desktop_path: Some(
                        base.join("also_gone.docx").to_string_lossy().to_string(),
                    ),
                    col: None,
                    row: None,
                    slot: Some(0),
                }],
            }],
            ..PersistedConfig::default()
        };
        let report = restore_all_vaulted_items(&mut cfg);
        assert_eq!(report.restored, 0);
        assert_eq!(report.failed.len(), 1);
        assert_eq!(report.failed[0].0, "MissingDoc");
        assert!(cfg.folders[0].apps[0].vaulted);

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn vaulted_missing_file_prunes_only_when_vault_dir_online_and_confirmed() {
        let base = std::env::temp_dir().join(format!(
            "deskcapsule_vault_prune_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let online_vault = base.join("online_vault");
        let offline_vault = base.join("offline_vault_absent");
        fs::create_dir_all(&online_vault).unwrap();

        let existing_file = online_vault.join("alive.txt");
        fs::write(&existing_file, b"ok").unwrap();
        assert!(!path_is_definitely_missing(&existing_file));
        assert!(path_is_definitely_missing(
            &online_vault.join("cut_out.txt")
        ));

        let mut cfg = PersistedConfig {
            folders: vec![crate::state::FolderCapsule {
                id: "f1".to_string(),
                title: "Docs".to_string(),
                col: 0,
                row: 0,
                apps: vec![
                    AppEntry {
                        id: "offline_item".to_string(),
                        name: "Offline".to_string(),
                        path: offline_vault
                            .join("secret.docx")
                            .to_string_lossy()
                            .to_string(),
                        color: "#059669".to_string(),
                        glyph: "doc".to_string(),
                        icon_data_url: None,
                        is_system: false,
                        vaulted: true,
                        original_desktop_path: None,
                        col: None,
                        row: None,
                        slot: Some(0),
                    },
                    AppEntry {
                        id: "cut_item".to_string(),
                        name: "CutOut".to_string(),
                        path: online_vault
                            .join("cut_out.txt")
                            .to_string_lossy()
                            .to_string(),
                        color: "#059669".to_string(),
                        glyph: "doc".to_string(),
                        icon_data_url: None,
                        is_system: false,
                        vaulted: true,
                        original_desktop_path: None,
                        col: None,
                        row: None,
                        slot: Some(1),
                    },
                ],
            }],
            ..PersistedConfig::default()
        };

        let cut_path = online_vault
            .join("cut_out.txt")
            .to_string_lossy()
            .to_string();

        // 1. Background single-shot observation does NOT immediately prune either item
        let p1 = prune_dead_entries_in_config_with_mode(&mut cfg, &online_vault, true, None);
        assert!(p1.removed_ids.is_empty());
        assert_eq!(cfg.folders[0].apps.len(), 2);

        // 2. Confirming an unrelated path must NOT bypass grace for `cut_item`
        let p_other = prune_dead_entries_in_config_with_mode(
            &mut cfg,
            &online_vault,
            true,
            Some(
                &online_vault
                    .join("unrelated.txt")
                    .to_string_lossy(),
            ),
        );
        assert!(p_other.removed_ids.is_empty());

        // 3. Confirmed prune targeting `cut_out.txt` prunes ONLY that online-vault missing item,
        //    NEVER touching the item whose vault directory is absent/offline!
        let p2 =
            prune_dead_entries_in_config_with_mode(&mut cfg, &online_vault, true, Some(&cut_path));
        assert_eq!(p2.removed_ids, vec!["cut_item".to_string()]);
        assert_eq!(cfg.folders[0].apps.len(), 1);
        assert_eq!(cfg.folders[0].apps[0].id, "offline_item");

        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn cloak_and_uncloak_desktop_folder_preserves_path_and_child_writes() {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;

        let base = std::env::temp_dir().join(format!(
            "deskcapsule_cloak_folder_test_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&base);
        let project = base.join("course-desgin");
        fs::create_dir_all(&project).unwrap();
        let pdf_note = project.join("flowchart.txt");
        fs::write(&pdf_note, b"v1").unwrap();

        cloak_desktop_folder(&project).unwrap();
        let attrs = fs::metadata(&project).unwrap().file_attributes();
        assert_ne!(attrs & FILE_ATTRIBUTE_HIDDEN, 0);
        assert_ne!(attrs & FILE_ATTRIBUTE_SYSTEM, 0);

        // Child files remain 100% accessible & writable at the exact original path!
        fs::write(&pdf_note, b"v2-updated-by-ai").unwrap();
        assert_eq!(fs::read(&pdf_note).unwrap(), b"v2-updated-by-ai");
        let child_attrs = fs::metadata(&pdf_note).unwrap().file_attributes();
        assert_eq!(
            child_attrs & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM),
            0
        );

        uncloak_desktop_folder(&project).unwrap();
        let restored_attrs = fs::metadata(&project).unwrap().file_attributes();
        assert_eq!(
            restored_attrs & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM),
            0
        );

        let _ = fs::remove_dir_all(&base);
    }
}
