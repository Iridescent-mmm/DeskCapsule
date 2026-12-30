//! Persist the two original attribute bits before hiding an in-place desktop folder.
//! Receipts are keyed by Windows identity, so renaming a folder preserves ownership.
use std::{
    fs,
    io::{self, Write},
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

static ATTR_TMP_SEQ: AtomicU64 = AtomicU64::new(1);
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        FileAttributeTagInfo, FileBasicInfo, GetFileInformationByHandle,
        GetFileInformationByHandleEx, SetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
        FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_ATTRIBUTE_SYSTEM, FILE_ATTRIBUTE_TAG_INFO, FILE_BASIC_INFO,
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        FILE_WRITE_ATTRIBUTES,
    },
};

const MASK: u32 = FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0;
const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;

/// Cloud Files (OneDrive / iCloud / Dropbox Files On-Demand) attach non-redirecting
/// `IO_REPARSE_TAG_CLOUD*` tags (`0x9000_001A`..`0x9000_F01A`) to normal Desktop folders.
/// Reject symlinks and directory junctions, while tolerating Microsoft Cloud placeholder tags.
fn is_allowed_cloud_reparse_tag(tag: u32) -> bool {
    if tag == IO_REPARSE_TAG_SYMLINK || tag == IO_REPARSE_TAG_MOUNT_POINT {
        return false;
    }
    // Microsoft Cloud Files reparse tag family (`IO_REPARSE_TAG_CLOUD*`):
    // strictly matches 0x9000_001A..0x9000_F01A and excludes Name Surrogate (0x2000_0000).
    (tag & !0x0000_F000) == 0x9000_001A
}

fn atomic_write_receipt(receipt: &Path, byte: u8) -> io::Result<()> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    if let Some(parent) = receipt.parent() {
        fs::create_dir_all(parent)?;
    }
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let seq = ATTR_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = receipt.with_extension(format!("attr.{}.{stamp}.{seq}.tmp", std::process::id()));
    {
        let mut f = fs::File::create_new(&tmp)?;
        f.write_all(&[byte])?;
        f.sync_all()?;
    }
    let src_w: Vec<u16> = OsStr::new(&tmp)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dst_w: Vec<u16> = OsStr::new(receipt)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let res = unsafe {
        MoveFileExW(
            PCWSTR(src_w.as_ptr()),
            PCWSTR(dst_w.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if let Err(e) = res {
        let _ = fs::remove_file(&tmp);
        return Err(io::Error::other(e.to_string()));
    }
    Ok(())
}

struct Folder {
    handle: fs::File,
    bits: u32,
    receipt: PathBuf,
}

impl Folder {
    fn open(path: &Path, store: &Path) -> io::Result<Self> {
        let handle = fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES.0 | FILE_WRITE_ATTRIBUTES.0)
            .share_mode(3)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0 | FILE_FLAG_OPEN_REPARSE_POINT.0)
            .open(path)?;
        let mut info = BY_HANDLE_FILE_INFORMATION::default();
        unsafe { GetFileInformationByHandle(HANDLE(handle.as_raw_handle()), &mut info) }
            .map_err(io::Error::other)?;
        let bits = info.dwFileAttributes;
        if (bits & FILE_ATTRIBUTE_DIRECTORY.0) == 0
            || (info.nFileIndexHigh == 0 && info.nFileIndexLow == 0)
        {
            return Err(io::Error::other("Unsupported folder identity"));
        }
        if (bits & FILE_ATTRIBUTE_REPARSE_POINT.0) != 0 {
            let mut tag_info = FILE_ATTRIBUTE_TAG_INFO::default();
            let got_tag = unsafe {
                GetFileInformationByHandleEx(
                    HANDLE(handle.as_raw_handle()),
                    FileAttributeTagInfo,
                    (&mut tag_info as *mut FILE_ATTRIBUTE_TAG_INFO).cast(),
                    std::mem::size_of::<FILE_ATTRIBUTE_TAG_INFO>() as u32,
                )
            };
            if got_tag.is_err() || !is_allowed_cloud_reparse_tag(tag_info.ReparseTag) {
                return Err(io::Error::other(
                    "Unsupported symlink or junction reparse point",
                ));
            }
        }
        let key = format!(
            "{:08x}-{:08x}{:08x}-{:08x}{:08x}.attr",
            info.dwVolumeSerialNumber,
            info.nFileIndexHigh,
            info.nFileIndexLow,
            info.ftCreationTime.dwHighDateTime,
            info.ftCreationTime.dwLowDateTime
        );
        Ok(Self {
            handle,
            bits,
            receipt: store.join(key),
        })
    }

    fn set(&self, mask: u32) -> io::Result<()> {
        let bits = (self.bits & !MASK) | (mask & MASK);
        if bits == self.bits {
            return Ok(());
        }
        let basic = FILE_BASIC_INFO {
            FileAttributes: bits,
            ..Default::default()
        };
        unsafe {
            SetFileInformationByHandle(
                HANDLE(self.handle.as_raw_handle()),
                FileBasicInfo,
                (&basic as *const FILE_BASIC_INFO).cast(),
                std::mem::size_of_val(&basic) as u32,
            )
        }
        .map_err(io::Error::other)
    }

    fn original(&self) -> io::Result<Option<u32>> {
        match fs::read(&self.receipt) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
            Ok(b) if b.len() == 1 && u32::from(b[0]) & !MASK == 0 => Ok(Some(u32::from(b[0]))),
            _ => Err(io::Error::other("Invalid folder attribute receipt")),
        }
    }

    fn hide(&self) -> io::Result<()> {
        if self.original()?.is_none() {
            atomic_write_receipt(&self.receipt, (self.bits & MASK) as u8)?;
        }
        self.set(MASK)
    }

    fn restore(&self, legacy: bool, delete_receipt: bool) -> io::Result<bool> {
        let original = match self.original() {
            Ok(v) => v,
            Err(_) if legacy => {
                // Corrupt/zero-byte legacy receipt: safely clear HIDDEN|SYSTEM when asked
                // during explicit user restore so exit/restore is never permanently wedged.
                let _ = fs::remove_file(&self.receipt);
                None
            }
            Err(e) => return Err(e),
        };
        if original.is_none() && (!legacy || self.bits & MASK != MASK) {
            return Ok(false);
        }
        self.set(original.unwrap_or(0))?;
        if delete_receipt && original.is_some() {
            let _ = fs::remove_file(&self.receipt);
        }
        Ok(true)
    }
}

