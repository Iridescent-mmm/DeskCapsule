use std::collections::HashSet;

/// Computes the canonical physical-pixel grid anchor modulo `step` from sampled
/// `SysListView32` item positions (`GetItemPosition` / `LVM_GETITEMPOSITION`).
/// Wraps values near `step` back into `[-step/4, 3*step/4)` so slight negative offsets
/// never split the median across the `0 / step` boundary.
pub(crate) fn compute_grid_anchor(coords: &[i32], step: i32) -> i32 {
    if coords.is_empty() || step <= 0 {
        return 0;
    }
    let quarter = step / 4;
    let mut residues: Vec<i32> = coords
        .iter()
        .map(|&v| {
            let mut r = v.rem_euclid(step);
            if r >= step - quarter {
                r -= step;
            }
            r
        })
        .collect();
    residues.sort_unstable();
    residues[residues.len() / 2]
}

pub(crate) fn point_to_cell(
    pt_x: i32,
    pt_y: i32,
    anchor_x: i32,
    anchor_y: i32,
    step_x: i32,
    step_y: i32,
) -> (u32, u32) {
    let sx = step_x.max(1) as f64;
    let sy = step_y.max(1) as f64;
    let col = ((pt_x - anchor_x) as f64 / sx).round().max(0.0) as u32;
    let row = ((pt_y - anchor_y) as f64 / sy).round().max(0.0) as u32;
    (col, row)
}

pub(crate) fn cell_to_point(
    col: u32,
    row: u32,
    anchor_x: i32,
    anchor_y: i32,
    step_x: i32,
    step_y: i32,
) -> (i32, i32) {
    (
        anchor_x + (col as i32) * step_x.max(1),
        anchor_y + (row as i32) * step_y.max(1),
    )
}

/// Finds the next free grid cell in Explorer's column-major order starting from
/// `(from_col, from_row)` forward so displaced icons never jump backward into slots
/// the user intentionally left empty earlier in the desktop; falls back to scanning
/// from `(0, 0)` if all cells after `(from_col, from_row)` are taken.
pub(crate) fn find_next_free_cell(
    from_col: u32,
    from_row: u32,
    cols: u32,
    rows: u32,
    reserved: &HashSet<(u32, u32)>,
) -> Option<(u32, u32)> {
    let cols = cols.max(1);
    let rows = rows.max(1);
    let start_col = from_col.min(cols - 1);
    let start_row = from_row.min(rows - 1);

    for col in start_col..cols {
        let r0 = if col == start_col { start_row + 1 } else { 0 };
        for row in r0..rows {
            if !reserved.contains(&(col, row)) {
                return Some((col, row));
            }
        }
    }
    for col in 0..=start_col {
        let r_end = if col == start_col { start_row } else { rows };
        for row in 0..r_end {
            if !reserved.contains(&(col, row)) {
                return Some((col, row));
            }
        }
    }
    None
}

