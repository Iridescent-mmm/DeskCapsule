use crate::state::HitRegionRect;

#[cfg(target_os = "windows")]
mod imp {
    use super::HitRegionRect;
    use crate::win32::desktop_layer::{
        collect_covering_windows, windows_animations_enabled, CoveringWindow,
    };
    use std::collections::{HashMap, HashSet};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock};
    use std::time::{Duration, Instant};
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{
        CombineRgn, CreateRectRgn, CreateRoundRectRgn, DeleteObject, EqualRgn, GetWindowRgn,
        RedrawWindow, SetWindowRgn, HGDIOBJ, HRGN, RDW_ALLCHILDREN, RDW_INVALIDATE, RDW_NOERASE,
        RGN_DIFF, RGN_ERROR, RGN_OR,
    };
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, KillTimer, SetTimer};

    /// Win32 WM_TIMER ID used on the main UI thread to apply deferred `RGN_DIFF`
    /// clipping right after a window's DWM open/unminimize/maximize animation finishes.
    pub const OCCLUSION_SETTLE_TIMER_ID: usize = 0x4443_5431;

    /// Windows 10/11 DWM open / unminimize / maximize / snap animations run ~200-260ms
    /// while `DWMWA_EXTENDED_FRAME_BOUNDS` jumps immediately at t=0. Waiting 340ms lets
    /// DWM composite the animating window smoothly over intact capsules before `RGN_DIFF`
    /// silently carves out its settled interior.
    const DWM_APPEAR_SETTLE_MS: u64 = 340;
    /// Short post-release settle after normal interactive drag/resize (2 compositor frames).
    const MOVESIZE_DROP_SETTLE_MS: u64 = 32;
    /// Sliding debounce for frameless/custom-titlebar windows dragged via raw SetWindowPos
    /// without emitting `EVENT_SYSTEM_MOVESIZESTART`.
    const CONTINUOUS_DRAG_SETTLE_MS: u64 = 150;
    /// Grace window when `EVENT_SYSTEM_MINIMIZESTART` fires just before `IsIconic` flips.
    const MINIMIZE_GRACE_MS: u64 = 160;
    /// Edge movement (physical px) treated as an animated jump (Maximize / Restore / Snap).
    const ANIMATE_JUMP_PX: i32 = 32;
    /// Minimum edge movement (physical px) treated as continuous dragging/resizing.
    const DRAG_MOVE_MIN_PX: i32 = 2;
    /// Safety timeout for `in_movesize` if a dragged window dies without `MOVESIZEEND`.
    const MOVESIZE_STALE_MS: u64 = 15_000;

    static TIMER_ARMED: AtomicBool = AtomicBool::new(false);

    /// Physical-pixel region specification in local window coordinates:
    /// `(left, top, right, bottom, corner_diameter)`.
    type RegionShape = (i32, i32, i32, i32, i32);

    type AppliedSignature = (bool, Vec<RegionShape>, Vec<RegionShape>);

    /// A temporary GDI region. Windows takes ownership only after a successful install.
    struct OwnedRegion(HRGN);

    impl Drop for OwnedRegion {
        fn drop(&mut self) {
            unsafe {
                let _ = DeleteObject(HGDIOBJ::from(self.0));
            }
        }
    }

    impl OwnedRegion {
        fn shape((l, t, r, b, diameter): RegionShape) -> Option<Self> {
            let region = unsafe {
                if diameter > 0 {
                    CreateRoundRectRgn(l, t, r, b, diameter, diameter)
                } else {
                    CreateRectRgn(l, t, r, b)
                }
            };
            if region.0.is_null() {
                None
            } else {
                Some(Self(region))
            }
        }

        fn compose(sig: &AppliedSignature, width: i32, height: i32) -> Option<Self> {
            let bounds = if sig.0 { (width, height) } else { (0, 0) };
            let region = Self::shape((0, 0, bounds.0, bounds.1, 0))?;
            for (shapes, mode) in [(&sig.1, RGN_OR), (&sig.2, RGN_DIFF)] {
                for &shape in shapes {
                    let part = Self::shape(shape)?;
                    if unsafe { CombineRgn(region.0, region.0, part.0, mode) } == RGN_ERROR {
                        return None;
                    }
                }
            }
            Some(region)
        }

        fn install(self, hwnd: HWND) -> bool {
            // Under Windows 10/11 DWM, SetWindowRgn updates the DirectComposition clip
            // geometry immediately even with bRedraw=false, without triggering a GDI
            // WM_ERASEBKGND / WM_PAINT flash across the transparent WebView2 host window.
            if unsafe { SetWindowRgn(hwnd, self.0, false) } == 0 {
                return false;
            }
            std::mem::forget(self);
            true
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct RectI {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    impl RectI {
        fn from_win(r: RECT) -> Self {
            Self {
                left: r.left,
                top: r.top,
                right: r.right,
                bottom: r.bottom,
            }
        }

        fn max_edge_delta(self, other: Self) -> i32 {
            (self.left - other.left)
                .abs()
                .max((self.top - other.top).abs())
                .max((self.right - other.right).abs())
                .max((self.bottom - other.bottom).abs())
        }

        fn intersect(self, other: Self) -> Option<Self> {
            let left = self.left.max(other.left);
            let top = self.top.max(other.top);
            let right = self.right.min(other.right);
            let bottom = self.bottom.min(other.bottom);
            if right > left && bottom > top {
                Some(Self {
                    left,
                    top,
                    right,
                    bottom,
                })
            } else {
                None
            }
        }
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    struct ClipSpec {
        rect: RectI,
        is_maximized: bool,
        corner_radius: i32,
    }

    impl ClipSpec {
        fn from_window(w: &CoveringWindow) -> Self {
            Self {
                rect: RectI::from_win(w.rect),
                is_maximized: w.is_maximized,
                corner_radius: w.corner_radius,
            }
        }

        fn intersect(self, other: Self) -> Option<Self> {
            self.rect.intersect(other.rect).map(|rect| Self {
                rect,
                is_maximized: self.is_maximized && other.is_maximized,
                corner_radius: self.corner_radius.max(other.corner_radius),
            })
        }

        /// Converts a screen-space covering window into a local physical-pixel `RGN_DIFF`
        /// shape. Non-maximized windows are inset by ~2 DIP with a concentric rounded corner
        /// radius so DWM smoothly blends the window's 1px frame, rounded corners, and drop
        /// shadow over frosted-glass capsules while keeping the window body 100% click/bleed proof.
        fn to_local_shape(self, win_rect: RECT, win_w: i32, win_h: i32, scale: f64) -> Option<RegionShape> {
            let inset = if self.is_maximized {
                0
            } else {
                (2.0 * scale).round().max(1.0) as i32
            };
            let screen_l = self.rect.left + inset;
            let screen_t = self.rect.top + inset;
            let screen_r = self.rect.right - inset;
            let screen_b = self.rect.bottom - inset;
            if screen_r <= screen_l + 4 || screen_b <= screen_t + 4 {
                return None;
            }

            let local_l = screen_l - win_rect.left;
            let local_t = screen_t - win_rect.top;
            let local_r = screen_r - win_rect.left;
            let local_b = screen_b - win_rect.top;

            // Must intersect the DeskCapsule window bounds to affect its region.
            if local_r <= 0 || local_b <= 0 || local_l >= win_w || local_t >= win_h {
                return None;
            }

            let inner_rad = if self.is_maximized {
                0
            } else {
                (self.corner_radius - inset).max(0)
            };
            let max_rad = ((local_r - local_l).min(local_b - local_t) / 2).max(0);
            let rad = inner_rad.min(max_rad);

            // Clamp slightly past window bounds (by `rad`) so partially off-screen edges
            // stay square at the monitor edge while keeping GDI coordinates bounded.
            let cl_l = local_l.clamp(-rad, win_w + rad);
            let cl_t = local_t.clamp(-rad, win_h + rad);
            let cl_r = local_r.clamp(-rad, win_w + rad);
            let cl_b = local_b.clamp(-rad, win_h + rad);
            if cl_r <= cl_l || cl_b <= cl_t {
                return None;
            }
            Some((cl_l, cl_t, cl_r, cl_b, rad * 2))
        }
    }

    #[derive(Clone, Debug)]
    struct TrackedWindow {
        spec: ClipSpec,
        /// Portion already guaranteed covered before an in-flight geometry jump
        /// (`old ∩ new`), or `None` when newly appearing / dragging so zero pixels cut early.
        transition_safe: Option<ClipSpec>,
        settle_at: Option<Instant>,
        in_movesize: bool,
    }

    #[derive(Default)]
    struct OcclusionTransitionTracker {
        seeded: bool,
        entries: HashMap<isize, TrackedWindow>,
        active_movesize: HashMap<isize, Instant>,
        recently_minimizing: HashMap<isize, Instant>,
    }

    impl OcclusionTransitionTracker {
        fn notify_movesize(&mut self, hwnd: isize, active: bool, now: Instant) {
            if hwnd == 0 {
                return;
            }
            if active {
                self.active_movesize.insert(hwnd, now);
                if let Some(entry) = self.entries.get_mut(&hwnd) {
                    entry.in_movesize = true;
                    entry.transition_safe = None;
                    entry.settle_at = None;
                }
            } else {
                self.active_movesize.remove(&hwnd);
            }
        }

        fn touch_movesize(
            &mut self,
            hwnd: isize,
            rect: Option<RECT>,
            is_maximized: bool,
            now: Instant,
        ) {
            if let Some(ts) = self.active_movesize.get_mut(&hwnd) {
                *ts = now;
            }
            // Keep the tracked rect synced during active drags so MOVESIZEEND can distinguish
            // a normal drop (delta ~0px -> 32ms settle) from an Aero Snap jump (>=32px -> 340ms).
            if let (Some(r), Some(entry)) = (rect, self.entries.get_mut(&hwnd)) {
                entry.spec.rect = RectI::from_win(r);
                entry.spec.is_maximized = is_maximized;
            }
        }

        fn is_tracked(&self, hwnd: isize) -> bool {
            self.entries.contains_key(&hwnd)
                || self.active_movesize.contains_key(&hwnd)
                || self.recently_minimizing.contains_key(&hwnd)
        }

        fn is_in_movesize(&self, hwnd: isize, now: Instant) -> bool {
            self.active_movesize
                .get(&hwnd)
                .is_some_and(|&ts| now.saturating_duration_since(ts) < Duration::from_millis(MOVESIZE_STALE_MS))
        }

        fn notify_minimizing(&mut self, hwnd: isize, now: Instant) {
            if hwnd == 0 {
                return;
            }
            self.entries.remove(&hwnd);
            self.active_movesize.remove(&hwnd);
            self.recently_minimizing
                .insert(hwnd, now + Duration::from_millis(MINIMIZE_GRACE_MS));
        }

        fn notify_appearing(&mut self, hwnd: isize, force: bool, now: Instant, anim_dur: Duration) {
            if hwnd == 0 {
                return;
            }
            self.recently_minimizing.remove(&hwnd);
            if anim_dur.is_zero() {
                return;
            }
            if force {
                if let Some(entry) = self.entries.get_mut(&hwnd) {
                    entry.transition_safe = None;
                    entry.settle_at = Some(now + anim_dur);
                }
            }
        }

        fn reconcile(
            &mut self,
            windows: &[CoveringWindow],
            now: Instant,
            anim_dur: Duration,
        ) -> (Vec<ClipSpec>, Option<Duration>) {
            // 1. Prune expired minimize graces & stale movesize entries
            self.recently_minimizing.retain(|_, &mut exp| now < exp);
            self.active_movesize.retain(|_, &mut ts| {
                now.saturating_duration_since(ts) < Duration::from_millis(MOVESIZE_STALE_MS)
            });

            // 2. Prune vanished windows immediately so next restore gets a fresh transition
            let visible_set: HashSet<isize> = windows.iter().map(|w| w.hwnd).collect();
            self.entries.retain(|hwnd, _| visible_set.contains(hwnd));
            self.active_movesize
                .retain(|hwnd, _| visible_set.contains(hwnd));

            // 3. Initial boot seeding: windows already sitting on screen are NOT animating
            if !self.seeded {
                self.seeded = true;
                let mut clips = Vec::with_capacity(windows.len());
                for w in windows {
                    let spec = ClipSpec::from_window(w);
                    self.entries.insert(
                        w.hwnd,
                        TrackedWindow {
                            spec,
                            transition_safe: None,
                            settle_at: None,
                            in_movesize: false,
                        },
                    );
                    clips.push(spec);
                }
                return (clips, None);
            }

            let mut clips = Vec::with_capacity(windows.len());
            let mut next_wakeup: Option<Duration> = None;
            let mut bump_wakeup = |dur: Duration| {
                next_wakeup = Some(match next_wakeup {
                    Some(cur) => cur.min(dur),
                    None => dur,
                });
            };

            for w in windows {
                let spec = ClipSpec::from_window(w);

                // Minimize just started (before IsIconic flipped): leave unclipped immediately
                if let Some(&exp) = self.recently_minimizing.get(&w.hwnd) {
                    self.entries.remove(&w.hwnd);
                    bump_wakeup(exp.saturating_duration_since(now));
                    continue;
                }

                let movesize_now = self.active_movesize.contains_key(&w.hwnd);
                if movesize_now {
                    self.entries.insert(
                        w.hwnd,
                        TrackedWindow {
                            spec,
                            transition_safe: None,
                            settle_at: None,
                            in_movesize: true,
                        },
                    );
                    continue;
                }

                let Some(entry) = self.entries.get_mut(&w.hwnd) else {
                    // Brand-new / unminimized / uncloaked window: defer RGN_DIFF during DWM zoom
                    if anim_dur.is_zero() {
                        self.entries.insert(
                            w.hwnd,
                            TrackedWindow {
                                spec,
                                transition_safe: None,
                                settle_at: None,
                                in_movesize: false,
                            },
                        );
                        clips.push(spec);
                    } else {
                        self.entries.insert(
                            w.hwnd,
                            TrackedWindow {
                                spec,
                                transition_safe: None,
                                settle_at: Some(now + anim_dur),
                                in_movesize: false,
                            },
                        );
                        bump_wakeup(anim_dur);
                    }
                    continue;
                };

                let edge_delta = entry.spec.rect.max_edge_delta(spec.rect);
                let max_toggled = entry.spec.is_maximized != spec.is_maximized;

                // Just finished an interactive drag/resize
                if entry.in_movesize {
                    entry.in_movesize = false;
                    let snapped = max_toggled || edge_delta >= ANIMATE_JUMP_PX;
                    let delay = if anim_dur.is_zero() {
                        Duration::ZERO
                    } else if snapped {
                        anim_dur
                    } else {
                        Duration::from_millis(MOVESIZE_DROP_SETTLE_MS)
                    };
                    entry.spec = spec;
                    if delay.is_zero() {
                        entry.settle_at = None;
                        entry.transition_safe = None;
                        clips.push(spec);
                    } else {
                        entry.transition_safe = None;
                        entry.settle_at = Some(now + delay);
                        bump_wakeup(delay);
                    }
                    continue;
                }

                if let Some(deadline) = entry.settle_at {
                    // Still within an active transition window
                    if max_toggled || edge_delta >= ANIMATE_JUMP_PX {
                        // Another large jump occurred mid-transition (e.g. rapid Snap/Maximize)
                        entry.transition_safe = entry
                            .transition_safe
                            .and_then(|safe| safe.intersect(spec));
                        entry.spec = spec;
                        if anim_dur.is_zero() {
                            entry.settle_at = None;
                            entry.transition_safe = None;
                            clips.push(spec);
                        } else {
                            entry.settle_at = Some(now + anim_dur);
                            if let Some(safe) = entry.transition_safe {
                                clips.push(safe);
                            }
                            bump_wakeup(anim_dur);
                        }
                    } else if edge_delta >= DRAG_MOVE_MIN_PX {
                        // Continuous frameless drag without MOVESIZESTART: slide debounce forward
                        entry.transition_safe = entry
                            .transition_safe
                            .and_then(|safe| safe.intersect(spec));
                        entry.spec = spec;
                        let drag_dur = Duration::from_millis(CONTINUOUS_DRAG_SETTLE_MS);
                        let next_deadline = now + drag_dur;
                        let eff = deadline.max(next_deadline);
                        entry.settle_at = Some(eff);
                        if let Some(safe) = entry.transition_safe {
                            clips.push(safe);
                        }
                        bump_wakeup(eff.saturating_duration_since(now));
                    } else if now >= deadline {
                        // Transition complete: silently engage settled RGN_DIFF behind resting window
                        entry.settle_at = None;
                        entry.transition_safe = None;
                        entry.spec = spec;
                        clips.push(spec);
                    } else {
                        // Waiting for DWM animation to finish
                        entry.spec = spec;
                        if let Some(safe) = entry.transition_safe {
                            clips.push(safe);
                        }
                        bump_wakeup(deadline.saturating_duration_since(now));
                    }
                } else {
                    // Currently settled window
                    if (max_toggled || edge_delta >= ANIMATE_JUMP_PX) && !anim_dur.is_zero() {
                        // Animated Maximize / Unmaximize / Win+Arrow Snap:
                        // keep only `old ∩ new` clipped so retreating edges unclip immediately
                        // and expanding edges never guillotine the capsule prematurely.
                        let safe = entry.spec.intersect(spec);
                        entry.spec = spec;
                        entry.transition_safe = safe;
                        entry.settle_at = Some(now + anim_dur);
                        if let Some(s) = safe {
                            clips.push(s);
                        }
                        bump_wakeup(anim_dur);
                    } else if edge_delta >= DRAG_MOVE_MIN_PX {
                        // Frameless/custom-titlebar drag or smooth resize without MOVESIZESTART
                        let safe = entry.spec.intersect(spec);
                        entry.spec = spec;
                        entry.transition_safe = safe;
                        let drag_dur = Duration::from_millis(CONTINUOUS_DRAG_SETTLE_MS);
                        entry.settle_at = Some(now + drag_dur);
                        if let Some(s) = safe {
                            clips.push(s);
                        }
                        bump_wakeup(drag_dur);
                    } else {
                        entry.spec = spec;
                        clips.push(spec);
                    }
                }
            }

            (clips, next_wakeup)
        }

        /// Strictly read-only check safe for the background watchdog thread.
        fn peek_needs_refresh(&self, windows: &[CoveringWindow], now: Instant) -> bool {
            if !self.seeded {
                return !windows.is_empty();
            }
            if self.recently_minimizing.values().any(|&exp| now >= exp) {
                return true;
            }
            if self.active_movesize.values().any(|&ts| {
                now.saturating_duration_since(ts) >= Duration::from_millis(MOVESIZE_STALE_MS)
            }) {
                return true;
            }
            if self
                .entries
                .values()
                .any(|e| e.settle_at.is_some_and(|t| now >= t))
            {
                return true;
            }
            if windows.len() != self.entries.len() {
                return true;
            }
            for w in windows {
                let Some(entry) = self.entries.get(&w.hwnd) else {
                    return true;
                };
                if entry.in_movesize {
                    if !self.active_movesize.contains_key(&w.hwnd) {
                        return true;
                    }
                    continue;
                }
                if entry.spec != ClipSpec::from_window(w) {
                    return true;
                }
            }
            false
        }
    }

    #[derive(Default)]
    struct HitRegionCache {
        initialized: bool,
        passthrough: bool,
        full_window: bool,
        rects: Vec<HitRegionRect>,
        last_sig: Option<AppliedSignature>,
        last_region_check: Option<Instant>,
        tracker: OcclusionTransitionTracker,
    }

    fn cache() -> &'static Mutex<HitRegionCache> {
        static CACHE: OnceLock<Mutex<HitRegionCache>> = OnceLock::new();
        CACHE.get_or_init(|| Mutex::new(HitRegionCache::default()))
    }

    fn current_anim_duration() -> Duration {
        if windows_animations_enabled() {
            Duration::from_millis(DWM_APPEAR_SETTLE_MS)
        } else {
            Duration::ZERO
        }
    }

    pub fn notify_window_movesize(hwnd: isize, active: bool) {
        let mut g = cache().lock().unwrap_or_else(|e| e.into_inner());
        g.tracker.notify_movesize(hwnd, active, Instant::now());
    }

    pub fn touch_window_movesize(hwnd: isize, rect: Option<RECT>, is_maximized: bool) {
        let mut g = cache().lock().unwrap_or_else(|e| e.into_inner());
        g.tracker
            .touch_movesize(hwnd, rect, is_maximized, Instant::now());
    }

    pub fn is_tracked_window(hwnd: isize) -> bool {
        let g = cache().lock().unwrap_or_else(|e| e.into_inner());
        g.tracker.is_tracked(hwnd)
    }

    pub fn is_window_in_movesize(hwnd: isize) -> bool {
        let g = cache().lock().unwrap_or_else(|e| e.into_inner());
        g.tracker.is_in_movesize(hwnd, Instant::now())
    }

    pub fn notify_window_minimizing(hwnd: isize) {
        let mut g = cache().lock().unwrap_or_else(|e| e.into_inner());
        g.tracker.notify_minimizing(hwnd, Instant::now());
    }

    pub fn notify_window_appearing(hwnd: isize, force: bool) {
        let anim_dur = current_anim_duration();
        let mut g = cache().lock().unwrap_or_else(|e| e.into_inner());
        g.tracker
            .notify_appearing(hwnd, force, Instant::now(), anim_dur);
    }

    pub fn on_occlusion_settle_timer(raw_hwnd: isize) {
        TIMER_ARMED.store(false, Ordering::Release);
        refresh_hit_regions_for_occlusion(raw_hwnd);
    }

    unsafe fn sync_settle_timer(hwnd: HWND, next_wakeup: Option<Duration>) {
        if let Some(delay) = next_wakeup {
            let ms = delay.as_millis().saturating_add(10).clamp(16, 2000) as u32;
            let armed = SetTimer(hwnd, OCCLUSION_SETTLE_TIMER_ID, ms, None) != 0;
            TIMER_ARMED.store(armed, Ordering::Release);
        } else if TIMER_ARMED.swap(false, Ordering::AcqRel) {
            let _ = KillTimer(hwnd, OCCLUSION_SETTLE_TIMER_ID);
        }
    }

    /// Updates the cached base hit regions from the frontend and immediately applies
    /// them clipped against any settled application windows covering the desktop.
    /// When `passthrough_enabled` is true and `full_window` is false with an empty `rects`
    /// slice, the window becomes 100% click-through (empty 0x0 HRGN) instead of trapping
    /// clicks across the entire desktop.
    pub fn apply_hit_regions(
        raw_hwnd: isize,
        passthrough_enabled: bool,
        full_window: bool,
        rects: &[HitRegionRect],
    ) {
        if raw_hwnd == 0 {
            return;
        }
        {
            let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
            guard.initialized = true;
            guard.passthrough = passthrough_enabled;
            guard.full_window = full_window;
            guard.rects = rects.to_vec();
        }
        refresh_hit_regions_for_occlusion(raw_hwnd);
    }

    fn build_signature(
        hwnd: HWND,
        passthrough: bool,
        full_window: bool,
        rects: &[HitRegionRect],
        clips: &[ClipSpec],
    ) -> Option<(i32, i32, AppliedSignature)> {
        unsafe {
            let mut win_rect = RECT::default();
            if GetWindowRect(hwnd, &mut win_rect).is_err() {
                return None;
            }
            let win_w = (win_rect.right - win_rect.left).max(1);
            let win_h = (win_rect.bottom - win_rect.top).max(1);

            let dpi = GetDpiForWindow(hwnd);
            let scale = if dpi >= 96 { dpi as f64 / 96.0 } else { 1.0 };
            let to_phys = |v: i32| (v as f64 * scale).round() as i32;

            let full_base = !passthrough || full_window;
            let base_phys: Vec<RegionShape> = if full_base {
                Vec::new()
            } else {
                rects
                    .iter()
                    .map(|r| {
                        (
                            to_phys(r.x),
                            to_phys(r.y),
                            to_phys(r.x + r.width.max(1)),
                            to_phys(r.y + r.height.max(1)),
                            to_phys(r.radius.max(0)) * 2,
                        )
                    })
                    .collect()
            };

            let mut covering_local: Vec<RegionShape> = Vec::with_capacity(clips.len());
            for clip in clips {
                if let Some(shape) = clip.to_local_shape(win_rect, win_w, win_h, scale) {
                    covering_local.push(shape);
                }
            }

            Some((win_w, win_h, (full_base, base_phys, covering_local)))
        }
    }

    /// Compare the entire hit mask, including holes between pods and any window clips.
    /// An explicit empty HRGN passes all clicks through. No HRGN traps the whole desktop.
    fn hybrid_region_changed(hwnd: HWND, sig: &AppliedSignature) -> bool {
        if sig.0 {
            return false;
        }
        let Some(actual) = OwnedRegion::shape((0, 0, 0, 0, 0)) else {
            return false;
        };
        if unsafe { GetWindowRgn(hwnd, actual.0) } == RGN_ERROR {
            return true;
        }
        OwnedRegion::compose(sig, 0, 0)
            .is_some_and(|expected| unsafe { !EqualRgn(actual.0, expected.0).as_bool() })
    }

    /// The background poll only invalidates the cache. All installs stay on the UI thread.
    /// Keep these inexpensive repairs independent of the health monitor's restart policy.
    pub fn needs_occlusion_refresh(raw_hwnd: isize) -> bool {
        if raw_hwnd == 0 {
            return false;
        }
        let snapshot = {
            let mut g = cache().lock().unwrap_or_else(|e| e.into_inner());
            if !g.initialized {
                return false;
            }
            let Some(sig) = &g.last_sig else {
                // Retry failed installs even when the covering windows are unchanged.
                return true;
            };
            if !sig.0
                && !g
                    .last_region_check
                    .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
            {
                let snapshot = sig.clone();
                g.last_region_check = Some(Instant::now());
                Some(snapshot)
            } else {
                None
            }
        };
        if let Some(sig) = snapshot {
            if hybrid_region_changed(HWND(raw_hwnd as *mut _), &sig) {
                let mut g = cache().lock().unwrap_or_else(|e| e.into_inner());
                // A newer layout may have arrived while we were inspecting the window.
                if g.last_sig.as_ref() == Some(&sig) {
                    g.last_sig = None;
                    return true;
                }
            }
        }
        let covering = collect_covering_windows(raw_hwnd);
        let now = Instant::now();
        let g = cache().lock().unwrap_or_else(|e| e.into_inner());
        g.tracker.peek_needs_refresh(&covering, now)
    }

    // An empty window region is legitimate while other windows cover the pods.
    // Only test centers that our last applied clip expected to leave exposed.
    pub fn lost_region(raw: isize) -> bool {
        use windows::Win32::Graphics::Gdi::PtInRegion;
        let Ok(g) = cache().try_lock() else {
            return false;
        };
        let Some((false, base, covers)) = &g.last_sig else {
            return false;
        };
        let expected = base
            .iter()
            .filter_map(|&(l, t, r, b, _)| {
                let (x, y) = (l + (r - l) / 2, t + (b - t) / 2);
                (!covers
                    .iter()
                    .any(|&(a, b, c, d, _)| a <= x && x < c && b <= y && y < d))
                .then_some((x, y))
            })
            .collect::<Vec<_>>();
        drop(g);
        if expected.is_empty() {
            return false;
        }
        let Some(region) = OwnedRegion::shape((0, 0, 0, 0, 0)) else {
            return false;
        };
        unsafe {
            let rgn_type = GetWindowRgn(HWND(raw as *mut _), region.0);
            if rgn_type == RGN_ERROR {
                // Null window region in hybrid mode traps all desktop clicks!
                return true;
            }
            expected
                .iter()
                .all(|&(x, y)| !PtInRegion(region.0, x, y).as_bool())
        }
    }

    pub fn rebuild(raw: isize) {
        cache().lock().unwrap_or_else(|e| e.into_inner()).last_sig = None;
        refresh_hit_regions_for_occlusion(raw);
    }

    /// Recomputes `SetWindowRgn` as `(base_hit_region) \ (settled_covering_windows)`
    /// using `RGN_DIFF` with concentric rounded-corner insets for non-maximized Win11 windows.
    ///
    /// Newly opening, unminimizing, maximizing, or dragged windows stay excluded from (or
    /// safely intersected within) `RGN_DIFF` during their DWM transition animation so native
    /// GPU compositing glides smoothly over intact capsules, and a deterministic `WM_TIMER`
    /// silently engages full `RGN_DIFF` protection right after the animation settles.
    pub fn refresh_hit_regions_for_occlusion(raw_hwnd: isize) {
        if raw_hwnd == 0 {
            return;
        }
        let (initialized, passthrough, full_window, rects) = {
            let g = cache().lock().unwrap_or_else(|e| e.into_inner());
            (g.initialized, g.passthrough, g.full_window, g.rects.clone())
        };
        if !initialized {
            return;
        }

        let covering = collect_covering_windows(raw_hwnd);
        let anim_dur = current_anim_duration();
        let now = Instant::now();
        let (clips, next_wakeup) = {
            let mut g = cache().lock().unwrap_or_else(|e| e.into_inner());
            g.tracker.reconcile(&covering, now, anim_dur)
        };

        let hwnd = HWND(raw_hwnd as *mut _);
        unsafe {
            sync_settle_timer(hwnd, next_wakeup);
        }

        let Some((win_w, win_h, sig)) =
            build_signature(hwnd, passthrough, full_window, &rects, &clips)
        else {
            cache().lock().unwrap_or_else(|e| e.into_inner()).last_sig = None;
            return;
        };

        let (prev_full, prev_covers) = {
            let mut guard = cache().lock().unwrap_or_else(|e| e.into_inner());
            if guard.last_sig.as_ref() == Some(&sig) {
                return;
            }
            let prev = guard
                .last_sig
                .as_ref()
                .map(|s| (s.0, s.2.len()))
                .unwrap_or((false, 0));
            guard.last_sig = None;
            prev
        };

        // Only an explicitly enabled full-window mode may clear the window region.
        // A hybrid layout with no visible pods needs a real, empty region.
        let installed = if sig.0 && sig.2.is_empty() {
            unsafe { SetWindowRgn(hwnd, HRGN::default(), false) != 0 }
        } else {
            OwnedRegion::compose(&sig, win_w, win_h).is_some_and(|region| region.install(hwnd))
        };
        if installed {
            let exposed_expanded = sig.2.len() < prev_covers || (sig.0 && !prev_full);
            cache().lock().unwrap_or_else(|e| e.into_inner()).last_sig = Some(sig);
            if exposed_expanded {
                unsafe {
                    let _ = RedrawWindow(
                        hwnd,
                        None,
                        None,
                        RDW_INVALIDATE | RDW_NOERASE | RDW_ALLCHILDREN,
                    );
                }
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        fn win(hwnd: isize, l: i32, t: i32, r: i32, b: i32, max: bool, rad: i32) -> CoveringWindow {
            CoveringWindow {
                hwnd,
                rect: RECT {
                    left: l,
                    top: t,
                    right: r,
                    bottom: b,
                },
                is_maximized: max,
                corner_radius: rad,
            }
        }

        fn hidden_test_window() -> HWND {
            use windows::core::w;
            use windows::Win32::UI::WindowsAndMessaging::*;
            unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    w!("STATIC"),
                    w!("test"),
                    WS_POPUP,
                    0,
                    0,
                    100,
                    100,
                    None,
                    None,
                    None,
                    None,
                )
                .unwrap()
            }
        }

        #[test]
        fn empty_clip_requires_exposed_pods_to_count_as_lost() {
            use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
            let hwnd = hidden_test_window();
            let raw = hwnd.0 as isize;
            let base = vec![(10, 10, 80, 80, 0)];
            cache().lock().unwrap().last_sig = Some((false, base.clone(), vec![]));
            assert!(OwnedRegion::shape(base[0]).unwrap().install(hwnd));
            assert!(!lost_region(raw));
            assert!(OwnedRegion::shape((0, 0, 0, 0, 0)).unwrap().install(hwnd));
            assert!(lost_region(raw));

            let covered = (false, base, vec![(0, 0, 100, 100, 0)]);
            cache().lock().unwrap().last_sig = Some(covered.clone());
            assert!(!lost_region(raw));
            assert!(!hybrid_region_changed(hwnd, &covered));

            // With an unchanged layout, clearing the HRGN must trigger a UI repair,
            // even if every pod is covered. An uninstalled region is not an empty one.
            assert_ne!(unsafe { SetWindowRgn(hwnd, HRGN::default(), false) }, 0);
            cache().lock().unwrap().initialized = true;
            assert!(needs_occlusion_refresh(raw));
            assert!(cache().lock().unwrap().last_sig.is_none());
            assert!(needs_occlusion_refresh(raw));
            *cache().lock().unwrap() = HitRegionCache::default();
            unsafe { DestroyWindow(hwnd).unwrap() };
        }

        #[test]
        fn hybrid_probe_detects_partial_loss_and_unwanted_desktop_capture() {
            use windows::Win32::UI::WindowsAndMessaging::DestroyWindow;
            let hwnd = hidden_test_window();
            let sig = (
                false,
                vec![(2, 2, 32, 32, 8), (60, 60, 92, 92, 12)],
                vec![(70, 70, 74, 74, 0)],
            );
            assert!(OwnedRegion::compose(&sig, 100, 100).unwrap().install(hwnd));
            assert!(!hybrid_region_changed(hwnd, &sig));
            assert!(OwnedRegion::shape(sig.1[0]).unwrap().install(hwnd));
            assert!(hybrid_region_changed(hwnd, &sig));
            assert!(OwnedRegion::shape((0, 0, 100, 100, 0))
                .unwrap()
                .install(hwnd));
            assert!(hybrid_region_changed(hwnd, &sig));
            assert_ne!(unsafe { SetWindowRgn(hwnd, HRGN::default(), false) }, 0);
            assert!(hybrid_region_changed(hwnd, &sig));
            assert!(!hybrid_region_changed(hwnd, &(true, vec![], vec![])));
            unsafe { DestroyWindow(hwnd).unwrap() };
        }

        #[test]
        fn boot_seeds_existing_windows_as_settled_without_delay() {
            let mut tr = OcclusionTransitionTracker::default();
            let t0 = Instant::now();
            let dur = Duration::from_millis(340);
            let w1 = win(100, 300, 100, 1800, 1200, false, 12);

            let (clips, wakeup) = tr.reconcile(&[w1], t0, dur);
            assert_eq!(clips.len(), 1);
            assert!(wakeup.is_none());
        }

        #[test]
        fn unminimizing_window_defers_clip_during_dwm_animation_then_settles() {
            let mut tr = OcclusionTransitionTracker::default();
            let t0 = Instant::now();
            let dur = Duration::from_millis(340);

            // Seed empty desktop
            let (clips, wakeup) = tr.reconcile(&[], t0, dur);
            assert!(clips.is_empty());
            assert!(wakeup.is_none());

            // User clicks Gemini on taskbar -> window appears at t0 + 10ms
            let w = win(42, 320, 80, 2200, 1400, false, 12);
            let t1 = t0 + Duration::from_millis(10);
            let (clips, wakeup) = tr.reconcile(&[w], t1, dur);
            assert!(clips.is_empty(), "must not prematurely guillotine capsule");
            assert_eq!(wakeup, Some(dur));

            // Mid-animation (150ms later): still unclipped, remaining ~190ms
            let t2 = t1 + Duration::from_millis(150);
            let (clips, wakeup) = tr.reconcile(&[w], t2, dur);
            assert!(clips.is_empty());
            assert_eq!(wakeup, Some(Duration::from_millis(190)));
            assert!(!tr.peek_needs_refresh(&[w], t2));

            // Animation finished (340ms): peek reports ready, reconcile engages RGN_DIFF
            let t3 = t1 + dur;
            assert!(tr.peek_needs_refresh(&[w], t3));
            let (clips, wakeup) = tr.reconcile(&[w], t3, dur);
            assert_eq!(clips.len(), 1);
            assert_eq!(clips[0].rect, RectI::from_win(w.rect));
            assert!(wakeup.is_none());

            // Minimize -> immediately unclipped; next restore gets a fresh 340ms grace
            let t4 = t3 + Duration::from_millis(200);
            let (clips, wakeup) = tr.reconcile(&[], t4, dur);
            assert!(clips.is_empty());
            assert!(wakeup.is_none());

            let t5 = t4 + Duration::from_millis(500);
            let (clips, wakeup) = tr.reconcile(&[w], t5, dur);
            assert!(clips.is_empty());
            assert_eq!(wakeup, Some(dur));
        }

        #[test]
        fn minimize_start_unclips_even_before_is_iconic_flips() {
            let mut tr = OcclusionTransitionTracker::default();
            let t0 = Instant::now();
            let dur = Duration::from_millis(340);
            let w = win(7, 200, 100, 1600, 1100, false, 12);

            let (clips, _) = tr.reconcile(&[w], t0, dur);
            assert_eq!(clips.len(), 1);

            let t1 = t0 + Duration::from_millis(50);
            tr.notify_minimizing(7, t1);
            // Even if collect_covering_windows still returns `w` for a few ms, it is unclipped
            let (clips, wakeup) = tr.reconcile(&[w], t1, dur);
            assert!(clips.is_empty());
            assert!(wakeup.is_some());
        }

        #[test]
        fn maximize_and_unmaximize_preserve_only_safe_intersection() {
            let mut tr = OcclusionTransitionTracker::default();
            let t0 = Instant::now();
            let dur = Duration::from_millis(340);
            let small = win(9, 400, 200, 1400, 1000, false, 12);
            let full = win(9, 0, 0, 2560, 1528, true, 0);

            // Seed small window
            let (clips, _) = tr.reconcile(&[small], t0, dur);
            assert_eq!(clips.len(), 1);

            // Maximize: only old small rect stays clipped during zoom-out; outer area stays intact
            let t1 = t0 + Duration::from_millis(100);
            let (clips, wakeup) = tr.reconcile(&[full], t1, dur);
            assert_eq!(clips.len(), 1);
            assert_eq!(clips[0].rect, RectI::from_win(small.rect));
            assert_eq!(wakeup, Some(dur));

            // Settle maximized
            let t2 = t1 + dur;
            let (clips, wakeup) = tr.reconcile(&[full], t2, dur);
            assert_eq!(clips.len(), 1);
            assert_eq!(clips[0].rect, RectI::from_win(full.rect));
            assert!(wakeup.is_none());

            // Unmaximize: outer area IMMEDIATELY unclips to small rect so retreating edge is smooth
            let t3 = t2 + Duration::from_millis(200);
            let (clips, wakeup) = tr.reconcile(&[small], t3, dur);
            assert_eq!(clips.len(), 1);
            assert_eq!(clips[0].rect, RectI::from_win(small.rect));
            assert_eq!(wakeup, Some(dur));
        }

        #[test]
        fn interactive_drag_and_aero_snap_stay_tear_free() {
            let mut tr = OcclusionTransitionTracker::default();
            let t0 = Instant::now();
            let dur = Duration::from_millis(340);
            let w0 = win(55, 500, 200, 1500, 1000, false, 12);
            let _ = tr.reconcile(&[w0], t0, dur);

            // Begin drag -> immediately unclipped
            let t1 = t0 + Duration::from_millis(50);
            tr.notify_movesize(55, true, t1);
            let (clips, _) = tr.reconcile(&[w0], t1, dur);
            assert!(clips.is_empty());
            assert!(tr.is_in_movesize(55, t1));

            // Move while dragging -> stays unclipped
            let w1 = win(55, 100, 200, 1100, 1000, false, 12);
            let t2 = t1 + Duration::from_millis(60);
            let (clips, _) = tr.reconcile(&[w1], t2, dur);
            assert!(clips.is_empty());

            // Normal drop (no snap jump) -> short 32ms drop settle
            let t3 = t2 + Duration::from_millis(30);
            tr.notify_movesize(55, false, t3);
            let (clips, wakeup) = tr.reconcile(&[w1], t3, dur);
            assert!(clips.is_empty());
            assert_eq!(wakeup, Some(Duration::from_millis(MOVESIZE_DROP_SETTLE_MS)));

            let t4 = t3 + Duration::from_millis(MOVESIZE_DROP_SETTLE_MS);
            let (clips, wakeup) = tr.reconcile(&[w1], t4, dur);
            assert_eq!(clips.len(), 1);
            assert!(wakeup.is_none());

            // Drag to edge + Aero Snap jump -> gets full 340ms snap settle
            let t5 = t4 + Duration::from_millis(50);
            tr.notify_movesize(55, true, t5);
            let _ = tr.reconcile(&[w1], t5, dur);
            let w_snap = win(55, 0, 0, 1280, 1528, false, 12);
            let t6 = t5 + Duration::from_millis(40);
            tr.notify_movesize(55, false, t6);
            let (clips, wakeup) = tr.reconcile(&[w_snap], t6, dur);
            assert!(clips.is_empty());
            assert_eq!(wakeup, Some(dur));
        }

        #[test]
        fn zero_anim_duration_applies_immediately_when_os_animations_disabled() {
            let mut tr = OcclusionTransitionTracker::default();
            let t0 = Instant::now();
            let _ = tr.reconcile(&[], t0, Duration::ZERO);

            let w = win(88, 300, 100, 1600, 1000, false, 12);
            let (clips, wakeup) = tr.reconcile(&[w], t0 + Duration::from_millis(10), Duration::ZERO);
            assert_eq!(clips.len(), 1);
            assert!(wakeup.is_none());
        }

        #[test]
        fn frameless_continuous_drag_debounces_without_cutting_ahead() {
            let mut tr = OcclusionTransitionTracker::default();
            let t0 = Instant::now();
            let dur = Duration::from_millis(340);
            let w0 = win(77, 400, 200, 1200, 900, false, 12);
            let _ = tr.reconcile(&[w0], t0, dur);

            // Drag right by 16px without MOVESIZESTART -> only intersection (416..1200) clipped
            let w1 = win(77, 416, 200, 1216, 900, false, 12);
            let t1 = t0 + Duration::from_millis(20);
            let (clips, wakeup) = tr.reconcile(&[w1], t1, dur);
            assert_eq!(clips.len(), 1);
            assert_eq!(
                clips[0].rect,
                RectI {
                    left: 416,
                    top: 200,
                    right: 1200,
                    bottom: 900
                }
            );
            assert_eq!(wakeup, Some(Duration::from_millis(CONTINUOUS_DRAG_SETTLE_MS)));

            // Continue dragging right by another 16px -> safe rect narrows further, never cuts ahead
            let w2 = win(77, 432, 200, 1232, 900, false, 12);
            let t2 = t1 + Duration::from_millis(20);
            let (clips, wakeup) = tr.reconcile(&[w2], t2, dur);
            assert_eq!(clips.len(), 1);
            assert_eq!(
                clips[0].rect,
                RectI {
                    left: 432,
                    top: 200,
                    right: 1200,
                    bottom: 900
                }
            );
            assert!(wakeup.is_some());

            // Drag stops -> settles cleanly after debounce to final rect w2
            let t3 = t2 + Duration::from_millis(CONTINUOUS_DRAG_SETTLE_MS);
            let (clips, wakeup) = tr.reconcile(&[w2], t3, dur);
            assert_eq!(clips.len(), 1);
            assert_eq!(clips[0].rect, RectI::from_win(w2.rect));
            assert!(wakeup.is_none());
        }

        #[test]
        fn rounded_inset_preserves_win11_corners_and_leaves_maximized_flush() {
            let win_rect = RECT {
                left: 0,
                top: 0,
                right: 2560,
                bottom: 1528,
            };
            // Normal Win11 window at 150% DPI (12px corner radius, 3px inset -> 9px inner rad = 18px diam)
            let normal = ClipSpec {
                rect: RectI {
                    left: 600,
                    top: 200,
                    right: 1800,
                    bottom: 1200,
                },
                is_maximized: false,
                corner_radius: 12,
            };
            assert_eq!(
                normal.to_local_shape(win_rect, 2560, 1528, 1.5),
                Some((603, 203, 1797, 1197, 18))
            );

            // Maximized window has 0 inset and 0 corner radius
            let max = ClipSpec {
                rect: RectI {
                    left: 0,
                    top: 0,
                    right: 2560,
                    bottom: 1528,
                },
                is_maximized: true,
                corner_radius: 0,
            };
            assert_eq!(
                max.to_local_shape(win_rect, 2560, 1528, 1.5),
                Some((0, 0, 2560, 1528, 0))
            );
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::HitRegionRect;

    pub fn apply_hit_regions(
        _raw_hwnd: isize,
        _passthrough_enabled: bool,
        _full_window: bool,
        _rects: &[HitRegionRect],
    ) {
    }

    pub fn needs_occlusion_refresh(_raw_hwnd: isize) -> bool {
        false
    }

    pub fn refresh_hit_regions_for_occlusion(_raw_hwnd: isize) {}
}

pub use imp::{apply_hit_regions, needs_occlusion_refresh, refresh_hit_regions_for_occlusion};
#[cfg(windows)]
pub use imp::{
    is_tracked_window, is_window_in_movesize, lost_region, notify_window_appearing,
    notify_window_minimizing, notify_window_movesize, on_occlusion_settle_timer, rebuild,
    touch_window_movesize, OCCLUSION_SETTLE_TIMER_ID,
};
