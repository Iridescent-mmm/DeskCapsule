mod health;
mod persistence;
mod state;
mod tray;
mod win32;

use persistence::{
    app_data_root, append_diag_log, append_diag_log_to_dir, clear_session_marker,
    default_diag_log_dir, icon_cache_dir, load_config_checked, load_config_from_path,
    record_session_start, save_config, save_config_to_path, vault_dir, wait_for_pending_saves,
    ConfigLoadStatus,
};
use serde::Serialize;
use state::{
    AppEntry, AppRuntimeState, DesktopGridMetrics, HitRegionRect, PersistedConfig,
    PrunedItemsPayload, WallpaperInfo, WorkAreaRect,
};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use tauri::{AppHandle, DragDropEvent, Emitter, Manager, RunEvent, State, WindowEvent};
use win32::context_menu::{
    delete_item_to_recycle_bin, open_item_location, run_item_as_admin, show_item_properties,
    show_native_context_menu,
};
use win32::desktop_layer::{
    acquire_single_instance_mutex, create_graceful_exit_event, create_new_capsule_event,
    ensure_desktop_mount, focus_desktop_window, get_cursor_pos_screen, get_work_area,
    install_desktop_win_event_hooks, is_autostart_enabled, mount_to_desktop_layer,
    register_desktop_context_menu, run_native_icon_crash_guard, set_autostart,
    set_prior_native_icons_visible, spawn_native_icon_crash_guard, try_signal_existing_new_capsule,
    try_signal_graceful_exit, unregister_desktop_context_menu, wait_graceful_exit_event,
    wait_new_capsule_event,
};
use win32::desktop_scanner::{
    all_vault_dirs, classify_path_dead, entries_from_paths, has_unvaulted_desktop_entry,
    is_on_desktop, known_desktop_dirs, launch_shell_item,
    migrate_vaulted_desktop_folders_to_in_place, prune_dead_entries_in_config,
    recover_orphaned_vault_files, restore_all_vaulted_items, restore_vaulted_file,
    scan_desktop_items, DeadReason,
};
use win32::desktop_watcher::{
    commit_pruned_items, prune_missing_capsule_items, prune_missing_capsule_items_with_mode,
    resolve_capsule_native_collisions, spawn_desktop_watcher,
};
use win32::explorer_commands::{
    clipboard_set_file_drop, invoke_item_shell_command, query_item_shell_commands,
    rename_managed_file_on_disk, share_item_modern, warm_shell_command_index, ShellCommandItem,
};
use win32::hit_region::{apply_hit_regions, refresh_hit_regions_for_occlusion};
use win32::icon_extract::{
    extract_protocol_file_name, icon_file_name_for_target, icon_protocol_url,
    migrate_config_icons_to_protocol, prune_unused_icon_cache, read_or_rebuild_cached_icon_bytes,
    sanitize_icon_file_name, ICON_PROTOCOL_SCHEME,
};
use win32::native_icons::{
    get_desktop_grid_metrics, is_native_desktop_icons_visible, move_native_icon_between_cells,
    set_native_desktop_icons_visible,
};
use win32::occlusion::{set_webview_suspend_state, spawn_background_monitors};
use win32::wallpaper::{
    read_current_wallpaper, read_current_wallpaper_binary, WALLPAPER_PROTOCOL_PATH,
};

struct ActiveFileOpGuard(Arc<AppRuntimeState>);

impl ActiveFileOpGuard {
    fn enter(rt: &Arc<AppRuntimeState>) -> Result<Self, String> {
        // Paired with try_begin_exit. Each side publishes its intent before checking
        // the other, so even a queued worker cannot start after shutdown begins.
        rt.active_file_ops.fetch_add(1, Ordering::SeqCst);
        #[cfg(windows)]
        health::publish(rt.main_hwnd.load(Ordering::Acquire), "DC.Busy", 1);
        let guard = Self(rt.clone());
        if rt.exiting.load(Ordering::SeqCst) || rt.config_corrupted.load(Ordering::Acquire) {
            return Err("当前状态不允许文件操作".into());
        }
        Ok(guard)
    }
}

impl Drop for ActiveFileOpGuard {
    fn drop(&mut self) {
        let prev = self.0.active_file_ops.fetch_sub(1, Ordering::AcqRel);
        #[cfg(windows)]
        if prev == 1
            && !self.0.exiting.load(Ordering::Acquire)
            && !self.0.config_corrupted.load(Ordering::Acquire)
        {
            health::publish(self.0.main_hwnd.load(Ordering::Acquire), "DC.Busy", 0);
        }
        #[cfg(not(windows))]
        let _ = prev;
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeDragOverPayload {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NativeDragDropPayload {
    pub paths: Vec<String>,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopNewCapsulePayload {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InitialPayload {
    pub config: PersistedConfig,
    pub scanned_items: Vec<AppEntry>,
    pub wallpaper: WallpaperInfo,
    pub work_area: WorkAreaRect,
    pub grid_metrics: DesktopGridMetrics,
    pub pending_new_capsule: bool,
    pub pending_moves: bool,
}

#[tauri::command]
async fn get_initial_payload(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntimeState>>,
) -> Result<InitialPayload, String> {
    let rt = runtime.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        if rt.config_corrupted.load(Ordering::Acquire) {
            return Err("配置损坏，已暂停写入。请从数据目录恢复有效布局后重启。".into());
        }
        let mut cfg = rt
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        cfg.autostart = is_autostart_enabled();

        let work_area = get_work_area();
        let grid_metrics = get_desktop_grid_metrics(work_area.left, work_area.top);
        // Always supply the compact `dcicon://` wallpaper URL + monitor bounds so hybrid
        // transparent capsules render real, pixel-aligned optical frosted-glass blur.
        let wallpaper = read_current_wallpaper();
        let need_desktop_scan = cfg.hide_native_icons || has_unvaulted_desktop_entry(&cfg);
        let scanned_items = if need_desktop_scan {
            let cache_dir = icon_cache_dir(&app)?;
            scan_desktop_items(&cache_dir)
        } else {
            Vec::new()
        };
        if !cfg.hide_native_icons && !cfg.desktop_apps.is_empty() {
            cfg.desktop_apps.clear();
        }

        Ok(InitialPayload {
            config: cfg,
            scanned_items,
            wallpaper,
            work_area,
            grid_metrics,
            pending_moves: app_data_root(&app)?
                .join("pending-moves")
                .read_dir()
                .is_ok_and(|mut files| files.next().is_some()),
            pending_new_capsule: rt.pending_new_capsule.swap(false, Ordering::SeqCst),
        })
    })
    .await
    .map_err(|e| format!("get_initial_payload task failed: {e}"))?
}

const ALLOWED_SYSTEM_SHELL_PATHS: [&str; 2] = [
    "shell:::{20d04fe0-3aea-1069-a2d8-08002b30309d}",
    "shell:::{645ff040-5081-101b-9f08-00aa002f954e}",
];

/// Validates every entry in a frontend-submitted `PersistedConfig` against backend-managed
/// scope so a compromised or buggy WebView cannot inject arbitrary host paths or forge
/// `vaulted: true` flags on unmanaged desktop folders to bypass `validate_managed_item_path`.
fn validate_layout_config_entries(
    app: &AppHandle,
    prev: &PersistedConfig,
    next: &PersistedConfig,
) -> Result<(), String> {
    let mut prev_paths = std::collections::HashSet::new();
    let mut prev_vaulted = std::collections::HashSet::new();
    let mut prev_orig_paths = std::collections::HashSet::new();
    for a in prev
        .folders
        .iter()
        .flat_map(|f| f.apps.iter())
        .chain(prev.desktop_apps.iter())
    {
        let norm = normalize_scope_path(&a.path);
        prev_paths.insert(norm.clone());
        if a.vaulted {
            prev_vaulted.insert(norm);
        }
        if let Some(ref orig) = a.original_desktop_path {
            prev_orig_paths.insert(normalize_scope_path(orig));
        }
    }

    let vault_norms: Vec<String> = vault_dir(app)
        .map(|v| {
            all_vault_dirs(&v)
                .into_iter()
                .map(|d| normalize_scope_path(&d.to_string_lossy()))
                .collect()
        })
        .unwrap_or_default();
    let desktop_norms: Vec<String> = known_desktop_dirs()
        .into_iter()
        .map(|d| normalize_scope_path(&d.to_string_lossy()))
        .collect();

    for entry in next
        .folders
        .iter()
        .flat_map(|f| f.apps.iter())
        .chain(next.desktop_apps.iter())
    {
        if let Some(ref orig) = entry.original_desktop_path {
            let orig_trim = orig.trim();
            if !orig_trim.is_empty() {
                if orig_trim.contains('\0')
                    || std::path::Path::new(orig_trim)
                        .components()
                        .any(|c| matches!(c, std::path::Component::ParentDir))
                {
                    return Err("配置中包含非法的原始桌面路径".to_string());
                }
                let orig_norm = normalize_scope_path(orig_trim);
                if !prev_orig_paths.contains(&orig_norm) {
                    let orig_parent_norm = std::path::Path::new(orig_trim)
                        .parent()
                        .map(|p| normalize_scope_path(&p.to_string_lossy()))
                        .unwrap_or_default();
                    if orig_parent_norm.is_empty() || !desktop_norms.contains(&orig_parent_norm) {
                        return Err(format!("拒绝写入非桌面目录的原始路径：{orig_trim}"));
                    }
                }
            }
        }

        let raw = entry.path.trim();
        if raw.is_empty() || raw.starts_with("demo://") {
            continue;
        }
        if raw.contains('\0')
            || std::path::Path::new(raw)
                .components()
                .any(|c| matches!(c, std::path::Component::ParentDir))
        {
            return Err("配置中包含非法文件路径".to_string());
        }
        let norm = normalize_scope_path(raw);
        if norm.starts_with("shell:") {
            if !ALLOWED_SYSTEM_SHELL_PATHS.contains(&norm.as_str()) {
                return Err("配置中包含未授权的虚拟 Shell 路径".to_string());
            }
            continue;
        }

        let parent_norm = std::path::Path::new(raw)
            .parent()
            .map(|p| normalize_scope_path(&p.to_string_lossy()))
            .unwrap_or_default();
        let in_vault = !parent_norm.is_empty() && vault_norms.contains(&parent_norm);
        let on_desktop = !parent_norm.is_empty() && desktop_norms.contains(&parent_norm);
        #[cfg(windows)]
        let has_cloak_receipt = on_desktop
            && std::path::Path::new(raw).is_dir()
            && win32::desktop_scanner::folder_attributes::has_folder_receipt(std::path::Path::new(
                raw,
            ));
        #[cfg(not(windows))]
        let has_cloak_receipt = false;

        // Disallow forging `vaulted: true` on unmanaged host/desktop paths
        if entry.vaulted && !prev_vaulted.contains(&norm) && !in_vault && !has_cloak_receipt {
            return Err(format!("拒绝将未托管路径标记为托管项：{raw}"));
        }

        // New entries must already be known, inside a vault, on Desktop, or recently dropped
        if !prev_paths.contains(&norm) && !in_vault && !on_desktop {
            let now = std::time::Instant::now();
            let recently_dropped = app
                .try_state::<Arc<AppRuntimeState>>()
                .map(|rt| {
                    let drops = rt
                        .recent_native_drops
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    drops.iter().any(|(p, ts)| {
                        *p == norm
                            && now.saturating_duration_since(*ts)
                                < std::time::Duration::from_secs(NATIVE_DROP_TTL_SECS)
                    })
                })
                .unwrap_or(false);
            if !recently_dropped {
                return Err(format!("拒绝写入托管范围之外的新路径：{raw}"));
            }
        }
    }
    Ok(())
}

#[tauri::command]
async fn save_layout_config(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntimeState>>,
    mut config: PersistedConfig,
) -> Result<(), String> {
    let rt = runtime.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let mut guard = rt.config.lock().unwrap_or_else(|e| e.into_inner());
        if rt.exiting.load(Ordering::Acquire) {
            return Err("正在恢复或退出".to_string());
        }
        if rt.config_corrupted.load(Ordering::Acquire) {
            return Err("配置保护模式中，已暂停写入".to_string());
        }
        validate_layout_config_entries(&app, &guard, &config)?;
        // Only migrate inline icons to cache AFTER config passes validation & state checks!
        if let Ok(cache_dir) = icon_cache_dir(&app) {
            let _ = migrate_config_icons_to_protocol(&mut config, &cache_dir);
        }
        // Backend-authoritative system toggles (`hide_native_icons`, `autostart`, `auto_suspend`)
        // are mutated via dedicated IPC commands / tray actions; never let an in-flight layout
        // save roll back a concurrent tray emergency restore or desync `is_hybrid_passthrough`!
        config.hide_native_icons = guard.hide_native_icons;
        config.autostart = guard.autostart;
        config.auto_suspend = guard.auto_suspend;
        config.grid_layouts.truncate(16);
        save_config(&app, &config)?;
        *guard = config;
        Ok(())
    })
    .await
    .map_err(|e| format!("save_layout_config task failed: {e}"))?
}

#[tauri::command]
async fn scan_desktop(app: AppHandle) -> Result<Vec<AppEntry>, String> {
    let cache_dir = icon_cache_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || scan_desktop_items(&cache_dir))
        .await
        .map_err(|e| format!("scan_desktop task failed: {e}"))
}

