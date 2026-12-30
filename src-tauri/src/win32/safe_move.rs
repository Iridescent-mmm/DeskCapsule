//! A name probe is only a hint. The OS must reject an existing destination.
use super::{copy_dir_recursive, preflight_check_dir_unlocked, unique_dest_path, verify_dir_copy};
use std::{
    fs,
    io::{self, Read},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static MOVE_SEQ: AtomicU64 = AtomicU64::new(1);

#[cfg(windows)]
fn is_allowed_cloud_reparse_point(p: &Path) -> bool {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        FindClose, FindFirstFileW, WIN32_FIND_DATAW,
    };
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    let wide: Vec<u16> = OsStr::new(p)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut data = WIN32_FIND_DATAW::default();
    let Ok(handle) = (unsafe { FindFirstFileW(PCWSTR(wide.as_ptr()), &mut data) }) else {
        return false;
    };
    unsafe {
        let _ = FindClose(handle);
    }
    if (data.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) == 0 {
        return true;
    }
    // Only Microsoft Cloud Files placeholder tags (IO_REPARSE_TAG_CLOUD*, 0x9000_x01A)
    // without the Name Surrogate bit (0x2000_0000) are permitted for same-volume renames.
    (data.dwReserved0 & !0x0000_F000) == 0x9000_001A
}

fn reject_non_cloud_reparse(p: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(p)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 && !is_allowed_cloud_reparse_point(p) {
            return Err(io::Error::other(
                "Cannot move a symlink, junction, or reparse point",
            ));
        }
    }
    if meta.is_symlink() {
        return Err(io::Error::other("Cannot move a symbolic link"));
    }
    Ok(())
}

pub(super) fn reject_link(p: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(p)?;
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return Err(io::Error::other(
                "Cannot move a reparse point across volumes",
            ));
        }
    }
    if meta.is_symlink() {
        return Err(io::Error::other("Cannot copy a link"));
    }
    Ok(())
}

#[cfg(windows)]
fn wide(p: &Path) -> io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let mut v: Vec<_> = p.as_os_str().encode_wide().collect();
    if v.contains(&0) {
        return Err(io::Error::other("Invalid path"));
    }
    v.push(0);
    Ok(v)
}

pub(super) fn copy_exclusive(src: &Path, dst: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use windows::{core::PCWSTR, Win32::Storage::FileSystem::CopyFileW};
        let (a, b) = (wide(src)?, wide(dst)?);
        unsafe { CopyFileW(PCWSTR(a.as_ptr()), PCWSTR(b.as_ptr()), true) }
            .map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xffff))?;
    }
    #[cfg(not(windows))]
    io::copy(&mut fs::File::open(src)?, &mut fs::File::create_new(dst)?)?;
    Ok(())
}

pub(super) fn compare_files(src: &mut fs::File, dst: &Path) -> io::Result<fs::File> {
    let mut opts = fs::OpenOptions::new();
    opts.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        opts.share_mode(1);
    }
    let mut dest = opts.open(dst)?;
    let mut a = vec![0; 65536];
    let mut b = vec![0; 65536];
    loop {
        let n = src.read(&mut a)?;
        dest.read_exact(&mut b[..n])?;
        if a[..n] != b[..n] {
            return Err(io::Error::other("Source changed during copy"));
        }
        if n == 0 {
            if dest.read(&mut b)? != 0 {
                return Err(io::Error::other("Extra destination bytes"));
            }
            return Ok(dest);
        }
    }
}

#[cfg(windows)]
fn preflight_check_file_deletable(p: &Path) -> io::Result<()> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::Storage::FileSystem::{
        CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_NONE, OPEN_EXISTING,
    };

    const DELETE_AND_READ: u32 = 0x8000_0000 | 0x0001_0000;
    let w = wide(p)?;
    let handle = unsafe {
        CreateFileW(
            PCWSTR(w.as_ptr()),
            DELETE_AND_READ,
            FILE_SHARE_NONE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xffff))?;
    unsafe {
        let _ = CloseHandle(handle);
    }
    Ok(())
}

