use crate::persistence::{icon_cache_dir, save_config, vault_dir};
use crate::state::{AppRuntimeState, PrunedItemsPayload};
use crate::win32::desktop_layer::get_work_area;
use crate::win32::desktop_scanner::{
    archive_committed_dead_vault_lnks, has_unvaulted_desktop_entry,
    prune_dead_entries_in_config_with_mode, scan_desktop_items,
};
use crate::win32::native_icons::evict_native_icons_from_capsule_cells;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::{AppHandle, Emitter};

static EVICT_IN_FLIGHT: AtomicBool = AtomicBool::new(false);

struct EvictGuard;
impl Drop for EvictGuard {
    fn drop(&mut self) {
        EVICT_IN_FLIGHT.store(false, Ordering::Release);
    }
}

fn last_emitted_occupied() -> &'static Mutex<Vec<(u32, u32)>> {
    static LAST: OnceLock<Mutex<Vec<(u32, u32)>>> = OnceLock::new();
    LAST.get_or_init(|| Mutex::new(Vec::new()))
}

/// Checks every item in `runtime.config` and removes entries whose underlying file was
/// deleted or whose `.lnk` shortcut target was uninstalled. Persists the updated layout
/// and emits `capsule-items-pruned` so the frontend UI updates immediately.
pub fn prune_missing_capsule_items(
    app: &AppHandle,
    runtime: &Arc<AppRuntimeState>,
) -> PrunedItemsPayload {
    prune_missing_capsule_items_with_mode(app, runtime, None)
}

pub fn prune_missing_capsule_items_with_mode(
    app: &AppHandle,
    runtime: &Arc<AppRuntimeState>,
    confirm_target_path: Option<&str>,
) -> PrunedItemsPayload {
    // Pause all automatic pruning while operating in config-corruption guard, exiting,
    // or while another file move/rename/delete operation is actively in flight.
    if runtime.config_corrupted.load(Ordering::Acquire)
        || runtime.exiting.load(Ordering::Acquire)
        || runtime.active_file_ops.load(Ordering::Acquire) != 0
    {
        return PrunedItemsPayload::default();
    }
    let Ok(v_dir) = vault_dir(app) else {
        return PrunedItemsPayload::default();
    };
    let mut cfg = runtime
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let payload = prune_dead_entries_in_config_with_mode(&mut cfg, &v_dir, true, confirm_target_path);
    commit_pruned_items(app, runtime, payload)
}

// A rename or replacement can finish while the background scan is in flight.
// A stale result must match both fields of the same entry before it can remove it.
fn apply_pruned_pairs(
    cfg: &mut crate::state::PersistedConfig,
    payload: PrunedItemsPayload,
) -> PrunedItemsPayload {
    let pairs: std::collections::HashSet<_> = payload.removed_ids.into_iter()
        .zip(payload.removed_paths).collect();
    let mut actual = PrunedItemsPayload::default();
    let mut keep = |a: &crate::state::AppEntry| {
        if !pairs.contains(&(a.id.clone(), a.path.clone())) { return true; }
        actual.removed_ids.push(a.id.clone());
        actual.removed_paths.push(a.path.clone());
        false
    };
    for folder in &mut cfg.folders { folder.apps.retain(&mut keep); }
    cfg.desktop_apps.retain(keep);
    actual
}

// Perform filesystem and shell checks outside the layout mutex. A file can
// reappear between the initial scan and the commit (e.g. during an update).
fn recheck_pruned_items(payload: PrunedItemsPayload) -> PrunedItemsPayload {
    let (removed_ids, removed_paths) = payload.removed_ids.into_iter()
        .zip(payload.removed_paths)
        .filter(|(_, path)| super::desktop_scanner::classify_path_dead(path).is_some())
        .unzip();
    PrunedItemsPayload { removed_ids, removed_paths }
}

#[test]
fn reappeared_file_survives_delayed_prune() {
    let path = std::env::current_exe().unwrap();
    let actual = recheck_pruned_items(PrunedItemsPayload {
        removed_ids: vec!["restored".into()],
        removed_paths: vec![path.to_string_lossy().into_owned()],
    });
    assert!(actual.removed_ids.is_empty());
    assert!(actual.removed_paths.is_empty());
}

