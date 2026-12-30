use crate::state::PersistedConfig;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};
use tauri::{AppHandle, Manager};

fn save_mutex() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

/// Drain barrier invoked before `app.exit(0)` so no in-flight `save_config_to_path`
/// write or backup rotation is interrupted mid-flight by process termination.
pub fn wait_for_pending_saves() {
    let _guard = save_mutex().lock().unwrap_or_else(|e| e.into_inner());
}

fn log_mutex() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

// 2 MiB per log file, retaining up to 3 rotated archives for thorough crash diagnostics.
const MAX_DIAG_LOG_BYTES: u64 = 2 * 1024 * 1024;
const MAX_DIAG_LOG_BACKUPS: usize = 3;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigLoadStatus {
    FreshInstall,
    Loaded,
    RecoveredFromBackup(String),
    Corrupted,
}

#[derive(Debug, Clone)]
pub struct ConfigLoadResult {
    pub config: PersistedConfig,
    pub status: ConfigLoadStatus,
}

pub fn app_data_root(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app_data_dir: {e}"))?;
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create app_data_dir: {e}"))?;
    Ok(dir)
}

// Unit tests exercise recovery failures and must never touch the live session
// marker, attribute receipts or rotating diagnostic log.
#[cfg(test)]
pub fn default_diag_log_dir() -> Option<PathBuf> {
    static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    Some(ROOT.get_or_init(|| {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        std::env::temp_dir().join(format!("dc-test-data-{}-{stamp}", std::process::id()))
    }).clone())
}

#[cfg(not(test))]
pub fn default_diag_log_dir() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::System::Com::CoTaskMemFree;
        use windows::Win32::UI::Shell::{
            FOLDERID_RoamingAppData, SHGetKnownFolderPath, KNOWN_FOLDER_FLAG,
        };
        unsafe {
            if let Ok(pwstr) =
                SHGetKnownFolderPath(&FOLDERID_RoamingAppData, KNOWN_FOLDER_FLAG(0), None)
            {
                let res = pwstr
                    .to_string()
                    .ok()
                    .filter(|s| !s.trim().is_empty())
                    .map(|s| PathBuf::from(s).join("com.deskcapsule.desktop"));
                CoTaskMemFree(Some(pwstr.0 as *const _));
                if res.is_some() {
                    return res;
                }
            }
        }
        std::env::var_os("APPDATA").map(|p| PathBuf::from(p).join("com.deskcapsule.desktop"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".deskcapsule"))
    }
}

pub fn append_diag_log_to_dir(dir: &Path, message: &str) {
    let _guard = log_mutex().lock().unwrap_or_else(|e| e.into_inner());
    let _ = fs::create_dir_all(dir);
    let path = dir.join("deskcapsule.log");
    if let Ok(meta) = fs::metadata(&path) {
        if meta.len() >= MAX_DIAG_LOG_BYTES {
            for idx in (1..=MAX_DIAG_LOG_BACKUPS).rev() {
                let dst = dir.join(format!("deskcapsule.log.{idx}"));
                if idx == MAX_DIAG_LOG_BACKUPS {
                    let _ = fs::remove_file(&dst);
                }
                let src = if idx == 1 {
                    path.clone()
                } else {
                    dir.join(format!("deskcapsule.log.{}", idx - 1))
                };
                if src.exists() {
                    let _ = fs::rename(&src, &dst);
                }
            }
        }
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&path) {
        let _ = writeln!(file, "[{ts}] {message}");
    }
}

pub fn append_diag_log(app: &AppHandle, message: &str) {
    if let Ok(dir) = app_data_root(app) {
        append_diag_log_to_dir(&dir, message);
    }
}

pub fn config_file_path(app: &AppHandle) -> Result<PathBuf, String> {
    Ok(app_data_root(app)?.join("deskcapsule_layout.json"))
}

pub fn icon_cache_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app_data_root(app)?.join("icons");
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create icon cache dir: {e}"))?;
    Ok(dir)
}

pub fn vault_dir(app: &AppHandle) -> Result<PathBuf, String> {
    let dir = app_data_root(app)?.join("vault");
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create vault dir: {e}"))?;
    Ok(dir)
}

