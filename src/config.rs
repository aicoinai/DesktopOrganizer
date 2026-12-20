use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub enum ShapeMode {
    #[serde(rename = "rect")]
    Rectangle,
    #[serde(rename = "heart")]
    Heart,
    #[serde(rename = "circle")]
    Circle,
    #[serde(rename = "triangle")]
    Triangle,
    #[serde(rename = "diamond")]
    Diamond,
    #[serde(rename = "star")]
    Star,
    #[serde(rename = "spiral")]
    Spiral,
    #[serde(rename = "sine")]
    Sine,
    #[serde(rename = "vshape")]
    VShape,
    #[serde(rename = "arc")]
    Arc,
    #[serde(rename = "cross")]
    Cross,
    #[serde(rename = "text")]
    Text,
}

impl Default for ShapeMode {
    fn default() -> Self { ShapeMode::Rectangle }
}

impl ShapeMode {
    pub fn all() -> &'static [ShapeMode] {
        use ShapeMode::*;
        &[Rectangle, Heart, Circle, Triangle, Diamond, Star, Spiral, Sine, VShape, Arc, Cross, Text]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Zone {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub file_types: Vec<String>,
    #[serde(default = "default_spacing")]
    pub icon_spacing_x: i32,
    #[serde(default = "default_spacing")]
    pub icon_spacing_y: i32,
    #[serde(default = "default_true")]
    pub enabled: bool,
    #[serde(default = "default_sort_mode")]
    pub sort_mode: String,
    #[serde(default)]
    pub is_other: bool,
    #[serde(default)]
    pub children: Vec<Zone>,
    #[serde(default)]
    pub shape: ShapeMode,
    #[serde(default)]
    pub shape_text: String,
}

fn default_spacing() -> i32 { 80 }
fn default_sort_mode() -> String { "name".to_string() }
fn default_true() -> bool { true }
fn default_lang() -> String { "zh".to_string() }

/// Per-monitor layout. Keyed by a stable monitor identity (hardware/device interface id),
/// NOT by enumeration index, so connection/power-on order does not change the mapping.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorProfile {
    #[serde(default)]
    pub id: String,
    /// `\\.\DISPLAYn` at the time this profile was last active (diagnostic only).
    #[serde(default)]
    pub device_name: String,
    #[serde(default)]
    pub primary: bool,
    #[serde(default)]
    pub width: i32,
    #[serde(default)]
    pub height: i32,
    /// Last known virtual-desktop origin of this monitor. Used to detect topology changes
    /// (monitor connection order) and re-apply placements when coordinates shifted.
    #[serde(default)]
    pub monitor_x: i32,
    #[serde(default)]
    pub monitor_y: i32,
    #[serde(default)]
    pub zones: Vec<Zone>,
    /// Last organized icon placements: icon display name -> (x, y) relative to monitor top-left.
    #[serde(default)]
    pub placements: BTreeMap<String, [i32; 2]>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default)]
    pub version: u32,
    #[serde(default = "default_lang")]
    pub lang: String,
    /// Register the app to start in background at login and restore placements.
    #[serde(default = "default_true")]
    pub auto_start: bool,
    /// Re-apply saved icon placements after display topology changes.
    #[serde(default = "default_true")]
    pub auto_restore: bool,
    /// Re-organize automatically when new desktop icons appear (event-driven watcher).
    #[serde(default = "default_true")]
    pub auto_organize: bool,
    /// Closing the window minimizes to tray instead of exiting.
    #[serde(default = "default_true")]
    pub minimize_on_close: bool,
    /// Hardware id of the monitor selected in the editing view last time.
    #[serde(default)]
    pub last_monitor_id: Option<String>,
    /// Hardware ids of the monitors checked as organize targets.
    #[serde(default)]
    pub selected_monitor_ids: Vec<String>,
    #[serde(default)]
    pub profiles: BTreeMap<String, MonitorProfile>,
}

/// Legacy (v <= 3) single-monitor config, read only for migration.
#[derive(Debug, Clone, Deserialize)]
pub struct LegacyConfig {
    #[serde(default)]
    pub monitor_index: usize,
    #[serde(default)]
    pub zones: Vec<Zone>,
}