pub(crate) fn commit_pruned_items(
    app: &AppHandle,
    runtime: &Arc<AppRuntimeState>,
    payload: PrunedItemsPayload,
) -> PrunedItemsPayload {
    let payload = recheck_pruned_items(payload);
    if payload.removed_ids.is_empty() {
        return PrunedItemsPayload::default();
    }
    let mut guard = runtime.config.lock().unwrap_or_else(|e| e.into_inner());
    if runtime.exiting.load(Ordering::Acquire)
        || runtime.config_corrupted.load(Ordering::Acquire)
        || runtime.active_file_ops.load(Ordering::Acquire) != 0
    {
        return PrunedItemsPayload::default();
    }
    let mut next = guard.clone();
    let actual = apply_pruned_pairs(&mut next, payload);
    if actual.removed_ids.is_empty() {
        return actual;
    }
    if let Err(error) = save_config(app, &next) {
        drop(guard);
        let _ = app.emit(
            "layout-warning",
            format!("清理结果未保存，已保留布局。{error}"),
        );
        return PrunedItemsPayload::default();
    }
    *guard = next;
    drop(guard);
    for removed_path in &actual.removed_paths {
        super::desktop_scanner::safe_move::reconcile_superseded_receipt(removed_path, None);
    }
    // Only archive dead vault `.lnk` files AFTER the updated layout is durably saved on disk,
    // guarded by `active_file_ops` so concurrent exit never interrupts archiving.
    if let Ok(v_dir) = vault_dir(app) {
        runtime.active_file_ops.fetch_add(1, Ordering::SeqCst);
        let can_archive = !runtime.exiting.load(Ordering::SeqCst)
            && !runtime.config_corrupted.load(Ordering::Acquire);
        if can_archive {
            archive_committed_dead_vault_lnks(&actual.removed_paths, &v_dir);
        }
        runtime.active_file_ops.fetch_sub(1, Ordering::AcqRel);
    }
    let _ = app.emit("capsule-items-pruned", actual.clone());
    actual
}

#[test]
fn delayed_prune_keeps_renames_and_replacements() {
    let mut cfg = crate::state::PersistedConfig::default();
    for (id,path) in [("a","new"),("b","old"),("c","gone")] {
        cfg.desktop_apps.push(serde_json::from_value(serde_json::json!({
            "id":id,"name":"test","path":path,"color":"","glyph":"","isSystem":false,"vaulted":true
        })).unwrap());
    }
    let result = apply_pruned_pairs(&mut cfg, PrunedItemsPayload {
        removed_ids: vec!["a".into(),"c".into()],
        removed_paths: vec!["old".into(),"gone".into()],
    });
    assert_eq!(result.removed_ids, ["c"]);
    assert_eq!(result.removed_paths, ["gone"]);
    assert_eq!(cfg.desktop_apps.len(), 2);
}

pub fn resolve_capsule_native_collisions(app: &AppHandle, runtime: &Arc<AppRuntimeState>) {
    if runtime.exiting.load(Ordering::Acquire)
        || runtime.active_file_ops.load(Ordering::Acquire) != 0
        || runtime.native_icons_hidden.load(Ordering::Relaxed)
    {
        return;
    }
    let capsule_cells: Vec<(u32, u32)> = {
        let cfg = runtime.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.folders.iter().map(|f| (f.col, f.row)).collect()
    };
    if capsule_cells.is_empty() {
        return;
    }
    let work = get_work_area();
    if let Some(fresh_metrics) = evict_native_icons_from_capsule_cells(&capsule_cells, work) {
        let mut sorted = fresh_metrics.occupied_cells.clone();
        sorted.sort_unstable();
        let changed = {
            let mut last = last_emitted_occupied()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            if *last == sorted && fresh_metrics.auto_arrange {
                false
            } else {
                *last = sorted;
                true
            }
        };
        if changed {
            let _ = app.emit("native-grid-changed", fresh_metrics);
        }
    }
}

#[cfg(target_os = "windows")]
mod imp {
    use super::*;
    use crate::win32::desktop_scanner::{all_vault_dirs, known_desktop_dirs};
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
    use windows::Win32::Storage::FileSystem::{
        FindCloseChangeNotification, FindFirstChangeNotificationW, FindNextChangeNotification,
        FILE_NOTIFY_CHANGE_ATTRIBUTES, FILE_NOTIFY_CHANGE_CREATION, FILE_NOTIFY_CHANGE_DIR_NAME,
        FILE_NOTIFY_CHANGE_FILE_NAME, FILE_NOTIFY_CHANGE_LAST_WRITE, FILE_NOTIFY_CHANGE_SIZE,
    };
    use windows::Win32::System::Threading::WaitForMultipleObjects;