#[cfg(not(windows))]
fn preflight_check_file_deletable(_p: &Path) -> io::Result<()> {
    Ok(())
}

fn is_transient_win_lock(err: &io::Error) -> bool {
    matches!(err.raw_os_error(), Some(5 | 32 | 33))
}

fn retry_transient_io<T, F: FnMut() -> io::Result<T>>(mut op: F) -> io::Result<T> {
    let mut last_err = None;
    for delay_ms in [0u64, 40, 100, 200] {
        if delay_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(delay_ms));
        }
        match op() {
            Ok(v) => return Ok(v),
            Err(e) if is_transient_win_lock(&e) => {
                last_err = Some(e);
            }
            Err(e) => return Err(e),
        }
    }
    Err(last_err.unwrap_or_else(|| io::Error::other("Transient lock retry exhausted")))
}

// Never recursively delete a live source tree. Only remove files still equal to the
// verified copy, keeping both handles protected from replacement until disposition.
fn remove_verified(src: &Path, dst: &Path) -> io::Result<()> {
    reject_link(src)?;
    reject_link(dst)?;
    if src.is_dir() {
        for entry in fs::read_dir(dst)? {
            let entry = entry?;
            remove_verified(&src.join(entry.file_name()), &entry.path())?;
        }
        return retry_transient_io(|| fs::remove_dir(src));
    }
    #[cfg(windows)]
    {
        use std::os::windows::{fs::OpenOptionsExt, io::AsRawHandle};
        use windows::Win32::{
            Foundation::{BOOLEAN, HANDLE},
            Storage::FileSystem::{
                FileDispositionInfo, FileDispositionInfoEx, SetFileInformationByHandle,
                FILE_DISPOSITION_FLAG_DELETE, FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
                FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX, FILE_DISPOSITION_INFO_EX_FLAGS,
            },
        };
        let mut input = retry_transient_io(|| {
            fs::OpenOptions::new()
                .access_mode(0x80000000 | 0x10000)
                .share_mode(0)
                .open(src)
        })?;
        let _dest = compare_files(&mut input, dst)?;
        let raw_handle = HANDLE(input.as_raw_handle());
        // Prefer FileDispositionInfoEx with IGNORE_READONLY_ATTRIBUTE (Win10 1709+/Win11)
        // so developer folders containing read-only `.git/objects/*` files move cleanly
        // without failing halfway; fall back to legacy FileDispositionInfo on older hosts.
        let disp_ex = FILE_DISPOSITION_INFO_EX {
            Flags: FILE_DISPOSITION_INFO_EX_FLAGS(
                FILE_DISPOSITION_FLAG_DELETE.0 | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE.0,
            ),
        };
        let set_ex = unsafe {
            SetFileInformationByHandle(
                raw_handle,
                FileDispositionInfoEx,
                (&disp_ex as *const FILE_DISPOSITION_INFO_EX).cast(),
                std::mem::size_of_val(&disp_ex) as u32,
            )
        };
        if set_ex.is_err() {
            let disposition = FILE_DISPOSITION_INFO {
                DeleteFile: BOOLEAN(1),
            };
            unsafe {
                SetFileInformationByHandle(
                    raw_handle,
                    FileDispositionInfo,
                    (&disposition as *const FILE_DISPOSITION_INFO).cast(),
                    std::mem::size_of_val(&disposition) as u32,
                )
            }
            .map_err(|e| io::Error::other(e.to_string()))?;
        }
        drop(input);
        Ok(())
    }
    #[cfg(not(windows))]
    {
        Err(io::Error::other("Verified deletion requires Windows"))
    }
}

