use crate::persistence::{append_diag_log, save_config, vault_dir, wait_for_pending_saves};
use crate::state::AppRuntimeState;
use crate::win32::desktop_layer::{
    focus_desktop_window, set_autostart, set_prior_native_icons_visible,
};
use crate::win32::desktop_scanner::{all_vault_dirs, launch_shell_item, restore_all_vaulted_items};
use crate::win32::hit_region::apply_hit_regions;
use crate::win32::native_icons::set_native_desktop_icons_visible;
use crate::win32::occlusion::set_webview_suspend_state;
use crate::win32::wallpaper::is_system_taskbar_light;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tauri::image::Image;
use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Emitter, Manager};

static EMERGENCY_DIALOG_OPEN: AtomicBool = AtomicBool::new(false);

fn tray_autostart_slot() -> &'static Mutex<Option<CheckMenuItem<tauri::Wry>>> {
    static SLOT: OnceLock<Mutex<Option<CheckMenuItem<tauri::Wry>>>> = OnceLock::new();
    SLOT.get_or_init(|| Mutex::new(None))
}

pub fn sync_tray_autostart_checked(enabled: bool) {
    if let Some(ref item) = *tray_autostart_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner())
    {
        let _ = item.set_checked(enabled);
    }
}

const TRAY_ICON_ID: &str = "deskcapsule-tray";
const TRAY_ICON_DARK_PNG: &[u8] = include_bytes!("../icons/tray-dark.png");
const TRAY_ICON_LIGHT_PNG: &[u8] = include_bytes!("../icons/tray-light.png");

fn load_monochrome_tray_icon(taskbar_is_light: bool) -> Result<Image<'static>, String> {
    let bytes = if taskbar_is_light {
        TRAY_ICON_LIGHT_PNG
    } else {
        TRAY_ICON_DARK_PNG
    };
    Image::from_bytes(bytes).map_err(|e| format!("Failed to decode monochrome tray icon: {e}"))
}

pub fn update_tray_icon_for_taskbar_theme(app: &AppHandle, taskbar_is_light: bool) {
    if let Some(tray) = app.tray_by_id(TRAY_ICON_ID) {
        if let Ok(icon) = load_monochrome_tray_icon(taskbar_is_light) {
            let _ = tray.set_icon(Some(icon));
        }
    }
}

#[cfg(target_os = "windows")]
fn show_restore_warning_dialog(title: &str, body: &str) -> bool {
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        MessageBoxW, IDYES, MB_ICONWARNING, MB_SETFOREGROUND, MB_YESNO,
    };

    let wide_title: Vec<u16> = OsStr::new(title)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let wide_body: Vec<u16> = OsStr::new(body)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    unsafe {
        MessageBoxW(
            HWND::default(),
            PCWSTR(wide_body.as_ptr()),
            PCWSTR(wide_title.as_ptr()),
            MB_ICONWARNING | MB_YESNO | MB_SETFOREGROUND,
        ) == IDYES
    }
}

#[cfg(not(target_os = "windows"))]
fn show_restore_warning_dialog(_title: &str, _body: &str) -> bool {
    false
}