/// Each launch has a unique identity, even if Windows reuses a PID.
pub fn session_id() -> &'static str {
    static ID: OnceLock<String> = OnceLock::new();
    ID.get_or_init(|| {
        format!(
            "{}-{}",
            std::process::id(),
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        )
    })
}

fn parse_marker(content: &str, expected: Option<&str>) -> Option<bool> {
    let mut lines = content.lines();
    let visible = lines
        .next()?
        .strip_prefix("native_visible=")?
        .parse::<bool>()
        .ok()?;
    if let Some(expected) = expected {
        if lines.next()?.strip_prefix("session=")? != expected {
            return None;
        }
    }
    Some(visible)
}

pub fn record_session_start(app: &AppHandle, prior_native_visible: bool) -> Option<bool> {
    let dir = app_data_root(app).ok()?;
    let marker = dir.join("session.lock");
    // Legacy markers contain only the first line.
    let previous = fs::read_to_string(&marker)
        .ok()
        .and_then(|s| parse_marker(&s, None));
    let content = format!(
        "native_visible={}\nsession={}\n",
        previous.unwrap_or(prior_native_visible),
        session_id()
    );
    let staged = dir.join("session.lock.tmp");
    if let Err(e) = write_file_durable(&staged, content.as_bytes())
        .and_then(|_| atomic_replace_file(&staged, &marker))
    {
        append_diag_log_to_dir(&dir, &format!("Cannot write session marker: {e}"));
    }
    previous
}

fn clear_owned_marker(dir: &Path) {
    let path = dir.join("session.lock");
    if fs::read_to_string(&path)
        .ok()
        .and_then(|s| parse_marker(&s, Some(session_id())))
        .is_some()
    {
        let _ = fs::remove_file(path);
    }
}

pub fn clear_session_marker(app: &AppHandle) {
    if let Ok(dir) = app_data_root(app) {
        clear_owned_marker(&dir);
    }
}

pub fn clear_session_marker_default_dir() {
    if let Some(dir) = default_diag_log_dir() {
        clear_owned_marker(&dir);
    }
}

/// Unconditionally clears `session.lock` in the default app data dir.
/// MUST ONLY be called by `--restore-and-exit` AFTER acquiring `SINGLE_INSTANCE_MUTEX`
/// and cleanly finishing restore (since the helper process has a different `session_id()`).
pub fn force_clear_session_marker_default_dir() {
    if let Some(dir) = default_diag_log_dir() {
        let _ = fs::remove_file(dir.join("session.lock"));
    }
}

pub fn guard_visibility(expected: &str) -> Option<bool> {
    let content = fs::read_to_string(default_diag_log_dir()?.join("session.lock")).ok()?;
    parse_marker(&content, Some(expected))
}

#[test]
fn old_guard_cannot_change_new_session_visibility() {
    let current = "native_visible=true\nsession=12-new\n";
    assert_eq!(parse_marker(current, Some("12-new")), Some(true));
    assert_eq!(parse_marker(current, Some("12-old")), None);
    assert_eq!(parse_marker("native_visible=false\n", None), Some(false));
    assert_eq!(parse_marker("native_visible=true\n", Some("12-old")), None);
    assert_eq!(parse_marker("native_vis", None), None);
}

fn archive_corrupt_file(path: &Path) {
    const MAX_CORRUPT_ARCHIVES: usize = 5;
    let Some(parent) = path.parent() else {
        return;
    };
    let corrupt_dir = parent.join("corrupted");
    if fs::create_dir_all(&corrupt_dir).is_err() {
        return;
    }
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.json");
    let dst = corrupt_dir.join(format!("{ts}_{name}"));
    let _ = fs::copy(path, dst);

    // Keep forensic archive directory bounded to the latest MAX_CORRUPT_ARCHIVES files
    if let Ok(entries) = fs::read_dir(&corrupt_dir) {
        let mut files: Vec<(SystemTime, PathBuf)> = entries
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                let m = fs::metadata(&p).ok()?;
                if !m.is_file() {
                    return None;
                }
                Some((m.modified().unwrap_or(UNIX_EPOCH), p))
            })
            .collect();
        if files.len() > MAX_CORRUPT_ARCHIVES {
            files.sort_by_key(|a| std::cmp::Reverse(a.0));
            for (_, old) in files.into_iter().skip(MAX_CORRUPT_ARCHIVES) {
                let _ = fs::remove_file(old);
            }
        }
    }
}