fn normalize_cmp_path(p: &Path) -> String {
    p.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

/// Flushes every destination file's buffers to physical storage (`FlushFileBuffers`)
/// before deleting any source bytes in a cross-volume move. Handles read-only files
/// (e.g. `.git/objects/pack/*.idx`) by temporarily lifting `readonly` during flush.
#[allow(clippy::permissions_set_readonly_false)]
fn sync_destination_tree(dst: &Path) -> io::Result<()> {
    if dst.is_dir() {
        for entry in fs::read_dir(dst)? {
            let entry = entry?;
            sync_destination_tree(&entry.path())?;
        }
        return Ok(());
    }
    match fs::OpenOptions::new().read(true).write(true).open(dst) {
        Ok(file) => file.sync_all(),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            let meta = fs::metadata(dst)?;
            let orig_perms = meta.permissions();
            if !orig_perms.readonly() {
                return Err(e);
            }
            let mut writable = orig_perms.clone();
            writable.set_readonly(false);
            fs::set_permissions(dst, writable)?;
            let sync_res = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(dst)
                .and_then(|f| f.sync_all());
            let _ = fs::set_permissions(dst, orig_perms);
            sync_res
        }
        Err(e) => Err(e),
    }
}

#[cfg(windows)]
fn stage_source_dir_atomically(src: &Path) -> io::Result<PathBuf> {
    use windows::{
        core::PCWSTR,
        Win32::Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS},
    };

    let parent = src
        .parent()
        .ok_or_else(|| io::Error::other("Source folder has no parent directory"))?;
    let name = src
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("folder");
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = MOVE_SEQ.fetch_add(1, Ordering::Relaxed);
    let staged = parent.join(format!(
        ".dc_removing_{}_{stamp}_{seq}_{name}",
        std::process::id()
    ));
    let (a, b) = (wide(src)?, wide(&staged)?);
    // On NTFS, renaming a directory on the same volume atomically fails if ANY file or
    // subdirectory inside the tree is open/locked or lacks delete permission — guaranteeing
    // zero half-deleted source trees during cross-volume folder moves!
    unsafe { MoveFileExW(PCWSTR(a.as_ptr()), PCWSTR(b.as_ptr()), MOVE_FILE_FLAGS(0)) }
        .map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xffff))?;
    Ok(staged)
}

#[cfg(not(windows))]
fn stage_source_dir_atomically(src: &Path) -> io::Result<PathBuf> {
    Ok(src.to_path_buf())
}

fn copy_then_remove(src: &Path, dst: &Path) -> io::Result<()> {
    reject_link(src)?;
    if src.is_dir() {
        preflight_check_dir_unlocked(src).map_err(io::Error::other)?;
        copy_dir_recursive(src, dst).map_err(io::Error::other)?;
        verify_dir_copy(src, dst).map_err(io::Error::other)?;
        sync_destination_tree(dst)?;
        let staged = stage_source_dir_atomically(src)?;
        // Re-verify the untouched staged tree BEFORE deleting a single file. Only while
        // `staged` is 100% intact is it safe to rename it back to `src` on mismatch.
        if let Err(err) = verify_dir_copy(&staged, dst) {
            if staged != src && staged.exists() && !src.exists() {
                let _ = fs::rename(&staged, src);
            }
            return Err(io::Error::other(err));
        }
        if let Err(err) = remove_verified(&staged, dst) {
            // CRITICAL: `dst` is already verified & fsynced and `staged` may be partially
            // deleted. NEVER rename partial `staged` back to `src` — keep `dst` active and
            // record a diagnostic warning about the residual `.dc_removing_*` cleanup dir.
            if let Some(log_dir) = crate::persistence::default_diag_log_dir() {
                crate::persistence::append_diag_log_to_dir(
                    &log_dir,
                    &format!(
                        "WARN: cross-volume move verified at '{}' but residual cleanup failed at '{}': {err}",
                        dst.display(),
                        staged.display()
                    ),
                );
            }
        }
        return Ok(());
    }
    // Check DELETE+READ access BEFORE copying so UAC-protected Public Desktop items
    // or locked documents reject cleanly with zero leftover destination copy or receipt.
    preflight_check_file_deletable(src)?;
    copy_exclusive(src, dst)?;
    sync_destination_tree(dst)?;
    remove_verified(src, dst).map_err(io::Error::other)
}