#[cfg(target_os = "windows")]
mod imp {
    use super::{cell_to_point, compute_grid_anchor, find_next_free_cell, point_to_cell};
    use crate::state::{DesktopGridMetrics, WorkAreaRect};
    use crate::win32::desktop_layer::{find_desktop_host, get_work_area};
    use std::collections::HashSet;
    use std::path::Path;
    use windows::core::{w, Interface, PCWSTR, VARIANT};
    use windows::Win32::Foundation::{HWND, LPARAM, POINT, S_FALSE, S_OK, WPARAM};
    use windows::Win32::Graphics::Gdi::{ClientToScreen, InvalidateRect, ScreenToClient};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IServiceProvider,
        CLSCTX_ALL, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON};
    use windows::Win32::UI::Shell::Common::{ITEMIDLIST, STRRET};
    use windows::Win32::UI::Shell::{
        IFolderView, IFolderView2, IShellBrowser, IShellFolder, IShellView, IShellWindows,
        SID_STopLevelBrowser, ShellWindows, StrRetToBufW, FOLDERVIEWMODE, SHGDNF, SHGDN_FORPARSING,
        SHGDN_INFOLDER, SVGIO_ALLVIEW, SVSI_POSITIONITEM, SWC_DESKTOP, SWFO_NEEDDISPATCH,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetWindowLongPtrW, IsWindowVisible, SendMessageTimeoutW, ShowWindowAsync,
        GWL_STYLE, SMTO_ABORTIFHUNG, SMTO_NORMAL, SW_HIDE, SW_SHOW,
    };

    const EXPLORER_MSG_TIMEOUT_MS: u32 = 400;
    const EXPLORER_COM_TIMEOUT_MS: u64 = 650;
    const EXPLORER_DEGRADED_COOLDOWN_MS: u64 = 3000;

    fn now_epoch_ms() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0)
    }

    /// Runs a cross-process Explorer COM operation (`IShellWindows`/`IFolderView`) on an
    /// isolated worker thread with a strict timeout, single-flight concurrency guard, and
    /// degraded-mode backoff if Explorer stalls or restarts — ensuring `occlusion.rs` and
    /// Tauri commands can NEVER hang indefinitely.
    fn run_explorer_com_bounded<R, F>(timeout_ms: u64, f: F) -> Option<R>
    where
        R: Send + 'static,
        F: FnOnce() -> Option<R> + Send + 'static,
    {
        use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
        static COM_BUSY: AtomicBool = AtomicBool::new(false);
        static BACKOFF_UNTIL_MS: AtomicU64 = AtomicU64::new(0);

        let now = now_epoch_ms();
        if now < BACKOFF_UNTIL_MS.load(Ordering::Acquire) {
            return None;
        }
        if COM_BUSY.swap(true, Ordering::AcqRel) {
            return None;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        if std::thread::Builder::new()
            .name("dc-explorer-com".into())
            .spawn(move || {
                struct Reset;
                impl Drop for Reset {
                    fn drop(&mut self) {
                        COM_BUSY.store(false, Ordering::Release);
                    }
                }
                let _reset = Reset;
                let _ = tx.send(f());
            })
            .is_err()
        {
            COM_BUSY.store(false, Ordering::Release);
            return None;
        }
        match rx.recv_timeout(std::time::Duration::from_millis(timeout_ms)) {
            Ok(res) => res,
            Err(_) => {
                BACKOFF_UNTIL_MS.store(
                    now_epoch_ms().saturating_add(EXPLORER_DEGRADED_COOLDOWN_MS),
                    Ordering::Release,
                );
                if let Some(dir) = crate::persistence::default_diag_log_dir() {
                    crate::persistence::append_diag_log_to_dir(
                        &dir,
                        "WARN: Explorer COM call timed out; entering 3s degraded backoff",
                    );
                }
                None
            }
        }
    }

    /// Bounded-timeout cross-process ListView message wrapper so a hung or restarting
    /// `explorer.exe` can never freeze DeskCapsule indefinitely.
    unsafe fn send_lv_msg_timeout(
        lv: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> Option<usize> {
        let mut result: usize = 0;
        let ok = SendMessageTimeoutW(
            lv,
            msg,
            wparam,
            lparam,
            SMTO_ABORTIFHUNG | SMTO_NORMAL,
            EXPLORER_MSG_TIMEOUT_MS,
            Some(&mut result as *mut _),
        );
        if ok.0 != 0 {
            Some(result)
        } else {
            None
        }
    }

    const LVS_AUTOARRANGE: u32 = 0x0100;

    const LVM_GETITEMSPACING: u32 = 0x1000 + 51;

    struct OwnedPidl(*mut ITEMIDLIST);

    impl Drop for OwnedPidl {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    CoTaskMemFree(Some(self.0 as *const _));
                }
            }
        }
    }

    pub fn find_sys_listview() -> Option<HWND> {
        let (_, defview) = find_desktop_host()?;
        if defview.0.is_null() {
            return None;
        }
        unsafe {
            let listview = FindWindowExW(
                defview,
                HWND::default(),
                w!("SysListView32"),
                PCWSTR::null(),
            )
            .ok()?;
            if listview.0.is_null() {
                None
            } else {
                Some(listview)
            }
        }
    }

    pub fn is_native_desktop_icons_visible() -> bool {
        if let Some(lv) = find_sys_listview() {
            unsafe { IsWindowVisible(lv).as_bool() }
        } else {
            true
        }
    }

    pub fn set_native_desktop_icons_visible(visible: bool) -> bool {
        if let Some(lv) = find_sys_listview() {
            unsafe {
                if IsWindowVisible(lv).as_bool() == visible {
                    return true;
                }
                let cmd = if visible { SW_SHOW } else { SW_HIDE };
                let _ = ShowWindowAsync(lv, cmd);
            }
            return true;
        }
        false
    }

    fn strip_shortcut_ext(name: &str) -> String {
        let lower = name.to_ascii_lowercase();
        if lower.ends_with(".lnk") || lower.ends_with(".url") {
            Path::new(name)
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or(name)
                .to_string()
        } else {
            name.to_string()
        }
    }

    fn get_lv_spacing_phys(lv: HWND) -> (i32, i32, f64) {
        unsafe {
            let dpi = GetDpiForWindow(lv);
            let scale = if dpi >= 96 { dpi as f64 / 96.0 } else { 1.0 };
            let spacing = send_lv_msg_timeout(lv, LVM_GETITEMSPACING, WPARAM(0), LPARAM(0))
                .unwrap_or(0) as u32;
            let raw_cx = (spacing & 0xFFFF) as i32;
            let raw_cy = ((spacing >> 16) & 0xFFFF) as i32;
            let step_x = if raw_cx >= 48 {
                raw_cx
            } else {
                (104.0 * scale).round() as i32
            };
            let step_y = if raw_cy >= 48 {
                raw_cy
            } else {
                (108.0 * scale).round() as i32
            };
            (step_x, step_y, scale)
        }
    }

    /// Runs a closure with Windows Explorer's official Desktop `IShellView` and
    /// `IFolderView` COM interfaces. Positioning icons via `IFolderView::SelectAndPositionItems`
    /// followed by `IShellView::SaveViewState` updates Explorer's internal view state and
    /// persists icon coordinates into Windows' `Bags\1\Desktop\IconLayouts` registry so
    /// desktop layouts survive reboots intact.
    fn with_desktop_folder_view<F, R>(f: F) -> Option<R>
    where
        F: FnOnce(&IShellView, &IFolderView) -> Option<R>,
    {
        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let need_uninit = hr == S_OK || hr == S_FALSE;
            let res = (|| -> Option<R> {
                let shell_windows: IShellWindows =
                    CoCreateInstance(&ShellWindows, None, CLSCTX_ALL).ok()?;
                let empty = VARIANT::default();
                let mut hwnd_out: i32 = 0;
                let disp = shell_windows
                    .FindWindowSW(
                        &empty,
                        &empty,
                        SWC_DESKTOP,
                        &mut hwnd_out,
                        SWFO_NEEDDISPATCH,
                    )
                    .ok()?;
                let sp: IServiceProvider = disp.cast().ok()?;
                let browser: IShellBrowser = sp.QueryService(&SID_STopLevelBrowser).ok()?;
                let shell_view: IShellView = browser.QueryActiveShellView().ok()?;
                let folder_view: IFolderView = shell_view.cast().ok()?;
                f(&shell_view, &folder_view)
            })();
            if need_uninit {
                CoUninitialize();
            }
            res
        }
    }

    unsafe fn folder_view_spacing(folder_view: &IFolderView, lv: HWND) -> (i32, i32, f64) {
        let (lv_sx, lv_sy, scale) = get_lv_spacing_phys(lv);
        let mut sp = POINT::default();
        if folder_view.GetSpacing(&mut sp).is_ok() && sp.x >= 48 && sp.y >= 48 {
            (sp.x, sp.y, scale)
        } else {
            (lv_sx, lv_sy, scale)
        }
    }

    unsafe fn pidl_display_name(
        folder: &IShellFolder,
        pidl: *const ITEMIDLIST,
        flags: windows::Win32::UI::Shell::SHGDNF,
    ) -> Option<String> {
        let mut strret = STRRET::default();
        folder.GetDisplayNameOf(pidl, flags, &mut strret).ok()?;
        let mut buf = [0u16; 520];
        StrRetToBufW(&mut strret, Some(pidl), &mut buf).ok()?;
        let nul = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        Some(String::from_utf16_lossy(&buf[..nul]))
    }

    struct FolderViewSnapshot {
        items: Vec<(OwnedPidl, POINT)>,
        step_x: i32,
        step_y: i32,
    }

    /// Reads every desktop icon's `(OwnedPidl, POINT)` through `IFolderView` along with
    /// the canonical physical grid spacing `(step_x, step_y)`.
    unsafe fn snapshot_folder_view_items(
        folder_view: &IFolderView,
        lv: HWND,
    ) -> Option<FolderViewSnapshot> {
        let count = folder_view.ItemCount(SVGIO_ALLVIEW).ok()?;
        if !(0..=100_000).contains(&count) {
            return None;
        }
        let (step_x, step_y, _) = folder_view_spacing(folder_view, lv);
        let mut items = Vec::with_capacity(count as usize);

        for i in 0..count {
            let Ok(pidl) = folder_view.Item(i) else {
                continue;
            };
            if pidl.is_null() {
                continue;
            }
            let owned = OwnedPidl(pidl);
            if let Ok(pt) = folder_view.GetItemPosition(owned.0) {
                items.push((owned, pt));
            }
        }
        Some(FolderViewSnapshot {
            items,
            step_x,
            step_y,
        })
    }

    /// Computes the primary monitor work-area offset inside `SysListView32` client space
    /// (`base_x = work_left - lv_origin.x`, `base_y = work_top - lv_origin.y`) and filters
    /// anchor computation to primary-monitor icons so secondary monitors placed to the left
    /// or above primary (or top/left taskbars) never skew grid coordinates or evictions.
    unsafe fn work_base_in_listview(lv: HWND, work_left: i32, work_top: i32) -> Option<(i32, i32)> {
        let mut origin = POINT::default();
        if !ClientToScreen(lv, &mut origin).as_bool() {
            return None;
        }
        Some((work_left - origin.x, work_top - origin.y))
    }

    fn is_point_in_primary_work(
        pt: POINT,
        base_x: i32,
        base_y: i32,
        work: &WorkAreaRect,
        step_x: i32,
        step_y: i32,
    ) -> bool {
        let rel_x = pt.x - base_x;
        let rel_y = pt.y - base_y;
        rel_x >= -(step_x / 2)
            && rel_x < work.width + (step_x / 2)
            && rel_y >= -(step_y / 2)
            && rel_y < work.height + (step_y / 2)
    }

    fn primary_anchor_from_items(
        items: &[(OwnedPidl, POINT)],
        base_x: i32,
        base_y: i32,
        work: &WorkAreaRect,
        step_x: i32,
        step_y: i32,
    ) -> (i32, i32) {
        let mut xs = Vec::new();
        let mut ys = Vec::new();
        for (_, pt) in items {
            if is_point_in_primary_work(*pt, base_x, base_y, work, step_x, step_y) {
                xs.push(pt.x - base_x);
                ys.push(pt.y - base_y);
            }
        }
        if xs.is_empty() {
            return (0, 0);
        }
        (
            compute_grid_anchor(&xs, step_x),
            compute_grid_anchor(&ys, step_y),
        )
    }

    fn grid_dims_for_work(
        work: &WorkAreaRect,
        local_anchor_x: i32,
        local_anchor_y: i32,
        step_x: i32,
        step_y: i32,
    ) -> (u32, u32) {
        // Never place icons behind the taskbar or onto a secondary monitor: clamp strictly
        // to the primary monitor's visible work area.
        let usable_w = (work.width.max(step_x) - local_anchor_x.max(0)).max(step_x);
        let usable_h = (work.height.max(step_y) - local_anchor_y.max(0)).max(step_y);
        let cols = (usable_w / step_x.max(1)).max(1) as u32;
        let rows = (usable_h / step_y.max(1)).max(1) as u32;
        (cols, rows)
    }

    fn position_desktop_icon_via_com(
        lv: HWND,
        target_full: &str,
        target_stem: &str,
        screen_x: i32,
        screen_y: i32,
        capsule_cells: &[(u32, u32)],
    ) -> Option<bool> {
        with_desktop_folder_view(|shell_view, folder_view| unsafe {
            let folder: IShellFolder = folder_view.GetFolder().ok()?;
            let FolderViewSnapshot {
                items,
                step_x,
                step_y,
                ..
            } = snapshot_folder_view_items(folder_view, lv)?;

            let mut found_idx: Option<usize> = None;
            for (idx, (owned, _)) in items.iter().enumerate() {
                let disp = pidl_display_name(&folder, owned.0, SHGDN_INFOLDER)
                    .unwrap_or_default()
                    .trim()
                    .to_ascii_lowercase();
                let disp_stem = strip_shortcut_ext(&disp);
                let parse = pidl_display_name(
                    &folder,
                    owned.0,
                    SHGDNF(SHGDN_INFOLDER.0 | SHGDN_FORPARSING.0),
                )
                .unwrap_or_default()
                .trim()
                .to_ascii_lowercase();
                let parse_stem = strip_shortcut_ext(&parse);

                if disp == target_full
                    || disp == target_stem
                    || disp_stem == target_stem
                    || parse == target_full
                    || parse == target_stem
                    || parse_stem == target_stem
                {
                    found_idx = Some(idx);
                    break;
                }
            }

            let idx = found_idx?;
            let work = get_work_area();
            let (base_x, base_y) = work_base_in_listview(lv, work.left, work.top)?;
            let (local_ax, local_ay) =
                primary_anchor_from_items(&items, base_x, base_y, &work, step_x, step_y);
            let (cols, rows) = grid_dims_for_work(&work, local_ax, local_ay, step_x, step_y);

            let mut client_pt = POINT {
                x: screen_x,
                y: screen_y,
            };
            let _ = ScreenToClient(lv, &mut client_pt);
            // Snap drop center onto the nearest canonical primary-monitor desktop grid cell
            let desired_col =
                (((client_pt.x - base_x - local_ax - step_x / 2) as f64) / (step_x as f64))
                    .round()
                    .clamp(0.0, (cols.saturating_sub(1)) as f64) as u32;
            let desired_row =
                (((client_pt.y - base_y - local_ay - step_y / 2) as f64) / (step_y as f64))
                    .round()
                    .clamp(0.0, (rows.saturating_sub(1)) as f64) as u32;

            let mut occupied: HashSet<(u32, u32)> = HashSet::new();
            for (j, (_, pt)) in items.iter().enumerate() {
                if j == idx || !is_point_in_primary_work(*pt, base_x, base_y, &work, step_x, step_y)
                {
                    continue;
                }
                occupied.insert(point_to_cell(
                    pt.x - base_x,
                    pt.y - base_y,
                    local_ax,
                    local_ay,
                    step_x,
                    step_y,
                ));
            }
            for &c in capsule_cells {
                occupied.insert(c);
            }

            let mut chosen = (desired_col, desired_row);
            if occupied.contains(&chosen) {
                'ring: for ring in 1i32..=8 {
                    for dy in -ring..=ring {
                        for dx in -ring..=ring {
                            if dx.abs() != ring && dy.abs() != ring {
                                continue;
                            }
                            let nc = (desired_col as i32 + dx).clamp(0, cols as i32 - 1) as u32;
                            let nr = (desired_row as i32 + dy).clamp(0, rows as i32 - 1) as u32;
                            if !occupied.contains(&(nc, nr)) {
                                chosen = (nc, nr);
                                break 'ring;
                            }
                        }
                    }
                }
            }

            if occupied.contains(&chosen) {
                if let Some(fallback) =
                    find_next_free_cell(desired_col, desired_row, cols, rows, &occupied)
                {
                    chosen = fallback;
                } else {
                    return Some(false);
                }
            }
            let (lpx, lpy) =
                cell_to_point(chosen.0, chosen.1, local_ax, local_ay, step_x, step_y);
            let dest_pt = POINT {
                x: base_x + lpx,
                y: base_y + lpy,
            };
            let pidl_ptr = items[idx].0 .0 as *const ITEMIDLIST;
            folder_view
                .SelectAndPositionItems(1, &pidl_ptr, Some(&dest_pt), SVSI_POSITIONITEM.0 as u32)
                .ok()?;
            let _ = shell_view.SaveViewState();
            let _ = InvalidateRect(lv, None, true);
            Some(true)
        })
    }

    /// Moves a native Windows desktop icon inside Explorer's desktop view to the
    /// exact grid cell where the user released the mouse (avoiding both existing native
    /// icons and DeskCapsule capsules), persisting via `SaveViewState`.
    pub fn position_desktop_icon(
        item_name: &str,
        screen_x: i32,
        screen_y: i32,
        capsule_cells: &[(u32, u32)],
    ) -> bool {
        let Some(lv) = find_sys_listview() else {
            return false;
        };

        let target_full = item_name.trim().to_ascii_lowercase();
        let target_stem = strip_shortcut_ext(item_name).trim().to_ascii_lowercase();
        if target_stem.is_empty() {
            return false;
        }

        let capsule_vec = capsule_cells.to_vec();
        let lv_raw = lv.0 as isize;
        run_explorer_com_bounded(EXPLORER_COM_TIMEOUT_MS, move || {
            position_desktop_icon_via_com(
                HWND(lv_raw as *mut _),
                &target_full,
                &target_stem,
                screen_x,
                screen_y,
                &capsule_vec,
            )
        })
        .unwrap_or(false)
    }

    #[cfg(test)]
    static FRESH_SCANS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

    #[cfg(test)]
    #[test]
    #[ignore = "needs an interactive Windows Explorer desktop"]
    fn live_grid_scan_stability() {
        use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};
        let handles = || {
            let mut n = 0;
            unsafe {
                GetProcessHandleCount(GetCurrentProcess(), &mut n).unwrap();
            }
            n
        };
        let work = crate::win32::desktop_layer::get_work_area();
        let mut baseline = 0;
        let mut times = Vec::new();
        for i in 1..=100 {
            let start = std::time::Instant::now();
            let grid = get_desktop_grid_metrics(work.left, work.top);
            times.push(start.elapsed().as_millis());
            assert!(
                grid.cell_w.is_finite()
                    && grid.cell_w > 0.
                    && grid.cell_h.is_finite()
                    && grid.cell_h > 0.
            );
            std::thread::sleep(std::time::Duration::from_millis(100));
            if i == 10 {
                baseline = handles();
            }
            if i % 10 == 0 {
                println!("scan {i}: handles={}", handles());
            }
        }
        times.sort();
        let fresh = FRESH_SCANS.load(std::sync::atomic::Ordering::Relaxed);
        println!("fresh={fresh} p95={}ms max={}ms", times[94], times[99]);
        assert!(fresh >= 95);
        assert!(handles() <= baseline + 12);
    }

    // Only one outstanding COM scan. Returning the last complete snapshot on timeout
    // keeps the caller responsive without abandoning resources on the worker thread.
    pub fn get_desktop_grid_metrics(work_left: i32, work_top: i32) -> DesktopGridMetrics {
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Mutex,
        };
        static LAST: Mutex<Option<(i32, i32, DesktopGridMetrics)>> = Mutex::new(None);
        static BUSY: AtomicBool = AtomicBool::new(false);
        let cached = || {
            LAST.lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .filter(|(x, y, _)| (*x, *y) == (work_left, work_top))
                .map(|(_, _, m)| m.clone())
                .unwrap_or_default()
        };
        if BUSY.swap(true, Ordering::AcqRel) {
            return cached();
        }
        let (tx, rx) = std::sync::mpsc::channel();
        if std::thread::Builder::new()
            .name("desktop-grid".into())
            .spawn(move || {
                struct Reset;
                impl Drop for Reset {
                    fn drop(&mut self) {
                        BUSY.store(false, Ordering::Release);
                    }
                }
                let _reset = Reset;
                if let Some(m) = read_grid(work_left, work_top) {
                    #[cfg(test)]
                    FRESH_SCANS.fetch_add(1, Ordering::Relaxed);
                    *LAST.lock().unwrap_or_else(|e| e.into_inner()) =
                        Some((work_left, work_top, m.clone()));
                    let _ = tx.send(m);
                }
            })
            .is_err()
        {
            BUSY.store(false, Ordering::Release);
            return cached();
        }
        rx.recv_timeout(std::time::Duration::from_millis(400))
            .unwrap_or_else(|_| cached())
    }

    fn read_grid(work_left: i32, work_top: i32) -> Option<DesktopGridMetrics> {
        let lv = find_sys_listview()?;
        with_desktop_folder_view(|_, view| unsafe {
            let auto_arrange = (GetWindowLongPtrW(lv, GWL_STYLE) as u32 & LVS_AUTOARRANGE) != 0;
            let snapshot = snapshot_folder_view_items(view, lv)?;
            let (step_x, step_y) = (snapshot.step_x, snapshot.step_y);
            let scale = (GetDpiForWindow(lv) as f64 / 96.0).max(1.0);
            let (cell_w, cell_h) = (step_x as f64 / scale, step_y as f64 / scale);
            let mut size = 48i32;
            if let Ok(v) = view.cast::<IFolderView2>() {
                let mut mode = FOLDERVIEWMODE::default();
                let _ = v.GetViewModeAndIconSize(&mut mode, &mut size);
            }
            // IFolderView2::GetViewModeAndIconSize reports 96-DPI logical icon size
            // (e.g. 32 small, 48 medium, 96 large), NOT physical pixels — never divide
            // by DPI `scale` or capsules drift ~12-18px off-grid at 150%/200% scaling!
            let side = (size as f64).clamp(16.0, 256.0);
            let (base_x, base_y) = work_base_in_listview(lv, work_left, work_top)?;
            let work = get_work_area();
            let primary_positions: Vec<POINT> = snapshot
                .items
                .iter()
                .map(|(_, pt)| *pt)
                .filter(|pt| is_point_in_primary_work(*pt, base_x, base_y, &work, step_x, step_y))
                .collect();
            let icon_centers: Vec<_> = primary_positions
                .iter()
                .map(|p| {
                    (
                        (p.x - base_x) as f64 / scale + side * 0.5,
                        (p.y - base_y) as f64 / scale,
                        side,
                    )
                })
                .collect();
            if icon_centers.is_empty() {
                return Some(DesktopGridMetrics {
                    cell_w,
                    cell_h,
                    auto_arrange,
                    ..DesktopGridMetrics::default()
                });
            }

            // Pick canonical visual grid origin from the sampled primary-monitor icon rects.
            // Keep origin_x >= 0 and origin_y >= -icon_top + 2 so row-0 capsules & probes
            // never clip above the top/left viewport border (e.g. with top/left taskbar).
            let icon_top = 6.0;
            let mut origin_xs: Vec<f64> = icon_centers
                .iter()
                .map(|(cx, _, _)| {
                    let mut ox = (*cx - cell_w * 0.5).rem_euclid(cell_w);
                    if ox > cell_w * 0.65 {
                        ox -= cell_w;
                    }
                    ox.max(0.0)
                })
                .collect();
            let mut origin_ys: Vec<f64> = icon_centers
                .iter()
                .map(|(_, top, _)| {
                    let mut oy = (*top - icon_top).rem_euclid(cell_h);
                    if oy > cell_h * 0.75 {
                        oy -= cell_h;
                    }
                    oy.max(-icon_top + 2.0)
                })
                .collect();
            let mut heights: Vec<f64> = icon_centers.iter().map(|(_, _, h)| *h).collect();

            origin_xs.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            origin_ys.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
            heights.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));

            let origin_x = (origin_xs[origin_xs.len() / 2] * 10.0).round() / 10.0;
            let origin_y = (origin_ys[origin_ys.len() / 2] * 10.0).round() / 10.0;
            let icon_h = heights[heights.len() / 2];
            let pod_size = icon_h.clamp(48.0, 62.0).round();

            let (local_ax, local_ay) =
                primary_anchor_from_items(&snapshot.items, base_x, base_y, &work, step_x, step_y);
            let mut seen = HashSet::new();
            let occupied_cells = primary_positions
                .iter()
                .map(|pt| {
                    point_to_cell(
                        pt.x - base_x,
                        pt.y - base_y,
                        local_ax,
                        local_ay,
                        step_x,
                        step_y,
                    )
                })
                .filter(|cell| seen.insert(*cell))
                .collect();
            Some(DesktopGridMetrics {
                origin_x,
                origin_y,
                cell_w,
                cell_h,
                icon_top,
                pod_size,
                shortcut_size: pod_size,
                occupied_cells,
                auto_arrange,
            })
        })
    }

    /// Moves a native Windows desktop icon currently at grid `(from_col, from_row)` to
    /// `(to_col, to_row)` via Explorer's `IFolderView::SelectAndPositionItems` +
    /// `IShellView::SaveViewState` so the new coordinate persists cleanly across reboots.
    /// Returns `false` if Explorer has auto-arrange locked or no icon was found in that cell.
    pub fn move_native_icon_between_cells(
        from_col: u32,
        from_row: u32,
        to_col: u32,
        to_row: u32,
        work_left: i32,
        work_top: i32,
    ) -> bool {
        let Some(lv) = find_sys_listview() else {
            return false;
        };

        let auto_arrange = unsafe {
            let style = GetWindowLongPtrW(lv, GWL_STYLE) as u32;
            (style & LVS_AUTOARRANGE) != 0
        };
        if auto_arrange {
            return false;
        }

        let lv_raw = lv.0 as isize;
        run_explorer_com_bounded(EXPLORER_COM_TIMEOUT_MS, move || {
            let lv_h = HWND(lv_raw as *mut _);
            with_desktop_folder_view(|shell_view, folder_view| unsafe {
                let FolderViewSnapshot {
                    items,
                    step_x,
                    step_y,
                    ..
                } = snapshot_folder_view_items(folder_view, lv_h)?;
                let work = get_work_area();
                let (base_x, base_y) = work_base_in_listview(lv_h, work_left, work_top)?;
                let (local_ax, local_ay) =
                    primary_anchor_from_items(&items, base_x, base_y, &work, step_x, step_y);

                let target = items.iter().find(|(_, pt)| {
                    is_point_in_primary_work(*pt, base_x, base_y, &work, step_x, step_y)
                        && point_to_cell(
                            pt.x - base_x,
                            pt.y - base_y,
                            local_ax,
                            local_ay,
                            step_x,
                            step_y,
                        ) == (from_col, from_row)
                })?;

                let (lpx, lpy) = cell_to_point(to_col, to_row, local_ax, local_ay, step_x, step_y);
                let dest_pt = POINT {
                    x: base_x + lpx,
                    y: base_y + lpy,
                };
                let pidl_ptr = target.0 .0 as *const ITEMIDLIST;
                folder_view
                    .SelectAndPositionItems(
                        1,
                        &pidl_ptr,
                        Some(&dest_pt),
                        SVSI_POSITIONITEM.0 as u32,
                    )
                    .ok()?;
                let _ = shell_view.SaveViewState();
                let _ = InvalidateRect(lv_h, None, true);
                Some(true)
            })
        })
        .unwrap_or(false)
    }

    /// Scans Explorer's desktop `IFolderView` for any native desktop icon sitting on a
    /// grid cell owned by a DeskCapsule capsule (e.g. a newly installed app or shortcut
    /// placed by Explorer in the first "empty" slot). Relocates colliding native icons
    /// through `IFolderView::SelectAndPositionItems` + `IShellView::SaveViewState` so
    /// Explorer writes the new positions into `IconLayouts` and they never scramble on reboot.
    /// Skips while left mouse button is held down (active user drag).
    /// Returns `Some(fresh_metrics)` whenever icons were moved or `auto_arrange` blocked eviction.
    pub fn evict_native_icons_from_capsule_cells(
        capsule_cells: &[(u32, u32)],
        work: WorkAreaRect,
    ) -> Option<DesktopGridMetrics> {
        if capsule_cells.is_empty() {
            return None;
        }
        unsafe {
            // Never fight an active user mouse drag (e.g. dragging an icon into a capsule)
            if (GetAsyncKeyState(VK_LBUTTON.0 as i32) as u16 & 0x8000) != 0 {
                return None;
            }
        }
        let lv = find_sys_listview()?;

        let auto_arrange = unsafe {
            let style = GetWindowLongPtrW(lv, GWL_STYLE) as u32;
            (style & LVS_AUTOARRANGE) != 0
        };
        let capsule_set: HashSet<(u32, u32)> = capsule_cells.iter().copied().collect();

        if auto_arrange {
            let metrics = get_desktop_grid_metrics(work.left, work.top);
            let has_collision = metrics
                .occupied_cells
                .iter()
                .any(|c| capsule_set.contains(c));
            return if has_collision { Some(metrics) } else { None };
        }

        let lv_raw = lv.0 as isize;
        let capsule_vec = capsule_cells.to_vec();
        let work_copy = work.clone();
        let moved_any = run_explorer_com_bounded(EXPLORER_COM_TIMEOUT_MS, move || {
            let lv_h = HWND(lv_raw as *mut _);
            with_desktop_folder_view(|shell_view, folder_view| unsafe {
                let FolderViewSnapshot {
                    items,
                    step_x,
                    step_y,
                    ..
                } = snapshot_folder_view_items(folder_view, lv_h)?;
                if items.is_empty() {
                    return Some(false);
                }

                let (base_x, base_y) =
                    work_base_in_listview(lv_h, work_copy.left, work_copy.top)?;
                let (local_ax, local_ay) =
                    primary_anchor_from_items(&items, base_x, base_y, &work_copy, step_x, step_y);

                let mut reserved: HashSet<(u32, u32)> = HashSet::new();
                let mut colliding_indices: Vec<(usize, u32, u32)> = Vec::new();

                for (idx, (_, pt)) in items.iter().enumerate() {
                    if !is_point_in_primary_work(*pt, base_x, base_y, &work_copy, step_x, step_y) {
                        continue;
                    }
                    let cell = point_to_cell(
                        pt.x - base_x,
                        pt.y - base_y,
                        local_ax,
                        local_ay,
                        step_x,
                        step_y,
                    );
                    reserved.insert(cell);
                    if capsule_set.contains(&cell) {
                        colliding_indices.push((idx, cell.0, cell.1));
                    }
                }
                if colliding_indices.is_empty() {
                    return Some(false);
                }
                for &c in &capsule_vec {
                    reserved.insert(c);
                }

                let (cols, rows) =
                    grid_dims_for_work(&work_copy, local_ax, local_ay, step_x, step_y);
                let mut moved = false;

                for (idx, from_col, from_row) in colliding_indices {
                    if let Some((to_col, to_row)) =
                        find_next_free_cell(from_col, from_row, cols, rows, &reserved)
                    {
                        let (lpx, lpy) =
                            cell_to_point(to_col, to_row, local_ax, local_ay, step_x, step_y);
                        let dest_pt = POINT {
                            x: base_x + lpx,
                            y: base_y + lpy,
                        };
                        let pidl_ptr = items[idx].0 .0 as *const ITEMIDLIST;
                        if folder_view
                            .SelectAndPositionItems(
                                1,
                                &pidl_ptr,
                                Some(&dest_pt),
                                SVSI_POSITIONITEM.0 as u32,
                            )
                            .is_ok()
                        {
                            reserved.insert((to_col, to_row));
                            moved = true;
                        }
                    }
                }

                if moved {
                    let _ = shell_view.SaveViewState();
                    let _ = InvalidateRect(lv_h, None, true);
                }
                Some(moved)
            })
        })
        .unwrap_or(false);

        if moved_any {
            Some(get_desktop_grid_metrics(work.left, work.top))
        } else {
            None
        }
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use crate::state::{DesktopGridMetrics, WorkAreaRect};

    pub fn is_native_desktop_icons_visible() -> bool {
        true
    }

    pub fn set_native_desktop_icons_visible(_visible: bool) -> bool {
        true
    }

    pub fn position_desktop_icon(
        _item_name: &str,
        _screen_x: i32,
        _screen_y: i32,
        _capsule_cells: &[(u32, u32)],
    ) -> bool {
        false
    }

    pub fn get_desktop_grid_metrics(_work_left: i32, _work_top: i32) -> DesktopGridMetrics {
        DesktopGridMetrics::default()
    }

    pub fn move_native_icon_between_cells(
        _from_col: u32,
        _from_row: u32,
        _to_col: u32,
        _to_row: u32,
        _work_left: i32,
        _work_top: i32,
    ) -> bool {
        false
    }

    pub fn evict_native_icons_from_capsule_cells(
        _capsule_cells: &[(u32, u32)],
        _work: WorkAreaRect,
    ) -> Option<DesktopGridMetrics> {
        None
    }
}