    fn to_wide_path(p: &Path) -> Vec<u16> {
        p.as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    fn close_watch_handles(handles: &mut Vec<HANDLE>) {
        for h in handles.drain(..) {
            if !h.is_invalid() {
                unsafe {
                    let _ = FindCloseChangeNotification(h);
                }
            }
        }
    }

    // Debounce short bursts, but guarantee service under a continuous stream of writes.
    #[derive(Default)]
    struct Burst(Option<(Instant, Instant)>);
    impl Burst {
        fn record(&mut self, now: Instant) {
            self.0.get_or_insert((now, now)).1 = now;
        }
        fn take_due(&mut self, now: Instant) -> bool {
            if let Some((first, last)) = self.0 {
                if now.duration_since(last) >= Duration::from_millis(550)
                    || now.duration_since(first) >= Duration::from_secs(3)
                {
                    self.0 = None;
                    return true;
                }
            }
            false
        }
    }

    #[test]
    fn writes_cannot_starve_rescan_or_trigger_duplicate_cycles() {
        let mut burst = Burst::default();
        let start = Instant::now();
        for i in 0..=30 {
            let now = start + Duration::from_millis(i * 100);
            burst.record(now);
            assert_eq!(burst.take_due(now), i == 30);
        }
        let now = start + Duration::from_secs(4);
        assert!(!burst.take_due(now));
        burst.record(now);
        assert!(!burst.take_due(now + Duration::from_millis(549)));
        assert!(burst.take_due(now + Duration::from_millis(550)));
    }

    /// Lightweight, self-healing watch on the user + public desktop and vault directories.
    /// Batches bursts of filesystem churn into a single prune/rescan/evict cycle, and
    /// cleanly rebuilds directory notification handles with backoff if a handle errors.
    pub fn watch_loop(app: AppHandle, runtime: Arc<AppRuntimeState>) {
        let mut burst = Burst::default();
        loop {
            let mut dirs = known_desktop_dirs();
            if let Ok(v_dir) = vault_dir(&app) {
                for vd in all_vault_dirs(&v_dir) {
                    if vd.exists() && !dirs.contains(&vd) {
                        dirs.push(vd);
                    }
                }
            }
            let mut handles = Vec::new();
            for dir in &dirs {
                let wide = to_wide_path(dir);
                unsafe {
                    if let Ok(h) = FindFirstChangeNotificationW(
                        PCWSTR(wide.as_ptr()),
                        false,
                        FILE_NOTIFY_CHANGE_FILE_NAME
                            | FILE_NOTIFY_CHANGE_DIR_NAME
                            | FILE_NOTIFY_CHANGE_LAST_WRITE
                            | FILE_NOTIFY_CHANGE_SIZE
                            | FILE_NOTIFY_CHANGE_CREATION
                            | FILE_NOTIFY_CHANGE_ATTRIBUTES,
                    ) {
                        if !h.is_invalid() {
                            handles.push(h);
                        }
                    }
                }
            }
            if handles.is_empty() {
                std::thread::sleep(Duration::from_secs(3));
                continue;
            }

            let started = Instant::now();
            let mut last_vault_check = Instant::now();
            loop {
                let wait = unsafe { WaitForMultipleObjects(&handles, false, 300) };
                let signaled = wait.0.wrapping_sub(WAIT_OBJECT_0.0) as usize;
                if wait != WAIT_TIMEOUT && signaled < handles.len() {
                    let idx = signaled;
                    let rearmed = unsafe { FindNextChangeNotification(handles[idx]).is_ok() };
                    if !rearmed {
                        // Avoid spinning on a permanently signaled broken handle: rebuild cleanly.
                        close_watch_handles(&mut handles);
                        std::thread::sleep(Duration::from_secs(2));
                        break;
                    }
                    burst.record(Instant::now());
                } else if wait != WAIT_TIMEOUT {
                    close_watch_handles(&mut handles);
                    std::thread::sleep(Duration::from_secs(2));
                    break;
                }
                if handles.len() < dirs.len() && started.elapsed() >= Duration::from_secs(30) {
                    close_watch_handles(&mut handles);
                    burst.record(Instant::now());
                    break;
                }
                {
                    // Pick up newly created same-volume `.DeskCapsuleVault` directories
                    // dynamically when the user drops their first folder/document on another drive.
                    if last_vault_check.elapsed() >= Duration::from_secs(3) {
                        last_vault_check = Instant::now();
                        if let Ok(v_dir) = vault_dir(&app) {
                            let has_new_vault = all_vault_dirs(&v_dir)
                                .iter()
                                .any(|vd| vd.exists() && !dirs.contains(vd));
                            if has_new_vault {
                                close_watch_handles(&mut handles);
                                break;
                            }
                        }
                    }
                    if !runtime.exiting.load(Ordering::Acquire)
                        && !runtime.config_corrupted.load(Ordering::Acquire)
                        && runtime.active_file_ops.load(Ordering::Acquire) == 0
                        && burst.take_due(Instant::now())
                    {
                        let _ = prune_missing_capsule_items(&app, &runtime);
                        let cfg_snap = runtime
                            .config
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .clone();
                        let need_desktop_scan = runtime.native_icons_hidden.load(Ordering::Relaxed)
                            || has_unvaulted_desktop_entry(&cfg_snap);
                        if need_desktop_scan {
                            if let Ok(cache_dir) = icon_cache_dir(&app) {
                                let items = scan_desktop_items(&cache_dir);
                                let _ = app.emit("desktop-items-changed", items);
                            }
                        }
                        if !EVICT_IN_FLIGHT.swap(true, Ordering::AcqRel) {
                            let app_evict = app.clone();
                            let rt_evict = runtime.clone();
                            let spawned = std::thread::Builder::new()
                                .name("dc-evict".to_string())
                                .spawn(move || {
                                    let _guard = EvictGuard;
                                    for delay_ms in [50u64, 400, 900] {
                                        std::thread::sleep(Duration::from_millis(delay_ms));
                                        resolve_capsule_native_collisions(&app_evict, &rt_evict);
                                    }
                                });
                            if spawned.is_err() {
                                EVICT_IN_FLIGHT.store(false, Ordering::Release);
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::*;
    pub fn watch_loop(_app: AppHandle, _runtime: Arc<AppRuntimeState>) {}
}

pub fn spawn_desktop_watcher(app: AppHandle, runtime: Arc<AppRuntimeState>) {
    std::thread::spawn(move || imp::watch_loop(app, runtime));
}