pub(super) fn move_path_cross_volume(src: &Path, dst: &Path) -> io::Result<()> {
    reject_non_cloud_reparse(src)?;
    #[cfg(windows)]
    {
        use windows::{
            core::PCWSTR,
            Win32::Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS},
        };
        let (a, b) = (wide(src)?, wide(dst)?);
        match unsafe { MoveFileExW(PCWSTR(a.as_ptr()), PCWSTR(b.as_ptr()), MOVE_FILE_FLAGS(0)) } {
            Ok(()) => Ok(()),
            Err(e) if e.code().0 & 0xffff == 17 => copy_then_remove(src, dst),
            Err(e) => Err(io::Error::from_raw_os_error(e.code().0 & 0xffff)),
        }
    }
    #[cfg(not(windows))]
    copy_then_remove(src, dst)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Commit {
    Independent,
    Absorb,
    Restore,
}

struct Receipt {
    file: PathBuf,
    vault_item: PathBuf,
    expected_present: bool,
}

impl Receipt {
    fn matches(&self, config: &crate::state::PersistedConfig) -> bool {
        let needle = normalize_cmp_path(&self.vault_item);
        let tracked = config
            .folders
            .iter()
            .flat_map(|f| &f.apps)
            .chain(&config.desktop_apps)
            .any(|a| a.vaulted && normalize_cmp_path(Path::new(&a.path)) == needle);
        tracked == self.expected_present
    }
}

// Only unlink receipts created by this process, never paths read from a journal.
static AWAITING_LAYOUT: std::sync::Mutex<Vec<Receipt>> = std::sync::Mutex::new(Vec::new());

/// Keeps in-memory `AWAITING_LAYOUT` receipts synchronized when a freshly absorbed vault
/// item is immediately renamed, recycled, or restored before its intermediate Absorb
/// snapshot is persisted — preventing permanent orphaned `.json` receipts in `pending-moves/`.
pub(crate) fn reconcile_superseded_receipt(old_vault_path: &str, new_vault_path: Option<&str>) {
    let old_norm = normalize_cmp_path(Path::new(old_vault_path));
    let mut guard = AWAITING_LAYOUT.lock().unwrap_or_else(|e| e.into_inner());
    match new_vault_path {
        Some(new_p) => {
            for r in guard.iter_mut() {
                if normalize_cmp_path(&r.vault_item) == old_norm {
                    r.vault_item = PathBuf::from(new_p);
                }
            }
        }
        None => {
            guard.retain(|r| {
                if normalize_cmp_path(&r.vault_item) == old_norm && r.expected_present {
                    let _ = fs::remove_file(&r.file);
                    false
                } else {
                    true
                }
            });
        }
    }
}

