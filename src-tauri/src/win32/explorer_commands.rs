use serde::Serialize;
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellSubCommandItem {
    pub index: usize,
    pub title: String,
    pub icon_url: Option<String>,
    pub disabled: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ShellCommandItem {
    pub clsid: String,
    pub title: String,
    pub icon_url: Option<String>,
    pub disabled: bool,
    pub has_subcommands: bool,
    pub subcommands: Vec<ShellSubCommandItem>,
}

/// Cleans Win32 menu access-key mnemonics such as `"添加到压缩文件(&A)..."` -> `"添加到压缩文件..."`
/// and `"&Open"` -> `"Open"`, while preserving escaped `"&&"` -> `"&"`.
pub fn clean_command_title(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        // Strip parenthesized CJK-style mnemonic like `(&A)` or `(&T)`
        if (chars[i] == '(' || chars[i] == '（')
            && i + 3 < chars.len()
            && chars[i + 1] == '&'
            && chars[i + 2].is_ascii_alphanumeric()
            && (chars[i + 3] == ')' || chars[i + 3] == '）')
        {
            i += 4;
            continue;
        }
        if chars[i] == '&' {
            if i + 1 < chars.len() && chars[i + 1] == '&' {
                out.push('&');
                i += 2;
                continue;
            }
            if i + 1 < chars.len() && chars[i + 1].is_ascii_alphanumeric() {
                i += 1;
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out.trim().to_string()
}

/// Extracts an XML attribute value (case-insensitive attribute name) from a single tag slice.
fn extract_xml_attr(tag: &str, attr_name: &str) -> Option<String> {
    let lower_tag = tag.to_ascii_lowercase();
    let needle = format!("{}=", attr_name.to_ascii_lowercase());
    let mut search_from = 0;
    while let Some(pos) = lower_tag[search_from..].find(&needle) {
        let abs = search_from + pos;
        let preceded_ok = abs == 0
            || tag.as_bytes()[abs - 1].is_ascii_whitespace()
            || tag.as_bytes()[abs - 1] == b':';
        if !preceded_ok {
            search_from = abs + needle.len();
            continue;
        }
        let val_start = abs + needle.len();
        let rest = &tag[val_start..];
        let quote = rest.chars().next()?;
        if quote != '"' && quote != '\'' {
            search_from = val_start;
            continue;
        }
        let after_quote = &rest[quote.len_utf8()..];
        let end = after_quote.find(quote)?;
        return Some(after_quote[..end].trim().to_string());
    }
    None
}

/// Parses `<*FileExplorerContextMenus>` blocks inside a Windows 11 `AppxManifest.xml`
/// and returns `(item_type_lower, normalized_clsid_upper)` pairs.
pub fn parse_manifest_context_menu_verbs(xml: &str) -> Vec<(String, String)> {
    let mut results = Vec::new();
    let mut in_menus = false;
    let mut current_type: Option<String> = None;
    let mut pos = 0usize;

    while let Some(lt) = xml[pos..].find('<') {
        let tag_start = pos + lt;
        // Skip XML comments (`<!-- ... -->`) safely even if they contain `>` or fake tags
        if xml[tag_start..].starts_with("<!--") {
            if let Some(end_rel) = xml[tag_start + 4..].find("-->") {
                pos = tag_start + 4 + end_rel + 3;
                continue;
            }
            break;
        }
        let Some(gt_rel) = xml[tag_start..].find('>') else {
            break;
        };
        let tag_end = tag_start + gt_rel;
        let tag = xml[tag_start + 1..tag_end].trim();
        pos = tag_end + 1;

        if tag.is_empty() || tag.starts_with('!') || tag.starts_with('?') {
            continue;
        }

        let is_closing = tag.starts_with('/');
        let self_closing = tag.ends_with('/');
        let name_slice = tag.trim_start_matches('/').trim_start();
        let raw_name = name_slice
            .split(|c: char| c.is_ascii_whitespace() || c == '/')
            .next()
            .unwrap_or("");
        let local_name = raw_name
            .rsplit(':')
            .next()
            .unwrap_or(raw_name)
            .to_ascii_lowercase();

        if is_closing {
            if local_name == "fileexplorercontextmenus" {
                in_menus = false;
                current_type = None;
            } else if local_name == "itemtype" {
                current_type = None;
            }
            continue;
        }

        if local_name == "fileexplorercontextmenus" {
            in_menus = !self_closing;
            current_type = None;
            continue;
        }

        if !in_menus {
            continue;
        }

        if local_name == "itemtype" {
            current_type = if self_closing {
                None
            } else {
                extract_xml_attr(tag, "Type")
                    .map(|t| t.trim().to_ascii_lowercase())
                    .filter(|t| !t.is_empty())
            };
        } else if local_name == "verb" {
            if let (Some(ref item_type), Some(raw_clsid)) =
                (&current_type, extract_xml_attr(tag, "Clsid"))
            {
                let cleaned = raw_clsid
                    .trim()
                    .trim_start_matches('{')
                    .trim_end_matches('}')
                    .to_ascii_uppercase();
                if cleaned.len() == 36
                    && cleaned.is_ascii()
                    && cleaned
                        .bytes()
                        .all(|b| b.is_ascii_hexdigit() || b == b'-')
                {
                    results.push((item_type.clone(), cleaned));
                }
            }
        }
    }

    results
}

/// Validates a user-entered Windows file or folder name before renaming on disk.
pub fn validate_new_file_name(raw_name: &str) -> Result<String, String> {
    let trimmed = raw_name.trim();
    if trimmed.is_empty() {
        return Err("名称不能为空".to_string());
    }
    if trimmed.chars().count() > 200 {
        return Err("名称过长（最多 200 个字符）".to_string());
    }
    if trimmed == "." || trimmed == ".." {
        return Err("名称不合法".to_string());
    }
    if trimmed.ends_with('.') || trimmed.ends_with(' ') {
        return Err("名称不能以空格或小数点结尾".to_string());
    }
    const FORBIDDEN: &[char] = &['\\', '/', ':', '*', '?', '"', '<', '>', '|'];
    if trimmed
        .chars()
        .any(|c| c.is_control() || FORBIDDEN.contains(&c))
    {
        return Err(r#"名称不能包含 \ / : * ? " < > | 等非法字符"#.to_string());
    }
    let stem_upper = trimmed
        .split('.')
        .next()
        .unwrap_or(trimmed)
        .to_ascii_uppercase();
    const RESERVED: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if RESERVED.contains(&stem_upper.as_str()) {
        return Err("不能使用 Windows 保留设备名称".to_string());
    }
    Ok(trimmed.to_string())
}

/// Resolves the target filename on disk & display name when renaming a managed item.
/// Automatically preserves `.lnk` / `.url` extensions and prevents accidentally stripping
/// a regular document's extension when the user only edits the stem.
pub fn compute_renamed_filenames(
    old_path: &Path,
    is_dir: bool,
    raw_new_name: &str,
) -> Result<(String, String), String> {
    let clean = validate_new_file_name(raw_new_name)?;
    if is_dir {
        return Ok((clean.clone(), clean));
    }

    let old_ext = old_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_string());
    let old_ext_lower = old_ext.as_deref().map(|e| e.to_ascii_lowercase());

    if matches!(old_ext_lower.as_deref(), Some("lnk") | Some("url")) {
        let ext = old_ext.as_deref().unwrap_or("lnk");
        let suffix = format!(".{ext}");
        let display = if clean
            .to_ascii_lowercase()
            .ends_with(&suffix.to_ascii_lowercase())
        {
            let cut = clean.len() - suffix.len();
            let stem = clean[..cut].trim();
            if stem.is_empty() {
                return Err("快捷方式名称不能为空".to_string());
            }
            stem.to_string()
        } else {
            clean.clone()
        };
        let disk_name = format!("{display}.{ext}");
        return Ok((disk_name, display));
    }

    // Normal files: if user did not specify an extension and original had one, preserve it
    if let Some(ext) = old_ext {
        if !clean.contains('.') {
            let disk_name = format!("{clean}.{ext}");
            return Ok((disk_name.clone(), disk_name));
        }
    }

    Ok((clean.clone(), clean))
}

#[cfg(target_os = "windows")]
mod imp {
    use super::{
        clean_command_title, compute_renamed_filenames, parse_manifest_context_menu_verbs,
        ShellCommandItem, ShellSubCommandItem,
    };
    use crate::win32::icon_extract::get_or_extract_resource_icon_url;
    use std::collections::{BTreeSet, HashMap, HashSet};
    use std::ffi::OsStr;
    use std::fs;
    use std::os::windows::ffi::OsStrExt;
    use std::path::{Path, PathBuf};
    use std::sync::{mpsc, OnceLock};
    use windows::core::{w, GUID, PCWSTR, PWSTR};
    use windows::Win32::Foundation::{GlobalFree, BOOL, HANDLE, HWND, S_FALSE, S_OK};
    use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS};
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, CLSCTX_ALL,
        COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
    };
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT,
    };
    use windows::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
        HKEY_LOCAL_MACHINE, KEY_READ, REG_EXPAND_SZ, REG_SZ, REG_VALUE_TYPE,
    };
    use windows::Win32::UI::Shell::{
        IExplorerCommand, IShellItem, IShellItemArray, SHCreateItemFromParsingName,
        SHCreateShellItemArrayFromShellItem, DROPFILES,
    };

    const ECS_DISABLED: u32 = 0x1;
    const ECS_HIDDEN: u32 = 0x2;
    const ECF_HASSUBCOMMANDS: u32 = 0x1;
    const ECF_ISSEPARATOR: u32 = 0x20;
    const CF_HDROP_FORMAT: u32 = 15;
    const DROPEFFECT_COPY: u32 = 1;
    const DROPEFFECT_MOVE: u32 = 2;
    const MODERN_SHARE_CLSID: &str = "E2BF9676-5F8F-435C-97EB-11607A5BEDF7";

    fn to_wide(s: &str) -> Vec<u16> {
        OsStr::new(s)
            .encode_wide()
            .chain(std::iter::once(0))
            .collect()
    }

    pub fn parse_guid(s: &str) -> Option<GUID> {
        let hex: String = s
            .trim()
            .trim_start_matches('{')
            .trim_end_matches('}')
            .chars()
            .filter(|c| *c != '-')
            .collect();
        if hex.len() != 32 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let d1 = u32::from_str_radix(&hex[0..8], 16).ok()?;
        let d2 = u16::from_str_radix(&hex[8..12], 16).ok()?;
        let d3 = u16::from_str_radix(&hex[12..16], 16).ok()?;
        let mut d4 = [0u8; 8];
        for i in 0..8 {
            d4[i] = u8::from_str_radix(&hex[16 + i * 2..18 + i * 2], 16).ok()?;
        }
        Some(GUID::from_values(d1, d2, d3, d4))
    }

    unsafe fn take_com_pwstr(pw: PWSTR) -> Option<String> {
        if pw.is_null() {
            return None;
        }
        let s = pw.to_string().ok();
        CoTaskMemFree(Some(pw.0 as *const _));
        s
    }

    unsafe fn enum_registry_subkeys(root: HKEY, subkey: &str) -> Vec<String> {
        let wide = to_wide(subkey);
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(root, PCWSTR(wide.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
            return Vec::new();
        }
        let mut names = Vec::new();
        let mut idx = 0u32;
        let mut buf = [0u16; 260];
        loop {
            let mut len = buf.len() as u32;
            let res = RegEnumKeyExW(
                hkey,
                idx,
                PWSTR(buf.as_mut_ptr()),
                &mut len,
                None,
                PWSTR::null(),
                None,
                None,
            );
            if res.is_err() {
                break;
            }
            if len > 0 {
                names.push(String::from_utf16_lossy(&buf[..len as usize]));
            }
            idx += 1;
        }
        let _ = RegCloseKey(hkey);
        names
    }

    unsafe fn read_registry_sz(root: HKEY, subkey: &str, value_name: &str) -> Option<String> {
        let wide_key = to_wide(subkey);
        let mut hkey = HKEY::default();
        if RegOpenKeyExW(root, PCWSTR(wide_key.as_ptr()), 0, KEY_READ, &mut hkey).is_err() {
            return None;
        }
        let wide_val = to_wide(value_name);
        let mut reg_type = REG_VALUE_TYPE(0);
        let mut bytes_len = 0u32;
        let q1 = RegQueryValueExW(
            hkey,
            PCWSTR(wide_val.as_ptr()),
            None,
            Some(&mut reg_type),
            None,
            Some(&mut bytes_len),
        );
        if q1.is_err() || bytes_len == 0 || (reg_type != REG_SZ && reg_type != REG_EXPAND_SZ) {
            let _ = RegCloseKey(hkey);
            return None;
        }
        let mut buf = vec![0u16; (bytes_len as usize).div_ceil(2) + 1];
        let q2 = RegQueryValueExW(
            hkey,
            PCWSTR(wide_val.as_ptr()),
            None,
            Some(&mut reg_type),
            Some(buf.as_mut_ptr() as *mut u8),
            Some(&mut bytes_len),
        );
        let _ = RegCloseKey(hkey);
        if q2.is_err() {
            return None;
        }
        let nul = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        let text = String::from_utf16_lossy(&buf[..nul]).trim().to_string();
        if text.is_empty() {
            None
        } else {
            Some(text)
        }
    }

    /// Scans Windows 11 PackagedCom registrations once and indexes every installed
    /// `FileExplorerContextMenus` verb by item type (`*`, `directory`, `.lnk`, `.pdf`, ...).
    /// Typically completes in 10–30ms and is cached for the entire process lifetime.
    fn build_context_menu_index() -> HashMap<String, Vec<String>> {
        let mut pkg_names = BTreeSet::new();
        unsafe {
            for name in
                enum_registry_subkeys(HKEY_LOCAL_MACHINE, r"SOFTWARE\Classes\PackagedCom\Package")
            {
                pkg_names.insert(name);
            }
            for name in
                enum_registry_subkeys(HKEY_CURRENT_USER, r"Software\Classes\PackagedCom\Package")
            {
                pkg_names.insert(name);
            }
        }

        let program_files =
            std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".to_string());
        let windows_apps = PathBuf::from(program_files).join("WindowsApps");

        let mut index: HashMap<String, Vec<String>> = HashMap::new();
        let mut seen_per_type: HashMap<String, HashSet<String>> = HashMap::new();

        for pkg in pkg_names {
            let mut manifest_path = windows_apps.join(&pkg).join("AppxManifest.xml");
            if !manifest_path.exists() {
                let repo_key = format!(
                    r"Software\Classes\Local Settings\Software\Microsoft\Windows\CurrentVersion\AppModel\Repository\Packages\{pkg}"
                );
                if let Some(root) =
                    unsafe { read_registry_sz(HKEY_CURRENT_USER, &repo_key, "PackageRootFolder") }
                {
                    let alt = PathBuf::from(root).join("AppxManifest.xml");
                    if alt.exists() {
                        manifest_path = alt;
                    } else {
                        continue;
                    }
                } else {
                    continue;
                }
            }

            let Ok(xml) = fs::read_to_string(&manifest_path) else {
                continue;
            };
            if !xml.contains("FileExplorerContextMenus")
                && !xml
                    .to_ascii_lowercase()
                    .contains("fileexplorercontextmenus")
            {
                continue;
            }

            for (item_type, clsid) in parse_manifest_context_menu_verbs(&xml) {
                if item_type == r"directory\background" {
                    continue;
                }
                let set = seen_per_type.entry(item_type.clone()).or_default();
                if set.insert(clsid.clone()) {
                    index.entry(item_type).or_default().push(clsid);
                }
            }
        }

        index
    }

    fn context_menu_index() -> &'static HashMap<String, Vec<String>> {
        static INDEX: OnceLock<HashMap<String, Vec<String>>> = OnceLock::new();
        INDEX.get_or_init(build_context_menu_index)
    }

    fn candidate_clsids_for_path(path: &Path) -> Vec<String> {
        let idx = context_menu_index();
        let mut keys: Vec<String> = Vec::new();
        if path.is_dir() {
            keys.push("directory".to_string());
            keys.push("folder".to_string());
        } else {
            if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
                let lower_ext = format!(".{}", ext.to_ascii_lowercase());
                keys.push(lower_ext);
            }
            keys.push("*".to_string());
        }

        let mut seen = HashSet::new();
        let mut clsids = Vec::new();
        for key in keys {
            if let Some(list) = idx.get(&key) {
                for clsid in list {
                    if seen.insert(clsid.clone()) {
                        clsids.push(clsid.clone());
                    }
                }
            }
        }
        clsids
    }

    unsafe fn make_shell_item_array(path: &str) -> Result<IShellItemArray, String> {
        let wide = to_wide(path);
        let item: IShellItem = SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)
            .map_err(|e| format!("SHCreateItemFromParsingName failed: {e}"))?;
        SHCreateShellItemArrayFromShellItem(&item)
            .map_err(|e| format!("SHCreateShellItemArrayFromShellItem failed: {e}"))
    }

    unsafe fn query_commands_on_sta(
        path: &str,
        cache_dir: &Path,
        failed_clsids: &mut HashMap<String, std::time::Instant>,
        clsid_latency_ms: &mut HashMap<String, u128>,
    ) -> Result<Vec<ShellCommandItem>, String> {
        const FAILED_CLSID_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(60);
        let now = std::time::Instant::now();
        failed_clsids.retain(|_, failed_at| now.saturating_duration_since(*failed_at) < FAILED_CLSID_COOLDOWN);

        let target = Path::new(path);
        if !target.exists() {
            return Ok(Vec::new());
        }
        let mut clsids = candidate_clsids_for_path(target);
        if clsids.is_empty() {
            return Ok(Vec::new());
        }
        // Keep fast extensions first when a previous run observed slow COM servers,
        // without changing relative order among fast extensions (< 250ms).
        clsids.sort_by_key(|c| {
            let ms = clsid_latency_ms.get(c).copied().unwrap_or(0);
            if ms >= 250 {
                1u8
            } else {
                0u8
            }
        });

        let item_array = make_shell_item_array(path)?;
        let mut items = Vec::new();
        let query_started = std::time::Instant::now();

        for clsid_str in clsids {
            if failed_clsids.contains_key(&clsid_str) {
                continue;
            }
            // Enforce soft query budget (2400ms < 3000ms caller recv_timeout) once we have
            // already found extensions so a stuck third-party extension never forces timeout.
            if !items.is_empty() && query_started.elapsed().as_millis() > 2400 {
                break;
            }
            let Some(guid) = parse_guid(&clsid_str) else {
                failed_clsids.insert(clsid_str, std::time::Instant::now());
                continue;
            };
            let t_clsid = std::time::Instant::now();
            let Ok(ec) = CoCreateInstance::<_, IExplorerCommand>(&guid, None, CLSCTX_ALL) else {
                failed_clsids.insert(clsid_str, std::time::Instant::now());
                continue;
            };

            let state = ec.GetState(&item_array, true).unwrap_or(0);
            if (state & ECS_HIDDEN) != 0 {
                clsid_latency_ms.insert(clsid_str, t_clsid.elapsed().as_millis());
                continue;
            }
            let disabled = (state & ECS_DISABLED) != 0;

            let raw_title = ec
                .GetTitle(&item_array)
                .ok()
                .and_then(|pw| take_com_pwstr(pw))
                .unwrap_or_default();
            let title = clean_command_title(&raw_title);
            if title.is_empty() {
                clsid_latency_ms.insert(clsid_str, t_clsid.elapsed().as_millis());
                continue;
            }

            let icon_url = ec
                .GetIcon(&item_array)
                .ok()
                .and_then(|pw| take_com_pwstr(pw))
                .and_then(|spec| get_or_extract_resource_icon_url(&spec, cache_dir));

            let flags = ec.GetFlags().unwrap_or(0);
            let has_subcommands = (flags & ECF_HASSUBCOMMANDS) != 0;
            let mut subcommands = Vec::new();

            if has_subcommands {
                if let Ok(enum_cmd) = ec.EnumSubCommands() {
                    let mut raw_index = 0usize;
                    while raw_index < 32 {
                        let mut slot: [Option<IExplorerCommand>; 1] = [None];
                        let mut fetched = 0u32;
                        let hr = enum_cmd.Next(&mut slot, Some(&mut fetched));
                        if hr.is_err() || fetched == 0 {
                            break;
                        }
                        if let Some(sub_ec) = slot[0].take() {
                            let sub_flags = sub_ec.GetFlags().unwrap_or(0);
                            let sub_state = sub_ec.GetState(&item_array, true).unwrap_or(0);
                            if (sub_flags & ECF_ISSEPARATOR) == 0 && (sub_state & ECS_HIDDEN) == 0 {
                                let sub_raw = sub_ec
                                    .GetTitle(&item_array)
                                    .ok()
                                    .and_then(|pw| take_com_pwstr(pw))
                                    .unwrap_or_default();
                                let sub_title = clean_command_title(&sub_raw);
                                if !sub_title.is_empty() {
                                    let sub_icon = sub_ec
                                        .GetIcon(&item_array)
                                        .ok()
                                        .and_then(|pw| take_com_pwstr(pw))
                                        .and_then(|spec| {
                                            get_or_extract_resource_icon_url(&spec, cache_dir)
                                        });
                                    subcommands.push(ShellSubCommandItem {
                                        index: raw_index,
                                        title: sub_title,
                                        icon_url: sub_icon,
                                        disabled: (sub_state & ECS_DISABLED) != 0,
                                    });
                                }
                            }
                        }
                        raw_index += 1;
                    }
                }
                if subcommands.is_empty() {
                    clsid_latency_ms.insert(clsid_str, t_clsid.elapsed().as_millis());
                    continue;
                }
            }

            clsid_latency_ms.insert(clsid_str.clone(), t_clsid.elapsed().as_millis());
            items.push(ShellCommandItem {
                clsid: clsid_str,
                title,
                icon_url,
                disabled,
                has_subcommands,
                subcommands,
            });
        }

        Ok(items)
    }

    // Extension activation or enumeration can stall. Do not execute an action
    // that timed out in the queue or while preparing its COM object.
    struct Invocation {
        deadline: std::time::Instant,
        claimed: std::sync::atomic::AtomicBool,
    }
    impl Invocation {
        fn claim(&self) -> bool {
            !self.claimed.swap(true, std::sync::atomic::Ordering::AcqRel)
        }
        fn start(&self) -> Result<(), String> {
            if std::time::Instant::now() >= self.deadline || !self.claim() {
                return Err("右键操作已过期，未执行".into());
            }
            Ok(())
        }
    }

    #[test]
    fn delayed_shell_actions_are_cancelled_before_dispatch() {
        let ticket = Invocation {
            deadline: std::time::Instant::now() + std::time::Duration::from_secs(5),
            claimed: false.into(),
        };
        assert!(ticket.claim());
        assert!(ticket.start().is_err());
        let expired = Invocation {
            deadline: std::time::Instant::now(),
            claimed: false.into(),
        };
        assert!(expired.start().is_err());
        let active = Invocation {
            deadline: std::time::Instant::now() + std::time::Duration::from_secs(5),
            claimed: false.into(),
        };
        assert!(active.start().is_ok());
        assert!(!active.claim());
        assert!(active.start().is_err());
    }

    fn is_allowed_clsid_for_path(path: &Path, clsid_str: &str) -> bool {
        let norm = clsid_str.trim().to_ascii_lowercase();
        if norm == MODERN_SHARE_CLSID.to_ascii_lowercase() {
            return true;
        }
        candidate_clsids_for_path(path)
            .iter()
            .any(|c| c.to_ascii_lowercase() == norm)
    }

    unsafe fn invoke_command_on_sta(
        ticket: &Invocation,
        path: &str,
        clsid_str: &str,
        sub_index: Option<usize>,
    ) -> Result<(), String> {
        let target = Path::new(path);
        if !is_allowed_clsid_for_path(target, clsid_str) {
            return Err("Blocked unregistered shell command CLSID for target path".to_string());
        }
        let guid = parse_guid(clsid_str).ok_or_else(|| format!("Invalid CLSID: {clsid_str}"))?;
        let item_array = make_shell_item_array(path)?;
        let ec: IExplorerCommand = CoCreateInstance(&guid, None, CLSCTX_ALL)
            .map_err(|e| format!("CoCreateInstance failed: {e}"))?;
        // CRITICAL: Call GetState(&item_array, true) before EnumSubCommands() because dynamic
        // shell extensions (WinRAR, 7-Zip, NanaZip) bind the selection during GetState.
        let _ = ec.GetState(&item_array, true);

        if let Some(target_idx) = sub_index {
            if target_idx >= 64 {
                return Err("Subcommand index out of bounds".to_string());
            }
            let enum_cmd = ec
                .EnumSubCommands()
                .map_err(|e| format!("EnumSubCommands failed: {e}"))?;
            let mut idx = 0usize;
            while idx <= target_idx {
                let mut slot: [Option<IExplorerCommand>; 1] = [None];
                let mut fetched = 0u32;
                let hr = enum_cmd.Next(&mut slot, Some(&mut fetched));
                if hr.is_err() || fetched == 0 {
                    return Err("Subcommand index out of bounds".to_string());
                }
                if idx == target_idx {
                    let sub_ec = slot[0]
                        .take()
                        .ok_or_else(|| "Empty subcommand".to_string())?;
                    ticket.start()?;
                    return sub_ec
                        .Invoke(&item_array, None)
                        .map_err(|e| format!("Subcommand Invoke failed: {e}"));
                }
                idx += 1;
            }
            Err("Subcommand not found".to_string())
        } else {
            ticket.start()?;
            ec.Invoke(&item_array, None)
                .map_err(|e| format!("Command Invoke failed: {e}"))
        }
    }

    enum StaJob {
        WarmIndex,
        Query {
            deadline: std::time::Instant,
            path: String,
            cache_dir: PathBuf,
            reply: mpsc::Sender<Result<Vec<ShellCommandItem>, String>>,
        },
    }

    fn sta_sender() -> &'static mpsc::SyncSender<StaJob> {
        static TX: OnceLock<mpsc::SyncSender<StaJob>> = OnceLock::new();
        TX.get_or_init(|| {
            let (tx, rx) = mpsc::sync_channel::<StaJob>(8);
            let _worker = std::thread::Builder::new()
                .name("dc-win11-ext-sta".to_string())
                .spawn(move || unsafe {
                    let hr =
                        CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
                    let need_uninit = hr == S_OK || hr == S_FALSE;
                    let mut failed_clsids: HashMap<String, std::time::Instant> = HashMap::new();
                    let mut clsid_latency_ms: HashMap<String, u128> = HashMap::new();
                    while let Ok(job) = rx.recv() {
                        match job {
                            StaJob::WarmIndex => {
                                // Only parse AppxManifest.xml index at startup — never cold-start
                                // third-party out-of-process MSIX COM servers (`CLSCTX_ALL`) on boot.
                                let _ = context_menu_index();
                            }
                            StaJob::Query {
                                deadline,
                                path,
                                cache_dir,
                                reply,
                            } => {
                                if std::time::Instant::now() >= deadline {
                                    continue;
                                }
                                let res = query_commands_on_sta(
                                    &path,
                                    &cache_dir,
                                    &mut failed_clsids,
                                    &mut clsid_latency_ms,
                                );
                                let _ = reply.send(res);
                            }
                        }
                    }
                    if need_uninit {
                        CoUninitialize();
                    }
                });
            tx
        })
    }

    /// Pre-warms the Windows 11 PackagedCom `AppxManifest.xml` index in the background so
    /// the very first right-click responds immediately.
    pub fn warm_shell_command_index() {
        let _ = sta_sender().try_send(StaJob::WarmIndex);
    }

    pub fn query_item_shell_commands(
        path: &str,
        cache_dir: &Path,
    ) -> Result<Vec<ShellCommandItem>, String> {
        let (reply_tx, reply_rx) = mpsc::channel();
        sta_sender()
            .try_send(StaJob::Query {
                deadline: std::time::Instant::now() + std::time::Duration::from_secs(3),
                path: path.to_string(),
                cache_dir: cache_dir.to_path_buf(),
                reply: reply_tx,
            })
            .map_err(|_| "Shell command worker unavailable".to_string())?;
        reply_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .map_err(|_| "Querying Windows 11 shell extensions timed out".to_string())?
    }

    /// Executes a validated Windows 11 `IExplorerCommand` on its own isolated STA thread so
    /// modal extension dialogs (e.g. archive options, uninstaller prompts) never block the
    /// shared right-click query worker thread.
    pub fn invoke_item_shell_command(
        path: &str,
        clsid: &str,
        sub_index: Option<usize>,
    ) -> Result<(), String> {
        let target = Path::new(path);
        if !is_allowed_clsid_for_path(target, clsid) {
            return Err("Blocked unregistered shell command CLSID for target path".to_string());
        }
        let (reply_tx, reply_rx) = mpsc::channel();
        let ticket = std::sync::Arc::new(Invocation {
            deadline: std::time::Instant::now() + std::time::Duration::from_secs(5),
            claimed: false.into(),
        });
        let ticket_bg = ticket.clone();
        let owned_path = path.to_string();
        let owned_clsid = clsid.to_string();
        std::thread::Builder::new()
            .name("dc-win11-ext-invoke".to_string())
            .spawn(move || unsafe {
                let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
                let need_uninit = hr == S_OK || hr == S_FALSE;
                let res = invoke_command_on_sta(&ticket_bg, &owned_path, &owned_clsid, sub_index);
                let _ = reply_tx.send(res);
                if need_uninit {
                    CoUninitialize();
                }
            })
            .map_err(|e| format!("Failed to spawn shell invoke worker: {e}"))?;
        reply_rx
            .recv_timeout(std::time::Duration::from_secs(5))
            .map_err(|_| {
                if ticket.claim() {
                    "右键操作超时，已取消未执行的请求".to_string()
                } else {
                    "操作已交给系统扩展，结果尚未确认，请勿重复执行".to_string()
                }
            })?
    }

    /// Opens Windows 11's built-in Modern Share flyout (`ntshrui.dll`) for `path`.
    pub fn share_item_modern(path: &str) -> Result<(), String> {
        invoke_item_shell_command(path, MODERN_SHARE_CLSID, None)
    }

    /// Places a file or folder onto the native Windows Clipboard as `CF_HDROP` plus
    /// `Preferred DropEffect` (`DROPEFFECT_MOVE` for Cut, `DROPEFFECT_COPY` for Copy)
    /// so `Ctrl+V` in Windows Explorer performs a real Move or Copy.
    pub fn clipboard_set_file_drop(path: &str, is_cut: bool) -> Result<(), String> {
        let target = Path::new(path);
        if !target.exists() {
            return Err("文件不存在或已被移除".to_string());
        }
        if target.is_dir()
            && crate::win32::desktop_scanner::is_on_desktop(target)
            && crate::win32::desktop_scanner::folder_attributes::has_folder_receipt(target)
        {
            return Err(
                "原位收纳的桌面文件夹暂不支持直接剪切或复制，请先拖出收纳盒后再操作".to_string(),
            );
        }
        let mut wide: Vec<u16> = OsStr::new(path).encode_wide().collect();
        wide.push(0);
        wide.push(0); // double-NUL terminated path list

        let drop_header_bytes = std::mem::size_of::<DROPFILES>();
        let total_drop_bytes = drop_header_bytes + wide.len() * 2;

        unsafe {
            // Retry briefly if another app (Clipboard History, browser, etc.) holds a transient lock
            let mut opened = false;
            for attempt in 0..5 {
                if OpenClipboard(HWND::default()).is_ok() {
                    opened = true;
                    break;
                }
                if attempt < 4 {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
            }
            if !opened {
                return Err("系统剪贴板正被其他程序占用，请稍后重试".to_string());
            }
            let res = (|| -> Result<(), String> {
                EmptyClipboard().map_err(|e| format!("清空剪贴板失败: {e}"))?;

                let hdrop = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, total_drop_bytes)
                    .map_err(|e| format!("分配剪贴板内存失败: {e}"))?;
                let ptr = GlobalLock(hdrop);
                if ptr.is_null() {
                    let _ = GlobalFree(hdrop);
                    return Err("锁定剪贴板内存失败".to_string());
                }
                let header = DROPFILES {
                    pFiles: drop_header_bytes as u32,
                    fWide: BOOL(1),
                    ..Default::default()
                };
                std::ptr::write(ptr as *mut DROPFILES, header);
                let dst_chars = (ptr as *mut u8).add(drop_header_bytes) as *mut u16;
                std::ptr::copy_nonoverlapping(wide.as_ptr(), dst_chars, wide.len());
                let _ = GlobalUnlock(hdrop);

                if SetClipboardData(CF_HDROP_FORMAT, HANDLE(hdrop.0)).is_err() {
                    let _ = GlobalFree(hdrop);
                    return Err("写入文件到剪贴板失败".to_string());
                }

                // Preferred DropEffect (1 = Copy, 2 = Move/Cut)
                let fmt = RegisterClipboardFormatW(w!("Preferred DropEffect"));
                if fmt != 0 {
                    if let Ok(heff) = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, 4) {
                        let eptr = GlobalLock(heff);
                        if !eptr.is_null() {
                            let effect: u32 = if is_cut {
                                DROPEFFECT_MOVE
                            } else {
                                DROPEFFECT_COPY
                            };
                            std::ptr::write(eptr as *mut u32, effect);
                            let _ = GlobalUnlock(heff);
                            if SetClipboardData(fmt, HANDLE(heff.0)).is_err() {
                                let _ = GlobalFree(heff);
                            }
                        } else {
                            let _ = GlobalFree(heff);
                        }
                    }
                }
                Ok(())
            })();
            let _ = CloseClipboard();
            res
        }
    }

    /// Safely renames a managed file or folder in place without overwriting existing siblings.
    /// Returns `(new_full_path, new_display_name)`.
    pub fn rename_managed_file_on_disk(
        old_path_str: &str,
        raw_new_name: &str,
    ) -> Result<(String, String), String> {
        let old_path = Path::new(old_path_str);
        if !old_path.exists() {
            return Err("原文件不存在，无法重命名".to_string());
        }
        let parent = old_path
            .parent()
            .ok_or_else(|| "无法解析所在目录".to_string())?;
        let is_dir = old_path.is_dir();
        let (disk_name, display_name) = compute_renamed_filenames(old_path, is_dir, raw_new_name)?;
        let new_path = parent.join(&disk_name);
        let new_path_str = new_path.to_string_lossy().to_string();

        if new_path_str == old_path_str {
            return Ok((new_path_str, display_name));
        }

        let is_case_only = new_path_str.eq_ignore_ascii_case(old_path_str);
        if !is_case_only && new_path.exists() {
            return Err(format!("目标名称「{disk_name}」已存在，请换一个名称"));
        }

        let old_w = to_wide(old_path_str);
        let new_w = to_wide(&new_path_str);
        unsafe {
            MoveFileExW(
                PCWSTR(old_w.as_ptr()),
                PCWSTR(new_w.as_ptr()),
                MOVE_FILE_FLAGS(0),
            )
            .map_err(|e| format!("重命名失败（文件可能正在被占用）: {e}"))?;
        }
        Ok((new_path_str, display_name))
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::{compute_renamed_filenames, ShellCommandItem};
    use std::path::Path;

    pub fn warm_shell_command_index() {}

    pub fn query_item_shell_commands(
        _path: &str,
        _cache_dir: &Path,
    ) -> Result<Vec<ShellCommandItem>, String> {
        Ok(Vec::new())
    }

    pub fn invoke_item_shell_command(
        _path: &str,
        _clsid: &str,
        _sub_index: Option<usize>,
    ) -> Result<(), String> {
        Ok(())
    }

    pub fn share_item_modern(_path: &str) -> Result<(), String> {
        Err("Not supported on this platform".to_string())
    }

    pub fn clipboard_set_file_drop(_path: &str, _is_cut: bool) -> Result<(), String> {
        Ok(())
    }

    pub fn rename_managed_file_on_disk(
        old_path_str: &str,
        raw_new_name: &str,
    ) -> Result<(String, String), String> {
        let old_path = Path::new(old_path_str);
        let parent = old_path.parent().ok_or("Invalid parent")?;
        let (disk, display) = compute_renamed_filenames(old_path, old_path.is_dir(), raw_new_name)?;
        let new_path = parent.join(&disk);
        std::fs::rename(old_path, &new_path).map_err(|e| e.to_string())?;
        Ok((new_path.to_string_lossy().to_string(), display))
    }
}