pub const CURRENT_CONFIG_VERSION: u32 = 4;

impl Config {
    pub fn new() -> Self {
        Self {
            version: CURRENT_CONFIG_VERSION,
            lang: default_lang(),
            auto_start: true,
            auto_restore: true,
            auto_organize: true,
            minimize_on_close: true,
            last_monitor_id: None,
            selected_monitor_ids: Vec::new(),
            profiles: BTreeMap::new(),
        }
    }

    pub fn profile(&self, id: &str) -> Option<&MonitorProfile> {
        self.profiles.get(id)
    }

    pub fn zones_for(&self, mon: &crate::monitor::MonitorInfo) -> Vec<Zone> {
        match self.profiles.get(&mon.id) {
            Some(p) if !p.zones.is_empty() => {
                let mut zones = p.zones.clone();
                let overflow = zones.iter().any(|z| {
                    z.x < 0 || z.y < 0 || z.x + z.width > mon.w || z.y + z.height > mon.h
                });
                let same_size = p.width == mon.w && p.height == mon.h;
                // Saved profile size is the source resolution. If it matches but the stored
                // zones overflow (e.g. imported from another screen size before fitting existed),
                // infer the original resolution from the zone extents and refit.
                let (src_w, src_h) = if p.width > 0 && p.height > 0 && (!same_size || !overflow) {
                    (p.width, p.height)
                } else {
                    (0, 0)
                };
                fit_zones_to_monitor(&mut zones, src_w, src_h, mon.w, mon.h);
                zones
            }
            _ => default_zones(mon.w, mon.h),
        }
    }

    /// Ensure a profile exists for this monitor, creating defaults on first sight.
    /// Does NOT overwrite an existing (possibly intentionally empty) zone list.
    pub fn ensure_profile(&mut self, mon: &crate::monitor::MonitorInfo) -> &mut MonitorProfile {
        let entry = self.profiles.entry(mon.id.clone()).or_insert_with(|| MonitorProfile {
            id: mon.id.clone(),
            device_name: mon.device_name.clone(),
            primary: mon.primary,
            width: mon.w,
            height: mon.h,
            monitor_x: mon.x,
            monitor_y: mon.y,
            zones: default_zones(mon.w, mon.h),
            placements: BTreeMap::new(),
        });
        entry.id = mon.id.clone();
        entry
    }

    pub fn update_geometry(&mut self, mon: &crate::monitor::MonitorInfo) {
        let p = self.ensure_profile(mon);
        p.device_name = mon.device_name.clone();
        p.primary = mon.primary;
        p.width = mon.w;
        p.height = mon.h;
        p.monitor_x = mon.x;
        p.monitor_y = mon.y;
    }

    pub fn set_zones(&mut self, mon: &crate::monitor::MonitorInfo, zones: &[Zone]) {
        let p = self.ensure_profile(mon);
        p.zones = zones.to_vec();
    }

    pub fn set_placements(&mut self, mon: &crate::monitor::MonitorInfo, placements: BTreeMap<String, [i32; 2]>) {
        let p = self.ensure_profile(mon);
        p.placements = placements;
    }

    pub fn topology_changed(&self, monitors: &[crate::monitor::MonitorInfo]) -> bool {
        for m in monitors {
            if let Some(p) = self.profiles.get(&m.id) {
                if p.monitor_x != m.x
                    || p.monitor_y != m.y
                    || p.primary != m.primary
                    || p.width != m.w
                    || p.height != m.h
                {
                    return true;
                }
            }
        }
        // A previously present monitor missing from the current list also counts.
        for (id, p) in &self.profiles {
            if !p.placements.is_empty() && !monitors.iter().any(|m| &m.id == id) {
                return true;
            }
        }
        false
    }

    pub fn has_placements(&self) -> bool {
        self.profiles.values().any(|p| !p.placements.is_empty())
    }
}

pub fn config_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("DesktopOrganizer")
        .join("config.json")
}