/// Normalizes a filesystem path string for case-insensitive scope comparison on Windows.
fn normalize_scope_path(p: &str) -> String {
    p.trim()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

/// Validates that `path` belongs to DeskCapsule's managed scope (registered in a capsule
/// or desktop entry, located inside a DeskCapsule vault directory, or a desktop item when
/// `allow_desktop` is true). Blocks arbitrary out-of-scope host paths from destructive or
/// privileged commands (`recycle_capsule_item`, `run_item_admin`, `restore_item_to_desktop`).
fn validate_managed_item_path(
    app: &AppHandle,
    runtime: &Arc<AppRuntimeState>,
    raw_path: &str,
    allow_desktop: bool,
    allow_system_shell: bool,
) -> Result<String, String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err("Empty path".to_string());
    }
    if trimmed.contains('\0')
        || std::path::Path::new(trimmed)
            .components()
            .any(|part| matches!(part, std::path::Component::ParentDir))
    {
        return Err("Invalid file path".into());
    }
    let norm = normalize_scope_path(trimmed);
    if norm.starts_with("shell:") {
        return if allow_system_shell && ALLOWED_SYSTEM_SHELL_PATHS.contains(&norm.as_str()) {
            Ok(trimmed.to_string())
        } else {
            Err("Operation not permitted on virtual shell item".to_string())
        };
    }

    // 1. Registered in active capsules (or desktop shortcuts when permitted / in hide-native mode)
    let in_config = {
        let cfg = runtime.config.lock().unwrap_or_else(|e| e.into_inner());
        let in_capsules = cfg
            .folders
            .iter()
            .flat_map(|f| f.apps.iter())
            .any(|a| normalize_scope_path(&a.path) == norm);
        let in_desktop = (allow_desktop || cfg.hide_native_icons)
            && cfg
                .desktop_apps
                .iter()
                .any(|a| normalize_scope_path(&a.path) == norm);
        in_capsules || in_desktop
    };
    if in_config {
        return Ok(trimmed.to_string());
    }

    // 2. Located inside any DeskCapsule vault directory (case-insensitive on Windows)
    if let Ok(v_dir) = vault_dir(app) {
        if let Some(parent) = std::path::Path::new(trimmed).parent() {
            let p_norm = normalize_scope_path(&parent.to_string_lossy());
            for vd in all_vault_dirs(&v_dir) {
                let prefix = normalize_scope_path(&vd.to_string_lossy());
                if !prefix.is_empty() && p_norm == prefix {
                    return Ok(trimmed.to_string());
                }
            }
        }
    }

    // 3. Optionally located directly on a known Desktop directory (non-destructive ops only)
    if allow_desktop {
        if let Some(parent) = std::path::Path::new(trimmed).parent() {
            let p_norm = normalize_scope_path(&parent.to_string_lossy());
            if known_desktop_dirs()
                .iter()
                .any(|d| normalize_scope_path(&d.to_string_lossy()) == p_norm)
            {
                return Ok(trimmed.to_string());
            }
        }
    }

    append_diag_log(
        app,
        &format!("SECURITY: blocked out-of-scope path request: {trimmed}"),
    );
    Err("Path is outside DeskCapsule managed scope".to_string())
}

#[tauri::command]
async fn launch_item(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntimeState>>,
    path: String,
) -> Result<(), String> {
    let rt = runtime.inner().clone();
    let validated = validate_managed_item_path(&app, &rt, &path, true, true)?;
    tauri::async_runtime::spawn_blocking(move || {
        match classify_path_dead(&validated) {
            Some(DeadReason::FileMissing) => {
                // Respect the 2s grace window so transient AV/update blips on click never
                // prematurely delete a capsule item.
                let _ = prune_missing_capsule_items(&app, &rt);
                return Err("Shortcut or file no longer exists".to_string());
            }
            Some(DeadReason::TargetMissing) => {
                // Do not immediately delete the shortcut in case the app is mid-update;
                // still let the grace-period tracker record this check cleanly.
                let _ = prune_missing_capsule_items(&app, &rt);
                return Err("Target application is currently unavailable or updating".to_string());
            }
            None => {}
        }
        launch_shell_item(&validated)
    })
    .await
    .map_err(|e| format!("launch_item task failed: {e}"))?
}

const NATIVE_DROP_TTL_SECS: u64 = 30;

