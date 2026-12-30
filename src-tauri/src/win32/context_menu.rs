#[cfg(target_os = "windows")]
mod imp {
    use crate::win32::desktop_scanner::{expand_env_vars, launch_shell_item};
    use std::cell::RefCell;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::os::windows::process::CommandExt;
    use std::path::Path;
    use std::process::Command;
    use std::sync::Once;
    use windows::core::{w, Interface, PCSTR, PCWSTR};
    use windows::Win32::Foundation::{
        HWND, LPARAM, LRESULT, POINT, S_FALSE, S_OK, WPARAM,
    };
    use windows::Win32::Storage::FileSystem::WIN32_FIND_DATAW;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, STGM_READ,
    };
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    use windows::Win32::UI::Shell::{
        FileOperation, IContextMenu, IContextMenu2, IContextMenu3, IFileOperation, IShellFolder,
        IShellItem, IShellLinkW, SHBindToParent, SHCreateItemFromParsingName, SHObjectProperties,
        SHParseDisplayName, ShellExecuteExW, ShellLink, CMF_EXPLORE, CMF_NORMAL,
        CMIC_MASK_PTINVOKE, CMINVOKECOMMANDINFOEX, FOFX_ADDUNDORECORD, FOFX_RECYCLEONDELETE,
        FOF_ALLOWUNDO, FOF_NO_UI, GCS_VERBW, SEE_MASK_FLAG_NO_UI,
        SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC, SEE_MASK_UNICODE, SHELLEXECUTEINFOW,
        SHOP_FILEPATH,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        GetCursorPos, PostMessageW, RegisterClassExW, SetForegroundWindow, TrackPopupMenuEx,
        TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON, TPM_TOPALIGN, WINDOW_EX_STYLE,
        WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR, WM_NULL, WNDCLASSEXW,
        WS_POPUP,
    };

    const HELPER_CLASS_NAME: PCWSTR = w!("DeskCapsuleCtxMenuHost");
    static REGISTER_HELPER_CLASS: Once = Once::new();

    struct ActiveMenuInterfaces {
        cm2: Option<IContextMenu2>,
        cm3: Option<IContextMenu3>,
    }

    thread_local! {
        static ACTIVE_CM: RefCell<Option<ActiveMenuInterfaces>> = const { RefCell::new(None) };
    }

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(std::iter::once(0)).collect()
    }

    unsafe extern "system" fn ctx_helper_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        let handled = ACTIVE_CM.with(|cell| {
            let borrow = cell.borrow();
            let active = borrow.as_ref()?;
            match msg {
                WM_INITMENUPOPUP | WM_DRAWITEM | WM_MEASUREITEM | WM_MENUCHAR => {
                    if let Some(ref cm3) = active.cm3 {
                        let mut lres = LRESULT(0);
                        if cm3
                            .HandleMenuMsg2(msg, wparam, lparam, Some(&mut lres as *mut _))
                            .is_ok()
                        {
                            return Some(lres);
                        }
                    }
                    if msg != WM_MENUCHAR {
                        if let Some(ref cm2) = active.cm2 {
                            if cm2.HandleMenuMsg(msg, wparam, lparam).is_ok() {
                                return Some(LRESULT(0));
                            }
                        }
                    }
                    None
                }
                _ => None,
            }
        });
        if let Some(res) = handled {
            return res;
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    unsafe fn create_menu_helper_window() -> Option<HWND> {
        let hinst = GetModuleHandleW(None).unwrap_or_default();
        REGISTER_HELPER_CLASS.call_once(|| {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(ctx_helper_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: HELPER_CLASS_NAME,
                ..Default::default()
            };
            let _ = RegisterClassExW(&wc);
        });

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            HELPER_CLASS_NAME,
            PCWSTR::null(),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            hinst,
            None,
        )
        .ok()?;
        if hwnd.0.is_null() {
            None
        } else {
            Some(hwnd)
        }
    }

    unsafe fn resolve_lnk_target_path(lnk_path: &str) -> Option<String> {
        if !lnk_path.to_ascii_lowercase().ends_with(".lnk") {
            return None;
        }
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).ok()?;
        let pf = link.cast::<IPersistFile>().ok()?;
        let wide = to_wide(lnk_path);
        pf.Load(PCWSTR(wide.as_ptr()), STGM_READ).ok()?;
        let mut path_buf = [0u16; 1024];
        let mut find_data = WIN32_FIND_DATAW::default();
        link.GetPath(&mut path_buf, &mut find_data, 0).ok()?;
        let nul = path_buf
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(path_buf.len());
        let raw = String::from_utf16_lossy(&path_buf[..nul]).trim().to_string();
        if raw.is_empty() {
            return None;
        }
        let expanded = expand_env_vars(&raw);
        if Path::new(&expanded).exists() {
            Some(expanded)
        } else if Path::new(&raw).exists() {
            Some(raw)
        } else {
            None
        }
    }

    /// Shows the full Windows native Shell `IContextMenu` on a dedicated freshly initialized
    /// STA thread with a hidden Win32 helper window that forwards `IContextMenu2`/`IContextMenu3`
    /// submenu messages (`WM_INITMENUPOPUP`, `WM_DRAWITEM`, `WM_MEASUREITEM`, `WM_MENUCHAR`).
    /// Never blocks WebView2's UI thread and intercepts folder `"open"` verbs safely.
    pub fn show_native_context_menu(
        raw_hwnd: isize,
        target: &str,
        screen_x: i32,
        screen_y: i32,
    ) -> Result<(), String> {
        let owned_target = target.to_string();
        std::thread::spawn(move || -> Result<(), String> {
            unsafe {
                let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
                let need_uninit = hr == S_OK || hr == S_FALSE;
                let wide = to_wide(&owned_target);
                let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
                let mut sfgao = 0u32;

                let helper_hwnd = create_menu_helper_window();
                let menu_hwnd = helper_hwnd.unwrap_or(HWND(raw_hwnd as *mut _));

                let res = (|| -> Result<(), String> {
                    SHParseDisplayName(
                        PCWSTR(wide.as_ptr()),
                        None,
                        &mut pidl,
                        0,
                        Some(&mut sfgao as *mut _),
                    )
                    .map_err(|e| format!("SHParseDisplayName failed: {e}"))?;
                    if pidl.is_null() {
                        return Err("Null PIDL".to_string());
                    }

                    let mut child_pidl: *mut ITEMIDLIST = std::ptr::null_mut();
                    let folder: IShellFolder =
                        SHBindToParent(pidl, Some(&mut child_pidl as *mut _))
                            .map_err(|e| format!("SHBindToParent failed: {e}"))?;

                    let apidl = [child_pidl as *const ITEMIDLIST];
                    let cm: IContextMenu = folder
                        .GetUIObjectOf(menu_hwnd, &apidl, None)
                        .map_err(|e| format!("GetUIObjectOf(IContextMenu) failed: {e}"))?;

                    let hmenu =
                        CreatePopupMenu().map_err(|e| format!("CreatePopupMenu failed: {e}"))?;
                    let query_res =
                        cm.QueryContextMenu(hmenu, 0, 1, 0x7FFF, CMF_NORMAL | CMF_EXPLORE);
                    if query_res.is_err() {
                        let _ = DestroyMenu(hmenu);
                        return Err("QueryContextMenu failed".to_string());
                    }

                    let active_ifaces = ActiveMenuInterfaces {
                        cm2: cm.cast::<IContextMenu2>().ok(),
                        cm3: cm.cast::<IContextMenu3>().ok(),
                    };
                    ACTIVE_CM.with(|cell| {
                        *cell.borrow_mut() = Some(active_ifaces);
                    });

                    let mut pt = POINT {
                        x: screen_x,
                        y: screen_y,
                    };
                    let _ = GetCursorPos(&mut pt);

                    let _ = SetForegroundWindow(menu_hwnd);
                    let cmd = TrackPopupMenuEx(
                        hmenu,
                        (TPM_RETURNCMD | TPM_LEFTALIGN | TPM_TOPALIGN | TPM_RIGHTBUTTON).0,
                        pt.x,
                        pt.y,
                        menu_hwnd,
                        None,
                    );
                    let _ = PostMessageW(menu_hwnd, WM_NULL, WPARAM(0), LPARAM(0));

                    // Extract interfaces out of TLS RefCell BEFORE dropping them so a
                    // third-party Shell extension sending messages during Release() cannot
                    // trigger a reentrant RefCell borrow panic across the FFI boundary.
                    let dropped = ACTIVE_CM.with(|cell| cell.borrow_mut().take());
                    drop(dropped);

                    if cmd.0 > 0 {
                        let offset = (cmd.0 - 1) as usize;
                        // Check canonical verb so opening a folder from the native menu uses our
                        // deadlock-free `explorer.exe` path instead of DelegateExecute COM RPC.
                        let mut verb_buf = [0u16; 128];
                        let verb = if cm
                            .GetCommandString(
                                offset,
                                GCS_VERBW,
                                None,
                                windows::core::PSTR(verb_buf.as_mut_ptr() as *mut u8),
                                verb_buf.len() as u32,
                            )
                            .is_ok()
                        {
                            let nul = verb_buf
                                .iter()
                                .position(|&c| c == 0)
                                .unwrap_or(verb_buf.len());
                            String::from_utf16_lossy(&verb_buf[..nul])
                                .trim()
                                .to_ascii_lowercase()
                        } else {
                            String::new()
                        };

                        if (verb == "open" || verb == "explore")
                            && (Path::new(&owned_target).is_dir()
                                || owned_target.to_ascii_lowercase().starts_with("shell:"))
                        {
                            let _ = launch_shell_item(&owned_target);
                        } else {
                            // Use the long-lived DeskCapsule main HWND as owner for InvokeCommand
                            // so asynchronous dialogs (e.g. Properties) survive after `helper_hwnd`
                            // is destroyed on menu exit.
                            let invoke_hwnd = if raw_hwnd != 0 {
                                HWND(raw_hwnd as *mut _)
                            } else {
                                menu_hwnd
                            };
                            let invoke = CMINVOKECOMMANDINFOEX {
                                cbSize: std::mem::size_of::<CMINVOKECOMMANDINFOEX>() as u32,
                                fMask: SEE_MASK_UNICODE | CMIC_MASK_PTINVOKE,
                                hwnd: invoke_hwnd,
                                lpVerb: PCSTR(offset as *const u8),
                                lpVerbW: PCWSTR(offset as *const u16),
                                nShow: 1,
                                ptInvoke: pt,
                                ..Default::default()
                            };
                            let _ =
                                cm.InvokeCommand(&invoke as *const CMINVOKECOMMANDINFOEX as *const _);
                        }
                    }

                    let _ = DestroyMenu(hmenu);
                    Ok(())
                })();

                if let Some(h) = helper_hwnd {
                    let _ = DestroyWindow(h);
                }
                if !pidl.is_null() {
                    CoTaskMemFree(Some(pidl as *const _));
                }
                if need_uninit {
                    CoUninitialize();
                }
                res
            }
        })
        .join()
        .map_err(|_| "show_native_context_menu worker panicked".to_string())?
    }

    /// Runs an executable or shortcut elevated (`runas` verb) on a clean STA worker thread.
    pub fn run_item_as_admin(target: &str) -> Result<(), String> {
        let owned = target.trim().to_string();
        if owned.is_empty() {
            return Err("Empty path".to_string());
        }
        std::thread::spawn(move || -> Result<(), String> {
            unsafe {
                let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
                let need_uninit = hr == S_OK || hr == S_FALSE;
                let wide_path = to_wide(&owned);
                let wide_verb = to_wide("runas");
                let wide_dir = Path::new(&owned)
                    .parent()
                    .filter(|p| p.exists())
                    .map(|p| to_wide(&p.to_string_lossy()));
                let dir_ptr = wide_dir
                    .as_ref()
                    .map(|w| PCWSTR(w.as_ptr()))
                    .unwrap_or(PCWSTR::null());

                let mut sei = SHELLEXECUTEINFOW {
                    cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
                    fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
                    lpVerb: PCWSTR(wide_verb.as_ptr()),
                    lpFile: PCWSTR(wide_path.as_ptr()),
                    lpDirectory: dir_ptr,
                    nShow: 1,
                    ..Default::default()
                };
                let res = ShellExecuteExW(&mut sei)
                    .or_else(|_| {
                        sei.fMask = SEE_MASK_INVOKEIDLIST | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI;
                        ShellExecuteExW(&mut sei)
                    })
                    .map_err(|e| format!("Failed to launch as administrator: {e}"));
                if need_uninit {
                    CoUninitialize();
                }
                res
            }
        })
        .join()
        .map_err(|_| "run_item_as_admin worker panicked".to_string())?
    }

    /// Opens Windows Explorer with the item (or `.lnk` target executable/folder) selected.
    pub fn open_item_location(target: &str) -> Result<(), String> {
        let trimmed = target.trim();
        if trimmed.is_empty() {
            return Err("Empty path".to_string());
        }
        let resolved = unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let need_uninit = hr == S_OK || hr == S_FALSE;
            let t = resolve_lnk_target_path(trimmed).unwrap_or_else(|| trimmed.to_string());
            if need_uninit {
                CoUninitialize();
            }
            t
        };
        let mut clean = resolved.trim().replace('"', "");
        // Strip trailing backslashes on non-root paths; escape trailing backslash on drive
        // roots like `D:\` so `\"` does not escape the closing quote in CommandLineToArgvW.
        if clean.len() > 3 {
            clean = clean.trim_end_matches(['\\', '/']).to_string();
        } else if clean.ends_with('\\') {
            clean.push('\\');
        }
        Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{clean}\""))
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("Failed to open file location: {e}"))
    }

    /// Opens Windows' native File/Folder Properties sheet directly via `SHObjectProperties`
    /// without paying the 1-2s `IContextMenu::QueryContextMenu` shell-extension penalty.
    pub fn show_item_properties(target: &str) -> Result<(), String> {
        let owned = target.trim().to_string();
        if owned.is_empty() {
            return Err("Empty path".to_string());
        }
        std::thread::spawn(move || -> Result<(), String> {
            unsafe {
                let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
                let need_uninit = hr == S_OK || hr == S_FALSE;
                let wide = to_wide(&owned);
                let ok = SHObjectProperties(
                    HWND::default(),
                    SHOP_FILEPATH,
                    PCWSTR(wide.as_ptr()),
                    PCWSTR::null(),
                )
                .as_bool();
                if need_uninit {
                    CoUninitialize();
                }
                if ok {
                    Ok(())
                } else {
                    Err("SHObjectProperties failed".to_string())
                }
            }
        })
        .join()
        .map_err(|_| "show_item_properties worker panicked".to_string())?
    }

    /// Moves a vaulted file, shortcut, or folder safely into the Windows Recycle Bin
    /// using modern `IFileOperation` (`FOFX_RECYCLEONDELETE | FOF_ALLOWUNDO | FOF_NO_UI`).
    /// Crucially, `FOFX_RECYCLEONDELETE` refuses silent permanent deletion when the Recycle
    /// Bin is disabled or the item exceeds Recycle Bin quota, and supports long (>260 char) paths.
    pub fn delete_item_to_recycle_bin(target: &str) -> Result<(), String> {
        let trimmed = target.trim();
        let target_path = Path::new(trimmed);
        if trimmed.is_empty() || !target_path.exists() {
            return Err("File unavailable".into());
        }
        // Temporarily uncloak in-place desktop folders while preserving the attribute receipt;
        // if deletion fails, the folder is immediately re-cloaked and its receipt remains intact.
        let folder_receipt = if target_path.is_dir() {
            crate::win32::desktop_scanner::folder_attributes::prepare_folder_for_delete(target_path)
        } else {
            None
        };
        let owned = trimmed.to_string();
        let res = std::thread::spawn(move || -> Result<(), String> {
            unsafe {
                let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
                let need_uninit = hr == S_OK || hr == S_FALSE;
                let op_res = (|| -> Result<(), String> {
                    let fop: IFileOperation =
                        CoCreateInstance(&FileOperation, None, CLSCTX_INPROC_SERVER)
                            .map_err(|e| format!("Failed to create IFileOperation: {e}"))?;
                    // FOFX_RECYCLEONDELETE guarantees Recycle Bin ONLY (errors instead of
                    // silently permanently deleting oversized/non-recyclable files).
                    fop.SetOperationFlags(
                        FOF_ALLOWUNDO | FOF_NO_UI | FOFX_RECYCLEONDELETE | FOFX_ADDUNDORECORD,
                    )
                    .map_err(|e| format!("SetOperationFlags failed: {e}"))?;
                    let wide = to_wide(&owned);
                    let item: IShellItem =
                        SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)
                            .map_err(|e| format!("SHCreateItemFromParsingName failed: {e}"))?;
                    fop.DeleteItem(&item, None)
                        .map_err(|e| format!("IFileOperation::DeleteItem failed: {e}"))?;
                    fop.PerformOperations().map_err(|e| {
                        format!("无法安全移入回收站（文件可能正被占用或超出回收站配额）: {e}")
                    })?;
                    if fop.GetAnyOperationsAborted().map(|b| b.as_bool()).unwrap_or(false) {
                        return Err("Delete operation was cancelled".to_string());
                    }
                    Ok(())
                })();
                if need_uninit {
                    CoUninitialize();
                }
                op_res
            }
        })
        .join()
        .map_err(|_| "delete_item_to_recycle_bin worker panicked".to_string())?;

        let deleted_ok = res.is_ok() && !target_path.exists();
        if target_path.is_dir() || folder_receipt.is_some() {
            crate::win32::desktop_scanner::folder_attributes::finalize_folder_delete_receipt(
                folder_receipt,
                deleted_ok,
                target_path,
            );
        }
        res?;
        if target_path.exists() {
            return Err("删除未生效，文件仍存在于原位置".into());
        }
        Ok(())
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    pub fn show_native_context_menu(
        _raw_hwnd: isize,
        _target: &str,
        _screen_x: i32,
        _screen_y: i32,
    ) -> Result<(), String> {
        Ok(())
    }

    pub fn run_item_as_admin(_target: &str) -> Result<(), String> {
        Ok(())
    }

    pub fn open_item_location(_target: &str) -> Result<(), String> {
        Ok(())
    }

    pub fn show_item_properties(_target: &str) -> Result<(), String> {
        Ok(())
    }

    pub fn delete_item_to_recycle_bin(_target: &str) -> Result<(), String> {
        Ok(())
    }
}

pub use imp::{
    delete_item_to_recycle_bin, open_item_location, run_item_as_admin, show_item_properties,
    show_native_context_menu,
};