/// Legacy config locations (v <= 3 stored `config.json` next to the exe).
fn legacy_candidates() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let exe = std::env::current_exe().unwrap_or_default();
    if let Some(dir) = exe.parent() {
        out.push(dir.join("config.json"));
        if let Some(target_dir) = dir.parent() {
            // Also look at sibling debug/release builds of the same Cargo target dir.
            out.push(target_dir.join("debug").join("config.json"));
            out.push(target_dir.join("release").join("config.json"));
            out.push(target_dir.join("config.json"));
        }
    }
    out.push(PathBuf::from(".").join("config.json"));
    let mut seen = std::collections::HashSet::new();
    out.into_iter().filter(|p| seen.insert(p.clone())).collect()
}

pub fn load_config(monitors: &[crate::monitor::MonitorInfo]) -> Config {
    let path = config_path();
    if let Ok(data) = std::fs::read_to_string(&path) {
        if let Ok(cfg) = serde_json::from_str::<Config>(&data) {
            if cfg.version == CURRENT_CONFIG_VERSION {
                return cfg;
            }
        }
        // Possibly a legacy config written at this path.
        if let Ok(legacy) = serde_json::from_str::<LegacyConfig>(&data) {
            if !legacy.zones.is_empty() {
                return migrate_legacy(legacy, monitors);
            }
        }
    }
    for lp in legacy_candidates() {
        if lp == path {
            continue;
        }
        let Ok(data) = std::fs::read_to_string(&lp) else { continue };
        if let Ok(cfg) = serde_json::from_str::<Config>(&data) {
            if cfg.version == CURRENT_CONFIG_VERSION {
                return cfg;
            }
        }
        if let Ok(legacy) = serde_json::from_str::<LegacyConfig>(&data) {
            // Only accept plausible legacy files that actually contain zones.
            if !legacy.zones.is_empty() {
                return migrate_legacy(legacy, monitors);
            }
        }
    }
    Config::new()
}

fn migrate_legacy(legacy: LegacyConfig, monitors: &[crate::monitor::MonitorInfo]) -> Config {
    let mut cfg = Config::new();
    if !legacy.zones.is_empty() {
        if let Some(m) = monitors.get(legacy.monitor_index).or_else(|| monitors.first()) {
            let mut zones = legacy.zones;
            fit_zones_to_monitor(&mut zones, 0, 0, m.w, m.h);
            let p = cfg.ensure_profile(m);
            p.zones = zones;
        }
    }
    cfg
}

pub fn save_config(cfg: &Config) -> Result<(), String> {
    let path = config_path();
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("创建配置目录失败: {}", e))?;
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|e| format!("序列化配置失败: {}", e))?;
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json.as_bytes()).map_err(|e| format!("写入配置失败: {}", e))?;
    if std::fs::rename(&tmp, &path).is_err() {
        // Windows rename can fail if target exists and is locked; fall back to direct write.
        std::fs::write(&path, json.as_bytes()).map_err(|e| format!("写入配置失败: {}", e))?;
        let _ = std::fs::remove_file(&tmp);
    }
    Ok(())
}

/// Common desktop resolutions used to infer the source size of legacy/plain zone
/// exports that carry no resolution metadata.
const KNOWN_RESOLUTIONS: &[(i32, i32)] = &[
    (1280, 720),
    (1280, 800),
    (1366, 768),
    (1440, 900),
    (1600, 900),
    (1680, 1050),
    (1920, 1080),
    (1920, 1200),
    (2560, 1080),
    (2560, 1440),
    (2560, 1600),
    (3440, 1440),
    (3840, 2160),
    (1080, 1920),
    (1200, 1920),
    (1440, 2560),
    (2160, 3840),
];

fn infer_source_resolution(max_r: i32, max_b: i32, dst_w: i32, dst_h: i32) -> Option<(i32, i32)> {
    if max_r <= 0 || max_b <= 0 {
        return None;
    }
    for &(w, h) in KNOWN_RESOLUTIONS {
        if w == dst_w && h == dst_h {
            continue;
        }
        // Layouts usually leave a small margin, so accept bounds filling >=85% of the screen.
        if max_r <= w && max_b <= h
            && max_r as f32 >= w as f32 * 0.85
            && max_b as f32 >= h as f32 * 0.85
        {
            return Some((w, h));
        }
    }
    None
}