fn store() -> Result<PathBuf, String> {
    #[cfg(test)]
    return Ok(std::env::temp_dir().join(format!("dc-test-attrs-{}", std::process::id())));
    #[cfg(not(test))]
    crate::persistence::default_diag_log_dir()
        .map(|d| d.join("folder-attributes"))
        .ok_or("No application data directory".into())
}

pub fn has_folder_receipt(dir: &Path) -> bool {
    let Ok(st) = store() else {
        return false;
    };
    Folder::open(dir, &st)
        .ok()
        .and_then(|f| f.original().ok())
        .flatten()
        .is_some()
}

/// Captures the receipt path for `dir` (if any) without removing it, and temporarily clears
/// `HIDDEN | SYSTEM` so Recycle Bin deletion can proceed cleanly. If deletion fails,
/// callers invoke `recloak_after_failed_delete`; if deletion succeeds, remove the receipt.
pub fn prepare_folder_for_delete(dir: &Path) -> Option<PathBuf> {
    let st = store().ok()?;
    let folder = Folder::open(dir, &st).ok()?;
    let receipt = folder
        .original()
        .ok()
        .flatten()
        .map(|_| folder.receipt.clone());
    let _ = folder.restore(true, false);
    receipt
}

pub fn finalize_folder_delete_receipt(receipt: Option<PathBuf>, deleted_ok: bool, dir: &Path) {
    if deleted_ok {
        if let Some(r) = receipt {
            let _ = fs::remove_file(r);
        }
    } else if receipt.is_some() && dir.is_dir() {
        // Only re-cloak directories that actually had an in-place cloak receipt;
        // never stamp HIDDEN|SYSTEM onto an ordinary vault folder if deletion failed.
        if let Ok(st) = store() {
            if let Ok(folder) = Folder::open(dir, &st) {
                let _ = folder.set(MASK);
            }
        }
    }
}