fn parse_layout(content: &str) -> Option<PersistedConfig> {
    // serde(default) alone would silently accept {} as a valid empty layout.
    let value: serde_json::Value = serde_json::from_str(content).ok()?;
    value.get("folders")?.as_array()?;
    serde_json::from_value(value).ok()
}

pub fn load_config_from_path(path: &Path) -> ConfigLoadResult {
    let bak1 = path.with_extension("json.bak");
    let bak2 = path.with_extension("json.bak2");
    let tmp = path.with_extension("json.tmp");

    let any_exists = [path, &bak1, &bak2, &tmp]
        .iter()
        .any(|p| p.try_exists().unwrap_or(true));
    if !any_exists {
        return ConfigLoadResult {
            config: PersistedConfig::default(),
            status: ConfigLoadStatus::FreshInstall,
        };
    }

    if let Ok(content) = fs::read_to_string(path) {
        if let Some(cfg) = parse_layout(&content) {
            return ConfigLoadResult {
                config: cfg,
                status: ConfigLoadStatus::Loaded,
            };
        }
        // Primary file exists on disk but failed to parse: archive a forensic copy
        archive_corrupt_file(path);
    }

    // Try recovery candidates sorted by newest mtime first so a freshly staged `.tmp`
    // snapshot takes priority over older backups if primary replacement was interrupted.
    let mut candidates: Vec<(&str, &Path, SystemTime, usize)> = [
        ("deskcapsule_layout.json.bak", bak1.as_path(), 0usize),
        ("deskcapsule_layout.json.bak2", bak2.as_path(), 1usize),
        ("deskcapsule_layout.json.tmp", tmp.as_path(), 2usize),
    ]
    .into_iter()
    .filter_map(|(label, cand, tie)| {
        let meta = fs::metadata(cand).ok()?;
        let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
        Some((label, cand, mtime, tie))
    })
    .collect();
    candidates.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.3.cmp(&b.3)));

    for (label, cand, _, _) in candidates {
        if let Ok(content) = fs::read_to_string(cand) {
            if let Some(cfg) = parse_layout(&content) {
                return ConfigLoadResult {
                    config: cfg,
                    status: ConfigLoadStatus::RecoveredFromBackup(label.to_string()),
                };
            }
        }
    }

    ConfigLoadResult {
        config: PersistedConfig::default(),
        status: ConfigLoadStatus::Corrupted,
    }
}

pub fn load_config_checked(app: &AppHandle) -> ConfigLoadResult {
    let path = match config_file_path(app) {
        Ok(p) => p,
        Err(e) => {
            append_diag_log(app, &format!("ERROR: config_file_path failed: {e}"));
            return ConfigLoadResult {
                config: PersistedConfig::default(),
                status: ConfigLoadStatus::Corrupted,
            };
        }
    };
    let res = load_config_from_path(&path);
    match &res.status {
        ConfigLoadStatus::RecoveredFromBackup(src) => {
            append_diag_log(
                app,
                &format!("WARN: primary layout config invalid; recovered cleanly from {src}"),
            );
        }
        ConfigLoadStatus::Corrupted => {
            append_diag_log(
                app,
                "ERROR: all layout config & backup files failed to parse; entering safe recovery guard (auto orphan-restore & pruning paused)",
            );
        }
        _ => {}
    }
    res
}