pub fn setup_tray(app: &AppHandle, runtime: Arc<AppRuntimeState>) -> Result<(), String> {
    let autostart = {
        let cfg = runtime.config.lock().unwrap_or_else(|e| e.into_inner());
        cfg.autostart
    };

    let item_new = MenuItem::with_id(app, "new_capsule", "新建收纳盒", true, None::<&str>)
        .map_err(|e| format!("Tray item error: {e}"))?;
    let item_autostart = CheckMenuItem::with_id(
        app,
        "toggle_autostart",
        "开机自动启动",
        true,
        autostart,
        None::<&str>,
    )
    .map_err(|e| format!("Tray item error: {e}"))?;
    let item_restore_native = MenuItem::with_id(
        app,
        "restore_native_icons",
        "紧急恢复原生桌面图标显示",
        true,
        None::<&str>,
    )
    .map_err(|e| format!("Tray item error: {e}"))?;
    let item_quit = MenuItem::with_id(
        app,
        "quit",
        "安全退出 (保留盒内图标，下次启动继续生效)",
        true,
        None::<&str>,
    )
    .map_err(|e| format!("Tray item error: {e}"))?;
    let item_restore_quit = MenuItem::with_id(
        app,
        "restore_and_quit",
        "放回所有图标到桌面并退出",
        true,
        None::<&str>,
    )
    .map_err(|e| format!("Tray item error: {e}"))?;

    let emergency_exit = MenuItem::with_id(
        app,
        "emergency_exit",
        "界面无响应时退出…",
        true,
        None::<&str>,
    )
    .map_err(|e| e.to_string())?;
    let sep1 = PredefinedMenuItem::separator(app).map_err(|e| e.to_string())?;
    let sep2 = PredefinedMenuItem::separator(app).map_err(|e| e.to_string())?;

    let menu = Menu::with_items(
        app,
        &[
            &item_new,
            &item_autostart,
            &sep1,
            &item_restore_native,
            &emergency_exit,
            &sep2,
            &item_quit,
            &item_restore_quit,
        ],
    )
    .map_err(|e| format!("Tray menu build failed: {e}"))?;

    let icon = load_monochrome_tray_icon(is_system_taskbar_light()).or_else(|_| {
        app.default_window_icon()
            .cloned()
            .ok_or_else(|| "Missing default window icon".to_string())
    })?;

    let rt = runtime.clone();
    let autostart_item = item_autostart.clone();
    *tray_autostart_slot()
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = Some(item_autostart.clone());

    TrayIconBuilder::with_id(TRAY_ICON_ID)
        .icon(icon)
        .tooltip("DeskCapsule")
        .menu(&menu)
        .on_menu_event(move |app, event| {
            if rt.exiting.load(Ordering::Acquire) {
                return;
            }
            match event.id().as_ref() {
                "new_capsule" => {
                    set_webview_suspend_state(app, false);
                    focus_desktop_window(rt.main_hwnd.load(Ordering::Relaxed));
                    if let Some(w) = app.get_webview_window("main") {
                        let _ = w.set_focus();
                    }
                    let _ = app.emit("tray-new-capsule", ());
                }
                "toggle_autostart" => {
                    // Run registry & durable config write off the main UI thread so tray clicks
                    // never stall the Win32 message loop.
                    let app_bg = app.clone();
                    let rt_bg = rt.clone();
                    let item_bg = autostart_item.clone();
                    std::thread::spawn(move || {
                        if rt_bg.config_corrupted.load(Ordering::Acquire) {
                            let cur = rt_bg
                                .config
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .autostart;
                            let _ = item_bg.set_checked(cur);
                            let _ = app_bg.emit(
                                "layout-warning",
                                "配置保护模式中，暂时无法更改开机自启设置",
                            );
                            return;
                        }
                        let mut cfg_guard =
                            rt_bg.config.lock().unwrap_or_else(|e| e.into_inner());
                        let prev = cfg_guard.autostart;
                        let target = !prev;
                        let mut next_cfg = cfg_guard.clone();
                        next_cfg.autostart = target;
                        let final_val = match set_autostart(target) {
                            Ok(()) => {
                                if let Err(e) = save_config(&app_bg, &next_cfg) {
                                    let _ = set_autostart(prev);
                                    append_diag_log(
                                        &app_bg,
                                        &format!("WARN: tray toggle_autostart save failed: {e}"),
                                    );
                                    let _ = app_bg.emit(
                                        "layout-warning",
                                        format!("开机自启设置未保存：{e}"),
                                    );
                                    prev
                                } else {
                                    *cfg_guard = next_cfg;
                                    target
                                }
                            }
                            Err(e) => {
                                append_diag_log(
                                    &app_bg,
                                    &format!("WARN: tray set_autostart({target}) failed: {e}"),
                                );
                                let _ = app_bg
                                    .emit("layout-warning", format!("更改开机自启失败：{e}"));
                                prev
                            }
                        };
                        drop(cfg_guard);
                        let _ = item_bg.set_checked(final_val);
                        let _ = app_bg.emit("autostart-toggled", final_val);
                    });
                }
                "restore_native_icons" => {
                    // Restore native Explorer desktop icons AND immediately release Win32
                    // full-window hit region on the UI thread so desktop clicks work at once
                    // even when WebView2 is unresponsive or hung!
                    set_native_desktop_icons_visible(true);
                    rt.prior_native_icons_visible.store(true, Ordering::Relaxed);
                    set_prior_native_icons_visible(true);
                    rt.native_icons_hidden.store(false, Ordering::Relaxed);
                    rt.is_hybrid_passthrough.store(true, Ordering::Relaxed);
                    apply_hit_regions(rt.main_hwnd.load(Ordering::Relaxed), true, false, &[]);
                    let _ = app.emit("native-icons-toggled", false);

                    let app_bg = app.clone();
                    let rt_bg = rt.clone();
                    std::thread::spawn(move || {
                        let mut cfg_guard =
                            rt_bg.config.lock().unwrap_or_else(|e| e.into_inner());
                        cfg_guard.hide_native_icons = false;
                        if let Err(e) = save_config(&app_bg, &cfg_guard) {
                            append_diag_log(
                                &app_bg,
                                &format!("WARN: tray restore_native_icons save failed: {e}"),
                            );
                        }
                        drop(cfg_guard);
                        append_diag_log(
                            &app_bg,
                            "tray emergency action: restored native desktop icons & passthrough region",
                        );
                    });
                }
                "quit" | "restore_and_quit" => {
                    let restore = event.id().as_ref() == "restore_and_quit";
                    if rt.active_file_ops.load(Ordering::Acquire) > 0 {
                        let _ = app.emit("layout-warning", "正在处理文件，请稍候完成后再退出");
                        return;
                    }
                    if rt.config_corrupted.load(Ordering::Acquire) {
                        if !restore {
                            wait_for_pending_saves();
                            app.exit(0);
                        } else {
                            let _ = app.emit(
                                "layout-warning",
                                "配置损坏，已暂停自动恢复，请检查数据目录",
                            );
                        }
                        return;
                    }
                    set_webview_suspend_state(app, false);
                    let _ = app.emit("prepare-exit", restore);
                    // A slow or failed save must never cause a timed exit.
                }
                "emergency_exit" => {
                    if EMERGENCY_DIALOG_OPEN.swap(true, Ordering::AcqRel) {
                        return;
                    }
                    let app_bg = app.clone();
                    let rt_bg = rt.clone();
                    std::thread::spawn(move || {
                        struct DialogGuard;
                        impl Drop for DialogGuard {
                            fn drop(&mut self) {
                                EMERGENCY_DIALOG_OPEN.store(false, Ordering::Release);
                            }
                        }
                        let _g = DialogGuard;
                        if show_restore_warning_dialog(
                            "DeskCapsule 应急退出",
                            "仅在界面无响应时使用。未保存的布局可能丢失。确定退出吗？",
                        ) {
                            match rt_bg.try_begin_exit() {
                                Ok(()) => {
                                    append_diag_log(&app_bg, "User confirmed emergency exit");
                                    drop(rt_bg
                                        .config
                                        .lock()
                                        .unwrap_or_else(|e| e.into_inner()));
                                    wait_for_pending_saves();
                                    app_bg.exit(0);
                                }
                                Err(msg) => {
                                    let _ = app_bg.emit("layout-warning", msg);
                                }
                            }
                        }
                    });
                }
                _ => {}
            }
        })
        .build(app)
        .map_err(|e| format!("TrayIconBuilder failed: {e}"))?;

    Ok(())
}

