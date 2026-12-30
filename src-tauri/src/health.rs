use std::sync::atomic::{AtomicUsize, Ordering};

static PULSE: AtomicUsize = AtomicUsize::new(0);

#[tauri::command]
pub fn desktop_pulse(
    visible: bool,
    points: Vec<u32>,
    frame: u16,
    runtime: tauri::State<'_, std::sync::Arc<crate::state::AppRuntimeState>>,
) {
    #[cfg(windows)]
    {
        let raw = runtime.main_hwnd.load(Ordering::Acquire);
        for (i, name) in [
            "DC.Pod0", "DC.Pod1", "DC.Pod2", "DC.Pod3", "DC.Pod4", "DC.Pod5", "DC.Pod6", "DC.Pod7",
        ]
        .iter()
        .enumerate()
        {
            publish(raw, name, points.get(i).copied().unwrap_or(0) as usize);
        }
        publish(raw, "DC.Frame", frame as usize);
    }

    if visible {
        let first = PULSE.fetch_add(1, Ordering::Release) == 0;
        if first {
            if let Some(dir) = crate::persistence::default_diag_log_dir() {
                crate::persistence::append_diag_log_to_dir(
                    &dir,
                    "health: first visible frontend pulse",
                );
            }
        }
    }
}

#[cfg(windows)]
pub fn publish(raw: isize, key: &str, value: usize) {
    use windows::Win32::{
        Foundation::{HANDLE, HWND},
        UI::WindowsAndMessaging::{RemovePropW, SetPropW},
    };
    if raw == 0 {
        return;
    }
    let name = windows::core::HSTRING::from(key);
    unsafe {
        if value == 0 {
            let _ = RemovePropW(HWND(raw as *mut _), &name);
        } else {
            let _ = SetPropW(HWND(raw as *mut _), &name, HANDLE(value as *mut _));
        }
    }
}

#[derive(Debug, PartialEq)]
enum Action {
    Wait,
    Repair,
    Reload,
    Restart,
}

fn advance(misses: &mut u32, healthy_or_paused: bool) -> Action {
    *misses = if healthy_or_paused {
        0
    } else {
        misses.saturating_add(1)
    };
    match *misses {
        4 => Action::Repair,
        8 => Action::Reload,
        16 => Action::Restart,
        _ => Action::Wait,
    }
}