#[tauri::command]
async fn absorb_dropped_paths(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntimeState>>,
    paths: Vec<String>,
) -> Result<Vec<AppEntry>, String> {
    if runtime.exiting.load(Ordering::Acquire) || runtime.config_corrupted.load(Ordering::Acquire) {
        return Err("当前状态不允许移动文件".into());
    }
    let cache_dir = icon_cache_dir(&app)?;
    let v_dir = vault_dir(&app)?;
    // Validate that every requested path actually originated from a recent native OS
    // `WindowEvent::DragDrop(Drop)` event (prevents spoofed UNC/arbitrary IPC absorb calls).
    let now = std::time::Instant::now();
    let allowed: std::collections::HashSet<String> = {
        let mut drops = runtime
            .recent_native_drops
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        drops.retain(|(_, ts)| {
            now.saturating_duration_since(*ts) < std::time::Duration::from_secs(NATIVE_DROP_TTL_SECS)
        });
        drops.iter().map(|(p, _)| p.clone()).collect()
    };
    let path_bufs: Vec<std::path::PathBuf> = paths
        .into_iter()
        .filter(|p| !p.trim().is_empty())
        .filter(|p| allowed.contains(&normalize_scope_path(p)))
        .map(std::path::PathBuf::from)
        .collect();
    if path_bufs.is_empty() {
        return Err("未检测到有效的原生拖拽路径".into());
    }
    let rt = runtime.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _op_guard = ActiveFileOpGuard::enter(&rt)?;
        Ok(entries_from_paths(&path_bufs, &cache_dir, &v_dir))
    })
    .await
    .map_err(|e| format!("absorb_dropped_paths task failed: {e}"))?
}

#[tauri::command]
fn focus_main_window(window: tauri::WebviewWindow, runtime: State<'_, Arc<AppRuntimeState>>) {
    focus_desktop_window(runtime.main_hwnd.load(Ordering::Relaxed));
    let _ = window.set_focus();
}

#[tauri::command]
async fn restore_item_to_desktop(
    app: AppHandle,
    window: tauri::WebviewWindow,
    runtime: State<'_, Arc<AppRuntimeState>>,
    vault_path: String,
    original_desktop_path: Option<String>,
    drop_x: Option<f64>,
    drop_y: Option<f64>,
) -> Result<String, String> {
    let rt = runtime.inner().clone();
    if rt.exiting.load(Ordering::Acquire) || rt.config_corrupted.load(Ordering::Acquire) {
        return Err("当前状态不允许恢复文件".into());
    }
    let validated = validate_managed_item_path(&app, &rt, &vault_path, false, false)?;
    let validated_norm = normalize_scope_path(&validated);
    let (is_registered_vaulted, original_desktop_path) = {
        let cfg = rt.config.lock().unwrap_or_else(|e| e.into_inner());
        match cfg
            .folders
            .iter()
            .flat_map(|f| &f.apps)
            .find(|a| a.vaulted && normalize_scope_path(&a.path) == validated_norm)
        {
            Some(a) => (true, a.original_desktop_path.clone()),
            None => (false, original_desktop_path),
        }
    };
    let managed_parent_norm = std::path::Path::new(&validated)
        .parent()
        .map(|p| normalize_scope_path(&p.to_string_lossy()))
        .unwrap_or_default();
    let in_vault = all_vault_dirs(&vault_dir(&app)?)
        .iter()
        .any(|v| normalize_scope_path(&v.to_string_lossy()) == managed_parent_norm);
    let in_place_desktop_dir = is_registered_vaulted
        && std::path::Path::new(&validated).is_dir()
        && is_on_desktop(std::path::Path::new(&validated));
    if !in_vault && !in_place_desktop_dir {
        return Err("不是托管目录中的文件".into());
    }
    let scale = window.scale_factor().unwrap_or(1.0).max(0.5);
    let work = get_work_area();
    let phys_x = drop_x.map(|v| work.left + (v * scale).round() as i32);
    let phys_y = drop_y.map(|v| work.top + (v * scale).round() as i32);
    let capsule_cells: Vec<(u32, u32)> = {
        let cfg = rt.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.folders.iter().map(|f| (f.col, f.row)).collect()
    };
    let rt_op = rt.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let _op_guard = ActiveFileOpGuard::enter(&rt_op)?;
        restore_vaulted_file(
            &validated,
            original_desktop_path.as_deref(),
            phys_x,
            phys_y,
            &capsule_cells,
        )
    })
    .await
    .map_err(|e| format!("restore_item_to_desktop task failed: {e}"))?
}

#[tauri::command]
async fn show_item_context_menu(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntimeState>>,
    path: String,
    screen_x: i32,
    screen_y: i32,
) -> Result<(), String> {
    let hwnd = runtime.main_hwnd.load(Ordering::Relaxed);
    let rt = runtime.inner().clone();
    let validated = validate_managed_item_path(&app, &rt, &path, false, true)?;
    tauri::async_runtime::spawn_blocking(move || {
        let res = show_native_context_menu(hwnd, &validated, screen_x, screen_y);
        let _ = prune_missing_capsule_items_with_mode(&app, &rt, Some(&validated));
        // Asynchronous shell actions (e.g. Delete confirmation / Recycle Bin) may complete
        // shortly after InvokeCommand returns; follow up cleanly in the background.
        let follow_app = app.clone();
        let follow_rt = rt.clone();
        let follow_path = validated.clone();
        std::thread::spawn(move || {
            for delay_ms in [350u64, 1200] {
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                let _ = prune_missing_capsule_items_with_mode(
                    &follow_app,
                    &follow_rt,
                    Some(&follow_path),
                );
            }
        });
        res
    })
    .await
    .map_err(|e| format!("show_item_context_menu task failed: {e}"))?
}

#[tauri::command]
async fn run_item_admin(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntimeState>>,
    path: String,
) -> Result<(), String> {
    let rt = runtime.inner().clone();
    let validated = validate_managed_item_path(&app, &rt, &path, false, false)?;
    tauri::async_runtime::spawn_blocking(move || run_item_as_admin(&validated))
        .await
        .map_err(|e| format!("run_item_admin task failed: {e}"))?
}

#[tauri::command]
async fn open_item_file_location(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntimeState>>,
    path: String,
) -> Result<(), String> {
    let rt = runtime.inner().clone();
    let validated = validate_managed_item_path(&app, &rt, &path, true, false)?;
    tauri::async_runtime::spawn_blocking(move || open_item_location(&validated))
        .await
        .map_err(|e| format!("open_item_file_location task failed: {e}"))?
}

#[tauri::command]
async fn open_item_properties(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntimeState>>,
    path: String,
) -> Result<(), String> {
    let rt = runtime.inner().clone();
    let validated = validate_managed_item_path(&app, &rt, &path, true, false)?;
    tauri::async_runtime::spawn_blocking(move || show_item_properties(&validated))
        .await
        .map_err(|e| format!("open_item_properties task failed: {e}"))?
}

#[tauri::command]
async fn query_shell_commands(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntimeState>>,
    path: String,
) -> Result<Vec<ShellCommandItem>, String> {
    let rt = runtime.inner().clone();
    let validated = validate_managed_item_path(&app, &rt, &path, true, false)?;
    let cache_dir = icon_cache_dir(&app)?;
    tauri::async_runtime::spawn_blocking(move || query_item_shell_commands(&validated, &cache_dir))
        .await
        .map_err(|e| format!("query_shell_commands task failed: {e}"))?
}

#[tauri::command]
async fn invoke_shell_command(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntimeState>>,
    path: String,
    clsid: String,
    sub_index: Option<usize>,
) -> Result<(), String> {
    let rt = runtime.inner().clone();
    let validated = validate_managed_item_path(&app, &rt, &path, false, false)?;
    tauri::async_runtime::spawn_blocking(move || {
        let res = invoke_item_shell_command(&validated, &clsid, sub_index);
        // Extensions such as Uninstaller or Shredder may remove the target asynchronously
        let follow_app = app.clone();
        let follow_rt = rt.clone();
        let follow_path = validated.clone();
        std::thread::spawn(move || {
            for delay_ms in [500u64, 1800] {
                std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                let _ = prune_missing_capsule_items_with_mode(
                    &follow_app,
                    &follow_rt,
                    Some(&follow_path),
                );
            }
        });
        res
    })
    .await
    .map_err(|e| format!("invoke_shell_command task failed: {e}"))?
}

#[tauri::command]
async fn clipboard_copy_or_cut_item(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntimeState>>,
    path: String,
    is_cut: bool,
) -> Result<(), String> {
    let rt = runtime.inner().clone();
    let validated = validate_managed_item_path(&app, &rt, &path, true, false)?;
    tauri::async_runtime::spawn_blocking(move || clipboard_set_file_drop(&validated, is_cut))
        .await
        .map_err(|e| format!("clipboard_copy_or_cut_item task failed: {e}"))?
}

