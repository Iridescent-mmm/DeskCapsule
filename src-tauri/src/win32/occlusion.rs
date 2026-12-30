use crate::persistence::append_diag_log;
use crate::state::AppRuntimeState;
use crate::win32::desktop_layer::{
    ensure_desktop_mount, get_progman_hwnd, get_window_dpi, get_work_area, needs_desktop_remount,
    take_desktop_switched, take_power_resumed,
};
use crate::win32::desktop_watcher::{
    prune_missing_capsule_items, resolve_capsule_native_collisions,
};
use crate::win32::hit_region::{
    needs_occlusion_refresh, refresh_hit_regions_for_occlusion,
};
#[cfg(windows)]
use crate::win32::hit_region::rebuild as rebuild_hit_regions;
use crate::win32::native_icons::{get_desktop_grid_metrics, set_native_desktop_icons_visible};
use crate::win32::wallpaper::{
    get_wallpaper_fingerprint, is_system_taskbar_light, read_current_wallpaper,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager};

static WAKE_PENDING: AtomicBool = AtomicBool::new(false);
static WAKE_FORCE: AtomicBool = AtomicBool::new(false);

fn wake_signal() -> &'static (Mutex<bool>, Condvar) {
    static SIG: OnceLock<(Mutex<bool>, Condvar)> = OnceLock::new();
    SIG.get_or_init(|| (Mutex::new(false), Condvar::new()))
}

/// Immediately wakes the occlusion monitor thread (0ms latency instead of waiting for
/// the 150ms sleep timer) when `Win+D` or window minimize begins, so a long-suspended
/// WebView2 restores normal memory mode *during* the DWM minimize animation rather than
/// visibly repainting after the desktop is already exposed.
/// Pass `force = true` when minimize/Show-Desktop has started before `IsIconic` flips.
pub fn notify_desktop_visible_wake(force: bool) {
    if force {
        WAKE_FORCE.store(true, Ordering::Release);
    }
    WAKE_PENDING.store(true, Ordering::SeqCst);
    let (lock, cvar) = wake_signal();
    let mut pending = lock.lock().unwrap_or_else(|e| e.into_inner());
    *pending = true;
    cvar.notify_one();
}

fn wait_suspended_slice(dur: Duration) {
    let (lock, cvar) = wake_signal();
    let mut pending = lock.lock().unwrap_or_else(|e| e.into_inner());
    if *pending || WAKE_PENDING.swap(false, Ordering::SeqCst) {
        *pending = false;
        return;
    }
    let (mut guard, _) = cvar
        .wait_timeout(pending, dur)
        .unwrap_or_else(|e| e.into_inner());
    *guard = false;
    WAKE_PENDING.store(false, Ordering::SeqCst);
}

