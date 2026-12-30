use serde::{Deserialize, Serialize};
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicUsize};
use std::sync::Mutex;
use std::time::Instant;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppEntry {
    pub id: String,
    pub name: String,
    pub path: String,
    pub color: String,
    pub glyph: String,
    pub icon_data_url: Option<String>,
    pub is_system: bool,
    #[serde(default)]
    pub vaulted: bool,
    #[serde(default)]
    pub original_desktop_path: Option<String>,
    pub col: Option<u32>,
    pub row: Option<u32>,
    #[serde(default)]
    pub slot: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderCapsule {
    pub id: String,
    pub title: String,
    pub col: u32,
    pub row: u32,
    pub apps: Vec<AppEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PersistedConfig {
    pub active_grid: String,
    pub grid_layouts: Vec<GridLayout>,
    pub alpha: f64,
    pub blur: u32,
    pub radius: u32,
    pub stiffness: f64,
    pub damping: f64,
    pub time_scale: f64,
    pub pod_grid_mode: String,
    pub engine: String,
    pub close_on_launch: bool,
    pub show_ghost_anchor: bool,
    pub show_grid_lines: bool,
    pub hide_native_icons: bool,
    pub auto_suspend: bool,
    pub autostart: bool,
    pub folders: Vec<FolderCapsule>,
    pub desktop_apps: Vec<AppEntry>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GridLayout {
    pub grid: String,
    pub positions: Vec<(String, u32, u32)>,
}

impl Default for PersistedConfig {
    fn default() -> Self {
        Self {
            active_grid: String::new(),
            grid_layouts: Vec::new(),
            alpha: 0.46,
            blur: 48,
            radius: 38,
            stiffness: 520.0,
            damping: 40.0,
            time_scale: 1.0,
            pod_grid_mode: "2x2".to_string(),
            engine: "spring".to_string(),
            close_on_launch: true,
            show_ghost_anchor: true,
            show_grid_lines: false,
            hide_native_icons: false,
            auto_suspend: true,
            autostart: false,
            folders: Vec::new(),
            desktop_apps: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkAreaRect {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DesktopGridMetrics {
    pub origin_x: f64,
    pub origin_y: f64,
    pub cell_w: f64,
    pub cell_h: f64,
    pub icon_top: f64,
    pub pod_size: f64,
    pub shortcut_size: f64,
    pub occupied_cells: Vec<(u32, u32)>,
    pub auto_arrange: bool,
}

impl Default for DesktopGridMetrics {
    fn default() -> Self {
        Self {
            origin_x: 20.0,
            origin_y: 16.0,
            cell_w: 104.0,
            cell_h: 108.0,
            icon_top: 8.0,
            pod_size: 56.0,
            shortcut_size: 56.0,
            occupied_cells: Vec::new(),
            auto_arrange: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WallpaperInfo {
    pub data_url: Option<String>,
    pub is_dark: bool,
    pub source_path: Option<String>,
    #[serde(default)]
    pub wallpaper_style: String,
    #[serde(default)]
    pub monitor_left: i32,
    #[serde(default)]
    pub monitor_top: i32,
    #[serde(default)]
    pub monitor_width: i32,
    #[serde(default)]
    pub monitor_height: i32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HitRegionRect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub radius: i32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrunedItemsPayload {
    pub removed_ids: Vec<String>,
    pub removed_paths: Vec<String>,
}

pub struct AppRuntimeState {
    pub config: Mutex<PersistedConfig>,
    pub main_hwnd: AtomicIsize,
    pub native_icons_hidden: AtomicBool,
    pub prior_native_icons_visible: AtomicBool,
    pub config_corrupted: AtomicBool,
    pub exiting: AtomicBool,
    pub frontend_ready: AtomicBool,
    pub active_file_ops: AtomicUsize,
    pub auto_suspend_enabled: AtomicBool,
    pub is_suspended: AtomicBool,
    pub is_hybrid_passthrough: AtomicBool,
    pub pending_new_capsule: AtomicBool,
    /// Native OS DragDrop paths recorded directly from `WindowEvent::DragDrop(Drop)` with a
    /// short TTL so `absorb_dropped_paths` only accepts genuine user-dropped filesystem paths.
    pub recent_native_drops: Mutex<Vec<(String, Instant)>>,
}

impl AppRuntimeState {
    pub fn try_begin_exit(&self) -> Result<(), String> {
        use std::sync::atomic::Ordering::SeqCst;
        if self.exiting.swap(true, SeqCst) {
            return Err("已在退出".into());
        }
        if self.active_file_ops.load(SeqCst) != 0 {
            self.exiting.store(false, SeqCst);
            return Err("正在处理文件，请完成后再退出".into());
        }
        Ok(())
    }

    pub fn new(config: PersistedConfig) -> Self {
        let hide_native = config.hide_native_icons;
        let auto_suspend = config.auto_suspend;
        Self {
            config: Mutex::new(config),
            main_hwnd: AtomicIsize::new(0),
            native_icons_hidden: AtomicBool::new(false),
            prior_native_icons_visible: AtomicBool::new(true),
            config_corrupted: AtomicBool::new(false),
            exiting: AtomicBool::new(false),
            frontend_ready: AtomicBool::new(false),
            active_file_ops: AtomicUsize::new(0),
            auto_suspend_enabled: AtomicBool::new(auto_suspend),
            is_suspended: AtomicBool::new(false),
            is_hybrid_passthrough: AtomicBool::new(!hide_native),
            pending_new_capsule: AtomicBool::new(false),
            recent_native_drops: Mutex::new(Vec::new()),
        }
    }
}