/// The webview calls this only after all file tasks and the final save have completed.
#[tauri::command]
pub async fn finish_exit(
    app: AppHandle,
    runtime: tauri::State<'_, Arc<AppRuntimeState>>,
    restore: bool,
) -> Result<Option<crate::state::PersistedConfig>, String> {
    let rt = runtime.inner().clone();
    if restore && rt.config_corrupted.load(Ordering::Acquire) {
        return Err("配置保护模式中".into());
    }
    rt.try_begin_exit()?;
    if !restore {
        // Drain any in-flight config writes before tearing down the process.
        let rt_drain = rt.clone();
        let _ = tauri::async_runtime::spawn_blocking(move || {
            drop(rt_drain.config.lock().unwrap_or_else(|e| e.into_inner()));
            wait_for_pending_saves();
        })
        .await;
        app.exit(0);
        return Ok(None);
    }
    let rt_clone = rt.clone();
    let result = tauri::async_runtime::spawn_blocking(move || {
        let app_handle = app;
        let mut cfg = rt_clone
            .config
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let report = restore_all_vaulted_items(&mut cfg);
        #[cfg(windows)]
        let untracked_err =
            crate::win32::desktop_scanner::folder_attributes::recover_untracked(&cfg).err();
        #[cfg(not(windows))]
        let untracked_err: Option<String> = None;
        let save_err = save_config(&app_handle, &cfg).err();
        *rt_clone.config.lock().unwrap_or_else(|e| e.into_inner()) = cfg.clone();
        if !report.failed.is_empty() || save_err.is_some() || untracked_err.is_some() {
            for (name, reason) in &report.failed {
                append_diag_log(&app_handle, &format!("Restore failed for {name}: {reason}"));
            }
            if let Some(ref ue) = untracked_err {
                append_diag_log(&app_handle, &format!("Untracked folder recovery failed: {ue}"));
            }
            let mut lines = Vec::new();
            lines.push(format!(
                "已成功放回 {} 项，另有 {} 项未能放回（可能正被其他程序占用）：",
                report.restored,
                report.failed.len()
            ));
            for (name, reason) in report.failed.iter().take(8) {
                lines.push(format!("• {name}：{reason}"));
            }
            if report.failed.len() > 8 {
                lines.push(format!("… 其余 {} 项请查看日志", report.failed.len() - 8));
            }
            if let Some(ref ue) = untracked_err {
                lines.push(format!("原位文件夹恢复异常：{ue}"));
            }
            if let Some(ref se) = save_err {
                lines.push(format!("配置保存异常：{se}"));
            }
            lines.push(String::new());
            lines.push("为保护你的文件安全，DeskCapsule 将保持运行并保留未归还记录。".to_string());
            lines.push("是否立即打开托管目录检查这些文件？".to_string());

            let msg = lines.join("\n");
            append_diag_log(
                &app_handle,
                &format!(
                    "WARN: restore_and_quit aborted exit (restored={}, failed={}, save_err={:?}, untracked_err={:?})",
                    report.restored,
                    report.failed.len(),
                    save_err,
                    untracked_err
                ),
            );

            if show_restore_warning_dialog("DeskCapsule — 部分文件未能放回桌面", &msg) {
                if let Ok(v_dir) = vault_dir(&app_handle) {
                    for dir in all_vault_dirs(&v_dir) {
                        if dir.exists() {
                            let _ = launch_shell_item(&dir.to_string_lossy());
                        }
                    }
                }
            }

            return Some(cfg);
        }
        // User explicitly restored everything back to Desktop: ensure native icons stay visible on exit
        rt_clone
            .prior_native_icons_visible
            .store(true, Ordering::Relaxed);
        set_prior_native_icons_visible(true);
        set_native_desktop_icons_visible(true);
        wait_for_pending_saves();
        app_handle.exit(0);
        None
    })
    .await
    .map_err(|e| e.to_string());
    if !matches!(result, Ok(None)) {
        rt.exiting.store(false, Ordering::Release);
    }
    result
}