#[cfg(target_os = "windows")]
pub(crate) fn is_desktop_occluded_by_foreground(own_hwnd: isize) -> bool {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::Graphics::Dwm::{
        DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
    };
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTOPRIMARY,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        GetClassNameW, GetForegroundWindow, GetLayeredWindowAttributes, GetWindowLongPtrW,
        GetWindowRect, IsIconic, IsWindowVisible, GWL_EXSTYLE, LAYERED_WINDOW_ATTRIBUTES_FLAGS,
        LWA_ALPHA, LWA_COLORKEY, WS_EX_LAYERED, WS_EX_TRANSPARENT,
    };

    unsafe {
        let fg = GetForegroundWindow();
        if fg.0.is_null() || fg.0 as isize == own_hwnd {
            return false;
        }
        if !IsWindowVisible(fg).as_bool() || IsIconic(fg).as_bool() {
            return false;
        }
        let ex = GetWindowLongPtrW(fg, GWL_EXSTYLE) as u32;
        if (ex & WS_EX_TRANSPARENT.0) != 0 {
            return false;
        }
        if (ex & WS_EX_LAYERED.0) != 0 {
            let mut alpha: u8 = 255;
            let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
            match GetLayeredWindowAttributes(fg, None, Some(&mut alpha), Some(&mut flags)) {
                Ok(()) => {
                    if (flags.0 & LWA_COLORKEY.0) != 0
                        || ((flags.0 & LWA_ALPHA.0) != 0 && alpha < 240)
                    {
                        return false;
                    }
                }
                Err(_) => return false,
            }
        }
        let mut cloaked: u32 = 0;
        if DwmGetWindowAttribute(
            fg,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut _,
            std::mem::size_of::<u32>() as u32,
        )
        .is_ok()
            && cloaked != 0
        {
            return false;
        }

        let mut class_buf = [0u16; 64];
        let len = GetClassNameW(fg, &mut class_buf) as usize;
        let class_name = String::from_utf16_lossy(&class_buf[..len]);
        if matches!(
            class_name.as_str(),
            "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd" | "NotifyIconOverflowWindow"
        ) {
            return false;
        }

        let mut fg_rect = RECT::default();
        let got_rect = DwmGetWindowAttribute(
            fg,
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut fg_rect as *mut RECT as *mut _,
            std::mem::size_of::<RECT>() as u32,
        )
        .is_ok()
            || GetWindowRect(fg, &mut fg_rect).is_ok();
        if !got_rect {
            return false;
        }

        // Measure coverage against the monitor hosting DeskCapsule itself, so a
        // fullscreen/maximized app on a secondary monitor never suspends primary capsules.
        let target_hwnd = if own_hwnd != 0 {
            windows::Win32::Foundation::HWND(own_hwnd as *mut _)
        } else {
            fg
        };
        let hmon = MonitorFromWindow(target_hwnd, MONITOR_DEFAULTTOPRIMARY);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return false;
        }

        let work = mi.rcWork;
        let work_area = ((work.right - work.left).max(1) as i64) * ((work.bottom - work.top).max(1) as i64);

        let ix_left = fg_rect.left.max(work.left);
        let ix_top = fg_rect.top.max(work.top);
        let ix_right = fg_rect.right.min(work.right);
        let ix_bottom = fg_rect.bottom.min(work.bottom);

        if ix_right <= ix_left || ix_bottom <= ix_top {
            return false;
        }

        let cover_area = ((ix_right - ix_left) as i64) * ((ix_bottom - ix_top) as i64);
        // Considered occluded if foreground window covers >= 94% of the desktop work area
        (cover_area * 100) >= (work_area * 94)
    }
}

#[cfg(not(target_os = "windows"))]
fn is_desktop_occluded_by_foreground(_own_hwnd: isize) -> bool {
    false
}

#[cfg(target_os = "windows")]
pub fn set_webview_suspend_state(app: &AppHandle, suspend: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        ICoreWebView2_19, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW,
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL,
    };
    use windows_core::Interface;

    let app_clone = app.clone();
    let _ = app.run_on_main_thread(move || {
        if let Some(win) = app_clone.get_webview_window("main") {
            let _ = win.with_webview(move |wv| unsafe {
                let controller = wv.controller();
                if let Ok(core) = controller.CoreWebView2() {
                    if let Ok(core19) = core.cast::<ICoreWebView2_19>() {
                        let level = if suspend {
                            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                        } else {
                            COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                        };
                        let _ = core19.SetMemoryUsageTargetLevel(level);
                    }
                }
            });
        }
    });
}

#[cfg(not(target_os = "windows"))]
pub fn set_webview_suspend_state(_app: &AppHandle, _suspend: bool) {}