#[tauri::command]
async fn share_capsule_item(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntimeState>>,
    path: String,
) -> Result<(), String> {
    let rt = runtime.inner().clone();
    let validated = validate_managed_item_path(&app, &rt, &path, true, false)?;
    tauri::async_runtime::spawn_blocking(move || share_item_modern(&validated))
        .await
        .map_err(|e| format!("share_capsule_item task failed: {e}"))?
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct RenameItemResult {
    old_path: String,
    new_path: String,
    new_name: String,
    new_original_desktop_path: Option<String>,
    new_icon_data_url: Option<String>,
}

#[tauri::command]
async fn rename_capsule_item(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntimeState>>,
    path: String,
    new_name: String,
) -> Result<RenameItemResult, String> {
    let rt = runtime.inner().clone();
    let validated = validate_managed_item_path(&app, &rt, &path, false, false)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _op_guard = ActiveFileOpGuard::enter(&rt)?;
        if rt.exiting.load(Ordering::Acquire) || rt.config_corrupted.load(Ordering::Acquire) {
            return Err("当前状态不允许重命名文件".to_string());
        }
        let validated_norm = normalize_scope_path(&validated);
        let parent_norm = std::path::Path::new(&validated)
            .parent()
            .map(|p| normalize_scope_path(&p.to_string_lossy()))
            .unwrap_or_default();
        let is_in_vault = all_vault_dirs(&vault_dir(&app)?)
            .iter()
            .any(|d| normalize_scope_path(&d.to_string_lossy()) == parent_norm);
        let is_registered_vaulted = rt
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .folders
            .iter()
            .flat_map(|f| &f.apps)
            .any(|a| a.vaulted && normalize_scope_path(&a.path) == validated_norm);
        #[cfg(windows)]
        let has_cloak_receipt =
            win32::desktop_scanner::folder_attributes::has_folder_receipt(std::path::Path::new(
                &validated,
            ));
        #[cfg(not(windows))]
        let has_cloak_receipt = true;
        let is_in_place_desktop_dir = is_registered_vaulted
            && std::path::Path::new(&validated).is_dir()
            && is_on_desktop(std::path::Path::new(&validated))
            && has_cloak_receipt;
        if !is_in_vault && !is_in_place_desktop_dir {
            return Err("仅支持重命名收纳盒内托管的项目".to_string());
        }

        let (new_path, display_name) = rename_managed_file_on_disk(&validated, &new_name)?;
        win32::desktop_scanner::safe_move::reconcile_superseded_receipt(
            &validated,
            Some(&new_path),
        );
        let new_file_name = std::path::Path::new(&new_path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(&display_name)
            .to_string();

        // Keep cached icon aligned with new path hash so future self-heal lookups stay instant
        let mut new_icon_url: Option<String> = None;
        if let Ok(cache_dir) = icon_cache_dir(&app) {
            let old_icon = cache_dir.join(icon_file_name_for_target(&validated));
            let new_icon_name = icon_file_name_for_target(&new_path);
            let new_icon = cache_dir.join(&new_icon_name);
            let copied_or_present = new_icon.exists()
                || (old_icon.exists() && std::fs::copy(&old_icon, &new_icon).is_ok());
            if copied_or_present {
                new_icon_url = Some(icon_protocol_url(&new_icon_name));
            }
        }

        let mut updated_orig: Option<String> = None;
        {
            let mut cfg = rt.config.lock().unwrap_or_else(|e| e.into_inner());
            let mut next_cfg = cfg.clone();
            for folder in &mut next_cfg.folders {
                for entry in &mut folder.apps {
                    if normalize_scope_path(&entry.path) == validated_norm {
                        entry.path = new_path.clone();
                        entry.name = display_name.clone();
                        if let Some(ref icon_u) = new_icon_url {
                            entry.icon_data_url = Some(icon_u.clone());
                        }
                        if let Some(ref orig) = entry.original_desktop_path {
                            if let Some(orig_parent) = std::path::Path::new(orig).parent() {
                                let next_orig = orig_parent
                                    .join(&new_file_name)
                                    .to_string_lossy()
                                    .to_string();
                                entry.original_desktop_path = Some(next_orig.clone());
                                updated_orig = Some(next_orig);
                            }
                        }
                    }
                }
            }
            if let Err(save_err) = save_config(&app, &next_cfg) {
                // Roll back the disk rename if layout persistence failed so disk and config stay 1:1
                if new_path != validated {
                    let rb_ok = std::fs::rename(&new_path, &validated).is_ok();
                    if rb_ok {
                        win32::desktop_scanner::safe_move::reconcile_superseded_receipt(
                            &new_path,
                            Some(&validated),
                        );
                    } else {
                        append_diag_log(
                            &app,
                            &format!(
                                "WARN: rename rollback failed after save_config error ({new_path} -> {validated}): {save_err}"
                            ),
                        );
                    }
                }
                return Err(save_err);
            }
            *cfg = next_cfg;
        }

        Ok(RenameItemResult {
            old_path: validated,
            new_path,
            new_name: display_name,
            new_original_desktop_path: updated_orig,
            new_icon_data_url: new_icon_url,
        })
    })
    .await
    .map_err(|e| format!("rename_capsule_item task failed: {e}"))?
}

#[tauri::command]
async fn recycle_capsule_item(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntimeState>>,
    path: String,
) -> Result<PrunedItemsPayload, String> {
    let rt = runtime.inner().clone();
    // Strictly restrict Recycle Bin deletion to vaulted/registered capsule items only
    let validated = validate_managed_item_path(&app, &rt, &path, false, false)?;
    tauri::async_runtime::spawn_blocking(move || {
        let _op_guard = ActiveFileOpGuard::enter(&rt)?;
        let validated_norm = normalize_scope_path(&validated);
        let parent_norm = std::path::Path::new(&validated)
            .parent()
            .map(|p| normalize_scope_path(&p.to_string_lossy()))
            .unwrap_or_default();
        let in_vault = all_vault_dirs(&vault_dir(&app)?)
            .iter()
            .any(|d| normalize_scope_path(&d.to_string_lossy()) == parent_norm);
        let is_registered_vaulted = rt
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .folders
            .iter()
            .flat_map(|f| &f.apps)
            .any(|a| a.vaulted && normalize_scope_path(&a.path) == validated_norm);
        #[cfg(windows)]
        let has_cloak_receipt =
            win32::desktop_scanner::folder_attributes::has_folder_receipt(std::path::Path::new(
                &validated,
            ));
        #[cfg(not(windows))]
        let has_cloak_receipt = true;
        let is_in_place_desktop_dir = std::path::Path::new(&validated).is_dir()
            && is_on_desktop(std::path::Path::new(&validated))
            && has_cloak_receipt;
        if rt.exiting.load(Ordering::Acquire)
            || rt.config_corrupted.load(Ordering::Acquire)
            || !is_registered_vaulted
            || (!in_vault && !is_in_place_desktop_dir)
        {
            return Err("无法确认托管记录，已取消删除".into());
        }
        delete_item_to_recycle_bin(&validated)?;
        win32::desktop_scanner::safe_move::reconcile_superseded_receipt(&validated, None);
        let mut cfg = rt.config.lock().unwrap_or_else(|e| e.into_inner());
        let mut next_cfg = cfg.clone();
        let mut ids = Vec::new();
        for folder in &mut next_cfg.folders {
            folder.apps.retain(|a| {
                if normalize_scope_path(&a.path) == validated_norm {
                    ids.push(a.id.clone());
                    false
                } else {
                    true
                }
            });
        }
        save_config(&app, &next_cfg)?;
        *cfg = next_cfg;
        Ok(PrunedItemsPayload {
            removed_ids: ids,
            removed_paths: vec![validated],
        })
    })
    .await
    .map_err(|e| format!("recycle_capsule_item task failed: {e}"))?
}

#[tauri::command]
async fn open_app_data_dir(app: AppHandle) -> Result<(), String> {
    let dir = app_data_root(&app)?;
    tauri::async_runtime::spawn_blocking(move || launch_shell_item(&dir.to_string_lossy()))
        .await
        .map_err(|e| format!("open_app_data_dir task failed: {e}"))?
}

#[tauri::command]
async fn emergency_restore_native_desktop(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntimeState>>,
) -> Result<(), String> {
    let rt = runtime.inner().clone();
    if rt.exiting.load(Ordering::Acquire) {
        return Err("正在退出".into());
    }
    set_native_desktop_icons_visible(true);
    rt.prior_native_icons_visible.store(true, Ordering::Relaxed);
    set_prior_native_icons_visible(true);
    rt.native_icons_hidden.store(false, Ordering::Relaxed);
    rt.is_hybrid_passthrough.store(true, Ordering::Relaxed);
    let hwnd = rt.main_hwnd.load(Ordering::Relaxed);
    let _ = app.run_on_main_thread(move || {
        apply_hit_regions(hwnd, true, false, &[]);
    });
    tauri::async_runtime::spawn_blocking(move || {
        let mut cfg = rt.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.hide_native_icons = false;
        let _ = save_config(&app, &cfg);
        drop(cfg);
        append_diag_log(&app, "recovery UI action: restored native desktop icons");
    })
    .await
    .map_err(|e| format!("emergency_restore_native_desktop task failed: {e}"))?;
    Ok(())
}

