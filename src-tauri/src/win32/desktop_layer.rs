use crate::state::WorkAreaRect;

#[cfg(target_os = "windows")]
mod imp {
    use super::WorkAreaRect;
    use crate::win32::hit_region::{
        is_tracked_window, is_window_in_movesize, notify_window_appearing,
        notify_window_minimizing, notify_window_movesize, on_occlusion_settle_timer,
        rebuild as rebuild_hit_regions, refresh_hit_regions_for_occlusion, touch_window_movesize,
        OCCLUSION_SETTLE_TIMER_ID,
    };
    use crate::win32::native_icons::set_native_desktop_icons_visible;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    use windows::core::{w, PCWSTR};
    use windows::Win32::Foundation::{
        CloseHandle, GetLastError, BOOL, ERROR_ALREADY_EXISTS, HANDLE, HWND, LPARAM, LRESULT,
        POINT, RECT, WAIT_OBJECT_0, WPARAM,
    };
    use windows::Win32::Graphics::Dwm::{
        DwmGetWindowAttribute, DWMWA_CLOAKED, DWMWA_EXTENDED_FRAME_BOUNDS,
        DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND, DWMWCP_ROUND, DWMWCP_ROUNDSMALL,
        DWM_WINDOW_CORNER_PREFERENCE,
    };
    use windows::Win32::Graphics::Gdi::{
        GetMonitorInfoW, InvalidateRect, MonitorFromPoint, RedrawWindow, MONITORINFO,
        MONITOR_DEFAULTTOPRIMARY, RDW_ALLCHILDREN, RDW_INVALIDATE, RDW_NOERASE,
    };
    use windows::Win32::System::Registry::{
        RegCloseKey, RegCreateKeyExW, RegDeleteTreeW, RegDeleteValueW, RegOpenKeyExW,
        RegQueryValueExW, RegSetValueExW, HKEY_CURRENT_USER, KEY_READ, KEY_WRITE,
        REG_OPTION_NON_VOLATILE, REG_SZ,
    };
    use windows::Win32::System::Threading::{
        CreateEventW, CreateMutexW, OpenEventW, SetEvent, WaitForSingleObject, EVENT_MODIFY_STATE,
        INFINITE,
    };
    use windows::Win32::UI::Accessibility::{SetWinEventHook, UnhookWinEvent, HWINEVENTHOOK};
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, FindWindowExW, FindWindowW, GetAncestor, GetClassNameW, GetCursorPos,
        GetLayeredWindowAttributes, GetTopWindow, GetWindow, GetWindowLongPtrW, GetWindowRect,
        GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, IsZoomed, KillTimer,
        RegisterWindowMessageW, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowPos,
        ShowWindow, SystemParametersInfoW, ANIMATIONINFO, CHILDID_SELF, EVENT_OBJECT_CLOAKED,
        EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_SHOW,
        EVENT_OBJECT_UNCLOAKED, EVENT_SYSTEM_DESKTOPSWITCH, EVENT_SYSTEM_FOREGROUND,
        EVENT_SYSTEM_MINIMIZEEND, EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MOVESIZEEND,
        EVENT_SYSTEM_MOVESIZESTART, GA_ROOT, GWL_EXSTYLE, GWL_STYLE, GW_HWNDNEXT, HWND_BOTTOM,
        HWND_NOTOPMOST, HWND_TOP, HWND_TOPMOST, LAYERED_WINDOW_ATTRIBUTES_FLAGS, LWA_ALPHA,
        LWA_COLORKEY, OBJID_WINDOW, SET_WINDOW_POS_FLAGS, SPI_GETANIMATION, SPI_GETWORKAREA,
        SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOREDRAW, SWP_NOSENDCHANGING,
        SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_SHOWNOACTIVATE,
        SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, WINDOWPOS, WINEVENT_OUTOFCONTEXT,
        WINEVENT_SKIPOWNPROCESS, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_ENDSESSION, WM_NCACTIVATE,
        WM_NCCALCSIZE, WM_NCDESTROY, WM_NCPAINT, WM_POWERBROADCAST, WM_QUERYENDSESSION, WM_TIMER,
        WM_WINDOWPOSCHANGING, WS_BORDER, WS_CAPTION, WS_EX_APPWINDOW, WS_EX_LAYERED,
        WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_MAXIMIZEBOX, WS_MINIMIZEBOX,
        WS_POPUP, WS_SYSMENU, WS_THICKFRAME,
    };

    const SUBCLASS_ID: usize = 0x4443_5A31;
    const ZORDER_FOLLOWUP_TIMER_ID: usize = 0x4443_5A32;
    const PBT_APMRESUMESUSPEND: usize = 0x0007;
    const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub fn get_primary_monitor_rect() -> WorkAreaRect {
        unsafe {
            let hmon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
            let mut mi = MONITORINFO {
                cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                let r = mi.rcMonitor;
                let width = (r.right - r.left).max(800);
                let height = (r.bottom - r.top).max(600);
                return WorkAreaRect {
                    left: r.left,
                    top: r.top,
                    width,
                    height,
                };
            }
        }
        get_work_area()
    }

    pub fn get_work_area() -> WorkAreaRect {
        let mut rect = RECT::default();
        unsafe {
            let _ = SystemParametersInfoW(
                SPI_GETWORKAREA,
                0,
                Some(&mut rect as *mut RECT as *mut _),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            );
        }
        let width = (rect.right - rect.left).max(800);
        let height = (rect.bottom - rect.top).max(600);
        WorkAreaRect {
            left: rect.left,
            top: rect.top,
            width,
            height,
        }
    }

    struct EnumSearchState {
        workerw: HWND,
        defview_parent: HWND,
        progman_pid: u32,
    }

    unsafe extern "system" fn enum_find_workerw(hwnd: HWND, lparam: LPARAM) -> BOOL {
        let state = &mut *(lparam.0 as *mut EnumSearchState);
        // CRITICAL: Only match genuine Windows desktop host windows ("Progman" / "WorkerW"
        // belonging to the desktop explorer.exe process). Common File Open/Save dialogs
        // (`#32770`) and Explorer folder windows also create `SHELLDLL_DefView` children;
        // matching them mistakes a foreground dialog for the desktop floor, causing
        // DeskCapsule to jump above maximized apps.
        let cls = get_class_name_str(hwnd);
        if cls != "Progman" && cls != "WorkerW" {
            return BOOL(1);
        }
        if state.progman_pid != 0 {
            let mut pid: u32 = 0;
            GetWindowThreadProcessId(hwnd, Some(&mut pid as *mut _));
            if pid != state.progman_pid {
                return BOOL(1);
            }
        }
        if let Ok(def_view) = FindWindowExW(
            hwnd,
            HWND::default(),
            w!("SHELLDLL_DefView"),
            PCWSTR::null(),
        ) {
            if !def_view.0.is_null() {
                state.defview_parent = hwnd;
                if let Ok(next_worker) =
                    FindWindowExW(HWND::default(), hwnd, w!("WorkerW"), PCWSTR::null())
                {
                    if !next_worker.0.is_null() {
                        state.workerw = next_worker;
                    }
                }
                return BOOL(0);
            }
        }
        BOOL(1)
    }

    /// Finds the desktop host window (`Progman` or the `WorkerW` currently hosting
    /// `SHELLDLL_DefView`) and its `SHELLDLL_DefView` child **without** sending the
    /// undocumented `0x052C` message. Repeatedly sending `0x052C` causes Windows Explorer
    /// to recreate/shuffle `WorkerW` windows and invalidate the desktop anchor.
    pub fn find_desktop_host() -> Option<(HWND, HWND)> {
        unsafe {
            let progman = FindWindowW(w!("Progman"), PCWSTR::null()).ok()?;
            if progman.0.is_null() {
                return None;
            }

            // Fast path: SHELLDLL_DefView is directly under Progman (default on Windows 11).
            if let Ok(defview) = FindWindowExW(
                progman,
                HWND::default(),
                w!("SHELLDLL_DefView"),
                PCWSTR::null(),
            ) {
                if !defview.0.is_null() {
                    return Some((progman, defview));
                }
            }

            // Fallback: SHELLDLL_DefView was moved under a WorkerW (e.g. by a live wallpaper app).
            let mut progman_pid: u32 = 0;
            GetWindowThreadProcessId(progman, Some(&mut progman_pid as *mut _));
            let mut search = EnumSearchState {
                workerw: HWND::default(),
                defview_parent: HWND::default(),
                progman_pid,
            };
            let _ = EnumWindows(
                Some(enum_find_workerw),
                LPARAM(&mut search as *mut _ as isize),
            );

            if !search.defview_parent.0.is_null() {
                let defview = FindWindowExW(
                    search.defview_parent,
                    HWND::default(),
                    w!("SHELLDLL_DefView"),
                    PCWSTR::null(),
                )
                .unwrap_or_default();
                return Some((search.defview_parent, defview));
            }

            Some((progman, HWND::default()))
        }
    }

    unsafe fn find_desktop_floor_fast() -> (HWND, HWND) {
        let progman = FindWindowW(w!("Progman"), PCWSTR::null()).unwrap_or_default();
        if !progman.0.is_null() {
            if let Ok(defview) = FindWindowExW(
                progman,
                HWND::default(),
                w!("SHELLDLL_DefView"),
                PCWSTR::null(),
            ) {
                if !defview.0.is_null() {
                    return (progman, progman);
                }
            }
        }
        let mut progman_pid: u32 = 0;
        if !progman.0.is_null() {
            GetWindowThreadProcessId(progman, Some(&mut progman_pid as *mut _));
        }
        let mut search = EnumSearchState {
            workerw: HWND::default(),
            defview_parent: HWND::default(),
            progman_pid,
        };
        let _ = EnumWindows(
            Some(enum_find_workerw),
            LPARAM(&mut search as *mut _ as isize),
        );
        let floor = if !search.defview_parent.0.is_null() {
            search.defview_parent
        } else {
            progman
        };
        (floor, progman)
    }

    unsafe fn is_cloaked(hwnd: HWND) -> bool {
        let mut cloaked: u32 = 0;
        let hr = DwmGetWindowAttribute(
            hwnd,
            DWMWA_CLOAKED,
            &mut cloaked as *mut u32 as *mut _,
            std::mem::size_of::<u32>() as u32,
        );
        hr.is_ok() && cloaked != 0
    }

    unsafe fn get_class_name_str(hwnd: HWND) -> String {
        let mut buf = [0u16; 64];
        let len = GetClassNameW(hwnd, &mut buf) as usize;
        String::from_utf16_lossy(&buf[..len])
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub struct CoveringWindow {
        pub hwnd: isize,
        pub rect: RECT,
        pub is_maximized: bool,
        pub corner_radius: i32,
    }

    /// Returns whether Windows minimize/restore/open window animations are enabled.
    pub fn windows_animations_enabled() -> bool {
        unsafe {
            let mut info = ANIMATIONINFO {
                cbSize: std::mem::size_of::<ANIMATIONINFO>() as u32,
                iMinAnimate: 1,
            };
            if SystemParametersInfoW(
                SPI_GETANIMATION,
                info.cbSize,
                Some(&mut info as *mut ANIMATIONINFO as *mut _),
                SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
            )
            .is_ok()
            {
                info.iMinAnimate != 0
            } else {
                true
            }
        }
    }

    unsafe fn query_window_corner_radius(hwnd: HWND, is_maximized: bool) -> i32 {
        if is_maximized {
            return 0;
        }
        let mut pref = DWM_WINDOW_CORNER_PREFERENCE(0);
        let ok = DwmGetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &mut pref as *mut _ as *mut _,
            std::mem::size_of::<DWM_WINDOW_CORNER_PREFERENCE>() as u32,
        )
        .is_ok();
        if !ok {
            return 0;
        }
        let dpi = GetDpiForWindow(hwnd);
        let scale = if dpi >= 96 { dpi as f64 / 96.0 } else { 1.0 };
        let dip = match pref {
            DWMWCP_DONOTROUND => 0.0,
            DWMWCP_ROUNDSMALL => 4.0,
            DWMWCP_ROUND => 8.0,
            _ => {
                // DWMWCP_DEFAULT: Windows 11 rounds framed top-level windows by 8 DIP.
                let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
                if (style & (WS_CAPTION.0 | WS_THICKFRAME.0)) != 0 {
                    8.0
                } else {
                    0.0
                }
            }
        };
        (dip * scale).round() as i32
    }

    /// Collects the visible screen rectangles, HWND identity, maximize state, and Win11
    /// rounded-corner radius (via `DWMWA_EXTENDED_FRAME_BOUNDS` with `GetWindowRect` fallback)
    /// of every non-minimized, uncloaked, opaque application window currently sitting ABOVE
    /// the desktop floor (`Progman`/`WorkerW`).
    ///
    /// Used by `hit_region::refresh_hit_regions_for_occlusion` to apply DWM-transition-aware
    /// `RGN_DIFF` clipping so covered capsules stay hardware-isolated without premature cuts.
    pub fn collect_covering_windows(own_raw_hwnd: isize) -> Vec<CoveringWindow> {
        let mut windows = Vec::new();
        if own_raw_hwnd == 0 {
            return windows;
        }
        let own = HWND(own_raw_hwnd as *mut _);
        unsafe {
            let (floor, progman) = find_desktop_floor_fast();
            let mut cur = GetTopWindow(None).unwrap_or_default();
            let mut guard = 0usize;
            while !cur.0.is_null() && guard < 16384 {
                guard += 1;
                if (!floor.0.is_null() && cur == floor) || (!progman.0.is_null() && cur == progman)
                {
                    break;
                }
                if cur != own && IsWindowVisible(cur).as_bool() && !IsIconic(cur).as_bool() {
                    let ex = GetWindowLongPtrW(cur, GWL_EXSTYLE) as u32;
                    let is_tool = (ex & WS_EX_TOOLWINDOW.0) != 0;
                    let is_transparent = (ex & WS_EX_TRANSPARENT.0) != 0;
                    if !is_tool && !is_transparent && !is_cloaked(cur) {
                        let cls = get_class_name_str(cur);
                        if !matches!(
                            cls.as_str(),
                            "Progman"
                                | "WorkerW"
                                | "Shell_TrayWnd"
                                | "Shell_SecondaryTrayWnd"
                                | "NotifyIconOverflowWindow"
                                | "TaskListThumbnailWnd"
                                | "TaskListOverlayWnd"
                                | "ForegroundStaging"
                                | "Windows.UI.Core.CoreWindow"
                                | "ApplicationManager_DesktopShellWindow"
                                | "EdgeUiInputTopWndClass"
                                | "DummyDwmListenerWindow"
                                | "Shell_InputSwitchTopLevelWindow"
                                | "IME"
                                | "MSCTFIME UI"
                        ) {
                            let mut skip_alpha = false;
                            if (ex & WS_EX_LAYERED.0) != 0 {
                                let mut alpha: u8 = 255;
                                let mut flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS(0);
                                match GetLayeredWindowAttributes(
                                    cur,
                                    None,
                                    Some(&mut alpha),
                                    Some(&mut flags),
                                ) {
                                    Ok(()) => {
                                        if (flags.0 & LWA_COLORKEY.0) != 0
                                            || ((flags.0 & LWA_ALPHA.0) != 0 && alpha < 240)
                                        {
                                            skip_alpha = true;
                                        }
                                    }
                                    Err(_) => {
                                        // UpdateLayeredWindow per-pixel transparent overlay
                                        // (e.g. shadow halo, Snipaste, PowerToys): never carve out.
                                        skip_alpha = true;
                                    }
                                }
                            }
                            if !skip_alpha {
                                let mut r = RECT::default();
                                let ok = DwmGetWindowAttribute(
                                    cur,
                                    DWMWA_EXTENDED_FRAME_BOUNDS,
                                    &mut r as *mut RECT as *mut _,
                                    std::mem::size_of::<RECT>() as u32,
                                )
                                .is_ok()
                                    || GetWindowRect(cur, &mut r).is_ok();
                                if ok && (r.right - r.left) > 20 && (r.bottom - r.top) > 20 {
                                    let is_maximized = IsZoomed(cur).as_bool();
                                    let corner_radius =
                                        query_window_corner_radius(cur, is_maximized);
                                    windows.push(CoveringWindow {
                                        hwnd: cur.0 as isize,
                                        rect: r,
                                        is_maximized,
                                        corner_radius,
                                    });
                                }
                            }
                        }
                    }
                }
                cur = GetWindow(cur, GW_HWNDNEXT).unwrap_or_default();
            }
        }
        windows
    }

    static HOOK_OWN_HWND: AtomicIsize = AtomicIsize::new(0);
    static LAST_DESKTOP_FLOOR: AtomicIsize = AtomicIsize::new(0);
    static LAST_LOC_MS: AtomicU64 = AtomicU64::new(0);
    static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);
    static SINGLE_INSTANCE_MUTEX: AtomicIsize = AtomicIsize::new(0);
    static IN_WIN_EVENT: AtomicBool = AtomicBool::new(false);
    static PENDING_WIN_EVENT_REFRESH: AtomicBool = AtomicBool::new(false);
    static POWER_RESUMED: AtomicBool = AtomicBool::new(false);
    static DESKTOP_SWITCHED: AtomicBool = AtomicBool::new(false);
    static PRIOR_NATIVE_VISIBLE: AtomicBool = AtomicBool::new(true);

    fn installed_hooks() -> &'static std::sync::Mutex<Vec<isize>> {
        static HOOKS: std::sync::OnceLock<std::sync::Mutex<Vec<isize>>> =
            std::sync::OnceLock::new();
        HOOKS.get_or_init(|| std::sync::Mutex::new(Vec::new()))
    }

    pub fn uninstall_desktop_win_event_hooks() {
        HOOK_OWN_HWND.store(0, Ordering::SeqCst);
        let mut guard = installed_hooks()
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        for raw in guard.drain(..) {
            if raw != 0 {
                unsafe {
                    let _ = UnhookWinEvent(HWINEVENTHOOK(raw as *mut _));
                }
            }
        }
    }

    pub fn set_prior_native_icons_visible(visible: bool) {
        PRIOR_NATIVE_VISIBLE.store(visible, Ordering::Relaxed);
    }

    struct ReentrancyGuard;
    impl Drop for ReentrancyGuard {
        fn drop(&mut self) {
            IN_WIN_EVENT.store(false, Ordering::Release);
        }
    }

    pub fn take_power_resumed() -> bool {
        POWER_RESUMED.swap(false, Ordering::AcqRel)
    }

    pub fn take_desktop_switched() -> bool {
        DESKTOP_SWITCHED.swap(false, Ordering::AcqRel)
    }

    /// Acquires a per-user named mutex so duplicate launches (e.g. Windows login Run +
    /// manual click) exit cleanly instead of fighting over config/vault/window regions.
    pub fn acquire_single_instance_mutex() -> bool {
        unsafe {
            let Ok(h) = CreateMutexW(None, false, w!("Local\\DeskCapsule_SingleInstance_v1"))
            else {
                return false;
            };
            if h.0.is_null() {
                return false;
            }
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(h);
                return false;
            }
            SINGLE_INSTANCE_MUTEX.store(h.0 as isize, Ordering::SeqCst);
            true
        }
    }

    /// Returns the current `Progman` HWND as `isize` (0 if Explorer hasn't created it yet).
    pub fn get_progman_hwnd() -> isize {
        unsafe {
            FindWindowW(w!("Progman"), PCWSTR::null())
                .map(|h| h.0 as isize)
                .unwrap_or(0)
        }
    }

    fn now_ms() -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    unsafe extern "system" fn desktop_win_event_proc(
        _hook: HWINEVENTHOOK,
        event: u32,
        hwnd: HWND,
        id_object: i32,
        id_child: i32,
        _id_event_thread: u32,
        _dwms_event_time: u32,
    ) {
        // Desktop switches can arrive without a target HWND or during another event.
        if event == EVENT_SYSTEM_DESKTOPSWITCH {
            DESKTOP_SWITCHED.store(true, Ordering::Release);
        }
        let own = HOOK_OWN_HWND.load(Ordering::Relaxed);
        if own == 0 || hwnd.0 as isize == own {
            return;
        }
        // Only react to events that actually affect top-level window Z-order, visibility,
        // or bounds; ignore high-frequency click capture, scrolling, and menu events.
        let is_relevant = matches!(
            event,
            EVENT_SYSTEM_FOREGROUND
                | EVENT_SYSTEM_MOVESIZESTART
                | EVENT_SYSTEM_MOVESIZEEND
                | EVENT_SYSTEM_MINIMIZESTART
                | EVENT_SYSTEM_MINIMIZEEND
                | EVENT_SYSTEM_DESKTOPSWITCH
                | EVENT_OBJECT_DESTROY
                | EVENT_OBJECT_SHOW
                | EVENT_OBJECT_HIDE
                | EVENT_OBJECT_LOCATIONCHANGE
                | EVENT_OBJECT_CLOAKED
                | EVENT_OBJECT_UNCLOAKED
        );
        if !is_relevant {
            return;
        }
        if event >= 0x8000 {
            if id_object != OBJID_WINDOW.0 || id_child != CHILDID_SELF as i32 || hwnd.0.is_null() {
                return;
            }
            // Note: on EVENT_OBJECT_DESTROY the HWND may already be detached, so only
            // filter child controls via GetAncestor when the window handle is still valid.
            if event != EVENT_OBJECT_DESTROY && GetAncestor(hwnd, GA_ROOT) != hwnd {
                return;
            }
        }
        let target_hwnd = hwnd.0 as isize;
        // Record lightweight transition state BEFORE the reentrancy gate so nested WinEvents
        // (e.g. MOVESIZEEND or MINIMIZESTART arriving mid-SetWindowPos) are never lost.
        let mut quick_return = false;
        let mut need_remount_check = true;
        match event {
            EVENT_SYSTEM_MOVESIZESTART => {
                notify_window_movesize(target_hwnd, true);
                need_remount_check = false;
            }
            EVENT_SYSTEM_MOVESIZEEND => {
                notify_window_movesize(target_hwnd, false);
            }
            EVENT_SYSTEM_MINIMIZESTART => {
                // Force-wake any suspended WebView2 immediately before IsIconic flips.
                crate::win32::occlusion::notify_desktop_visible_wake(true);
                notify_window_minimizing(target_hwnd);
            }
            EVENT_OBJECT_LOCATIONCHANGE => {
                if is_window_in_movesize(target_hwnd) {
                    let mut r = RECT::default();
                    let rect_opt = if DwmGetWindowAttribute(
                        hwnd,
                        DWMWA_EXTENDED_FRAME_BOUNDS,
                        &mut r as *mut RECT as *mut _,
                        std::mem::size_of::<RECT>() as u32,
                    )
                    .is_ok()
                        || GetWindowRect(hwnd, &mut r).is_ok()
                    {
                        Some(r)
                    } else {
                        None
                    };
                    let is_max = IsZoomed(hwnd).as_bool();
                    touch_window_movesize(target_hwnd, rect_opt, is_max);
                    return;
                }
                if !IsWindowVisible(hwnd).as_bool()
                    || IsIconic(hwnd).as_bool()
                    || ((GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32) & WS_EX_TOOLWINDOW.0) != 0
                    || is_cloaked(hwnd)
                {
                    return;
                }
                let now = now_ms();
                let prev = LAST_LOC_MS.load(Ordering::Relaxed);
                if now.saturating_sub(prev) < 20 {
                    return;
                }
                LAST_LOC_MS.store(now, Ordering::Relaxed);
                need_remount_check = false;
            }
            EVENT_OBJECT_DESTROY => {
                let floor = LAST_DESKTOP_FLOOR.load(Ordering::Relaxed);
                if !is_tracked_window(target_hwnd) && (floor == 0 || target_hwnd != floor) {
                    quick_return = true;
                } else {
                    crate::win32::occlusion::notify_desktop_visible_wake(false);
                }
            }
            EVENT_OBJECT_HIDE | EVENT_OBJECT_CLOAKED => {
                if is_tracked_window(target_hwnd) {
                    crate::win32::occlusion::notify_desktop_visible_wake(false);
                }
            }
            EVENT_SYSTEM_MINIMIZEEND | EVENT_OBJECT_UNCLOAKED => {
                notify_window_appearing(target_hwnd, true);
            }
            EVENT_OBJECT_SHOW => {
                notify_window_appearing(target_hwnd, false);
            }
            EVENT_SYSTEM_FOREGROUND => {
                let floor = LAST_DESKTOP_FLOOR.load(Ordering::Relaxed);
                if (floor != 0 && target_hwnd == floor)
                    || matches!(get_class_name_str(hwnd).as_str(), "Progman" | "WorkerW")
                {
                    crate::win32::occlusion::notify_desktop_visible_wake(true);
                    let _ = SetTimer(HWND(own as *mut _), ZORDER_FOLLOWUP_TIMER_ID, 32, None);
                }
            }
            _ => {}
        }
        if quick_return {
            return;
        }
        if IN_WIN_EVENT.swap(true, Ordering::AcqRel) {
            PENDING_WIN_EVENT_REFRESH.store(true, Ordering::Release);
            return;
        }
        let _guard = ReentrancyGuard;
        if need_remount_check && needs_desktop_remount(own) {
            let _ = ensure_desktop_mount(own);
        }
        refresh_hit_regions_for_occlusion(own);

        // Drain any coalesced refresh requested while we were inside SetWindowPos / SetWindowRgn
        for _ in 0..3 {
            if !PENDING_WIN_EVENT_REFRESH.swap(false, Ordering::AcqRel) {
                break;
            }
            if needs_desktop_remount(own) {
                let _ = ensure_desktop_mount(own);
            }
            refresh_hit_regions_for_occlusion(own);
        }
    }

    /// Installs out-of-context WinEvent hooks on the main UI thread so opening, clicking,
    /// moving, minimizing, or closing File Explorer / any window updates DeskCapsule's
    /// Z-order and `RGN_DIFF` occlusion clipping in <1ms.
    pub fn install_desktop_win_event_hooks(raw_hwnd: isize) {
        if raw_hwnd == 0 {
            return;
        }
        if HOOK_OWN_HWND.swap(raw_hwnd, Ordering::SeqCst) != 0 {
            return;
        }
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        unsafe {
            let tb_msg = RegisterWindowMessageW(w!("TaskbarCreated"));
            TASKBAR_CREATED_MSG.store(tb_msg, Ordering::Relaxed);

            let ranges = [
                (EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND),
                (EVENT_SYSTEM_MOVESIZESTART, EVENT_SYSTEM_MOVESIZEEND),
                (EVENT_SYSTEM_MINIMIZESTART, EVENT_SYSTEM_MINIMIZEEND),
                (EVENT_SYSTEM_DESKTOPSWITCH, EVENT_SYSTEM_DESKTOPSWITCH),
                (EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE),
                (EVENT_OBJECT_LOCATIONCHANGE, EVENT_OBJECT_LOCATIONCHANGE),
                (EVENT_OBJECT_CLOAKED, EVENT_OBJECT_UNCLOAKED),
            ];
            let mut hooks = installed_hooks()
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            for (min_ev, max_ev) in ranges {
                let h = SetWinEventHook(
                    min_ev,
                    max_ev,
                    None,
                    Some(desktop_win_event_proc),
                    0,
                    0,
                    flags,
                );
                if !h.0.is_null() {
                    hooks.push(h.0 as isize);
                }
            }
        }
    }

    struct ZOrderPlan {
        anchors: Vec<HWND>,
        reached_floor: bool,
        already_in_slot: bool,
        below_floor: bool,
        accidental_topmost: bool,
    }

    impl ZOrderPlan {
        fn insert_after(&self) -> HWND {
            desktop_insert_after(self.anchors.last().copied(), self.reached_floor)
        }
    }

    fn is_desktop_anchor(ex_style: u32, class: &str) -> bool {
        // Interactive tool windows and taskbars also belong above the capsules.
        // Inserting after a topmost window could promote us into its band;
        // click-through transparent overlays should not pin capsules beneath them.
        (ex_style & (WS_EX_TOPMOST.0 | WS_EX_TRANSPARENT.0)) == 0
            && !matches!(class, "Progman" | "WorkerW")
    }

    fn desktop_insert_after(last_anchor: Option<HWND>, reached_floor: bool) -> HWND {
        // During Explorer restart or an incomplete scan, never raise a transparent
        // work-area-sized window above applications we may not have visited.
        if reached_floor {
            last_anchor.unwrap_or(HWND_TOP)
        } else {
            HWND_BOTTOM
        }
    }

    /// Places `hwnd` below the lowest non-elevated anchor above the desktop floor.
    /// Under Windows UIPI, `SetWindowPos(hwnd, elevated_hwnd, ...)` fails with
    /// `ERROR_ACCESS_DENIED (5)` when `elevated_hwnd` runs as Administrator (e.g. Task
    /// Manager, elevated PowerShell, Regedit). Walking `anchors` bottom-up skips elevated
    /// anchors, and if ALL anchors above `Progman` are elevated, safely sinks to
    /// `HWND_BOTTOM` so DeskCapsule is NEVER stranded above an elevated window!
    unsafe fn apply_zorder_below_anchors(
        hwnd: HWND,
        plan: &ZOrderPlan,
        work: Option<&WorkAreaRect>,
        flags: SET_WINDOW_POS_FLAGS,
    ) -> windows::core::Result<()> {
        let (x, y, w, h) = work
            .map(|r| (r.left, r.top, r.width, r.height))
            .unwrap_or((0, 0, 0, 0));
        if !plan.reached_floor {
            return SetWindowPos(hwnd, HWND_BOTTOM, x, y, w, h, flags);
        }
        if plan.anchors.is_empty() {
            return SetWindowPos(hwnd, HWND_TOP, x, y, w, h, flags);
        }
        for &anchor in plan.anchors.iter().rev() {
            match SetWindowPos(hwnd, anchor, x, y, w, h, flags) {
                Ok(()) => return Ok(()),
                Err(e) if (e.code().0 as u32 & 0xFFFF) == 5 => continue,
                Err(e) => return Err(e),
            }
        }
        // Every visible anchor above Progman rejected UIPI (all elevated admin windows):
        // stay strictly beneath them via HWND_BOTTOM instead of floating on top.
        SetWindowPos(hwnd, HWND_BOTTOM, x, y, w, h, flags)
    }

    /// Keep the window independent of Explorer. Even a top-level owner/owned
    /// relationship across threads would implicitly attach their input queues.
    /// Use the desktop host only as a Z-order boundary and destroy-event hint.
    unsafe fn compute_desktop_zorder(own: HWND) -> ZOrderPlan {
        let (floor, progman) = find_desktop_floor_fast();
        LAST_DESKTOP_FLOOR.store(floor.0 as isize, Ordering::Relaxed);
        let accidental_topmost = (GetWindowLongPtrW(own, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0) != 0;
        let mut anchors = Vec::new();
        let mut seen_own = false;
        let mut already_in_slot = false;
        let mut reached_floor = false;

        let mut cur = GetTopWindow(None).unwrap_or_default();
        let mut guard = 0usize;
        while !cur.0.is_null() && guard < 16384 {
            guard += 1;
            if cur == own {
                seen_own = true;
                already_in_slot = !accidental_topmost;
            } else if (!floor.0.is_null() && cur == floor)
                || (!progman.0.is_null() && cur == progman)
            {
                reached_floor = true;
                break;
            } else if IsWindowVisible(cur).as_bool() && !IsIconic(cur).as_bool() {
                let ex = GetWindowLongPtrW(cur, GWL_EXSTYLE) as u32;
                if is_desktop_anchor(ex, &get_class_name_str(cur)) && !is_cloaked(cur) {
                    let mut r = RECT::default();
                    if GetWindowRect(cur, &mut r).is_ok()
                        && (r.right - r.left) > 2
                        && (r.bottom - r.top) > 2
                    {
                        anchors.push(cur);
                        // An application below us means we must move back down.
                        already_in_slot = false;
                    }
                }
            }
            cur = GetWindow(cur, GW_HWNDNEXT).unwrap_or_default();
        }

        ZOrderPlan {
            anchors,
            reached_floor,
            already_in_slot: already_in_slot && !accidental_topmost,
            below_floor: reached_floor && !seen_own,
            accidental_topmost,
        }
    }

    /// On Windows 10/11, `Win+D` ("Show Desktop") raises `Progman`/`WorkerW` to the top of
    /// the non-topmost band as the foreground window, where `win32k` silently ignores plain
    /// `SetWindowPos(hwnd, HWND_TOP, SWP_NOACTIVATE)` for unowned non-topmost windows.
    /// A synchronous `HWND_TOPMOST -> HWND_NOTOPMOST` band cross (with `SWP_NOREDRAW` on the
    /// transient topmost step and `SWP_NOACTIVATE | SWP_NOSENDCHANGING`) lifts the window
    /// cleanly above raised `Progman` without stealing focus or leaving `WS_EX_TOPMOST` set,
    /// and immediately tucks it back beneath any visible anchor (including UIPI-safe handling
    /// of elevated admin windows) above the desktop floor.
    unsafe fn lift_above_raised_desktop_floor(hwnd: HWND, plan: &ZOrderPlan) {
        let base_flags =
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOSENDCHANGING | SWP_NOREDRAW;
        let _ = SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, base_flags);
        let _ = SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, base_flags);
        if !plan.anchors.is_empty() || !plan.reached_floor {
            let _ = apply_zorder_below_anchors(hwnd, plan, None, base_flags);
        }
        // Guarantee WS_EX_TOPMOST is never stranded even under unexpected DWM races
        if (GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0) != 0 {
            let _ = SetWindowPos(hwnd, HWND_NOTOPMOST, 0, 0, 0, 0, base_flags);
            let _ = SetWindowPos(hwnd, HWND_BOTTOM, 0, 0, 0, 0, base_flags);
        }
    }

    #[test]
    fn interactive_tool_windows_and_taskbars_stay_above_the_desktop() {
        assert!(is_desktop_anchor(WS_EX_TOOLWINDOW.0, "ChatPopup"));
        assert!(is_desktop_anchor(WS_EX_TOOLWINDOW.0, "Shell_TrayWnd"));
        assert!(is_desktop_anchor(0, "Shell_SecondaryTrayWnd"));
        assert!(!is_desktop_anchor(WS_EX_TOPMOST.0, "Shell_TrayWnd"));
        assert!(!is_desktop_anchor(WS_EX_TRANSPARENT.0, "OverlayWnd"));
        assert!(!is_desktop_anchor(0, "WorkerW"));
        assert!(!is_desktop_anchor(0, "Progman"));
    }

    #[test]
    fn raise_only_when_the_desktop_boundary_is_known() {
        let app = HWND(123usize as *mut _);
        assert_eq!(desktop_insert_after(Some(app), true), app);
        assert_eq!(desktop_insert_after(None, true), HWND_TOP);
        assert_eq!(desktop_insert_after(Some(app), false), HWND_BOTTOM);
        assert_eq!(desktop_insert_after(None, false), HWND_BOTTOM);
    }

    #[test]
    fn band_cross_lift_never_leaves_topmost_style_behind() {
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE,
        };
        unsafe {
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(WS_EX_TOOLWINDOW.0),
                w!("STATIC"),
                w!("dc-ztest"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                None,
                None,
            )
            .unwrap();
            let empty_plan = ZOrderPlan {
                anchors: Vec::new(),
                reached_floor: true,
                already_in_slot: false,
                below_floor: true,
                accidental_topmost: false,
            };
            lift_above_raised_desktop_floor(hwnd, &empty_plan);
            let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            assert_eq!(
                ex & WS_EX_TOPMOST.0,
                0,
                "lift must never leave WS_EX_TOPMOST set"
            );
            let _ = DestroyWindow(hwnd);
        }
    }

    unsafe extern "system" fn desktop_subclass_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
        _uid_subclass: usize,
        _dw_ref_data: usize,
    ) -> LRESULT {
        let tb_msg = TASKBAR_CREATED_MSG.load(Ordering::Relaxed);
        if tb_msg != 0 && msg == tb_msg {
            let raw = hwnd.0 as isize;
            let _ = ensure_desktop_mount(raw);
            rebuild_hit_regions(raw);
            return DefSubclassProc(hwnd, msg, wparam, lparam);
        }
        match msg {
            // Strip any non-client caption / border so Windows never paints a 31px white
            // titlebar on Win-key activation or SetWindowRgn invalidations.
            WM_NCCALCSIZE => return LRESULT(0),
            WM_NCPAINT => return LRESULT(0),
            WM_NCACTIVATE => return LRESULT(1),
            // Allow clean Windows shutdown/reboot/logoff without stalling the OS
            WM_QUERYENDSESSION => return LRESULT(1),
            WM_ENDSESSION => {
                if wparam.0 != 0 {
                    set_native_desktop_icons_visible(PRIOR_NATIVE_VISIBLE.load(Ordering::Relaxed));
                    crate::persistence::clear_session_marker_default_dir();
                }
                return LRESULT(0);
            }
            // Recover desktop mount, hit regions & compositor after sleep/hibernation
            WM_POWERBROADCAST => {
                if wparam.0 == PBT_APMRESUMEAUTOMATIC || wparam.0 == PBT_APMRESUMESUSPEND {
                    let raw = hwnd.0 as isize;
                    POWER_RESUMED.store(true, Ordering::Release);
                    let _ = ensure_desktop_mount(raw);
                    rebuild_hit_regions(raw);
                    let _ = InvalidateRect(hwnd, None, false);
                }
            }
            WM_TIMER if wparam.0 == ZORDER_FOLLOWUP_TIMER_ID => {
                let _ = KillTimer(hwnd, ZORDER_FOLLOWUP_TIMER_ID);
                let raw = hwnd.0 as isize;
                if needs_desktop_remount(raw) {
                    let _ = ensure_desktop_mount(raw);
                }
                refresh_hit_regions_for_occlusion(raw);
                return LRESULT(0);
            }
            WM_TIMER if wparam.0 == OCCLUSION_SETTLE_TIMER_ID => {
                let _ = KillTimer(hwnd, OCCLUSION_SETTLE_TIMER_ID);
                let raw = hwnd.0 as isize;
                if needs_desktop_remount(raw) {
                    let _ = ensure_desktop_mount(raw);
                }
                on_occlusion_settle_timer(raw);
                return LRESULT(0);
            }
            WM_DISPLAYCHANGE => {
                let raw = hwnd.0 as isize;
                let _ = ensure_desktop_mount(raw);
                rebuild_hit_regions(raw);
            }
            WM_DPICHANGED => {
                // Let Tauri/tao process WM_DPICHANGED first so our work-area geometry and
                // rebuilt SetWindowRgn are NOT immediately overwritten by the default handler.
                let res = DefSubclassProc(hwnd, msg, wparam, lparam);
                let raw = hwnd.0 as isize;
                let _ = ensure_desktop_mount(raw);
                rebuild_hit_regions(raw);
                return res;
            }
            WM_WINDOWPOSCHANGING if lparam.0 != 0 => {
                let wp = &mut *(lparam.0 as *mut WINDOWPOS);
                if (wp.flags & SWP_NOZORDER) == SET_WINDOW_POS_FLAGS(0)
                    && wp.hwndInsertAfter != HWND_BOTTOM
                {
                    let plan = compute_desktop_zorder(hwnd);
                    wp.hwndInsertAfter = plan.insert_after();
                }
            }
            WM_NCDESTROY => {
                let _ = KillTimer(hwnd, ZORDER_FOLLOWUP_TIMER_ID);
                let _ = KillTimer(hwnd, OCCLUSION_SETTLE_TIMER_ID);
                uninstall_desktop_win_event_hooks();
                let res = DefSubclassProc(hwnd, msg, wparam, lparam);
                let _ = RemoveWindowSubclass(hwnd, Some(desktop_subclass_proc), SUBCLASS_ID);
                return res;
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wparam, lparam)
    }

    unsafe fn enforce_borderless_popup_style(hwnd: HWND) -> bool {
        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
        let strip_mask = (WS_CAPTION.0
            | WS_THICKFRAME.0
            | WS_MINIMIZEBOX.0
            | WS_MAXIMIZEBOX.0
            | WS_SYSMENU.0
            | WS_BORDER.0) as isize;
        let clean_style = (style & !strip_mask) | (WS_POPUP.0 as isize);
        let changed = clean_style != style;
        if changed {
            SetWindowLongPtrW(hwnd, GWL_STYLE, clean_style);
        }
        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let next_ex = (ex_style | WS_EX_TOOLWINDOW.0 as isize) & !(WS_EX_APPWINDOW.0 as isize);
        if next_ex != ex_style {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, next_ex);
        }
        changed
    }

    pub fn mount_to_desktop_layer(raw_hwnd: isize) -> Result<(), String> {
        if raw_hwnd == 0 {
            return Err("Invalid window handle".to_string());
        }
        let hwnd = HWND(raw_hwnd as *mut _);
        let work = get_work_area();

        unsafe {
            let _ = enforce_borderless_popup_style(hwnd);

            // Ensure desktop Z-order & borderless non-client subclass is installed once
            let _ = SetWindowSubclass(hwnd, Some(desktop_subclass_proc), SUBCLASS_ID, 0);

            let plan = compute_desktop_zorder(hwnd);
            if plan.accidental_topmost {
                let _ = SetWindowPos(
                    hwnd,
                    HWND_NOTOPMOST,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOSENDCHANGING,
                );
            }
            apply_zorder_below_anchors(
                hwnd,
                &plan,
                Some(&work),
                SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_FRAMECHANGED | SWP_NOSENDCHANGING,
            )
            .map_err(|e| format!("SetWindowPos failed: {e}"))?;
            if plan.below_floor {
                let after = compute_desktop_zorder(hwnd);
                if after.below_floor {
                    lift_above_raised_desktop_floor(hwnd, &after);
                }
            }
        }
        Ok(())
    }

    #[test]
    #[ignore = "requires DC_LIVE_PID of a running desktop instance"]
    fn live_desktop_mount() {
        use windows::Win32::UI::WindowsAndMessaging::GW_OWNER;

        let pid: u32 = std::env::var("DC_LIVE_PID").unwrap().parse().unwrap();
        assert_ne!(pid, 0);
        unsafe {
            let (floor, _) = find_desktop_floor_fast();
            assert!(!floor.0.is_null(), "Explorer desktop absent");
            let mut cur = GetTopWindow(None).unwrap_or_default();
            for _ in 0..8192 {
                if cur.0.is_null() {
                    break;
                }
                let mut candidate = 0;
                GetWindowThreadProcessId(cur, Some(&mut candidate));
                if candidate == pid && IsWindowVisible(cur).as_bool() {
                    let mut rect = RECT::default();
                    GetWindowRect(cur, &mut rect).unwrap();
                    let owner = GetWindow(cur, GW_OWNER).unwrap_or_default();
                    let mut owner_pid = 0;
                    if !owner.0.is_null() {
                        GetWindowThreadProcessId(owner, Some(&mut owner_pid));
                    }
                    let repair = needs_desktop_remount(cur.0 as isize);
                    eprintln!(
                        "pid={pid} rect={rect:?} owner_pid={owner_pid} needs_repair={repair}"
                    );
                    if (owner.0.is_null() || owner_pid == pid) && !repair {
                        return;
                    }
                }
                cur = GetWindow(cur, GW_HWNDNEXT).unwrap_or_default();
            }
        }
        panic!("No healthy desktop window for PID {pid}");
    }

    /// Fast read-only probe called from the background watchdog thread to decide whether
    /// `ensure_desktop_mount` needs to be dispatched onto the UI thread.
    pub fn needs_desktop_remount(raw_hwnd: isize) -> bool {
        if raw_hwnd == 0 {
            return false;
        }
        let hwnd = HWND(raw_hwnd as *mut _);
        unsafe {
            if !IsWindow(hwnd).as_bool() {
                return false;
            }
            if IsIconic(hwnd).as_bool() || !IsWindowVisible(hwnd).as_bool() {
                return true;
            }
            let work = get_work_area();
            let mut rect = RECT::default();
            let _ = GetWindowRect(hwnd, &mut rect);
            if (rect.left - work.left).abs() > 4
                || (rect.top - work.top).abs() > 4
                || ((rect.right - rect.left) - work.width).abs() > 8
                || ((rect.bottom - rect.top) - work.height).abs() > 8
            {
                return true;
            }
            let plan = compute_desktop_zorder(hwnd);
            !plan.already_in_slot
        }
    }

    /// Restore visibility, geometry and Z-order on the UI thread after Win+D,
    /// Explorer restarts and display changes, without activating the window.
    /// Returns `true` if window position/size/visibility changed so WebView2 can refresh.
    pub fn ensure_desktop_mount(raw_hwnd: isize) -> bool {
        if raw_hwnd == 0 {
            return false;
        }
        let hwnd = HWND(raw_hwnd as *mut _);
        unsafe {
            if !IsWindow(hwnd).as_bool() {
                return false;
            }

            let style_changed = enforce_borderless_popup_style(hwnd);
            let work = get_work_area();
            let mut rect = RECT::default();
            let _ = GetWindowRect(hwnd, &mut rect);
            let wrong_geometry = (rect.left - work.left).abs() > 4
                || (rect.top - work.top).abs() > 4
                || ((rect.right - rect.left) - work.width).abs() > 8
                || ((rect.bottom - rect.top) - work.height).abs() > 8;

            let plan = compute_desktop_zorder(hwnd);
            let is_iconic = IsIconic(hwnd).as_bool();
            if is_iconic {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }
            let not_visible = !IsWindowVisible(hwnd).as_bool() || is_iconic;

            if style_changed || not_visible || wrong_geometry || !plan.already_in_slot {
                if plan.accidental_topmost {
                    let _ = SetWindowPos(
                        hwnd,
                        HWND_NOTOPMOST,
                        0,
                        0,
                        0,
                        0,
                        SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOSENDCHANGING | SWP_NOREDRAW,
                    );
                }
                let mut flags = SWP_NOACTIVATE | SWP_NOSENDCHANGING;
                if not_visible {
                    flags |= SWP_SHOWWINDOW;
                }
                if !wrong_geometry {
                    flags |= SWP_NOMOVE | SWP_NOSIZE;
                }
                if style_changed {
                    flags |= SWP_FRAMECHANGED;
                } else if !not_visible && !wrong_geometry {
                    flags |= SWP_NOREDRAW;
                }
                let _ = apply_zorder_below_anchors(hwnd, &plan, Some(&work), flags);
                let mut lifted = false;
                if plan.below_floor {
                    let after = compute_desktop_zorder(hwnd);
                    if after.below_floor {
                        lift_above_raised_desktop_floor(hwnd, &after);
                        lifted = true;
                    }
                }
                if not_visible || wrong_geometry {
                    let _ = InvalidateRect(hwnd, None, false);
                } else if lifted {
                    let _ = RedrawWindow(
                        hwnd,
                        None,
                        None,
                        RDW_INVALIDATE | RDW_NOERASE | RDW_ALLCHILDREN,
                    );
                }
                return wrong_geometry || not_visible;
            }
            false
        }
    }

    const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
    const VALUE_NAME: PCWSTR = w!("DeskCapsule");

    pub fn is_autostart_enabled() -> bool {
        unsafe {
            let mut hkey = Default::default();
            if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, 0, KEY_READ, &mut hkey).is_err() {
                return false;
            }
            let ok = RegQueryValueExW(hkey, VALUE_NAME, None, None, None, None).is_ok();
            let _ = RegCloseKey(hkey);
            ok
        }
    }

    pub fn set_autostart(enabled: bool) -> Result<(), String> {
        let cmd_opt = if enabled {
            let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
            Some(format!("\"{}\"", exe.to_string_lossy()))
        } else {
            None
        };
        unsafe {
            let mut hkey = Default::default();
            if enabled {
                RegCreateKeyExW(
                    HKEY_CURRENT_USER,
                    RUN_KEY,
                    0,
                    None,
                    REG_OPTION_NON_VOLATILE,
                    KEY_WRITE,
                    None,
                    &mut hkey,
                    None,
                )
                .ok()
                .map_err(|e| format!("RegCreateKeyExW failed: {e}"))?;
            } else if RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, 0, KEY_WRITE, &mut hkey).is_err() {
                // Run key does not exist yet -> autostart is already disabled
                return Ok(());
            }

            let res = if let Some(cmd) = cmd_opt {
                let wide = to_wide(&cmd);
                let bytes = std::slice::from_raw_parts(
                    wide.as_ptr() as *const u8,
                    wide.len() * std::mem::size_of::<u16>(),
                );
                RegSetValueExW(hkey, VALUE_NAME, 0, REG_SZ, Some(bytes))
                    .ok()
                    .map_err(|e| format!("RegSetValueExW failed: {e}"))
            } else {
                let _ = RegDeleteValueW(hkey, VALUE_NAME);
                Ok(())
            };

            let _ = RegCloseKey(hkey);
            res
        }
    }

    const DESKTOP_BG_SHELL_KEY: PCWSTR =
        w!("Software\\Classes\\DesktopBackground\\Shell\\DeskCapsuleNew");
    const DESKTOP_BG_CMD_KEY: PCWSTR =
        w!("Software\\Classes\\DesktopBackground\\Shell\\DeskCapsuleNew\\command");
    const NEW_CAPSULE_EVENT: PCWSTR = w!("Local\\DeskCapsule_TriggerNewCapsule");
    const GRACEFUL_EXIT_EVENT: PCWSTR = w!("Local\\DeskCapsule_GracefulExit");

    pub fn unregister_desktop_context_menu() {
        unsafe {
            let _ = RegDeleteTreeW(HKEY_CURRENT_USER, DESKTOP_BG_SHELL_KEY);
        }
    }

    pub fn try_signal_graceful_exit() -> bool {
        unsafe {
            if let Ok(ev) = OpenEventW(EVENT_MODIFY_STATE, false, GRACEFUL_EXIT_EVENT) {
                let _ = SetEvent(ev);
                let _ = CloseHandle(ev);
                return true;
            }
            false
        }
    }

    pub fn create_graceful_exit_event() -> Option<isize> {
        unsafe {
            CreateEventW(None, false, false, GRACEFUL_EXIT_EVENT)
                .ok()
                .map(|h| h.0 as isize)
        }
    }

    pub fn wait_graceful_exit_event(raw_handle: isize) -> bool {
        if raw_handle == 0 {
            return false;
        }
        unsafe { WaitForSingleObject(HANDLE(raw_handle as *mut _), INFINITE) == WAIT_OBJECT_0 }
    }

    pub fn get_window_dpi(raw_hwnd: isize) -> u32 {
        if raw_hwnd == 0 {
            return 96;
        }
        unsafe { GetDpiForWindow(HWND(raw_hwnd as *mut _)).max(96) }
    }

    fn reg_set_sz(
        hkey: windows::Win32::System::Registry::HKEY,
        name: PCWSTR,
        val: &str,
    ) -> Result<(), String> {
        unsafe {
            let wide = to_wide(val);
            let bytes = std::slice::from_raw_parts(
                wide.as_ptr() as *const u8,
                wide.len() * std::mem::size_of::<u16>(),
            );
            RegSetValueExW(hkey, name, 0, REG_SZ, Some(bytes))
                .ok()
                .map_err(|e| format!("RegSetValueExW failed: {e}"))
        }
    }

    /// Registers "添加桌面胶囊" inside the per-user Windows Desktop background context menu.
    pub fn register_desktop_context_menu() -> Result<(), String> {
        unsafe {
            let exe = std::env::current_exe().map_err(|e| format!("current_exe failed: {e}"))?;
            let exe_str = exe.to_string_lossy();

            let mut hkey = Default::default();
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                DESKTOP_BG_SHELL_KEY,
                0,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &mut hkey,
                None,
            )
            .ok()
            .map_err(|e| format!("RegCreateKeyExW shell failed: {e}"))?;
            let r1 = reg_set_sz(hkey, PCWSTR::null(), "添加桌面胶囊");
            let r2 = reg_set_sz(hkey, w!("Icon"), &format!("\"{exe_str}\",0"));
            let _ = RegCloseKey(hkey);
            r1?;
            r2?;

            let mut cmd_key = Default::default();
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                DESKTOP_BG_CMD_KEY,
                0,
                None,
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &mut cmd_key,
                None,
            )
            .ok()
            .map_err(|e| format!("RegCreateKeyExW command failed: {e}"))?;
            let r3 = reg_set_sz(
                cmd_key,
                PCWSTR::null(),
                &format!("\"{exe_str}\" --new-capsule"),
            );
            let _ = RegCloseKey(cmd_key);
            r3
        }
    }

    pub fn try_signal_existing_new_capsule() -> bool {
        unsafe {
            if let Ok(ev) = OpenEventW(EVENT_MODIFY_STATE, false, NEW_CAPSULE_EVENT) {
                let _ = SetEvent(ev);
                let _ = CloseHandle(ev);
                return true;
            }
            false
        }
    }

    pub fn create_new_capsule_event() -> Option<isize> {
        unsafe {
            CreateEventW(None, false, false, NEW_CAPSULE_EVENT)
                .ok()
                .map(|h| h.0 as isize)
        }
    }

    pub fn wait_new_capsule_event(raw_handle: isize) -> bool {
        if raw_handle == 0 {
            return false;
        }
        unsafe { WaitForSingleObject(HANDLE(raw_handle as *mut _), INFINITE) == WAIT_OBJECT_0 }
    }

    pub fn get_cursor_pos_screen() -> (i32, i32) {
        let mut pt = POINT::default();
        unsafe {
            if GetCursorPos(&mut pt).is_ok() {
                (pt.x, pt.y)
            } else {
                (0, 0)
            }
        }
    }

    pub fn focus_desktop_window(raw_hwnd: isize) {
        if raw_hwnd == 0 {
            return;
        }
        unsafe {
            let _ = SetForegroundWindow(HWND(raw_hwnd as *mut _));
        }
    }

    static ICON_GUARD_SPAWNED: AtomicBool = AtomicBool::new(false);

    /// Spawns a lightweight self-hosted `--icon-guard <pid>` watchdog process ONLY when
    /// DeskCapsule actively hides native Windows desktop icons (`hide_native_icons == true`).
    /// Blocks with 0% CPU on `WaitForSingleObject(parent_handle, INFINITE)` and restores
    /// native desktop icons immediately if the main process is killed via Task Manager / OOM.
    pub fn spawn_native_icon_crash_guard() -> bool {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;

        let session = crate::persistence::session_id();
        if crate::persistence::guard_visibility(session).is_none() {
            return false;
        }
        if ICON_GUARD_SPAWNED.swap(true, Ordering::AcqRel) {
            return true;
        }
        let pid = std::process::id().to_string();
        let launched = std::env::current_exe()
            .and_then(|exe| {
                std::process::Command::new(exe)
                    .args(["--icon-guard", &pid, session])
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn()
            })
            .is_ok();
        if !launched {
            ICON_GUARD_SPAWNED.store(false, Ordering::Release);
        }
        launched
    }

    /// Entry point for `--icon-guard <parent_pid>`: waits for `parent_pid` to exit and,
    /// if `session.lock` still exists with `native_visible=true` (unclean termination),
    /// immediately restores Windows Explorer's native desktop icons.
    pub fn run_native_icon_crash_guard(parent_pid: u32, session: &str) {
        use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE};
        if parent_pid == 0 {
            return;
        }
        unsafe {
            if let Ok(handle) = OpenProcess(PROCESS_SYNCHRONIZE, false, parent_pid) {
                let _ = WaitForSingleObject(handle, INFINITE);
                let _ = CloseHandle(handle);
            }
        }
        // Small grace period so normal RunEvent::Exit can remove session.lock cleanly first
        std::thread::sleep(std::time::Duration::from_millis(120));
        if let Some(prior_visible) = crate::persistence::guard_visibility(session) {
            if prior_visible {
                set_native_desktop_icons_visible(true);
                if let Some(dir) = crate::persistence::default_diag_log_dir() {
                    crate::persistence::append_diag_log_to_dir(
                        &dir,
                        "icon-guard: parent exited uncleanly; restored native desktop icons",
                    );
                }
            }
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::WorkAreaRect;

    pub fn set_prior_native_icons_visible(_visible: bool) {}
    pub fn spawn_native_icon_crash_guard() -> bool {
        false
    }
    pub fn run_native_icon_crash_guard(_parent_pid: u32, _session: &str) {}

    pub fn get_primary_monitor_rect() -> WorkAreaRect {
        get_work_area()
    }

    pub fn get_work_area() -> WorkAreaRect {
        WorkAreaRect {
            left: 0,
            top: 0,
            width: 1440,
            height: 860,
        }
    }

    pub fn mount_to_desktop_layer(_raw_hwnd: isize) -> Result<(), String> {
        Ok(())
    }

    pub fn ensure_desktop_mount(_raw_hwnd: isize) -> bool {
        false
    }

    pub fn needs_desktop_remount(_raw_hwnd: isize) -> bool {
        false
    }

    pub fn is_autostart_enabled() -> bool {
        false
    }

    pub fn set_autostart(_enabled: bool) -> Result<(), String> {
        Ok(())
    }

    pub fn register_desktop_context_menu() -> Result<(), String> {
        Ok(())
    }

    pub fn try_signal_existing_new_capsule() -> bool {
        false
    }

    pub fn create_new_capsule_event() -> Option<isize> {
        None
    }

    pub fn wait_new_capsule_event(_raw_handle: isize) -> bool {
        false
    }

    pub fn get_cursor_pos_screen() -> (i32, i32) {
        (0, 0)
    }

    pub fn acquire_single_instance_mutex() -> bool {
        true
    }

    pub fn get_progman_hwnd() -> isize {
        0
    }

    pub fn install_desktop_win_event_hooks(_raw_hwnd: isize) {}

    pub fn focus_desktop_window(_raw_hwnd: isize) {}

    pub fn take_power_resumed() -> bool {
        false
    }

    pub fn take_desktop_switched() -> bool {
        false
    }

    pub fn unregister_desktop_context_menu() {}

    pub fn try_signal_graceful_exit() -> bool {
        false
    }

    pub fn create_graceful_exit_event() -> Option<isize> {
        None
    }

    pub fn wait_graceful_exit_event(_raw_handle: isize) -> bool {
        false
    }

    pub fn get_window_dpi(_raw_hwnd: isize) -> u32 {
        96
    }
}

pub use imp::{
    acquire_single_instance_mutex, create_graceful_exit_event, create_new_capsule_event,
    ensure_desktop_mount, focus_desktop_window, get_cursor_pos_screen, get_primary_monitor_rect,
    get_progman_hwnd, get_window_dpi, get_work_area, install_desktop_win_event_hooks,
    is_autostart_enabled, mount_to_desktop_layer, needs_desktop_remount,
    register_desktop_context_menu, run_native_icon_crash_guard, set_autostart,
    set_prior_native_icons_visible, spawn_native_icon_crash_guard, take_desktop_switched,
    take_power_resumed, try_signal_existing_new_capsule, try_signal_graceful_exit,
    unregister_desktop_context_menu, wait_graceful_exit_event, wait_new_capsule_event,
};
#[cfg(target_os = "windows")]
pub use imp::{
    collect_covering_windows, find_desktop_host, windows_animations_enabled, CoveringWindow,
};