pub fn spawn_background_monitors(app: AppHandle, runtime: Arc<AppRuntimeState>) {
    std::thread::spawn(move || {
        let mut last_wallpaper = get_wallpaper_fingerprint();
        let mut last_taskbar_light = is_system_taskbar_light();
        let mut last_work_area = get_work_area();
        let mut last_monitor_rect = crate::win32::desktop_layer::get_primary_monitor_rect();
        let mut last_progman = get_progman_hwnd();
        let mut last_dpi = get_window_dpi(runtime.main_hwnd.load(Ordering::Relaxed));
        let mut occluded_streak = 0u32;
        let mut tick = 0u32;

        loop {
            if runtime.exiting.load(Ordering::Acquire) {
                break;
            }
            // While suspended behind a fullscreen app, wait on the wake condvar (up to 150ms)
            // so `Win+D` / minimize wakes WebView2 in <1ms instead of 150ms after desktop reveal.
            if runtime.is_suspended.load(Ordering::Relaxed) {
                wait_suspended_slice(Duration::from_millis(150));
            } else {
                std::thread::sleep(Duration::from_millis(400));
            }
            if runtime.exiting.load(Ordering::Acquire) {
                break;
            }
            tick = tick.wrapping_add(1);

            // Fast wake-up path while suspended: restore normal memory mode without forcing
            // a DirectComposition surface reset or redundant SetWindowRgn redraw flash.
            let force_wake = WAKE_FORCE.swap(false, Ordering::AcqRel);
            if runtime.is_suspended.load(Ordering::Relaxed) {
                let own_hwnd = runtime.main_hwnd.load(Ordering::Relaxed);
                if force_wake
                    || !runtime.auto_suspend_enabled.load(Ordering::Relaxed)
                    || !is_desktop_occluded_by_foreground(own_hwnd)
                {
                    occluded_streak = 0;
                    if runtime.is_suspended.swap(false, Ordering::Relaxed) {
                        set_webview_suspend_state(&app, false);
                        let _ = app.emit("suspend-state-changed", false);
                        let _ = app.run_on_main_thread(move || {
                            if needs_desktop_remount(own_hwnd) {
                                let _ = ensure_desktop_mount(own_hwnd);
                            }
                            refresh_hit_regions_for_occlusion(own_hwnd);
                        });
                        let _ = prune_missing_capsule_items(&app, &runtime);
                    }
                }
            }

            // 0. Instant recovery after system sleep / hibernation resume
            let own = runtime.main_hwnd.load(Ordering::Relaxed);
            if take_power_resumed() {
                append_diag_log(&app, "power-resume: refreshing desktop mount, hit regions & WebView2");
                if runtime.is_suspended.swap(false, Ordering::Relaxed) {
                    let _ = app.emit("suspend-state-changed", false);
                }
                set_webview_suspend_state(&app, false);
                let app_wake = app.clone();
                let _ = app.run_on_main_thread(move || {
                    let _ = ensure_desktop_mount(own);
                    #[cfg(windows)]
                    rebuild_hit_regions(own);
                    #[cfg(not(windows))]
                    refresh_hit_regions_for_occlusion(own);
                    if let Some(win) = app_wake.get_webview_window("main") {
                        let _ = win.with_webview(|wv| unsafe {
                            let _ = wv.controller().NotifyParentWindowPositionChanged();
                        });
                    }
                });
                let cur_work = get_work_area();
                last_work_area = cur_work.clone();
                last_monitor_rect = crate::win32::desktop_layer::get_primary_monitor_rect();
                last_wallpaper = get_wallpaper_fingerprint();
                last_progman = get_progman_hwnd();
                last_dpi = get_window_dpi(own);
                let _ = app.emit("work-area-changed", cur_work.clone());
                let _ = app.emit("wallpaper-changed", read_current_wallpaper());
                let gm = get_desktop_grid_metrics(cur_work.left, cur_work.top);
                let _ = app.emit("native-grid-changed", gm);
            }

            // While suspended behind a fullscreen/maximized window, stay genuinely idle
            // (only fast-wake & power-resume checks run above) so we never burn CPU/disk
            // parsing `.lnk` targets or polling registry every 150-300ms during games/videos.
            if runtime.is_suspended.load(Ordering::Relaxed) {
                continue;
            }

            // A secure desktop switch (including lock/unlock) may leave WebView2
            // without a pointerup. Consume the flag only once the WebView is awake.
            if take_desktop_switched() {
                let _ = app.emit("desktop-input-reset", ());
                #[cfg(windows)]
                let _ = app.run_on_main_thread(move || rebuild_hit_regions(own));
            }

            // 0.1 Desktop-layer Z-order & occlusion-clip watchdog (400ms fallback
            // complementing the real-time <1ms SetWinEventHook on the UI thread)
            if needs_desktop_remount(own) {
                let app_clone = app.clone();
                let _ = app.run_on_main_thread(move || {
                    let changed = ensure_desktop_mount(own);
                    #[cfg(windows)]
                    if changed {
                        rebuild_hit_regions(own);
                    } else {
                        refresh_hit_regions_for_occlusion(own);
                    }
                    #[cfg(not(windows))]
                    refresh_hit_regions_for_occlusion(own);
                    if changed {
                        if let Some(win) = app_clone.get_webview_window("main") {
                            let _ = win.with_webview(|wv| unsafe {
                                let _ = wv.controller().NotifyParentWindowPositionChanged();
                            });
                        }
                    }
                });
            } else if needs_occlusion_refresh(own) {
                let _ = app.run_on_main_thread(move || {
                    refresh_hit_regions_for_occlusion(own);
                });
            }

            if !tick.is_multiple_of(2) {
                continue;
            }

            // 0a. Self-heal on display/DPI/taskbar work-area change or Explorer restart
            let cur_work = get_work_area();
            let cur_progman = get_progman_hwnd();
            let cur_dpi = get_window_dpi(own);
            if cur_work != last_work_area
                || (cur_progman != 0 && cur_progman != last_progman)
                || (own != 0 && cur_dpi != last_dpi)
            {
                if cur_progman != 0 && cur_progman != last_progman {
                    append_diag_log(
                        &app,
                        &format!("explorer-restart detected: progman {last_progman} -> {cur_progman}"),
                    );
                    if !runtime.exiting.load(Ordering::Acquire)
                        && runtime.native_icons_hidden.load(Ordering::Relaxed)
                    {
                        let _ = set_native_desktop_icons_visible(false);
                    }
                }
                last_work_area = cur_work.clone();
                last_progman = cur_progman;
                last_dpi = cur_dpi;
                let app_heal = app.clone();
                let _ = app.run_on_main_thread(move || {
                    let _ = ensure_desktop_mount(own);
                    #[cfg(windows)]
                    rebuild_hit_regions(own);
                    #[cfg(not(windows))]
                    refresh_hit_regions_for_occlusion(own);
                    if let Some(win) = app_heal.get_webview_window("main") {
                        let _ = win.with_webview(|wv| unsafe {
                            let _ = wv.controller().NotifyParentWindowPositionChanged();
                        });
                    }
                });
                let _ = app.emit("work-area-changed", cur_work.clone());
                let cur_monitor = crate::win32::desktop_layer::get_primary_monitor_rect();
                let cur_wp = get_wallpaper_fingerprint();
                if cur_monitor != last_monitor_rect || cur_wp != last_wallpaper {
                    last_monitor_rect = cur_monitor;
                    last_wallpaper = cur_wp;
                    let _ = app.emit("wallpaper-changed", read_current_wallpaper());
                }
                let gm = get_desktop_grid_metrics(cur_work.left, cur_work.top);
                let _ = app.emit("native-grid-changed", gm);
            }

            // 0b. Periodic guard (~12s) to nudge any native desktop icon that landed behind a
            // capsule (real-time additions are already handled in <0.6s by `desktop_watcher`).
            if tick.is_multiple_of(30) && !runtime.is_suspended.load(Ordering::Relaxed) {
                resolve_capsule_native_collisions(&app, &runtime);
            }

            // 0c. Periodic fallback (~15s while awake on desktop) to prune uninstalled targets;
            // real-time file/folder deletions are already caught in <0.6s by `desktop_watcher`.
            if tick.is_multiple_of(38) {
                let _ = prune_missing_capsule_items(&app, &runtime);
            }

            // 1. Check wallpaper & taskbar theme changes (~800ms); skip heavy image read/decode in hybrid mode
            let current_taskbar_light = is_system_taskbar_light();
            if current_taskbar_light != last_taskbar_light {
                last_taskbar_light = current_taskbar_light;
                crate::tray::update_tray_icon_for_taskbar_theme(&app, current_taskbar_light);
            }
            let current_wp = get_wallpaper_fingerprint();
            if current_wp != last_wallpaper {
                last_wallpaper = current_wp;
                let info = read_current_wallpaper();
                let _ = app.emit("wallpaper-changed", info);
            }

            // 2. Check fullscreen/maximized occlusion auto-suspend (60s hysteresis: keeps GPU
            // tiles warm across normal IDE/browser <-> desktop switches with zero flicker,
            // while still lowering memory during long fullscreen games or video playback).
            let auto_enabled = runtime.auto_suspend_enabled.load(Ordering::Relaxed);
            let own_hwnd = runtime.main_hwnd.load(Ordering::Relaxed);

            if !auto_enabled {
                if runtime.is_suspended.swap(false, Ordering::Relaxed) {
                    set_webview_suspend_state(&app, false);
                    let _ = app.emit("suspend-state-changed", false);
                }
                occluded_streak = 0;
                continue;
            }

            let occluded = is_desktop_occluded_by_foreground(own_hwnd);
            if occluded {
                occluded_streak = occluded_streak.saturating_add(1);
                if occluded_streak >= 75 && !runtime.is_suspended.swap(true, Ordering::Relaxed) {
                    let _ = app.emit("suspend-state-changed", true);
                    set_webview_suspend_state(&app, true);
                }
            } else {
                occluded_streak = 0;
                if runtime.is_suspended.swap(false, Ordering::Relaxed) {
                    set_webview_suspend_state(&app, false);
                    let _ = app.emit("suspend-state-changed", false);
                    let _ = prune_missing_capsule_items(&app, &runtime);
                }
            }
        }
    });
}