/// Clamp a single zone (and its children) into the given bounds.
fn sanitize_zone(z: &mut Zone, max_w: i32, max_h: i32) {
    let max_w = max_w.max(1);
    let max_h = max_h.max(1);
    let min_w = 16.min(max_w);
    let min_h = 16.min(max_h);
    z.width = z.width.clamp(min_w, max_w);
    z.height = z.height.clamp(min_h, max_h);
    z.x = z.x.clamp(0, (max_w - z.width).max(0));
    z.y = z.y.clamp(0, (max_h - z.height).max(0));
    let (pw, ph) = (z.width, z.height);
    for c in z.children.iter_mut() {
        let cmin_w = 8.min(pw).max(1);
        let cmin_h = 8.min(ph).max(1);
        c.width = c.width.clamp(cmin_w, pw);
        c.height = c.height.clamp(cmin_h, ph);
        c.x = c.x.clamp(0, (pw - c.width).max(0));
        c.y = c.y.clamp(0, (ph - c.height).max(0));
    }
}

/// Fit zones to the target monitor resolution.
/// * `src_w/src_h > 0`: scale proportionally from the explicit source resolution
///   when it differs from the target; otherwise only clamp into bounds.
/// * `src_w/src_h == 0`: infer the source resolution from the zone extents (known
///   resolution match or overflow bounding box) and scale to fit; finally clamp.
pub fn fit_zones_to_monitor(zones: &mut [Zone], src_w: i32, src_h: i32, dst_w: i32, dst_h: i32) {
    let dst_w = dst_w.max(1);
    let dst_h = dst_h.max(1);
    if zones.is_empty() {
        return;
    }
    let max_r = zones.iter().map(|z| z.x.saturating_add(z.width)).max().unwrap_or(0);
    let max_b = zones.iter().map(|z| z.y.saturating_add(z.height)).max().unwrap_or(0);
    let (mut fx, mut fy) = (1.0f32, 1.0f32);
    if src_w > 0 && src_h > 0 {
        if src_w != dst_w || src_h != dst_h {
            fx = dst_w as f32 / src_w as f32;
            fy = dst_h as f32 / src_h as f32;
        }
    } else if let Some((w, h)) = infer_source_resolution(max_r, max_b, dst_w, dst_h) {
        fx = dst_w as f32 / w as f32;
        fy = dst_h as f32 / h as f32;
    } else if max_r > dst_w || max_b > dst_h {
        if max_r > dst_w {
            fx = dst_w as f32 / max_r.max(1) as f32;
        }
        if max_b > dst_h {
            fy = dst_h as f32 / max_b.max(1) as f32;
        }
    }
    let scale = (fx - 1.0).abs() > 0.001 || (fy - 1.0).abs() > 0.001;
    for z in zones.iter_mut() {
        if scale {
            z.x = (z.x as f32 * fx).round() as i32;
            z.y = (z.y as f32 * fy).round() as i32;
            z.width = (z.width as f32 * fx).round().max(1.0) as i32;
            z.height = (z.height as f32 * fy).round().max(1.0) as i32;
            z.icon_spacing_x = (z.icon_spacing_x as f32 * fx).round().max(20.0) as i32;
            z.icon_spacing_y = (z.icon_spacing_y as f32 * fy).round().max(20.0) as i32;
            for c in z.children.iter_mut() {
                c.x = (c.x as f32 * fx).round() as i32;
                c.y = (c.y as f32 * fy).round() as i32;
                c.width = (c.width as f32 * fx).round().max(1.0) as i32;
                c.height = (c.height as f32 * fy).round().max(1.0) as i32;
                c.icon_spacing_x = (c.icon_spacing_x as f32 * fx).round().max(10.0) as i32;
                c.icon_spacing_y = (c.icon_spacing_y as f32 * fy).round().max(10.0) as i32;
            }
        }
        sanitize_zone(z, dst_w, dst_h);
    }
}