#[cfg(windows)]
mod monitor {
    use super::*;
    use crate::persistence::{append_diag_log, session_id};
    use crate::state::AppRuntimeState;
    use crate::win32::{desktop_layer, hit_region, occlusion};
    use std::{
        sync::Arc,
        thread,
        time::{Duration, Instant},
    };
    use tauri::{AppHandle, Manager};
    use windows::Win32::Foundation::{CloseHandle, HWND};
    use windows::Win32::System::Threading::{OpenEventW, SYNCHRONIZATION_SYNCHRONIZE};
    use windows::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetSystemMetrics, IsIconic, IsWindowVisible, SM_SHUTTINGDOWN,
    };

    #[link(name = "user32")]
    extern "system" {
        fn OpenInputDesktop(flags: u32, inherit: i32, access: u32) -> isize;
        fn CloseDesktop(desk: isize) -> i32;
        fn IsHungAppWindow(hwnd: isize) -> i32;
        fn IsWindowEnabled(hwnd: isize) -> i32;
        fn SendMessageTimeoutW(
            hwnd: isize,
            msg: u32,
            wparam: usize,
            lparam: isize,
            flags: u32,
            timeout: u32,
            result: *mut usize,
        ) -> usize;
    }

    /// Probes the main UI thread's message pump with a 1-second bounded `WM_NULL`.
    /// Only when the UI thread actually pumps messages do we advance `DC.Beat`, ensuring
    /// a UI-thread deadlock is never masked by this background monitor thread.
    fn ui_thread_responsive(raw: isize) -> bool {
        if raw == 0 {
            return false;
        }
        const SMTO_BLOCK: u32 = 0x0001;
        const SMTO_ABORTIFHUNG: u32 = 0x0002;
        let mut out: usize = 0;
        unsafe {
            SendMessageTimeoutW(
                raw,
                0,
                0,
                0,
                SMTO_BLOCK | SMTO_ABORTIFHUNG,
                1000,
                &mut out as *mut usize,
            ) != 0
        }
    }

    fn interactive() -> bool {
        unsafe {
            if GetSystemMetrics(SM_SHUTTINGDOWN) != 0 || GetForegroundWindow().0.is_null() {
                return false;
            }
            let desktop = OpenInputDesktop(0, 0, 0x100);
            if desktop == 0 {
                return false;
            }
            CloseDesktop(desktop);
            true
        }
    }

    fn guarded() -> bool {
        let name =
            windows::core::HSTRING::from(format!(r"Local\DeskCapsule.Ready.{}", session_id()));
        unsafe {
            if let Ok(handle) = OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, false, &name) {
                let _ = CloseHandle(handle);
                return true;
            }
        }
        false
    }

    #[test]
    fn restart_requires_live_session_guard() {
        use windows::Win32::System::Threading::CreateEventW;
        assert!(!guarded());
        let name =
            windows::core::HSTRING::from(format!(r"Local\DeskCapsule.Ready.{}", session_id()));
        unsafe {
            let handle = CreateEventW(None, true, true, &name).unwrap();
            assert!(guarded());
            CloseHandle(handle).unwrap();
        }
        assert!(!guarded());
    }

    fn stale_pixels(hwnd: HWND) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::GetPropW;
        #[link(name = "kernel32")]
        extern "system" {
            fn GetTickCount64() -> u64;
        }
        unsafe {
            let stamp = GetPropW(hwnd, windows::core::w!("DC.Stale")).0 as u64;
            stamp != 0 && GetTickCount64().wrapping_sub(stamp) < 7500
        }
    }

    fn busy(rt: &AppRuntimeState) -> bool {
        rt.exiting.load(Ordering::SeqCst)
            || rt.config_corrupted.load(Ordering::Acquire)
            || rt.active_file_ops.load(Ordering::SeqCst) != 0
    }

    pub fn start(app: AppHandle, rt: Arc<AppRuntimeState>) {
        thread::spawn(move || {
            let mut misses = 0;
            let mut beat = 0usize;
            let mut last = 0;
            let started = Instant::now();
            let mut prior = Instant::now();
            loop {
                thread::sleep(Duration::from_secs(5));
                let gap = prior.elapsed();
                prior = Instant::now();
                let raw = rt.main_hwnd.load(Ordering::Acquire);
                let hwnd = HWND(raw as *mut _);
                publish(raw, "DC.Busy", busy(&rt) as usize);
                if ui_thread_responsive(raw) {
                    beat = beat.wrapping_add(1);
                    publish(raw, "DC.Beat", beat);
                }
                let pulse = PULSE.load(Ordering::Acquire);
                let fresh = pulse != last;
                last = pulse;
                // Give slower/cold-boot systems up to 60s before first frontend pulse triggers Reload
                if pulse == 0 && started.elapsed() < Duration::from_secs(60) {
                    misses = 0;
                    continue;
                }
                if raw == 0
                    || gap > Duration::from_secs(12)
                    || busy(&rt)
                    || !interactive()
                    || occlusion::is_desktop_occluded_by_foreground(raw)
                    || unsafe {
                        IsWindowEnabled(raw) == 0
                            && windows::Win32::UI::WindowsAndMessaging::IsWindow(hwnd).as_bool()
                    }
                {
                    misses = 0;
                    continue;
                }
                let shown = unsafe { IsWindowVisible(hwnd).as_bool() && !IsIconic(hwnd).as_bool() };
                let hung = unsafe { IsHungAppWindow(raw) != 0 };
                let lost = shown && !hung && hit_region::lost_region(raw);
                let stale = stale_pixels(hwnd);
                let action = advance(&mut misses, fresh && shown && !hung && !lost && !stale);
                if action == Action::Wait {
                    continue;
                }
                append_diag_log(
                    &app,
                    &format!("health: {action:?} fresh={fresh} shown={shown} hung={hung} lost_region={lost} stale_pixels={stale}"),
                );
                if action == Action::Restart {
                    if guarded()
                        && crate::persistence::guard_visibility(session_id()).is_some()
                        && interactive()
                        && !busy(&rt)
                        && rt.try_begin_exit().is_ok()
                    {
                        // Drain any in-flight config mutation & layout save before exiting, while
                        // leaving session.lock intact for the independent restart and icon guards.
                        drop(rt.config.lock().unwrap_or_else(|e| e.into_inner()));
                        crate::persistence::wait_for_pending_saves();
                        std::process::exit(72);
                    }
                    append_diag_log(&app, "health: restart withheld (busy or no guard budget)");
                    misses = 0;
                    continue;
                }
                let ui = app.clone();
                let state = rt.clone();
                let _ = app.run_on_main_thread(move || {
                    if busy(&state)
                        || !interactive()
                        || occlusion::is_desktop_occluded_by_foreground(raw)
                    {
                        return;
                    }
                    if !stale
                        && !lost
                        && PULSE.load(Ordering::Acquire) != pulse
                        && unsafe { IsWindowVisible(HWND(raw as *mut _)).as_bool() }
                    {
                        return;
                    }
                    desktop_layer::ensure_desktop_mount(raw);
                    hit_region::rebuild(raw);
                    occlusion::set_webview_suspend_state(&ui, false);
                    if action == Action::Reload {
                        if let Some(win) = ui.get_webview_window("main") {
                            let _ = win.reload();
                        }
                    }
                });
            }
        });
    }
}
#[cfg(windows)]
pub use monitor::start;

#[test]
fn health_escalates_only_after_continuous_failures() {
    let mut n = 0;
    for i in 1..=16 {
        let expected = match i {
            4 => Action::Repair,
            8 => Action::Reload,
            16 => Action::Restart,
            _ => Action::Wait,
        };
        assert_eq!(advance(&mut n, false), expected);
    }
    for _ in 0..20 {
        assert_eq!(advance(&mut n, true), Action::Wait);
        for _ in 0..3 {
            assert_eq!(advance(&mut n, false), Action::Wait);
        }
    }
}