#[tauri::command]
async fn prune_capsule_items(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntimeState>>,
) -> Result<PrunedItemsPayload, String> {
    let rt = runtime.inner().clone();
    tauri::async_runtime::spawn_blocking(move || prune_missing_capsule_items(&app, &rt))
        .await
        .map_err(|e| format!("prune_capsule_items task failed: {e}"))
}

#[tauri::command]
fn sync_hit_regions(
    runtime: State<'_, Arc<AppRuntimeState>>,
    rects: Vec<HitRegionRect>,
    full_window: Option<bool>,
) -> Result<(), String> {
    let hwnd = runtime.main_hwnd.load(Ordering::Relaxed);
    let passthrough = runtime.is_hybrid_passthrough.load(Ordering::Relaxed);
    let full = full_window.unwrap_or(rects.is_empty());
    apply_hit_regions(hwnd, passthrough, full, &rects);
    Ok(())
}

#[tauri::command]
fn notify_frontend_ready(runtime: State<'_, Arc<AppRuntimeState>>) {
    if runtime.frontend_ready.swap(true, Ordering::AcqRel) {
        return;
    }
    if runtime.config_corrupted.load(Ordering::Acquire) {
        return;
    }
    let should_hide = runtime
        .config
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .hide_native_icons;
    if should_hide && spawn_native_icon_crash_guard() {
        set_native_desktop_icons_visible(false);
        runtime.native_icons_hidden.store(true, Ordering::Relaxed);
    }
}

#[tauri::command]
async fn toggle_native_icons(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntimeState>>,
    hide: bool,
) -> Result<(), String> {
    let rt = runtime.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        if rt.exiting.load(Ordering::Acquire) {
            return Err("正在退出，已暂停切换桌面图标显示模式".into());
        }
        if rt.config_corrupted.load(Ordering::Acquire) {
            return Err("配置保护模式中，已暂停切换桌面图标显示模式".into());
        }
        if hide && !spawn_native_icon_crash_guard() {
            return Err("无法启动图标恢复保护，已保留原生桌面".into());
        }
        let mut cfg = rt.config.lock().unwrap_or_else(|e| e.into_inner());
        if rt.exiting.load(Ordering::Acquire) {
            return Err("正在退出".into());
        }
        let mut next_cfg = cfg.clone();
        next_cfg.hide_native_icons = hide;
        save_config(&app, &next_cfg)?;
        *cfg = next_cfg;
        drop(cfg);

        set_native_desktop_icons_visible(!hide);
        rt.native_icons_hidden.store(hide, Ordering::Relaxed);
        rt.is_hybrid_passthrough.store(!hide, Ordering::Relaxed);
        let hwnd = rt.main_hwnd.load(Ordering::Relaxed);
        if hide {
            let _ = app.run_on_main_thread(move || {
                apply_hit_regions(hwnd, false, true, &[]);
            });
            let full_wp = read_current_wallpaper();
            let _ = app.emit("wallpaper-changed", full_wp);
        } else {
            // Immediately release full-window hit region so restoring native desktop icons
            // never races with frontend `sync_hit_regions` and leaves desktop unclickable.
            let _ = app.run_on_main_thread(move || {
                apply_hit_regions(hwnd, true, false, &[]);
            });
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("toggle_native_icons task failed: {e}"))?
}

#[tauri::command]
async fn toggle_auto_suspend(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntimeState>>,
    enabled: bool,
) -> Result<(), String> {
    let rt = runtime.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        if rt.exiting.load(Ordering::Acquire) {
            return Err("正在退出，已暂停写入设置".into());
        }
        if rt.config_corrupted.load(Ordering::Acquire) {
            return Err("配置保护模式中，已暂停写入设置".into());
        }
        let mut cfg = rt.config.lock().unwrap_or_else(|e| e.into_inner());
        if rt.exiting.load(Ordering::Acquire) {
            return Err("正在退出".into());
        }
        let mut next_cfg = cfg.clone();
        next_cfg.auto_suspend = enabled;
        save_config(&app, &next_cfg)?;
        *cfg = next_cfg;
        drop(cfg);

        rt.auto_suspend_enabled.store(enabled, Ordering::Relaxed);
        if !enabled {
            if rt.is_suspended.swap(false, Ordering::AcqRel) {
                let _ = app.emit("suspend-state-changed", false);
            }
            set_webview_suspend_state(&app, false);
        }
        Ok(())
    })
    .await
    .map_err(|e| format!("toggle_auto_suspend task failed: {e}"))?
}

#[tauri::command]
async fn toggle_autostart(
    app: AppHandle,
    runtime: State<'_, Arc<AppRuntimeState>>,
    enabled: bool,
) -> Result<(), String> {
    let rt = runtime.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        if rt.exiting.load(Ordering::Acquire) {
            return Err("正在退出，已暂停更改开机自启".into());
        }
        if rt.config_corrupted.load(Ordering::Acquire) {
            return Err("配置保护模式中，已暂停更改开机自启".into());
        }
        let mut cfg = rt.config.lock().unwrap_or_else(|e| e.into_inner());
        if rt.exiting.load(Ordering::Acquire) {
            return Err("正在退出".into());
        }
        let prev = cfg.autostart;
        let mut next_cfg = cfg.clone();
        next_cfg.autostart = enabled;
        set_autostart(enabled)?;
        if let Err(e) = save_config(&app, &next_cfg) {
            let _ = set_autostart(prev);
            return Err(e);
        }
        *cfg = next_cfg;
        drop(cfg);
        tray::sync_tray_autostart_checked(enabled);
        Ok(())
    })
    .await
    .map_err(|e| format!("toggle_autostart task failed: {e}"))?
}

#[tauri::command]
fn get_wallpaper_info() -> WallpaperInfo {
    read_current_wallpaper()
}

#[tauri::command]
fn get_work_area_rect() -> WorkAreaRect {
    get_work_area()
}

#[tauri::command]
async fn fetch_desktop_grid_metrics() -> Result<DesktopGridMetrics, String> {
    tauri::async_runtime::spawn_blocking(|| {
        let work = get_work_area();
        get_desktop_grid_metrics(work.left, work.top)
    })
    .await
    .map_err(|e| format!("fetch_desktop_grid_metrics task failed: {e}"))
}

#[tauri::command]
async fn swap_native_icon_cell(
    from_col: u32,
    from_row: u32,
    to_col: u32,
    to_row: u32,
) -> Result<bool, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let work = get_work_area();
        move_native_icon_between_cells(from_col, from_row, to_col, to_row, work.left, work.top)
    })
    .await
    .map_err(|e| format!("swap_native_icon_cell task failed: {e}"))
}

fn restore_visibility(app: &AppHandle) {
    if let Some(rt) = app.try_state::<Arc<AppRuntimeState>>() {
        set_native_desktop_icons_visible(rt.prior_native_icons_visible.load(Ordering::Relaxed));
    }
    clear_session_marker(app);
}