pub fn default_zones(mon_w: i32, mon_h: i32) -> Vec<Zone> {
    default_zones_with_padding(mon_w, mon_h, 30)
}

pub fn default_zones_with_padding(mon_w: i32, mon_h: i32, pad: i32) -> Vec<Zone> {
    let cols: usize = 3;
    let cw = mon_w / cols as i32;
    let p = pad.max(5).min(150);

    let row_weights: [i32; 4] = [3, 3, 2, 2];
    let total_weight: i32 = row_weights.iter().sum();
    let mut row_ys: [i32; 4] = [0; 4];
    let mut row_hs: [i32; 4] = [0; 4];
    let mut cum = 0;
    for i in 0..4 {
        let rh = mon_h * row_weights[i] / total_weight;
        row_ys[i] = cum;
        row_hs[i] = rh;
        cum += rh;
    }

    let grid: [(&str, &[&str], bool); 12] = [
        ("浏览器",   &["浏览器"],   false),
        ("编程开发", &["编程开发"], false),
        ("办公学习", &["办公学习"], false),
        ("社交聊天", &["社交聊天"], false),
        ("文件夹",   &["文件夹"],   false),
        ("影音娱乐", &["影音娱乐"], false),
        ("游戏",     &["游戏"],     false),
        ("系统工具", &["系统工具"], false),
        // Default catch-all: every unmatched icon (especially shortcuts not covered by
        // other zones) lands here instead of being left behind.
        ("程序(未分类)", &["程序"], true),
        ("系统图标", &["系统图标"], false),
        ("网络位置", &["网络位置"], false),
        ("文档", &[".txt", ".doc", ".docx", ".pdf", ".xls", ".xlsx", ".ppt", ".pptx", ".csv", ".md", ".rtf", ".odt"], false),
    ];

    let mut zones = Vec::with_capacity(12);
    for (i, (name, types, is_other)) in grid.iter().enumerate() {
        let col = (i % cols) as i32;
        let row_idx = (i / cols) as usize;
        zones.push(Zone {
            name: name.to_string(),
            x: col * cw + p,
            y: row_ys[row_idx] + p,
            width: cw - p * 2,
            height: (row_hs[row_idx] - p * 2).max(40),
            file_types: types.iter().map(|s| s.to_string()).collect(),
            icon_spacing_x: 80,
            icon_spacing_y: 80,
            enabled: true,
            sort_mode: "name".to_string(),
            is_other: *is_other,
            children: vec![],
            shape: ShapeMode::Rectangle,
            shape_text: String::new(),
        });
    }
    zones
}

pub const FILE_TYPE_PRESETS: &[(&str, &[&str])] = &[
    ("编程开发", &["编程开发"]),
    ("设计创作", &["设计创作"]),
    ("办公学习", &["办公学习"]),
    ("浏览器",   &["浏览器"]),
    ("社交聊天", &["社交聊天"]),
    ("影音娱乐", &["影音娱乐"]),
    ("游戏",     &["游戏"]),
    ("系统工具", &["系统工具"]),
    ("程序",     &["程序"]),
    ("文档",      &[".txt",".doc",".docx",".pdf",".xls",".xlsx",".ppt",".pptx",".csv",".md",".rtf",".odt"]),
    ("图片",    &[".jpg",".jpeg",".png",".gif",".bmp",".svg",".webp",".ico",".tiff",".psd"]),
    ("视频",    &[".mp4",".avi",".mkv",".mov",".wmv",".flv",".webm",".m4v",".mpg"]),
    ("音频",     &[".mp3",".wav",".flac",".aac",".wma",".ogg",".m4a"]),
    ("代码",      &[".py",".js",".ts",".html",".css",".json",".xml",".yaml",".yml",".java",".cpp",".c",".h",".cs",".go",".rs",".rb",".sh",".bat",".ps1"]),
    ("压缩包",  &[".zip",".rar",".7z",".tar",".gz",".bz2",".xz"]),
    ("快捷方式", &[".lnk",".url"]),
    ("文件夹",   &["文件夹"]),
    ("系统图标", &["系统图标"]),
    ("网络位置", &["网络位置"]),
];