pub fn cloak_desktop_folder(dir: &Path) -> Result<(), String> {
    Folder::open(dir, &store()?)
        .and_then(|f| f.hide())
        .map_err(|e| e.to_string())
}

pub fn uncloak_desktop_folder(dir: &Path) -> Result<(), String> {
    let st = store()?;
    match Folder::open(dir, &st) {
        Ok(f) => f.restore(true, true).map(|_| ()).map_err(|e| e.to_string()),
        Err(e) => {
            // If a directory already has neither HIDDEN nor SYSTEM (e.g. OneDrive/external
            // junction that was never cloaked), do not wedge restore/exit.
            use std::os::windows::fs::MetadataExt;
            if let Ok(meta) = fs::symlink_metadata(dir) {
                if (meta.file_attributes() & MASK) == 0 {
                    return Ok(());
                }
            }
            Err(e.to_string())
        }
    }
}

// Only walk known desktop roots. Never trust a path from a journal record.
pub fn recover_untracked(cfg: &crate::state::PersistedConfig) -> io::Result<usize> {
    let store = store().map_err(io::Error::other)?;
    if !store.try_exists()? || fs::read_dir(&store)?.next().is_none() {
        return Ok(0);
    }
    let tracked = cfg
        .folders
        .iter()
        .flat_map(|f| &f.apps)
        .chain(&cfg.desktop_apps)
        .filter(|a| a.vaulted)
        .map(|a| {
            a.path
                .replace('/', "\\")
                .trim_end_matches('\\')
                .to_ascii_lowercase()
        })
        .collect();
    recover(&store, &super::known_desktop_dirs(), &tracked)
}