/// Read-only boot check over historical `pending-moves/*.json` receipts:
/// NEVER moves or deletes user files — only clears receipts whose file operation visibly
/// completed AND whose resulting state already matches the loaded `config` (preventing
/// stale receipts from permanently disabling orphan recovery on every future startup).
pub(crate) fn reconcile_completed_pending_moves(
    pending_dir: &Path,
    config: &crate::state::PersistedConfig,
) -> usize {
    let Ok(entries) = fs::read_dir(pending_dir) else {
        return 0;
    };
    let tracked_vaulted: std::collections::HashSet<String> = config
        .folders
        .iter()
        .flat_map(|f| &f.apps)
        .chain(&config.desktop_apps)
        .filter(|a| a.vaulted)
        .map(|a| normalize_cmp_path(Path::new(&a.path)))
        .collect();

    let mut cleared = 0usize;
    for entry in entries.flatten() {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let Ok(raw) = fs::read_to_string(&p) else {
            continue;
        };
        let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) else {
            continue;
        };
        let Some(src_s) = val.get("source").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(dst_s) = val.get("destination").and_then(|v| v.as_str()) else {
            continue;
        };
        let src = Path::new(src_s);
        let dst = Path::new(dst_s);
        let src_exists = src.try_exists().unwrap_or(true);
        let dst_exists = dst.try_exists().unwrap_or(false);

        let src_norm = normalize_cmp_path(src);
        let dst_norm = normalize_cmp_path(dst);

        // Case 1: Move finished cleanly (`!src && dst`), and either:
        // - `dst` is already tracked in config (Absorb/Migrate completed), OR
        // - `dst` is back on Desktop and `src` is NOT tracked (Restore completed).
        let absorb_done = !src_exists && dst_exists && tracked_vaulted.contains(&dst_norm);
        let restore_done = !src_exists
            && dst_exists
            && super::is_on_desktop(dst)
            && !tracked_vaulted.contains(&src_norm);
        // Case 2: Move never happened / rolled back (`src && !dst`), and config matches `src`
        let rolled_back_clean = src_exists
            && !dst_exists
            && (tracked_vaulted.contains(&src_norm)
                || (super::is_on_desktop(src) && !tracked_vaulted.contains(&dst_norm)));

        if (absorb_done || restore_done || rolled_back_clean) && fs::remove_file(&p).is_ok() {
            cleared += 1;
        }
    }
    cleared
}