#[cfg(target_os = "windows")]
fn atomic_replace_file(src: &Path, dst: &Path) -> Result<(), String> {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };

    let src_w: Vec<u16> = OsStr::new(src)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let dst_w: Vec<u16> = OsStr::new(dst)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let mut last_err = String::new();
    for (attempt, delay_ms) in [25u64, 50, 100, 0].iter().enumerate() {
        let res = unsafe {
            MoveFileExW(
                PCWSTR(src_w.as_ptr()),
                PCWSTR(dst_w.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        match res {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = format!("{e}");
            }
        }
        if attempt < 3 && *delay_ms > 0 {
            std::thread::sleep(std::time::Duration::from_millis(*delay_ms));
        }
    }
    // CRITICAL: Never delete `dst` when atomic replacement fails — preserve the last known
    // good primary config file intact so a transient AV/file lock can never wipe user layout.
    Err(format!(
        "Atomic MoveFileExW replace failed after 4 attempts ({last_err}); existing config preserved"
    ))
}

#[cfg(not(target_os = "windows"))]
fn atomic_replace_file(src: &Path, dst: &Path) -> Result<(), String> {
    fs::rename(src, dst).map_err(|e| format!("Failed to finalize config file: {e}"))
}

fn write_file_durable(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let mut file = fs::File::create(path)
        .map_err(|e| format!("Failed to create '{}': {e}", path.display()))?;
    file.write_all(bytes)
        .map_err(|e| format!("Failed to write '{}': {e}", path.display()))?;
    file.sync_all()
        .map_err(|e| format!("Failed to sync '{}': {e}", path.display()))?;
    Ok(())
}

pub fn save_config_to_path(path: &Path, config: &PersistedConfig) -> Result<(), String> {
    let _guard = save_mutex().lock().unwrap_or_else(|e| e.into_inner());
    let json =
        serde_json::to_string(config).map_err(|e| format!("Failed to serialize config: {e}"))?;
    let tmp_path = path.with_extension("json.tmp");
    let bak1_path = path.with_extension("json.bak");
    let bak1_tmp_path = path.with_extension("json.bak.tmp");
    let bak2_path = path.with_extension("json.bak2");
    let bak2_tmp_path = path.with_extension("json.bak2.tmp");

    write_file_durable(&tmp_path, json.as_bytes())?;
    // Verify staged temp file parses cleanly before touching backups or primary file
    let staged_check = fs::read_to_string(&tmp_path)
        .map_err(|e| format!("Failed to verify staged config: {e}"))?;
    parse_layout(&staged_check)
        .ok_or_else(|| "Staged config failed integrity parse".to_string())?;

    if path.exists() {
        if let Ok(prev) = fs::read_to_string(path) {
            if let Some(prev_cfg) = parse_layout(&prev) {
                let prev_app_count: usize = prev_cfg.folders.iter().map(|f| f.apps.len()).sum::<usize>()
                    + prev_cfg.desktop_apps.len();
                if prev_app_count > 0 || !bak1_path.exists() {
                    let existing_bak1 = fs::read_to_string(&bak1_path).ok();
                    let changed_from_bak1 = existing_bak1.as_deref() != Some(prev.as_str());
                    if changed_from_bak1 {
                        if let Some(old_bak1) = existing_bak1 {
                            if parse_layout(&old_bak1).is_some()
                                && write_file_durable(&bak2_tmp_path, old_bak1.as_bytes()).is_ok()
                            {
                                let _ = atomic_replace_file(&bak2_tmp_path, &bak2_path);
                            }
                        }
                        if let Err(e) = write_file_durable(&bak1_tmp_path, prev.as_bytes())
                            .and_then(|_| atomic_replace_file(&bak1_tmp_path, &bak1_path))
                        {
                            if let Some(parent) = path.parent() {
                                append_diag_log_to_dir(
                                    parent,
                                    &format!("WARN: backup rotation failed: {e}"),
                                );
                            }
                        }
                    }
                }
            }
        }
    }
    atomic_replace_file(&tmp_path, path)?;
    crate::win32::desktop_scanner::safe_move::layout_committed(config);
    Ok(())
}

pub fn save_config(app: &AppHandle, config: &PersistedConfig) -> Result<(), String> {
    if app
        .try_state::<std::sync::Arc<crate::state::AppRuntimeState>>()
        .is_some_and(|rt| {
            rt.config_corrupted
                .load(std::sync::atomic::Ordering::Acquire)
        })
    {
        return Err("Layout recovery mode: writes disabled".into());
    }
    let path = config_file_path(app)?;
    if let Err(e) = save_config_to_path(&path, config) {
        append_diag_log(app, &format!("ERROR: save_config failed: {e}"));
        return Err(e);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{AppEntry, FolderCapsule};

    #[test]
    fn empty_json_is_not_a_layout() {
        assert!(parse_layout("{}").is_none());
        assert!(parse_layout(r#"{"folders":[]}"#).is_some());
    }

    fn sample_config(title: &str) -> PersistedConfig {
        PersistedConfig {
            folders: vec![FolderCapsule {
                id: "f1".to_string(),
                title: title.to_string(),
                col: 1,
                row: 2,
                apps: vec![AppEntry {
                    id: "a1".to_string(),
                    name: "Note".to_string(),
                    path: "D:\\vault\\note.txt".to_string(),
                    color: "#059669".to_string(),
                    glyph: "doc".to_string(),
                    icon_data_url: None,
                    is_system: false,
                    vaulted: true,
                    original_desktop_path: Some("D:\\Desktop\\note.txt".to_string()),
                    col: None,
                    row: None,
                    slot: Some(0),
                }],
            }],
            ..PersistedConfig::default()
        }
    }

    #[test]
    fn load_distinguishes_fresh_backup_recovery_and_total_corruption() {
        let base =
            std::env::temp_dir().join(format!("deskcapsule_persist_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let cfg_path = base.join("deskcapsule_layout.json");

        // 1. Fresh install
        let r0 = load_config_from_path(&cfg_path);
        assert_eq!(r0.status, ConfigLoadStatus::FreshInstall);

        // 2. Save twice so .bak and .bak2 rotate cleanly
        save_config_to_path(&cfg_path, &sample_config("V1")).unwrap();
        save_config_to_path(&cfg_path, &sample_config("V2")).unwrap();
        save_config_to_path(&cfg_path, &sample_config("V3")).unwrap();
        assert!(cfg_path.with_extension("json.bak").exists());
        assert!(cfg_path.with_extension("json.bak2").exists());

        // 3. Corrupt primary -> recovers V2 from .json.bak
        fs::write(&cfg_path, "{broken json").unwrap();
        let r1 = load_config_from_path(&cfg_path);
        assert_eq!(
            r1.status,
            ConfigLoadStatus::RecoveredFromBackup("deskcapsule_layout.json.bak".to_string())
        );
        assert_eq!(r1.config.folders[0].title, "V2");

        // 4. Corrupt .bak too -> recovers V1 from .json.bak2
        fs::write(cfg_path.with_extension("json.bak"), "bad").unwrap();
        let r2 = load_config_from_path(&cfg_path);
        assert_eq!(
            r2.status,
            ConfigLoadStatus::RecoveredFromBackup("deskcapsule_layout.json.bak2".to_string())
        );
        assert_eq!(r2.config.folders[0].title, "V1");

        // 5. Corrupt all files -> must report Corrupted (NEVER FreshInstall)
        fs::write(cfg_path.with_extension("json.bak2"), "bad").unwrap();
        let r3 = load_config_from_path(&cfg_path);
        assert_eq!(r3.status, ConfigLoadStatus::Corrupted);

        // 6. Newer valid staged `.tmp` wins over older `.bak` on interrupted atomic replace
        save_config_to_path(&cfg_path, &sample_config("OlderGood")).unwrap();
        save_config_to_path(&cfg_path, &sample_config("BackupSnapshot")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(30));
        let newer_json = serde_json::to_string(&sample_config("NewerTmpSnapshot")).unwrap();
        fs::write(cfg_path.with_extension("json.tmp"), newer_json).unwrap();
        fs::write(&cfg_path, "{corrupt primary").unwrap();
        let r4 = load_config_from_path(&cfg_path);
        assert_eq!(
            r4.status,
            ConfigLoadStatus::RecoveredFromBackup("deskcapsule_layout.json.tmp".to_string())
        );
        assert_eq!(r4.config.folders[0].title, "NewerTmpSnapshot");

        let _ = fs::remove_dir_all(&base);
    }
}