pub fn run() {
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--icon-guard") {
        if let Some(pid) = args.get(pos + 1).and_then(|s| s.parse::<u32>().ok()) {
            if let Some(session) = args.get(pos + 2) {
                run_native_icon_crash_guard(pid, session);
            }
        }
        return;
    }

    // Controlled graceful shutdown signal for NSIS upgrade/uninstall hooks so existing
    // DeskCapsule instances drain saves, restore native icons, and exit cleanly.
    if args.iter().any(|a| a == "--graceful-exit") {
        if try_signal_graceful_exit() {
            for _ in 0..40 {
                if acquire_single_instance_mutex() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        }
        return;
    }

    // Uninstall helper invoked by NSIS pre-uninstall: gracefully stops any running instance,
    // restores all vaulted/cloaked items back to Windows Desktop, restores native icon
    // visibility, and removes per-user autostart & desktop context-menu registry keys.
    // Exits non-zero (2 = incomplete restore / remaining vault files, 3 = live instance lock)
    // so NSIS never deletes `%APPDATA%\com.deskcapsule.desktop` while user files remain inside!
    if args.iter().any(|a| a == "--restore-and-exit") {
        let mut mutex_acquired = false;
        if try_signal_graceful_exit() {
            for _ in 0..60 {
                if acquire_single_instance_mutex() {
                    mutex_acquired = true;
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
        } else {
            mutex_acquired = acquire_single_instance_mutex();
        }
        if !mutex_acquired {
            if let Some(dir) = default_diag_log_dir() {
                append_diag_log_to_dir(
                    &dir,
                    "ERROR: uninstall restore-and-exit could not acquire single-instance mutex; aborting",
                );
            }
            std::process::exit(3);
        }
        set_native_desktop_icons_visible(true);
        let _ = set_autostart(false);
        unregister_desktop_context_menu();
        let mut had_failure = false;
        if let Some(dir) = default_diag_log_dir() {
            let cfg_path = dir.join("deskcapsule_layout.json");
            let v_dir = dir.join("vault");
            let load_res = load_config_from_path(&cfg_path);
            if load_res.status != ConfigLoadStatus::Corrupted {
                let mut cfg = load_res.config;
                let report = restore_all_vaulted_items(&mut cfg);
                #[cfg(windows)]
                let untracked_res =
                    win32::desktop_scanner::folder_attributes::recover_untracked(&cfg);
                #[cfg(not(windows))]
                let untracked_res: Result<usize, String> = Ok(0);
                // Also rescue any untracked vault files so uninstall leaves zero orphaned files
                let orphans = win32::desktop_scanner::boot_orphans(&v_dir, &cfg);
                if !orphans.is_empty() {
                    let never_exit = std::sync::atomic::AtomicBool::new(false);
                    recover_orphaned_vault_files(&v_dir, orphans, &never_exit);
                }
                let save_err = save_config_to_path(&cfg_path, &cfg).err();
                if !report.failed.is_empty() || untracked_res.is_err() || save_err.is_some() {
                    had_failure = true;
                }
                append_diag_log_to_dir(
                    &dir,
                    &format!(
                        "uninstall restore-and-exit: restored={}, failed={}, untracked={:?}, save_err={:?}",
                        report.restored,
                        report.failed.len(),
                        untracked_res,
                        save_err
                    ),
                );
            } else {
                // Even if layout JSON is corrupted, rescue all cloaked desktop folders and vault files
                let empty_cfg = PersistedConfig::default();
                #[cfg(windows)]
                let untracked_res =
                    win32::desktop_scanner::folder_attributes::recover_untracked(&empty_cfg);
                #[cfg(not(windows))]
                let untracked_res: Result<usize, String> = Ok(0);
                let orphans = win32::desktop_scanner::boot_orphans(&v_dir, &empty_cfg);
                if !orphans.is_empty() {
                    let never_exit = std::sync::atomic::AtomicBool::new(false);
                    recover_orphaned_vault_files(&v_dir, orphans, &never_exit);
                }
                if untracked_res.is_err() {
                    had_failure = true;
                }
                append_diag_log_to_dir(
                    &dir,
                    &format!(
                        "WARN: uninstall restore-and-exit ran emergency rescue under corrupted config (untracked={:?})",
                        untracked_res
                    ),
                );
            }

            // Final ground-truth check: verify zero user files remain inside any vault directory
            let remaining_vault_items: usize = all_vault_dirs(&v_dir)
                .into_iter()
                .filter_map(|vd| std::fs::read_dir(vd).ok())
                .flatten()
                .flatten()
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_str()
                        .map(|n| {
                            let l = n.to_ascii_lowercase();
                            l != "desktop.ini" && l != "thumbs.db" && !l.starts_with(".dc_removing_")
                        })
                        .unwrap_or(true)
                })
                .count();
            if remaining_vault_items > 0 {
                had_failure = true;
                append_diag_log_to_dir(
                    &dir,
                    &format!(
                        "ERROR: uninstall restore-and-exit found {remaining_vault_items} remaining item(s) in vault; returning exit code 2"
                    ),
                );
            }
            if !had_failure {
                persistence::force_clear_session_marker_default_dir();
            }
        }
        if had_failure {
            std::process::exit(2);
        }
        return;
    }

    let launch_with_new_capsule = args.iter().any(|arg| arg == "--new-capsule");
    if launch_with_new_capsule && try_signal_existing_new_capsule() {
        return;
    }
    if !acquire_single_instance_mutex() {
        if launch_with_new_capsule {
            let _ = try_signal_existing_new_capsule();
        }
        return;
    }

    // Embedding the window under Progman/WorkerW makes Chromium's native occlusion
    // tracker misreport the webview as occluded, which silently drops mouse input
    // and throttles the renderer. Disable it before the WebView2 env is created.
    #[cfg(target_os = "windows")]
    std::env::set_var(
        "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
        "--disable-features=CalculateNativeWinOcclusion",
    );

    // Ensure native desktop icons are always restored and panic details are recorded
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        set_native_desktop_icons_visible(true);
        if let Some(dir) = default_diag_log_dir() {
            append_diag_log_to_dir(&dir, &format!("PANIC: {info}"));
        }
        default_hook(info);
    }));

    tauri::Builder::default()
        .register_asynchronous_uri_scheme_protocol(ICON_PROTOCOL_SCHEME, |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            let raw_uri_path = request.uri().path().to_string();
            tauri::async_runtime::spawn_blocking(move || {
                let build_resp = || -> tauri::http::Response<Vec<u8>> {
                    let raw_path = raw_uri_path.trim_start_matches('/');
                    if raw_path == WALLPAPER_PROTOCOL_PATH {
                        if let Some((bytes, mime)) = read_current_wallpaper_binary() {
                            return tauri::http::Response::builder()
                                .status(tauri::http::StatusCode::OK)
                                .header(tauri::http::header::CONTENT_TYPE, mime)
                                .header(
                                    tauri::http::header::CACHE_CONTROL,
                                    "private, max-age=31536000, immutable",
                                )
                                .header(tauri::http::header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                                .body(bytes)
                                .unwrap();
                        }
                        return tauri::http::Response::builder()
                            .status(tauri::http::StatusCode::NOT_FOUND)
                            .header(tauri::http::header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                            .body(Vec::new())
                            .unwrap();
                    }
                    let Some(file_name) = sanitize_icon_file_name(&raw_uri_path) else {
                        return tauri::http::Response::builder()
                            .status(tauri::http::StatusCode::BAD_REQUEST)
                            .header(tauri::http::header::CONTENT_TYPE, "text/plain")
                            .body(b"invalid icon key".to_vec())
                            .unwrap();
                    };

                    let Ok(cache_dir) = icon_cache_dir(&app) else {
                        return tauri::http::Response::builder()
                            .status(tauri::http::StatusCode::INTERNAL_SERVER_ERROR)
                            .body(Vec::new())
                            .unwrap();
                    };

                    // Fast path: serve binary PNG straight from local icon cache without touching locks
                    if let Some(bytes) =
                        read_or_rebuild_cached_icon_bytes(file_name, &cache_dir, None)
                    {
                        return tauri::http::Response::builder()
                            .status(tauri::http::StatusCode::OK)
                            .header(tauri::http::header::CONTENT_TYPE, "image/png")
                            .header(
                                tauri::http::header::CACHE_CONTROL,
                                "public, max-age=31536000, immutable",
                            )
                            .header(tauri::http::header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                            .body(bytes)
                            .unwrap();
                    }

                    // Self-heal fallback: locate the matching entry's path and re-extract on demand
                    let fallback_path = app.try_state::<Arc<AppRuntimeState>>().and_then(|rt| {
                        let cfg = rt.config.lock().unwrap_or_else(|e| e.into_inner());
                        let target_lower = file_name.to_ascii_lowercase();
                        cfg.folders
                            .iter()
                            .flat_map(|f| f.apps.iter())
                            .chain(cfg.desktop_apps.iter())
                            .find(|a| {
                                a.icon_data_url
                                    .as_deref()
                                    .and_then(extract_protocol_file_name)
                                    .map(|n| n.eq_ignore_ascii_case(&target_lower))
                                    .unwrap_or(false)
                                    || icon_file_name_for_target(&a.path)
                                        .eq_ignore_ascii_case(&target_lower)
                            })
                            .map(|a| a.path.clone())
                    });

                    if let Some(bytes) = read_or_rebuild_cached_icon_bytes(
                        file_name,
                        &cache_dir,
                        fallback_path.as_deref(),
                    ) {
                        return tauri::http::Response::builder()
                            .status(tauri::http::StatusCode::OK)
                            .header(tauri::http::header::CONTENT_TYPE, "image/png")
                            .header(
                                tauri::http::header::CACHE_CONTROL,
                                "public, max-age=31536000, immutable",
                            )
                            .header(tauri::http::header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                            .body(bytes)
                            .unwrap();
                    }

                    tauri::http::Response::builder()
                        .status(tauri::http::StatusCode::NOT_FOUND)
                        .header(tauri::http::header::ACCESS_CONTROL_ALLOW_ORIGIN, "*")
                        .body(Vec::new())
                        .unwrap()
                };
                responder.respond(build_resp());
            });
        })
        .setup(move |app| {
            let handle = app.handle().clone();
            let mut prior_native_visible = is_native_desktop_icons_visible();
            if let Some(prev_native_visible) = record_session_start(&handle, prior_native_visible) {
                append_diag_log(
                    &handle,
                    &format!(
                        "WARN: previous session ended uncleanly (prior_native_visible={prev_native_visible}); ensuring native desktop icons restored"
                    ),
                );
                prior_native_visible = prev_native_visible;
                if prev_native_visible {
                    set_native_desktop_icons_visible(true);
                }
            }

            let load_res = load_config_checked(&handle);
            let config_corrupted = load_res.status == ConfigLoadStatus::Corrupted;
            let mut initial_cfg = load_res.config;
            let recovered_from_backup = matches!(
                load_res.status,
                ConfigLoadStatus::RecoveredFromBackup(_)
            );
            // Auto-heal the primary layout file immediately after recovering from backup so
            // repeated restarts do not keep archiving the same corrupt primary file.
            let healed_primary = if recovered_from_backup {
                match save_config(&handle, &initial_cfg) {
                    Ok(()) => {
                        append_diag_log(&handle, "auto-healed primary deskcapsule_layout.json from backup");
                        true
                    }
                    Err(e) => {
                        append_diag_log(&handle, &format!("WARN: failed to self-heal primary config: {e}"));
                        false
                    }
                }
            } else {
                false
            };

            // Read-only reconciliation of already-completed historical pending-moves receipts
            if !config_corrupted {
                if let Ok(dir) = app_data_root(&handle) {
                    let pending_dir = dir.join("pending-moves");
                    let cleared = win32::desktop_scanner::safe_move::reconcile_completed_pending_moves(
                        &pending_dir,
                        &initial_cfg,
                    );
                    if cleared > 0 {
                        append_diag_log(
                            &handle,
                            &format!("cleared {cleared} already-completed pending-moves receipt(s)"),
                        );
                    }
                }
            }

            let pending = app_data_root(&handle)
                .ok()
                .map(|dir| dir.join("pending-moves"))
                .is_some_and(|p| {
                    p.exists()
                        && std::fs::read_dir(p)
                            .map(|mut it| it.next().is_some())
                            .unwrap_or(true)
                });
            let trusted_layout =
                (load_res.status == ConfigLoadStatus::Loaded || healed_primary) && !pending;
            if pending {
                append_diag_log(&handle, "Interrupted file operation: review pending-moves before orphan recovery");
            }
            #[cfg(windows)]
            if !config_corrupted {
                match win32::desktop_scanner::folder_attributes::recover_untracked(&initial_cfg) {
                    Ok(0) => (),
                    Ok(n) => append_diag_log(&handle, &format!("Recovered {n} untracked desktop folders")),
                    Err(e) => append_diag_log(&handle, &format!("Folder attribute recovery failed: {e}")),
                }
            }
            initial_cfg.autostart = is_autostart_enabled();

            let work_boot = get_work_area();
            append_diag_log(
                &handle,
                &format!(
                    "boot v{} status={:?} capsules={} work={}x{}@({},{})",
                    env!("CARGO_PKG_VERSION"),
                    load_res.status,
                    initial_cfg.folders.len(),
                    work_boot.width,
                    work_boot.height,
                    work_boot.left,
                    work_boot.top
                ),
            );

            // One-time transparent upgrade: externalize legacy inline base64 PNGs into
            // `icons/` served over `dcicon`, and migrate legacy vaulted desktop folders
            // back to their original Desktop path (cloaked in place via `HIDDEN | SYSTEM`)
            // so AI workspaces / IDE projects / links never break with "File not found"!
            if !config_corrupted {
                if let Ok(cache_dir) = icon_cache_dir(&handle) {
                    let migrated = migrate_config_icons_to_protocol(&mut initial_cfg, &cache_dir);
                    let migrated_folders = if !pending {
                        vault_dir(&handle)
                            .map(|v_dir| {
                                migrate_vaulted_desktop_folders_to_in_place(
                                    &mut initial_cfg,
                                    &v_dir,
                                    &cache_dir,
                                )
                            })
                            .unwrap_or(0)
                    } else {
                        0
                    };
                    let drop_unused_desktop =
                        !initial_cfg.hide_native_icons && !initial_cfg.desktop_apps.is_empty();
                    if drop_unused_desktop {
                        initial_cfg.desktop_apps.clear();
                    }
                    if migrated > 0 || migrated_folders > 0 || drop_unused_desktop {
                        let saved = save_config(&handle, &initial_cfg);
                        if let Err(error) = &saved {
                            append_diag_log(&handle, &format!("WARN: startup layout changes not saved: {error}"));
                        }
                        if saved.is_ok() && migrated > 0 {
                            append_diag_log(
                                &handle,
                                &format!("v0.2.0 icon-protocol migration: externalized {migrated} icons"),
                            );
                        }
                        if saved.is_ok() && migrated_folders > 0 {
                            append_diag_log(
                                &handle,
                                &format!(
                                    "in-place folder migration: restored {migrated_folders} vaulted desktop folder(s) to original Desktop path"
                                ),
                            );
                        }
                    }
                }
            }

            let boot_candidates=if trusted_layout {
                vault_dir(&handle).map(|v|win32::desktop_scanner::boot_orphans(&v,&initial_cfg)).unwrap_or_default()
            } else { Vec::new() };
            let hide_native = initial_cfg.hide_native_icons;

            let runtime = Arc::new(AppRuntimeState::new(initial_cfg));
            set_prior_native_icons_visible(prior_native_visible);
            runtime
                .prior_native_icons_visible
                .store(prior_native_visible, Ordering::Relaxed);
            runtime
                .config_corrupted
                .store(config_corrupted, Ordering::Relaxed);
            if launch_with_new_capsule {
                runtime.pending_new_capsule.store(true, Ordering::SeqCst);
            }
            app.manage(runtime.clone());

            if let Some(window) = app.get_webview_window("main") {
                #[cfg(target_os = "windows")]
                {
                    if let Ok(hwnd) = window.hwnd() {
                        let raw_hwnd = hwnd.0 as isize;
                        runtime.main_hwnd.store(raw_hwnd, Ordering::Relaxed);
                        let _ = mount_to_desktop_layer(raw_hwnd);
                        install_desktop_win_event_hooks(raw_hwnd);
                        // Required by WebView2 after reparenting/position changes so
                        // its input coordinate mapping stays correct, and auto-recover
                        // if the WebView2 renderer ever exits after long idle/GPU reset.
                        let recover_app = handle.clone();
                        let _ = window.with_webview(move |wv| unsafe {
                            let controller = wv.controller();
                            let _ = controller.NotifyParentWindowPositionChanged();
                            if let Ok(core) = controller.CoreWebView2() {
                                let app_pf = recover_app.clone();
                                let handler = webview2_com::ProcessFailedEventHandler::create(
                                    Box::new(move |sender, _args| {
                                        append_diag_log(
                                            &app_pf,
                                            "webview2 ProcessFailed: triggering auto-reload & remount",
                                        );
                                        if let Some(core_wv) = sender {
                                            let _ = core_wv.Reload();
                                        }
                                        let app_ref = app_pf.clone();
                                        let _ = app_pf.run_on_main_thread(move || {
                                            let _ = ensure_desktop_mount(raw_hwnd);
                                            refresh_hit_regions_for_occlusion(raw_hwnd);
                                            if let Some(w) = app_ref.get_webview_window("main") {
                                                let _ = w.with_webview(|wv2| {
                                                    let _ = wv2
                                                        .controller()
                                                        .NotifyParentWindowPositionChanged();
                                                });
                                            }
                                        });
                                        Ok(())
                                    }),
                                );
                                let mut token = 0i64;
                                let _ = core.add_ProcessFailed(&handler, &mut token);
                            }
                        });
                    }
                }
                #[cfg(not(target_os = "windows"))]
                let _ = window;
            }

            // Native desktop icons stay visible until React invokes `notify_frontend_ready`
            // after hydration succeeds, so a WebView2 initialization failure never hides them.
            tray::setup_tray(&handle, runtime.clone())?;
            spawn_desktop_watcher(handle.clone(), runtime.clone());
            spawn_background_monitors(handle.clone(), runtime.clone());
            #[cfg(windows)]
            health::start(handle.clone(), runtime.clone());

            // Defer non-rendering boot housekeeping (registry context-menu check, vault
            // orphan recovery, cold-boot Explorer grid readiness sync, collision guard, and
            // stale icon cache pruning) off the main thread for instant startup!
            {
                let boot_app = handle.clone();
                let boot_rt = runtime.clone();
                std::thread::spawn(move || {
                    if !hide_native && boot_rt.prior_native_icons_visible.load(Ordering::Relaxed) {
                        // Safety guard: never leave SysListView32 hidden after an earlier crash
                        // (while respecting users who intentionally hid native desktop icons).
                        set_native_desktop_icons_visible(true);
                    }
                    let _ = register_desktop_context_menu();
                    // Pre-warm Windows 11 PackagedCom modern context menu index (~15ms off UI thread)
                    warm_shell_command_index();

                    if !boot_rt.config_corrupted.load(Ordering::Acquire) {
                        if let Ok(v_dir) = vault_dir(&boot_app) {
                            if !boot_candidates.is_empty() {
                                if let Ok(_op_guard) = ActiveFileOpGuard::enter(&boot_rt) {
                                    recover_orphaned_vault_files(
                                        &v_dir,
                                        boot_candidates,
                                        &boot_rt.exiting,
                                    );
                                }
                            }
                            if !boot_rt.exiting.load(Ordering::Acquire)
                                && boot_rt.active_file_ops.load(Ordering::Acquire) == 0
                            {
                                let mut snap = boot_rt
                                    .config
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .clone();
                                let pruned = prune_dead_entries_in_config(&mut snap, &v_dir, false);
                                let _ = commit_pruned_items(&boot_app, &boot_rt, pruned);
                            }
                        }
                    } else {
                        append_diag_log(
                            &boot_app,
                            "safe-guard: skipped boot orphan recovery & pruning due to corrupted config",
                        );
                    }

                    // Cold-boot Explorer readiness loop: at Windows login, DeskCapsule can
                    // start before SysListView32 has finished loading and laying out icons.
                    // Wait until Explorer has populated the desktop grid (and let its initial
                    // layout settle for 1s) before running any collision eviction.
                    let mut metrics_ready = false;
                    for attempt in 0..60 {
                        let work = get_work_area();
                        let gm = get_desktop_grid_metrics(work.left, work.top);
                        if gm.occupied_cells.len() >= 2
                            || (!gm.occupied_cells.is_empty() && attempt >= 8)
                        {
                            if attempt > 0 {
                                let own = boot_rt.main_hwnd.load(Ordering::Relaxed);
                                let _ = boot_app.run_on_main_thread(move || {
                                    let _ = ensure_desktop_mount(own);
                                    refresh_hit_regions_for_occlusion(own);
                                });
                                let _ = boot_app.emit("work-area-changed", work);
                                let _ = boot_app.emit("native-grid-changed", gm);
                            }
                            metrics_ready = true;
                            break;
                        }
                        std::thread::sleep(std::time::Duration::from_millis(250));
                    }
                    if metrics_ready {
                        std::thread::sleep(std::time::Duration::from_millis(1000));
                        resolve_capsule_native_collisions(&boot_app, &boot_rt);
                    }

                    // Deferred stale icon cache pruning (runs 4s after boot so cold start stays instant;
                    // NEVER run while config_corrupted is active with an empty fallback config!)
                    std::thread::sleep(std::time::Duration::from_millis(4000));
                    if !boot_rt.config_corrupted.load(Ordering::Acquire)
                        && !boot_rt.exiting.load(Ordering::Acquire)
                    {
                        if let Ok(cache_dir) = icon_cache_dir(&boot_app) {
                            let snap = boot_rt
                                .config
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .clone();
                            let cleaned = prune_unused_icon_cache(&snap, &cache_dir);
                            if cleaned > 0 {
                                append_diag_log(
                                    &boot_app,
                                    &format!("pruned {cleaned} stale cached icon files"),
                                );
                            }
                        }
                    }
                });
            }
            if let Some(exit_ev) = create_graceful_exit_event() {
                let exit_app = handle.clone();
                let exit_rt = runtime.clone();
                std::thread::spawn(move || {
                    while wait_graceful_exit_event(exit_ev) {
                        append_diag_log(&exit_app, "received graceful-exit signal (installer/CLI)");
                        // Wait up to 15s for any active file transfer to finish cleanly.
                        // NEVER force-exit while an active file move/rename is still running!
                        let mut acquired = false;
                        for _ in 0..150 {
                            if exit_rt.try_begin_exit().is_ok() {
                                acquired = true;
                                break;
                            }
                            std::thread::sleep(std::time::Duration::from_millis(100));
                        }
                        if !acquired {
                            append_diag_log(
                                &exit_app,
                                "WARN: graceful-exit refused because file operations are still active after 15s",
                            );
                            continue;
                        }
                        drop(exit_rt.config.lock().unwrap_or_else(|e| e.into_inner()));
                        wait_for_pending_saves();
                        exit_app.exit(0);
                        break;
                    }
                });
            }
            if let Some(ev_handle) = create_new_capsule_event() {
                let signal_app = handle.clone();
                let signal_rt = runtime.clone();
                std::thread::spawn(move || {
                    while wait_new_capsule_event(ev_handle) {
                        set_webview_suspend_state(&signal_app, false);
                        focus_desktop_window(signal_rt.main_hwnd.load(Ordering::Relaxed));
                        let mut scale = 1.0_f64;
                        if let Some(w) = signal_app.get_webview_window("main") {
                            scale = w.scale_factor().unwrap_or(1.0).max(0.5);
                            let _ = w.set_focus();
                        }
                        let work = get_work_area();
                        let (sx, sy) = get_cursor_pos_screen();
                        let _ = signal_app.emit(
                            "desktop-new-capsule",
                            DesktopNewCapsulePayload {
                                x: (sx - work.left) as f64 / scale,
                                y: (sy - work.top) as f64 / scale,
                            },
                        );
                    }
                });
            }
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                // Keep the desktop capsule overlay alive against accidental Alt+F4 / WM_CLOSE;
                // intentional exits go through the system tray (`app.exit(0)`).
                api.prevent_close();
            }
            WindowEvent::DragDrop(drop_event) => {
                let scale = window.scale_factor().unwrap_or(1.0).max(0.5);
                match drop_event {
                    DragDropEvent::Enter { position, .. }
                    | DragDropEvent::Over { position } => {
                        let _ = window.emit(
                            "native-drag-over",
                            NativeDragOverPayload {
                                x: position.x / scale,
                                y: position.y / scale,
                            },
                        );
                    }
                    DragDropEvent::Leave => {
                        let _ = window.emit("native-drag-leave", ());
                    }
                    DragDropEvent::Drop { paths, position } => {
                        // Record genuine OS-dropped paths in `recent_native_drops` so
                        // `absorb_dropped_paths` only accepts authentic drag-and-drop paths.
                        let raw_paths: Vec<String> = paths
                            .iter()
                            .map(|p| p.to_string_lossy().to_string())
                            .collect();
                        if let Some(rt) = window.try_state::<Arc<AppRuntimeState>>() {
                            let now = std::time::Instant::now();
                            let mut drops = rt
                                .recent_native_drops
                                .lock()
                                .unwrap_or_else(|e| e.into_inner());
                            drops.retain(|(_, ts)| {
                                now.saturating_duration_since(*ts)
                                    < std::time::Duration::from_secs(NATIVE_DROP_TTL_SECS)
                            });
                            for p in &raw_paths {
                                drops.push((normalize_scope_path(p), now));
                            }
                        }
                        let _ = window.emit(
                            "native-drag-drop",
                            NativeDragDropPayload {
                                paths: raw_paths,
                                x: position.x / scale,
                                y: position.y / scale,
                            },
                        );
                    }
                    _ => {}
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            get_initial_payload,
            save_layout_config,
            tray::finish_exit,
            scan_desktop,
            launch_item,
            absorb_dropped_paths,
            focus_main_window,
            restore_item_to_desktop,
            show_item_context_menu,
            run_item_admin,
            open_item_file_location,
            open_item_properties,
            query_shell_commands,
            invoke_shell_command,
            clipboard_copy_or_cut_item,
            share_capsule_item,
            rename_capsule_item,
            recycle_capsule_item,
            open_app_data_dir,
            emergency_restore_native_desktop,
            prune_capsule_items,
            health::desktop_pulse,
            notify_frontend_ready,
            sync_hit_regions,
            toggle_native_icons,
            toggle_auto_suspend,
            toggle_autostart,
            get_wallpaper_info,
            get_work_area_rect,
            fetch_desktop_grid_metrics,
            swap_native_icon_cell,
        ])
        .build(tauri::generate_context!())
        .expect("error while building DeskCapsule")
        .run(|app_handle, event| match event {
            RunEvent::ExitRequested { api, code, .. } => {
                if code.is_none() {
                    api.prevent_exit();
                } else {
                    restore_visibility(app_handle);
                }
            }
            RunEvent::Exit => restore_visibility(app_handle),
            _ => {}
        });
}

#[cfg(test)]
mod exit_tests {
    use super::*;
    #[test]
    fn file_operations_and_exit_exclude_each_other() {
        let rt = Arc::new(AppRuntimeState::new(PersistedConfig::default()));
        let first = ActiveFileOpGuard::enter(&rt).unwrap();
        let second = ActiveFileOpGuard::enter(&rt).unwrap();
        assert!(rt.try_begin_exit().is_err());
        drop(first);
        assert!(rt.try_begin_exit().is_err());
        drop(second);
        rt.try_begin_exit().unwrap();
        assert!(ActiveFileOpGuard::enter(&rt).is_err());
        assert_eq!(rt.active_file_ops.load(Ordering::Acquire), 0);
        assert!(rt.try_begin_exit().is_err());
    }
}