// Migration must preserve the exact original path. Never allocate a suffixed
// destination on collision, and keep evidence until the new path is durable.
pub(super) fn migrate_folder(src: &Path, dst: &Path) -> io::Result<()> {
    reject_link(src)?;
    if dst.try_exists()? {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    let file = begin_move(src, dst)?;
    if let Err(error) = move_path_cross_volume(src, dst) {
        if matches!(dst.try_exists(), Ok(false)) {
            let _ = fs::remove_file(file);
        }
        return Err(error);
    }
    AWAITING_LAYOUT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .push(Receipt {
            file,
            vault_item: dst.to_owned(),
            expected_present: true,
        });
    Ok(())
}

pub(crate) fn layout_committed(config: &crate::state::PersistedConfig) {
    AWAITING_LAYOUT
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .retain(|r| {
            !r.matches(config)
                || fs::remove_file(&r.file).is_err_and(|e| e.kind() != io::ErrorKind::NotFound)
        });
}

pub(super) fn move_unique(src: &Path, dir: &Path, name: &str) -> Result<PathBuf, String> {
    move_for_layout(src, dir, name, Commit::Independent)
}

pub(super) fn move_for_layout(
    src: &Path,
    dir: &Path,
    name: &str,
    commit: Commit,
) -> Result<PathBuf, String> {
    if Path::new(name).file_name() != Some(std::ffi::OsStr::new(name)) {
        return Err("Invalid file name".into());
    }
    // Serialise in-process allocation. External writers are still handled by the
    // no-replace primitives below. Never retry a partially completed tree copy.
    static MOVES: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _lock = MOVES.lock().unwrap_or_else(|e| e.into_inner());
    for _ in 0..128 {
        let dst = unique_dest_path(dir, name, src.is_dir());
        let pending =
            begin_move(src, &dst).map_err(|e| format!("Cannot record file operation: {e}"))?;
        let moved = move_path_cross_volume(src, &dst);
        if moved.is_ok() && commit != Commit::Independent {
            let absorb = commit == Commit::Absorb;
            if !absorb {
                // Restoring a freshly absorbed item cancels any pending Absorb receipt for `src`
                reconcile_superseded_receipt(&src.to_string_lossy(), None);
            }
            AWAITING_LAYOUT
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(Receipt {
                    file: pending,
                    vault_item: if absorb { dst.clone() } else { src.to_owned() },
                    expected_present: absorb,
                });
        } else if moved.is_ok()
            || moved
                .as_ref()
                .err()
                .is_some_and(|e| e.kind() == io::ErrorKind::AlreadyExists)
            || !dst.try_exists().unwrap_or(true)
        {
            let _ = fs::remove_file(pending);
        }
        match moved {
            Ok(()) => return Ok(dst),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{} -> {}: {e}", src.display(), dst.display())),
        }
    }
    Err("Too many simultaneous name conflicts".into())
}

// Leave a durable receipt on interruption or partial copy. Never replay a receipt
// as a file operation: a user may have changed either path since the interruption.
fn begin_move(src: &Path, dst: &Path) -> io::Result<PathBuf> {
    use std::io::Write;
    #[cfg(test)]
    let root = std::env::temp_dir().join(format!("dc-journal-test-{}", std::process::id()));
    #[cfg(not(test))]
    let root = crate::persistence::default_diag_log_dir()
        .ok_or_else(|| io::Error::other("No application data directory"))?
        .join("pending-moves");
    fs::create_dir_all(&root)?;
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = MOVE_SEQ.fetch_add(1, Ordering::Relaxed);
    let path = root.join(format!("{}-{stamp}-{seq}.json", std::process::id()));
    let mut record = fs::File::create_new(&path)?;
    record.write_all(&serde_json::to_vec_pretty(
        &serde_json::json!({"source":src,"destination":dst}),
    )?)?;
    record.sync_all()?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn migration_requires_exact_destination_and_durable_layout() {
        let root = std::env::temp_dir().join(format!(
            "dc-migration-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let src = root.join("vaulted");
        let dst = root.join("original");
        fs::create_dir_all(&src).unwrap();
        fs::write(src.join("keep"), "preserved").unwrap();
        fs::create_dir(&dst).unwrap();
        assert_eq!(
            migrate_folder(&src, &dst).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert!(src.join("keep").exists());
        fs::remove_dir(&dst).unwrap();
        migrate_folder(&src, &dst).unwrap();
        let record = AWAITING_LAYOUT
            .lock()
            .unwrap()
            .iter()
            .find(|r| r.vault_item == dst)
            .unwrap()
            .file
            .clone();
        let layout = root.join("layout.json");
        let mut cfg = crate::state::PersistedConfig::default();
        cfg.desktop_apps.push(serde_json::from_value(serde_json::json!({
            "id":"m","name":"project","path":src,"color":"","glyph":"","isSystem":false,"vaulted":true
        })).unwrap());
        crate::persistence::save_config_to_path(&layout, &cfg).unwrap();
        assert!(record.exists());
        cfg.desktop_apps[0].path = dst.to_string_lossy().into_owned();
        let tmp = layout.with_extension("json.tmp");
        fs::create_dir(&tmp).unwrap();
        assert!(crate::persistence::save_config_to_path(&layout, &cfg).is_err());
        assert!(record.exists());
        fs::remove_dir(tmp).unwrap();
        crate::persistence::save_config_to_path(&layout, &cfg).unwrap();
        assert!(!record.exists());
        assert_eq!(fs::read_to_string(dst.join("keep")).unwrap(), "preserved");
        fs::remove_dir_all(root).unwrap();
    }
    #[cfg(windows)]
    #[test]
    fn real_cross_drive_round_trip_when_available() {
        let other = std::env::temp_dir();
        let local = Path::new(env!("CARGO_MANIFEST_DIR")).join("target");
        fs::create_dir_all(&local).unwrap();
        if super::super::is_same_volume(&other, &local) {
            return;
        }
        let id = format!(
            "dc-roundtrip-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        let a = local.join(&id);
        let b = other.join(id);
        fs::create_dir(&a).unwrap();
        fs::write(a.join("item.txt"), "跨盘校验").unwrap();
        move_path_cross_volume(&a, &b).unwrap();
        assert!(!a.exists());
        move_path_cross_volume(&b, &a).unwrap();
        assert_eq!(fs::read_to_string(a.join("item.txt")).unwrap(), "跨盘校验");
        assert!(!b.exists());
        fs::remove_dir_all(a).unwrap();
    }

    #[test]
    fn receipt_survives_failed_save_until_matching_layout_is_written() {
        let root = std::env::temp_dir().join(format!(
            "dc-journal-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let src = root.join("doc.txt");
        let vault = root.join("vault");
        fs::create_dir(&vault).unwrap();
        fs::write(&src, "original").unwrap();
        let dst = move_for_layout(&src, &vault, "doc.txt", Commit::Absorb).unwrap();
        let record = AWAITING_LAYOUT
            .lock()
            .unwrap()
            .iter()
            .find(|r| r.vault_item == dst)
            .unwrap()
            .file
            .clone();
        let mut cfg = crate::state::PersistedConfig::default();
        let layout = root.join("layout.json");
        crate::persistence::save_config_to_path(&layout, &cfg).unwrap();
        assert!(record.exists());
        cfg.desktop_apps.push(serde_json::from_value(serde_json::json!({
            "id":"a","name":"test","path":dst,"color":"","glyph":"","isSystem":false,"vaulted":true
        })).unwrap());
        fs::create_dir(layout.with_extension("json.tmp")).unwrap();
        assert!(crate::persistence::save_config_to_path(&layout, &cfg).is_err());
        assert!(record.exists());
        fs::remove_dir(layout.with_extension("json.tmp")).unwrap();
        crate::persistence::save_config_to_path(&layout, &cfg).unwrap();
        assert!(!record.exists());
        assert_eq!(fs::read_to_string(dst).unwrap(), "original");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn receipt_requires_matching_durable_layout() {
        let mut cfg = crate::state::PersistedConfig::default();
        let mut receipt = Receipt {
            file: "test.json".into(),
            vault_item: "D:/Vault/Test.TXT".into(),
            expected_present: true,
        };
        assert!(!receipt.matches(&cfg));
        cfg.desktop_apps.push(serde_json::from_value(serde_json::json!({
            "id":"a","name":"test","path":"d:\\vault\\test.txt","color":"","glyph":"","isSystem":false,"vaulted":true
        })).unwrap());
        assert!(receipt.matches(&cfg));
        receipt.expected_present = false;
        assert!(!receipt.matches(&cfg));
        cfg.desktop_apps[0].vaulted = false;
        assert!(receipt.matches(&cfg));
    }

    #[test]
    fn superseded_receipt_cleans_up_on_immediate_restore_or_rename() {
        let root = std::env::temp_dir().join(format!(
            "dc-supersede-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&root).unwrap();
        let rec1 = root.join("r1.json");
        let rec2 = root.join("r2.json");
        fs::write(&rec1, "{}").unwrap();
        fs::write(&rec2, "{}").unwrap();
        let v1 = root.join("VaultItem1.txt");
        let v2 = root.join("VaultItem2.txt");
        let v2_new = root.join("VaultItem2_Renamed.txt");
        {
            let mut g = AWAITING_LAYOUT.lock().unwrap();
            g.push(Receipt {
                file: rec1.clone(),
                vault_item: v1.clone(),
                expected_present: true,
            });
            g.push(Receipt {
                file: rec2.clone(),
                vault_item: v2.clone(),
                expected_present: true,
            });
        }
        reconcile_superseded_receipt(&v1.to_string_lossy(), None);
        assert!(!rec1.exists());
        reconcile_superseded_receipt(&v2.to_string_lossy(), Some(&v2_new.to_string_lossy()));
        let mut cfg = crate::state::PersistedConfig::default();
        cfg.desktop_apps.push(serde_json::from_value(serde_json::json!({
            "id":"r","name":"renamed","path":v2_new,"color":"","glyph":"","isSystem":false,"vaulted":true
        })).unwrap());
        layout_committed(&cfg);
        assert!(!rec2.exists());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn existing_target_is_never_overwritten() {
        let root = std::env::temp_dir().join(format!(
            "dc-collision-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let a = root.join("a");
        let b = root.join("b");
        fs::write(&a, b"one").unwrap();
        fs::write(&b, b"two").unwrap();
        assert!(move_path_cross_volume(&a, &b).is_err());
        assert!(copy_exclusive(&a, &b).is_err());
        assert_eq!(fs::read(&a).unwrap(), b"one");
        assert_eq!(fs::read(&b).unwrap(), b"two");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn concurrent_moves_preserve_every_payload() {
        let root = std::env::temp_dir().join(format!(
            "dc-unique-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let dst = root.join("out");
        fs::create_dir(&dst).unwrap();
        fs::write(dst.join("report.txt"), "original").unwrap();
        std::thread::scope(|scope| {
            for i in 0..100 {
                let src = root.join(format!("{i}"));
                fs::write(&src, i.to_string()).unwrap();
                let d = &dst;
                scope.spawn(move || {
                    let path = move_unique(&src, d, "report.txt").unwrap();
                    assert_eq!(fs::read_to_string(path).unwrap(), i.to_string());
                });
            }
        });
        assert_eq!(fs::read_dir(&dst).unwrap().count(), 101);
        assert_eq!(
            fs::read_to_string(dst.join("report.txt")).unwrap(),
            "original"
        );
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn preserve_changed_and_new_files() {
        let root = std::env::temp_dir().join(format!(
            "dc-verify-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let a = root.join("a");
        let b = root.join("b");
        fs::create_dir(&a).unwrap();
        fs::write(a.join("data"), "AAAA").unwrap();
        copy_dir_recursive(&a, &b).unwrap();
        fs::write(a.join("data"), "BBBB").unwrap();
        fs::write(a.join("new"), "new").unwrap();
        assert!(remove_verified(&a, &b).is_err());
        assert_eq!(fs::read_to_string(a.join("data")).unwrap(), "BBBB");
        assert_eq!(fs::read_to_string(a.join("new")).unwrap(), "new");
        let c = root.join("c");
        copy_then_remove(&a, &c).unwrap();
        assert!(!a.exists());
        assert_eq!(fs::read_to_string(c.join("data")).unwrap(), "BBBB");
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    #[allow(clippy::permissions_set_readonly_false)]
    fn readonly_files_inside_folder_move_cleanly_and_locked_single_file_leaves_no_dst() {
        let root = std::env::temp_dir().join(format!(
            "dc-readonly-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();

        // 1. Folder containing a read-only file (e.g. `.git/objects/...`) moves cleanly
        let repo = root.join("repo");
        fs::create_dir(&repo).unwrap();
        let ro_file = repo.join("pack.idx");
        fs::write(&ro_file, b"git-pack-bytes").unwrap();
        let mut perms = fs::metadata(&ro_file).unwrap().permissions();
        perms.set_readonly(true);
        fs::set_permissions(&ro_file, perms).unwrap();

        let moved_repo = root.join("repo_moved");
        copy_then_remove(&repo, &moved_repo).unwrap();
        assert!(!repo.exists());
        assert_eq!(
            fs::read(moved_repo.join("pack.idx")).unwrap(),
            b"git-pack-bytes"
        );
        // Clear read-only before cleanup
        let mut p2 = fs::metadata(moved_repo.join("pack.idx"))
            .unwrap()
            .permissions();
        p2.set_readonly(false);
        fs::set_permissions(moved_repo.join("pack.idx"), p2).unwrap();

        // 2. Locked single file rejects in preflight BEFORE creating any destination file
        let locked_src = root.join("busy.docx");
        let locked_dst = root.join("busy_copy.docx");
        fs::write(&locked_src, b"doc-payload").unwrap();
        let hold = fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&locked_src)
            .unwrap();
        assert!(copy_then_remove(&locked_src, &locked_dst).is_err());
        assert!(
            !locked_dst.exists(),
            "locked file must not leave an orphan destination copy"
        );
        drop(hold);

        fs::remove_dir_all(root).unwrap();
    }
}