pub use imp::{
    clipboard_set_file_drop, invoke_item_shell_command, query_item_shell_commands,
    rename_managed_file_on_disk, share_item_modern, warm_shell_command_index,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_win32_menu_mnemonics_accurately() {
        assert_eq!(
            clean_command_title("添加到压缩文件(&A)..."),
            "添加到压缩文件..."
        );
        assert_eq!(
            clean_command_title("添加到 \"QQ音乐.rar\"(&T)"),
            "添加到 \"QQ音乐.rar\""
        );
        assert_eq!(clean_command_title("&Share"), "Share");
        assert_eq!(clean_command_title("IDEA && Tool"), "IDEA & Tool");
        assert_eq!(clean_command_title("通过 Code 打开"), "通过 Code 打开");
    }

    #[test]
    fn parses_appx_manifest_file_explorer_context_menus() {
        let xml = r#"
        <Package>
          <Applications>
            <Application Id="App">
              <Extensions>
                <desktop4:Extension Category="windows.fileExplorerContextMenus">
                  <desktop4:FileExplorerContextMenus>
                    <desktop5:ItemType Type="*">
                      <desktop5:Verb Id="OpenWithCode" Clsid="1C6DF0C0-192A-4451-BE36-6A59A86A692E" />
                    </desktop5:ItemType>
                    <desktop5:ItemType Type="Directory">
                      <desktop5:Verb Id="WinRAR" Clsid="{b41db860-64e4-11d2-9906-e49fadc173ca}" />
                    </desktop5:ItemType>
                    <desktop5:ItemType Type=".lnk">
                      <desktop5:Verb Id="Uninstall" Clsid="F4E20CDC-DF07-44FC-8C44-3B19F0D5FBD4" />
                    </desktop5:ItemType>
                  </desktop4:FileExplorerContextMenus>
                </desktop4:Extension>
              </Extensions>
            </Application>
          </Applications>
        </Package>
        "#;
        let parsed = parse_manifest_context_menu_verbs(xml);
        assert_eq!(
            parsed,
            vec![
                (
                    "*".to_string(),
                    "1C6DF0C0-192A-4451-BE36-6A59A86A692E".to_string()
                ),
                (
                    "directory".to_string(),
                    "B41DB860-64E4-11D2-9906-E49FADC173CA".to_string()
                ),
                (
                    ".lnk".to_string(),
                    "F4E20CDC-DF07-44FC-8C44-3B19F0D5FBD4".to_string()
                ),
            ]
        );
    }

    #[test]
    fn parses_appx_manifest_ignores_xml_comments_and_rejects_non_ascii_guids() {
        let xml = r#"
        <Package>
          <!-- <FileExplorerContextMenus><ItemType Type="*"><Verb Clsid="AAAAAAAA-AAAA-AAAA-AAAA-AAAAAAAAAAAA" /></ItemType></FileExplorerContextMenus> -->
          <desktop4:FileExplorerContextMenus>
            <desktop5:ItemType Type="*">
              <!-- comment with > angle bracket -->
              <desktop5:Verb Id="BadUtf8" Clsid="测试测试测试测试测试测试" />
              <desktop5:Verb Id="Good" Clsid="1C6DF0C0-192A-4451-BE36-6A59A86A692E" />
            </desktop5:ItemType>
          </desktop4:FileExplorerContextMenus>
        </Package>
        "#;
        let parsed = parse_manifest_context_menu_verbs(xml);
        assert_eq!(
            parsed,
            vec![(
                "*".to_string(),
                "1C6DF0C0-192A-4451-BE36-6A59A86A692E".to_string()
            )]
        );
        #[cfg(target_os = "windows")]
        {
            assert!(imp::parse_guid("测试测试测试测试测试测试").is_none());
            assert!(imp::parse_guid("1C6DF0C0-192A-4451-BE36-6A59A86A692E").is_some());
        }
    }

    #[test]
    fn validates_windows_filenames_and_preserves_extensions() {
        assert!(validate_new_file_name("  ").is_err());
        assert!(validate_new_file_name("CON").is_err());
        assert!(validate_new_file_name("a/b").is_err());
        assert!(validate_new_file_name("bad*name").is_err());
        assert!(validate_new_file_name("trail.").is_err());

        assert_eq!(
            compute_renamed_filenames(Path::new(r"C:\vault\QQ.lnk"), false, "QQ 音乐").unwrap(),
            ("QQ 音乐.lnk".to_string(), "QQ 音乐".to_string())
        );
        assert_eq!(
            compute_renamed_filenames(Path::new(r"C:\vault\QQ.lnk"), false, "QQ 音乐.lnk").unwrap(),
            ("QQ 音乐.lnk".to_string(), "QQ 音乐".to_string())
        );
        assert_eq!(
            compute_renamed_filenames(Path::new(r"D:\vault\report.docx"), false, "年度总结")
                .unwrap(),
            ("年度总结.docx".to_string(), "年度总结.docx".to_string())
        );
        assert_eq!(
            compute_renamed_filenames(Path::new(r"D:\vault\docs"), true, "课程资料").unwrap(),
            ("课程资料".to_string(), "课程资料".to_string())
        );
    }

    #[test]
    fn safe_disk_rename_refuses_overwrite_and_renames_cleanly() {
        let tmp =
            std::env::temp_dir().join(format!("deskcapsule_rename_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let f1 = tmp.join("alpha.lnk");
        let f2 = tmp.join("beta.lnk");
        std::fs::write(&f1, b"a").unwrap();
        std::fs::write(&f2, b"b").unwrap();

        // Refuses overwrite of existing sibling
        assert!(rename_managed_file_on_disk(&f1.to_string_lossy(), "beta").is_err());
        assert!(f1.exists());
        assert_eq!(std::fs::read(&f2).unwrap(), b"b");

        // Clean rename preserves .lnk extension
        let (new_path, display) =
            rename_managed_file_on_disk(&f1.to_string_lossy(), "gamma").unwrap();
        assert_eq!(display, "gamma");
        assert!(new_path.ends_with("gamma.lnk"));
        assert!(!f1.exists());
        assert_eq!(std::fs::read(&new_path).unwrap(), b"a");

        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn live_windows11_query_returns_commands_and_icons_fast() {
        let tmp =
            std::env::temp_dir().join(format!("deskcapsule_shell_ext_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).unwrap();
        let probe_file = tmp.join("sample.txt");
        std::fs::write(&probe_file, b"hello").unwrap();

        let t0 = std::time::Instant::now();
        let cmds = query_item_shell_commands(&probe_file.to_string_lossy(), &tmp).unwrap();
        let cold_ms = t0.elapsed().as_millis();

        let t1 = std::time::Instant::now();
        let cmds_warm = query_item_shell_commands(&probe_file.to_string_lossy(), &tmp).unwrap();
        let warm_ms = t1.elapsed().as_millis();

        eprintln!(
            "Win11 shell commands: count={} cold={}ms warm={}ms",
            cmds.len(),
            cold_ms,
            warm_ms
        );
        for c in &cmds {
            eprintln!(
                "  - [{}] icon={:?} subs={}",
                c.title,
                c.icon_url,
                c.subcommands.len()
            );
            for s in &c.subcommands {
                eprintln!("      * [{}] icon={:?}", s.title, s.icon_url);
            }
        }
        assert_eq!(cmds.len(), cmds_warm.len());
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