pub use imp::{
    evict_native_icons_from_capsule_cells, get_desktop_grid_metrics,
    is_native_desktop_icons_visible, move_native_icon_between_cells, position_desktop_icon,
    set_native_desktop_icons_visible,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_anchor_and_cell_roundtrip_matches_explorer_grid() {
        // Typical 150% DPI Windows 11 desktop spacing (156 x 162 px), anchor (21, 2)
        let xs = [21, 21, 177, 177, 333, 489];
        let ys = [2, 164, 326, 488, 650, 2];
        let ax = compute_grid_anchor(&xs, 156);
        let ay = compute_grid_anchor(&ys, 162);
        assert_eq!((ax, ay), (21, 2));

        assert_eq!(point_to_cell(177, 326, ax, ay, 156, 162), (1, 2));
        assert_eq!(cell_to_point(1, 2, ax, ay, 156, 162), (177, 326));
        assert_eq!(cell_to_point(3, 4, ax, ay, 156, 162), (489, 650));
    }

    #[test]
    fn grid_anchor_handles_small_negative_offset_without_wrapping() {
        let xs = [-2, 102, 206, 310];
        assert_eq!(compute_grid_anchor(&xs, 104), -2);
    }

    #[test]
    fn find_next_free_cell_scans_forward_before_wrapping() {
        let mut reserved = HashSet::new();
        // Leave (0, 2) intentionally empty, occupy (1, 2..=5)
        reserved.insert((0, 0));
        reserved.insert((0, 1));
        reserved.insert((1, 2));
        reserved.insert((1, 3));
        reserved.insert((1, 4));
        reserved.insert((1, 5));

        // Displacing from (1, 2) must move forward to (1, 6), NOT jump backward to (0, 2)
        assert_eq!(find_next_free_cell(1, 2, 10, 8, &reserved), Some((1, 6)));

        // If every cell from (1, 2) onward is full, fall back to (0, 2)
        for c in 1..10 {
            for r in 0..8 {
                reserved.insert((c, r));
            }
        }
        assert_eq!(find_next_free_cell(1, 2, 10, 8, &reserved), Some((0, 2)));
    }

    #[test]
    fn logical_icon_size_aligns_origin_across_100_150_200_dpi() {
        // Real Windows 11 Medium icon (logical size=48) measurements:
        // 100% DPI: step_x=76, p.x=14  -> center = 14 + 24 = 38 == 76/2
        // 150% DPI: step_x=115, p.x=21 -> center = 21/1.5 + 24 = 38.0 vs 76.67/2 = 38.33
        // 200% DPI: step_x=152, p.x=28 -> center = 28/2.0 + 24 = 38.0 == 76/2
        for (scale, step_x, px) in [
            (1.0_f64, 76.0, 14.0),
            (1.5, 115.0, 21.0),
            (2.0, 152.0, 28.0),
        ] {
            let cell_w = step_x / scale;
            let logical_side = 48.0_f64;
            let cx = px / scale + logical_side * 0.5;
            let origin_x = cx - cell_w * 0.5;
            assert!(
                origin_x.abs() < 1.0,
                "DPI scale {scale}: origin_x={origin_x} drifted off native grid"
            );
        }
    }
}