fn recover(
    store: &Path,
    roots: &[PathBuf],
    tracked: &std::collections::HashSet<String>,
) -> io::Result<usize> {
    let mut restored = 0;
    for desktop in roots {
        let entries = match fs::read_dir(desktop) {
            Ok(it) => it,
            Err(e) => {
                if let Some(log) = crate::persistence::default_diag_log_dir() {
                    crate::persistence::append_diag_log_to_dir(
                        &log,
                        &format!(
                            "WARN: folder_attributes::recover skipped unreadable root '{}': {e}",
                            desktop.display()
                        ),
                    );
                }
                continue;
            }
        };
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_dir() {
                continue;
            }
            let p = entry.path();
            let norm = p
                .to_string_lossy()
                .replace('/', "\\")
                .trim_end_matches('\\')
                .to_ascii_lowercase();
            if tracked.contains(&norm) {
                continue;
            }
            if let Ok(folder) = Folder::open(&p, store) {
                match folder.restore(false, true) {
                    Ok(true) => restored += 1,
                    Ok(false) => {}
                    Err(e) => {
                        if let Some(log) = crate::persistence::default_diag_log_dir() {
                            crate::persistence::append_diag_log_to_dir(
                                &log,
                                &format!(
                                    "WARN: folder_attributes::recover skipped '{}': {e}",
                                    p.display()
                                ),
                            );
                        }
                    }
                }
            }
        }
    }
    Ok(restored)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cloud_reparse_tag_filter_rejects_symlinks_and_allows_onedrive_cloud() {
        assert!(!is_allowed_cloud_reparse_tag(IO_REPARSE_TAG_SYMLINK));
        assert!(!is_allowed_cloud_reparse_tag(IO_REPARSE_TAG_MOUNT_POINT));
        assert!(is_allowed_cloud_reparse_tag(0x9000_001A)); // IO_REPARSE_TAG_CLOUD
        assert!(is_allowed_cloud_reparse_tag(0x9000_301A)); // IO_REPARSE_TAG_CLOUD_3
        assert!(!is_allowed_cloud_reparse_tag(0x8000_0017)); // unrelated tag
    }

    #[test]
    fn recover_continues_past_corrupt_receipt_to_restore_healthy_sibling() {
        let root = std::env::temp_dir().join(format!(
            "dc-attr-resilient-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let store = root.join("records");
        let desktop = root.join("Desktop");
        let bad_dir = desktop.join("a_bad");
        let good_dir = desktop.join("z_good");
        fs::create_dir_all(&bad_dir).unwrap();
        fs::create_dir_all(&good_dir).unwrap();

        let bad = Folder::open(&bad_dir, &store).unwrap();
        bad.hide().unwrap();
        // Corrupt the first folder's receipt to 0 bytes
        fs::write(&bad.receipt, b"").unwrap();
        let good = Folder::open(&good_dir, &store).unwrap();
        good.hide().unwrap();

        // Recovery must NOT abort on bad_dir and MUST still restore good_dir!
        let restored = recover(&store, std::slice::from_ref(&desktop), &Default::default()).unwrap();
        assert_eq!(restored, 1);
        assert_eq!(Folder::open(&good_dir, &store).unwrap().bits & MASK, 0);
        // Clean up bad_dir attributes before removing temp dir
        let _ = Folder::open(&bad_dir, &store).unwrap().set(0);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn process_killed_between_hide_and_save() {
        const CHILD: &str = "DC_CLOAK_CRASH_TEST";
        if let Some(root) = std::env::var_os(CHILD) {
            let root = PathBuf::from(root);
            assert!(root.parent() == Some(std::env::temp_dir().as_path()));
            assert!(root
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("dc-crash-"));
            Folder::open(&root.join("Desktop/work"), &root.join("records"))
                .unwrap()
                .hide()
                .unwrap();
            fs::write(root.join("ready"), b"ok").unwrap();
            std::thread::sleep(std::time::Duration::from_secs(15));
            return;
        }
        let root = std::env::temp_dir().join(format!(
            "dc-crash-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let p = root.join("Desktop/work");
        let store = root.join("records");
        fs::create_dir_all(&p).unwrap();
        fs::write(p.join("doc"), b"original").unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("process_killed_between_hide_and_save")
            .env(CHILD, &root)
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        for _ in 0..500 {
            if root.join("ready").exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(root.join("ready").exists());
        assert_eq!(Folder::open(&p, &store).unwrap().bits & MASK, MASK);
        assert_eq!(
            recover(&store, &[root.join("Desktop")], &Default::default()).unwrap(),
            1
        );
        assert_eq!(Folder::open(&p, &store).unwrap().bits & MASK, 0);
        assert_eq!(fs::read(p.join("doc")).unwrap(), b"original");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn interrupted_hide_and_rename_leave_replacement_untouched() {
        let root = std::env::temp_dir().join(format!(
            "dc-attr-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        let store = root.join("records");
        let desktop = root.join("Desktop");
        let p = desktop.join("work");
        let renamed = desktop.join("renamed");
        fs::create_dir_all(&p).unwrap();
        Folder::open(&p, &store)
            .unwrap()
            .set(FILE_ATTRIBUTE_HIDDEN.0)
            .unwrap();
        Folder::open(&p, &store).unwrap().hide().unwrap();
        Folder::open(&p, &store).unwrap().hide().unwrap();
        let roots = [desktop.clone()];
        let tracked = [p.to_string_lossy().to_ascii_lowercase()]
            .into_iter()
            .collect();
        assert_eq!(recover(&store, &roots, &tracked).unwrap(), 0);
        fs::rename(&p, &renamed).unwrap();
        fs::create_dir(&p).unwrap();
        Folder::open(&p, &store).unwrap().set(MASK).unwrap();
        assert_eq!(recover(&store, &roots, &Default::default()).unwrap(), 1);
        assert_eq!(
            Folder::open(&renamed, &store).unwrap().bits & MASK,
            FILE_ATTRIBUTE_HIDDEN.0
        );
        assert_eq!(Folder::open(&p, &store).unwrap().bits & MASK, MASK);
        assert_eq!(recover(&store, &roots, &Default::default()).unwrap(), 0);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_delete_without_receipt_never_cloaks_ordinary_folder() {
        use std::os::windows::fs::MetadataExt;
        let root = std::env::temp_dir().join(format!(
            "dc-no-receipt-cloak-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let ordinary = root.join("vault_dir");
        fs::create_dir_all(&ordinary).unwrap();
        finalize_folder_delete_receipt(None, false, &ordinary);
        let attrs = fs::metadata(&ordinary).unwrap().file_attributes();
        assert_eq!(
            attrs & MASK,
            0,
            "failed delete without a receipt must never stamp HIDDEN|SYSTEM"
        );
        fs::remove_dir_all(root).unwrap();
    }
}
