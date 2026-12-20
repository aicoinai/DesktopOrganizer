//! Application state and behaviour (independent of GDI drawing).

use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::config::{self, Config, Zone, ShapeMode};
use crate::desktop;
use crate::icons;
use crate::i18n::{Lang};
use crate::monitor::{self, MonitorInfo};
use crate::shapes;
use crate::ui::Gfx;

pub const TIMER_SAVE: usize = 1;
pub const TIMER_RESTORE: usize = 2;
pub const TIMER_AUTO_ORG: usize = 4;

pub const ES_AUTOHSCROLL: u32 = 0x0080;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RectI {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

impl RectI {
    pub fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    pub fn right(&self) -> i32 { self.x + self.w }
    pub fn bottom(&self) -> i32 { self.y + self.h }
    pub fn contains(&self, px: i32, py: i32) -> bool {
        px >= self.x && py >= self.y && px < self.x + self.w && py < self.y + self.h
    }
    pub fn inset(&self, n: i32) -> Self {
        Self { x: self.x + n, y: self.y + n, w: (self.w - n * 2).max(0), h: (self.h - n * 2).max(0) }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SidebarTab { Layout, Preview, Settings }

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dropdown { Monitor, Sort, ShapeMode }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusKind { Info, Success, Error }

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditField { Name, Types, Spx, Spy, X, Y, W, H, ShapeText }

pub const EDIT_FIELDS: [EditField; 9] = [
    EditField::Name, EditField::Types, EditField::Spx, EditField::Spy,
    EditField::X, EditField::Y, EditField::W, EditField::H, EditField::ShapeText,
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hit {
    Tab(SidebarTab),
    MonitorCombo,
    MonitorPick(usize),
    MonitorCheck(usize),
    Density(i32),
    SpacingSlider,
    AddZone,
    DeleteZone,
    ClearZones,
    ResetZones,
    Organize,
    Undo,
    Redo,
    ZoneRow(usize),
    ChildRow(usize),
    DeleteChild(usize),
    AddChild,
    BackParent,
    Preset(usize),
    SortCombo,
    SortPick(String),
    ShapeModeCombo,
    ShapeModePick(usize),
    RefreshPreview,
    ToggleAutoStart,
    ToggleAutoRestore,
    ToggleAutoOrganize,
    ToggleMinimizeOnClose,
    ToggleKeybinds,
    RestoreNow,
    MinimizeToTray,
    ImportZones,
    ExportZones,
    CheckEnabled,
    CheckOther,
    LangPick(usize),
}

pub struct EditCtl {
    pub field: EditField,
    pub hwnd: HWND,
}

pub struct Thumb {
    pub w: u32,
    pub h: u32,
    pub dib: HBITMAP,
}

impl Drop for Thumb {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(self.dib.0));
        }
    }
}

#[derive(Clone)]
pub struct Drawing {
    pub start: (i32, i32),
    pub current: (i32, i32),
}

#[derive(Debug, Clone)]
pub struct ResizeDrag {
    pub zone_idx: usize,
    pub child_idx: Option<usize>,
    pub edge: u8,
    pub orig_x: i32,
    pub orig_y: i32,
    pub orig_w: i32,
    pub orig_h: i32,
    pub start_dx: i32,
    pub start_dy: i32,
}

#[derive(Debug, Clone)]
pub struct ZoneDrag {
    pub zone_idx: usize,
    pub child_idx: Option<usize>,
    pub orig_x: i32,
    pub orig_y: i32,
    pub start_dx: i32,
    pub start_dy: i32,
}

pub const GRID_SNAP: i32 = 80;

pub struct PendingRestore {
    pub at: Instant,
    pub attempts: u32,
    pub silent: bool,
}

#[derive(Default)]
pub struct UiState {
    pub hits: Vec<(RectI, Hit)>,
    pub tooltips: Vec<(RectI, String)>,
    pub hover: Option<Hit>,
    pub edit_slots: Vec<(EditField, Option<RectI>)>,
}

pub struct App {
    pub hwnd: HWND,
    pub monitors: Vec<MonitorInfo>,
    pub cur_mon: usize,
    pub sel_mons: Vec<String>,
    pub mon_x: i32,
    pub mon_y: i32,
    pub mon_w: i32,
    pub mon_h: i32,
    pub zones: Vec<Zone>,
    pub sel_zone: i32,
    pub sel_child: Option<usize>,
    pub drawing: Option<Drawing>,
    pub resize_drag: Option<ResizeDrag>,
    pub zone_drag: Option<ZoneDrag>,
    pub edit_name: String,
    pub edit_types: String,
    pub edit_spx: String,
    pub edit_spy: String,
    pub edit_enabled: bool,
    pub edit_x: String,
    pub edit_y: String,
    pub edit_w: String,
    pub edit_h: String,
    pub edit_sort_mode: String,
    pub edit_is_other: bool,
    pub edit_shape: ShapeMode,
    pub edit_shape_text: String,
    pub spacing_pct: i32,
    pub grid_padding: i32,
    pub status: String,
    pub status_kind: StatusKind,
    pub preview_icons: Vec<desktop::IconClass>,
    pub preview_dirty: bool,
    pub keybinds_enabled: bool,
    pub undo_stack: Vec<Vec<Zone>>,
    pub redo_stack: Vec<Vec<Zone>>,
    pub thumb_cache: HashMap<String, Thumb>,
    pub lang: Lang,
    pub config: Config,
    pub config_dirty: bool,
    pub saved_at: Option<Instant>,
    pub sidebar_tab: SidebarTab,
    pub layout_scroll: i32,
    pub zone_list_scroll: i32,
    pub preview_scroll: i32,
    pub settings_scroll: i32,
    pub settings_content_h: i32,
    pub settings_view_rect: RectI,
    pub dropdown: Option<Dropdown>,
    pub mouse: (i32, i32),
    pub slider_drag: bool,
    pub ui_scale: f32,
    pub pending_restore: Option<PendingRestore>,
    pub gfx: Gfx,
    pub edit_controls: Vec<EditCtl>,
    pub syncing_edits: bool,
    pub last_edit_undo: Option<Instant>,
    pub last_edit_rects: Vec<(EditField, Option<RectI>)>,
    pub scroll_selected_into_view: bool,
    pub cursor_kind: CursorKind,
    pub canvas_rect: RectI,
    pub ui: UiState,
    pub sidebar_rect: RectI,
    pub zone_list_view_rect: RectI,
    pub props_view_rect: RectI,
    pub preview_view_rect: RectI,
    pub slider_rect: RectI,
    pub monitor_combo_rect: RectI,
    pub sort_combo_rect: RectI,
    pub shape_combo_rect: RectI,
    pub props_content_h: i32,
    pub preview_content_h: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorKind { Arrow, Hand, SizeWE, SizeNS, SizeNWSE, SizeNESW }

impl App {
    pub fn new(hwnd: HWND, background_mode: bool) -> Self {
        let monitors = monitor::enumerate();
        let mut config = config::load_config(&monitors);
        let lang = Lang::from_code(&config.lang);
        let topology_changed = config.topology_changed(&monitors);
        for m in &monitors {
            config.ensure_profile(m);
        }
        // Restore the monitor the user was last viewing; fall back to the primary monitor
        // only when it is absent (first launch or disconnected).
        let cur_mon = config
            .last_monitor_id
            .as_ref()
            .and_then(|id| monitors.iter().position(|m| &m.id == id))
            .or_else(|| monitors.iter().position(|m| m.primary))
            .unwrap_or(0);
        let (mon_x, mon_y, mon_w, mon_h) = if let Some(m) = monitors.get(cur_mon) {
            (m.x, m.y, m.w, m.h)
        } else {
            (0, 0, 1920, 1080)
        };
        let zones = if let Some(m) = monitors.get(cur_mon) {
            config.zones_for(m)
        } else {
            config::default_zones(mon_w, mon_h)
        };
        let mut sel_mons: Vec<String> = config
            .selected_monitor_ids
            .iter()
            .filter(|id| monitors.iter().any(|m| &&m.id == id))
            .cloned()
            .collect();
        if sel_mons.is_empty() {
            sel_mons = monitors.get(cur_mon).map(|m| vec![m.id.clone()]).unwrap_or_default();
        }
        if let Some(m) = monitors.get(cur_mon) {
            if !sel_mons.contains(&m.id) {
                sel_mons.push(m.id.clone());
            }
        }

        let dpi = unsafe { windows::Win32::UI::HiDpi::GetDpiForWindow(hwnd) };
        let ui_scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let gfx = Gfx::new(ui_scale, lang);

        let mut app = Self {
            hwnd,
            monitors,
            cur_mon,
            sel_mons,
            mon_x, mon_y, mon_w, mon_h,
            zones,
            sel_zone: -1,
            sel_child: None,
            drawing: None,
            resize_drag: None,
            zone_drag: None,
            edit_name: String::new(),
            edit_types: String::new(),
            edit_spx: "80".into(),
            edit_spy: "80".into(),
            edit_enabled: true,
            edit_x: String::new(),
            edit_y: String::new(),
            edit_w: String::new(),
            edit_h: String::new(),
            edit_sort_mode: "name".into(),
            edit_is_other: false,
            edit_shape: ShapeMode::Rectangle,
            edit_shape_text: String::new(),
            spacing_pct: 100,
            grid_padding: 30,
            status: String::new(),
            status_kind: StatusKind::Info,
            preview_icons: Vec::new(),
            preview_dirty: true,
            keybinds_enabled: true,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            thumb_cache: HashMap::new(),
            lang,
            config,
            config_dirty: false,
            saved_at: None,
            sidebar_tab: SidebarTab::Layout,
            layout_scroll: 0,
            zone_list_scroll: 0,
            preview_scroll: 0,
            settings_scroll: 0,
            settings_content_h: 0,
            settings_view_rect: RectI::new(0, 0, 0, 0),
            dropdown: None,
            mouse: (0, 0),
            slider_drag: false,
            ui_scale,
            pending_restore: None,
            gfx,
            edit_controls: Vec::new(),
            syncing_edits: false,
            last_edit_undo: None,
            last_edit_rects: Vec::new(),
            scroll_selected_into_view: false,
            cursor_kind: CursorKind::Arrow,
            canvas_rect: RectI::new(0, 0, 100, 100),
            ui: UiState::default(),
            sidebar_rect: RectI::new(0, 0, 0, 0),
            zone_list_view_rect: RectI::new(0, 0, 0, 0),
            props_view_rect: RectI::new(0, 0, 0, 0),
            preview_view_rect: RectI::new(0, 0, 0, 0),
            slider_rect: RectI::new(0, 0, 100, 24),
            monitor_combo_rect: RectI::new(0, 0, 0, 0),
            sort_combo_rect: RectI::new(0, 0, 0, 0),
            shape_combo_rect: RectI::new(0, 0, 0, 0),
            props_content_h: 0,
            preview_content_h: 0,
        };

        // Keep the login auto-start entry in sync with the saved preference.
        if let Err(e) = crate::autostart::set_enabled(app.config.auto_start) {
            app.set_status(&app.trf1("autostart_failed", e), StatusKind::Error);
        }

        app.config_dirty = true;
        unsafe {
            SetTimer(hwnd, TIMER_SAVE, 400, None);
        }

        if app.config.auto_restore && app.config.has_placements() && (background_mode || topology_changed) {
            app.schedule_restore(2000, background_mode);
        }
        app
    }

    pub fn tr<'a>(&self, key: &'a str) -> &'a str {
        crate::i18n::t(self.lang, key)
    }

    pub fn trf1(&self, key: &str, a: impl std::fmt::Display) -> String {
        self.tr(key).replacen("{}", &a.to_string(), 1)
    }
    pub fn trf2(&self, key: &str, a: impl std::fmt::Display, b: impl std::fmt::Display) -> String {
        self.tr(key).replacen("{}", &a.to_string(), 1).replacen("{}", &b.to_string(), 1)
    }
    pub fn trf3(&self, key: &str, a: impl std::fmt::Display, b: impl std::fmt::Display, c: impl std::fmt::Display) -> String {
        self.tr(key)
            .replacen("{}", &a.to_string(), 1)
            .replacen("{}", &b.to_string(), 1)
            .replacen("{}", &c.to_string(), 1)
    }
    pub fn trf4(&self, key: &str, a: impl std::fmt::Display, b: impl std::fmt::Display, c: impl std::fmt::Display, d: impl std::fmt::Display) -> String {
        self.tr(key)
            .replacen("{}", &a.to_string(), 1)
            .replacen("{}", &b.to_string(), 1)
            .replacen("{}", &c.to_string(), 1)
            .replacen("{}", &d.to_string(), 1)
    }
    pub fn trf5(&self, key: &str, a: impl std::fmt::Display, b: impl std::fmt::Display, c: impl std::fmt::Display, d: impl std::fmt::Display, e: impl std::fmt::Display) -> String {
        self.tr(key)
            .replacen("{}", &a.to_string(), 1)
            .replacen("{}", &b.to_string(), 1)
            .replacen("{}", &c.to_string(), 1)
            .replacen("{}", &d.to_string(), 1)
            .replacen("{}", &e.to_string(), 1)
    }

    pub fn set_status(&mut self, msg: &str, kind: StatusKind) {
        self.status = msg.to_string();
        self.status_kind = kind;
        self.invalidate();
    }

    pub fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(self.hwnd, None, false);
        }
    }

    pub fn monitor_label(&self, idx: usize) -> String {
        if let Some(m) = self.monitors.get(idx) {
            let n = idx + 1;
            let key = if m.primary { "monitor_main" } else { "monitor_aux" };
            self.tr(key)
                .replacen("{}", &n.to_string(), 1)
                .replacen("{}", &m.w.to_string(), 1)
                .replacen("{}", &m.h.to_string(), 1)
        } else {
            String::new()
        }
    }

    pub fn is_monitor_selected(&self, idx: usize) -> bool {
        self.monitors.get(idx).map(|m| self.sel_mons.contains(&m.id)).unwrap_or(false)
    }

    pub fn toggle_monitor_selected(&mut self, idx: usize) {
        if let Some(m) = self.monitors.get(idx).cloned() {
            if let Some(pos) = self.sel_mons.iter().position(|id| id == &m.id) {
                self.sel_mons.remove(pos);
            } else {
                self.sel_mons.push(m.id);
            }
            self.touch();
        }
    }

    /// Switch the editing view to another monitor, saving current state first.
    pub fn switch_to_monitor(&mut self, idx: usize) {
        if idx >= self.monitors.len() || idx == self.cur_mon {
            return;
        }
        self.apply_editor();
        self.sync_current_profile();
        self.save_now();
        self.cur_mon = idx;
        let m = self.monitors[idx].clone();
        self.mon_x = m.x;
        self.mon_y = m.y;
        self.mon_w = m.w;
        self.mon_h = m.h;
        if !self.sel_mons.contains(&m.id) {
            self.sel_mons.push(m.id.clone());
        }
        self.zones = self.config.zones_for(&m);
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.sel_zone = -1;
        self.sel_child = None;
        self.drawing = None;
        self.zone_drag = None;
        self.resize_drag = None;
        self.load_editor(-1);
        self.preview_dirty = true;
        self.layout_scroll = 0;
        self.zone_list_scroll = 0;
        self.preview_scroll = 0;
        self.sync_monitor_state();
        self.save_now();
        self.invalidate();
    }

    /// Persist the active editing monitor and the checked organize targets.
    pub fn sync_monitor_state(&mut self) {
        self.config.last_monitor_id = self.monitors.get(self.cur_mon).map(|m| m.id.clone());
        self.config.selected_monitor_ids = self.sel_mons.clone();
    }

    /// Mirror current zones into the active monitor profile, mark dirty and debounce-save.
    pub fn touch(&mut self) {
        self.sync_monitor_state();
        self.sync_current_profile();
        self.config_dirty = true;
        unsafe {
            SetTimer(self.hwnd, TIMER_SAVE, 350, None);
        }
    }

    pub fn sync_current_profile(&mut self) {
        if let Some(m) = self.monitors.get(self.cur_mon).cloned() {
            self.config.set_zones(&m, &self.zones);
        }
    }

    pub fn save_now(&mut self) {
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_SAVE);
        }
        self.sync_current_profile();
        let monitors = self.monitors.clone();
        for m in &monitors {
            self.config.update_geometry(m);
        }
        self.config_dirty = false;
        match config::save_config(&self.config) {
            Ok(()) => {
                self.saved_at = Some(Instant::now());
            }
            Err(e) => {
                self.set_status(&e, StatusKind::Error);
            }
        }
    }

    pub fn flush_if_dirty(&mut self) {
        if self.config_dirty {
            self.save_now();
        }
    }

    pub fn load_editor(&mut self, idx: i32) {
        self.sel_child = None;
        if idx < 0 || idx >= self.zones.len() as i32 {
            self.edit_name.clear();
            self.edit_types.clear();
            self.edit_spx = "80".into();
            self.edit_spy = "80".into();
            self.edit_enabled = true;
            self.edit_x.clear();
            self.edit_y.clear();
            self.edit_w.clear();
            self.edit_h.clear();
            self.edit_sort_mode = "name".into();
            self.edit_is_other = false;
            self.edit_shape = ShapeMode::Rectangle;
            self.edit_shape_text.clear();
            self.sync_edit_controls();
            return;
        }
        let z = &self.zones[idx as usize];
        self.edit_name = z.name.clone();
        self.edit_types = z.file_types.join(", ");
        self.edit_spx = z.icon_spacing_x.to_string();
        self.edit_spy = z.icon_spacing_y.to_string();
        self.edit_enabled = z.enabled;
        self.edit_x = z.x.to_string();
        self.edit_y = z.y.to_string();
        self.edit_w = z.width.to_string();
        self.edit_h = z.height.to_string();
        self.edit_sort_mode = z.sort_mode.clone();
        self.edit_is_other = z.is_other;
        self.edit_shape = z.shape.clone();
        self.edit_shape_text = z.shape_text.clone();
        self.sync_edit_controls();
    }

    pub fn load_child_editor(&mut self, ci: usize) {
        let zi = self.sel_zone as usize;
        if zi >= self.zones.len() {
            return;
        }
        if let Some(c) = self.zones[zi].children.get(ci) {
            self.sel_child = Some(ci);
            self.edit_name = c.name.clone();
            self.edit_types = c.file_types.join(", ");
            self.edit_spx = c.icon_spacing_x.to_string();
            self.edit_spy = c.icon_spacing_y.to_string();
            self.edit_enabled = c.enabled;
            self.edit_x = c.x.to_string();
            self.edit_y = c.y.to_string();
            self.edit_w = c.width.to_string();
            self.edit_h = c.height.to_string();
            self.edit_sort_mode = c.sort_mode.clone();
            self.edit_is_other = false;
            self.edit_shape = c.shape.clone();
            self.edit_shape_text = c.shape_text.clone();
            self.sync_edit_controls();
        }
    }

    pub fn apply_editor(&mut self) {
        if self.sel_zone < 0 || self.sel_zone as usize >= self.zones.len() {
            return;
        }
        let name = if self.edit_name.is_empty() {
            self.trf1("zone_default", self.sel_zone + 1)
        } else {
            self.edit_name.clone()
        };
        let types: Vec<String> = self
            .edit_types
            .split(',')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let spx = self.edit_spx.parse().unwrap_or(80);
        let spy = self.edit_spy.parse().unwrap_or(80);
        let en = self.edit_enabled;
        let sm = self.edit_sort_mode.clone();

        let (cur_name, cur_types, cur_spx, cur_spy, cur_en, cur_ex, cur_ey, cur_ew, cur_eh, cur_sm, cur_other, cur_shape, cur_shape_text) =
            if let Some(ci) = self.sel_child {
                let zi = self.sel_zone as usize;
                if let Some(c) = self.zones[zi].children.get(ci) {
                    (
                        c.name.clone(), c.file_types.clone(), c.icon_spacing_x, c.icon_spacing_y,
                        c.enabled, c.x, c.y, c.width, c.height, c.sort_mode.clone(), false,
                        c.shape.clone(), c.shape_text.clone(),
                    )
                } else {
                    return;
                }
            } else {
                let z = &self.zones[self.sel_zone as usize];
                (
                    z.name.clone(), z.file_types.clone(), z.icon_spacing_x, z.icon_spacing_y,
                    z.enabled, z.x, z.y, z.width, z.height, z.sort_mode.clone(), z.is_other,
                    z.shape.clone(), z.shape_text.clone(),
                )
            };
        let ex_raw: i32 = self.edit_x.parse().unwrap_or(cur_ex);
        let ey_raw: i32 = self.edit_y.parse().unwrap_or(cur_ey);
        let ew_raw: i32 = self.edit_w.parse().unwrap_or(cur_ew);
        let eh_raw: i32 = self.edit_h.parse().unwrap_or(cur_eh);
        let (bound_w, bound_h) = if self.sel_child.is_some() {
            let zi = self.sel_zone as usize;
            let p = &self.zones[zi];
            (p.width.max(1), p.height.max(1))
        } else {
            (self.mon_w.max(1), self.mon_h.max(1))
        };
        let min_w = GRID_SNAP.min(bound_w);
        let min_h = GRID_SNAP.min(bound_h);
        let ew = ew_raw.clamp(min_w, bound_w);
        let eh = eh_raw.clamp(min_h, bound_h);
        let ex = ex_raw.clamp(0, (bound_w - ew).max(0));
        let ey = ey_raw.clamp(0, (bound_h - eh).max(0));
        let clamped = ex != ex_raw || ey != ey_raw || ew != ew_raw || eh != eh_raw;
        let other = if self.sel_child.is_some() { false } else { self.edit_is_other };
        let changed = cur_name != name
            || cur_types != types
            || cur_spx != spx
            || cur_spy != spy
            || cur_en != en
            || cur_ex != ex
            || cur_ey != ey
            || cur_ew != ew
            || cur_eh != eh
            || cur_sm != sm
            || cur_other != other
            || cur_shape != self.edit_shape
            || cur_shape_text != self.edit_shape_text;
        if !changed {
            return;
        }
        if clamped {
            self.edit_x = ex.to_string();
            self.edit_y = ey.to_string();
            self.edit_w = ew.to_string();
            self.edit_h = eh.to_string();
            self.sync_edit_controls();
        }
        let allow_undo = self
            .last_edit_undo
            .map(|t| t.elapsed() > Duration::from_millis(600))
            .unwrap_or(true);
        if allow_undo {
            self.push_undo();
            self.last_edit_undo = Some(Instant::now());
        }
        if let Some(ci) = self.sel_child {
            let zi = self.sel_zone as usize;
            if let Some(c) = self.zones[zi].children.get_mut(ci) {
                c.name = name;
                c.file_types = types;
                c.icon_spacing_x = spx;
                c.icon_spacing_y = spy;
                c.enabled = en;
                c.x = ex;
                c.y = ey;
                c.width = ew;
                c.height = eh;
                c.sort_mode = sm;
                c.shape = self.edit_shape.clone();
                c.shape_text = self.edit_shape_text.clone();
            }
        } else {
            let zi = self.sel_zone as usize;
            let z = &mut self.zones[zi];
            z.name = name;
            z.file_types = types;
            z.icon_spacing_x = spx;
            z.icon_spacing_y = spy;
            z.enabled = en;
            z.x = ex;
            z.y = ey;
            z.width = ew;
            z.height = eh;
            z.sort_mode = sm;
            z.shape = self.edit_shape.clone();
            z.shape_text = self.edit_shape_text.clone();
            z.is_other = other;
            if other {
                for (i, oz) in self.zones.iter_mut().enumerate() {
                    if i != zi {
                        oz.is_other = false;
                    }
                }
            }
        }
        self.touch();
    }

    pub fn push_undo(&mut self) {
        self.undo_stack.push(self.zones.clone());
        if self.undo_stack.len() > 50 {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    pub fn undo(&mut self) {
        if let Some(prev) = self.undo_stack.pop() {
            self.redo_stack.push(self.zones.clone());
            self.zones = prev;
            self.sel_zone = -1;
            self.sel_child = None;
            self.load_editor(-1);
            self.status = self.tr("undo_status").to_string();
            self.status_kind = StatusKind::Info;
            self.touch();
        }
    }

    pub fn redo(&mut self) {
        if let Some(next) = self.redo_stack.pop() {
            self.undo_stack.push(self.zones.clone());
            self.zones = next;
            self.sel_zone = -1;
            self.sel_child = None;
            self.load_editor(-1);
            self.status = self.tr("redo_status").to_string();
            self.status_kind = StatusKind::Info;
            self.touch();
        }
    }

    pub fn zone_at(&self, dx: i32, dy: i32) -> Option<(usize, Option<usize>)> {
        for (zi, z) in self.zones.iter().enumerate() {
            if !z.enabled { continue; }
            for (ci, child) in z.children.iter().enumerate() {
                if !child.enabled { continue; }
                let cx = z.x + child.x;
                let cy = z.y + child.y;
                if dx >= cx && dx <= cx + child.width && dy >= cy && dy <= cy + child.height {
                    return Some((zi, Some(ci)));
                }
            }
        }
        for (zi, z) in self.zones.iter().enumerate() {
            if !z.enabled { continue; }
            if dx >= z.x && dx <= z.x + z.width && dy >= z.y && dy <= z.y + z.height {
                return Some((zi, None));
            }
        }
        None
    }

    pub fn resize_edge_at(&self, dx: i32, dy: i32) -> Option<(usize, Option<usize>, u8)> {
        // edges: 0=N 1=S 2=E 3=W 4=NE 5=NW 6=SE 7=SW
        let edge_dist = 12i32;
        let corner_dist = 24i32;
        for (zi, z) in self.zones.iter().enumerate() {
            if !z.enabled { continue; }
            for (ci, child) in z.children.iter().enumerate() {
                if !child.enabled { continue; }
                let cx = z.x + child.x;
                let cy = z.y + child.y;
                let cw = child.width;
                let ch = child.height;
                let near_l = (dx - cx).abs() <= edge_dist;
                let near_r = (dx - (cx + cw)).abs() <= edge_dist;
                let near_t = (dy - cy).abs() <= edge_dist;
                let near_b = (dy - (cy + ch)).abs() <= edge_dist;
                if near_l && near_t && (dx - cx).abs() <= corner_dist && (dy - cy).abs() <= corner_dist { return Some((zi, Some(ci), 5)); }
                if near_r && near_t && (dx - (cx + cw)).abs() <= corner_dist && (dy - cy).abs() <= corner_dist { return Some((zi, Some(ci), 4)); }
                if near_l && near_b && (dx - cx).abs() <= corner_dist && (dy - (cy + ch)).abs() <= corner_dist { return Some((zi, Some(ci), 7)); }
                if near_r && near_b && (dx - (cx + cw)).abs() <= corner_dist && (dy - (cy + ch)).abs() <= corner_dist { return Some((zi, Some(ci), 6)); }
                if near_l && dy >= cy + edge_dist && dy <= cy + ch - edge_dist { return Some((zi, Some(ci), 3)); }
                if near_r && dy >= cy + edge_dist && dy <= cy + ch - edge_dist { return Some((zi, Some(ci), 2)); }
                if near_t && dx >= cx + edge_dist && dx <= cx + cw - edge_dist { return Some((zi, Some(ci), 0)); }
                if near_b && dx >= cx + edge_dist && dx <= cx + cw - edge_dist { return Some((zi, Some(ci), 1)); }
            }
        }
        for (zi, z) in self.zones.iter().enumerate() {
            if !z.enabled { continue; }
            let l = z.x;
            let r = z.x + z.width;
            let t = z.y;
            let b = z.y + z.height;
            let near_l = (dx - l).abs() <= edge_dist;
            let near_r = (dx - r).abs() <= edge_dist;
            let near_t = (dy - t).abs() <= edge_dist;
            let near_b = (dy - b).abs() <= edge_dist;
            if near_l && near_t && (dx - l).abs() <= corner_dist && (dy - t).abs() <= corner_dist { return Some((zi, None, 5)); }
            if near_r && near_t && (dx - r).abs() <= corner_dist && (dy - t).abs() <= corner_dist { return Some((zi, None, 4)); }
            if near_l && near_b && (dx - l).abs() <= corner_dist && (dy - b).abs() <= corner_dist { return Some((zi, None, 7)); }
            if near_r && near_b && (dx - r).abs() <= corner_dist && (dy - b).abs() <= corner_dist { return Some((zi, None, 6)); }
            if near_l && dy >= t + edge_dist && dy <= b - edge_dist { return Some((zi, None, 3)); }
            if near_r && dy >= t + edge_dist && dy <= b - edge_dist { return Some((zi, None, 2)); }
            if near_t && dx >= l + edge_dist && dx <= r - edge_dist { return Some((zi, None, 0)); }
            if near_b && dx >= l + edge_dist && dx <= r - edge_dist { return Some((zi, None, 1)); }
        }
        None
    }

    pub fn snap_to_grid(x: i32, y: i32) -> (i32, i32) {
        let sx = ((x as f32 / GRID_SNAP as f32).round() * GRID_SNAP as f32) as i32;
        let sy = ((y as f32 / GRID_SNAP as f32).round() * GRID_SNAP as f32) as i32;
        (sx.max(0), sy.max(0))
    }

    /// Keep a zone (and its children) inside the given bounds.
    pub fn clamp_zone_to_bounds(z: &mut Zone, max_w: i32, max_h: i32) {
        let max_w = max_w.max(1);
        let max_h = max_h.max(1);
        let min_w = GRID_SNAP.min(max_w);
        let min_h = GRID_SNAP.min(max_h);
        z.width = z.width.clamp(min_w, max_w);
        z.height = z.height.clamp(min_h, max_h);
        z.x = z.x.clamp(0, (max_w - z.width).max(0));
        z.y = z.y.clamp(0, (max_h - z.height).max(0));
        let (pw, ph) = (z.width, z.height);
        for c in z.children.iter_mut() {
            Self::clamp_child_zone(c, pw, ph);
        }
    }

    pub fn clamp_child_zone(c: &mut Zone, pw: i32, ph: i32) {
        let pw = pw.max(1);
        let ph = ph.max(1);
        let min_w = GRID_SNAP.min(pw);
        let min_h = GRID_SNAP.min(ph);
        c.width = c.width.clamp(min_w, pw);
        c.height = c.height.clamp(min_h, ph);
        c.x = c.x.clamp(0, (pw - c.width).max(0));
        c.y = c.y.clamp(0, (ph - c.height).max(0));
    }

    pub fn nudge_zone(&mut self, dx: i32, dy: i32) {
        if self.sel_zone < 0 || (self.sel_zone as usize) >= self.zones.len() {
            return;
        }
        self.push_undo();
        if let Some(ci) = self.sel_child {
            let p = &self.zones[self.sel_zone as usize];
            let pw = p.width;
            let ph = p.height;
            if let Some(c) = self.zones[self.sel_zone as usize].children.get_mut(ci) {
                c.x = (c.x + dx).clamp(0, (pw - c.width).max(0));
                c.y = (c.y + dy).clamp(0, (ph - c.height).max(0));
                self.edit_x = c.x.to_string();
                self.edit_y = c.y.to_string();
            }
        } else {
            let z = &mut self.zones[self.sel_zone as usize];
            z.x = (z.x + dx).clamp(0, (self.mon_w - z.width).max(0));
            z.y = (z.y + dy).clamp(0, (self.mon_h - z.height).max(0));
            self.edit_x = z.x.to_string();
            self.edit_y = z.y.to_string();
        }
        self.touch();
    }

    pub fn add_zone(&mut self) {
        self.apply_editor();
        let (nx, ny) = if self.sel_zone >= 0 && (self.sel_zone as usize) < self.zones.len() {
            let sz = &self.zones[self.sel_zone as usize];
            let right = sz.x + sz.width + 10;
            if right + 200 <= self.mon_w {
                (right, sz.y)
            } else {
                let below = sz.y + sz.height + 10;
                if below + 200 <= self.mon_h {
                    (sz.x, below)
                } else {
                    (10, 10)
                }
            }
        } else {
            ((self.mon_w / 2 - 200).max(0), (self.mon_h / 2 - 200).max(0))
        };
        let mut z = Zone {
            name: self.trf1("zone_default", self.zones.len() + 1),
            x: nx, y: ny, width: 400, height: 400,
            file_types: vec![],
            icon_spacing_x: 80, icon_spacing_y: 80,
            enabled: true,
            sort_mode: "none".into(),
            is_other: false,
            children: vec![],
            shape: ShapeMode::Rectangle,
            shape_text: String::new(),
        };
        Self::clamp_zone_to_bounds(&mut z, self.mon_w, self.mon_h);
        self.push_undo();
        self.zones.push(z);
        self.sel_zone = self.zones.len() as i32 - 1;
        self.scroll_selected_into_view = true;
        self.layout_scroll = 0;
        self.load_editor(self.sel_zone);
        self.touch();
        self.invalidate();
    }

    pub fn delete_selected(&mut self) {
        if let Some(ci) = self.sel_child {
            if self.sel_zone >= 0 {
                let zi = self.sel_zone as usize;
                if zi < self.zones.len() && ci < self.zones[zi].children.len() {
                    self.push_undo();
                    self.zones[zi].children.remove(ci);
                    self.status = self.tr("del_child_status").to_string();
                    self.status_kind = StatusKind::Info;
                    self.sel_child = None;
                    self.load_editor(self.sel_zone);
                    self.touch();
                    self.invalidate();
                }
            }
        } else if self.sel_zone >= 0 && (self.sel_zone as usize) < self.zones.len() {
            self.push_undo();
            self.zones.remove(self.sel_zone as usize);
            self.status = self.tr("del_zone_status").to_string();
            self.status_kind = StatusKind::Info;
            self.sel_zone = -1;
            self.sel_child = None;
            self.load_editor(-1);
            self.touch();
            self.invalidate();
        }
    }

    pub fn clear_zones(&mut self) {
        self.apply_editor();
        self.push_undo();
        self.zones.clear();
        self.sel_zone = -1;
        self.sel_child = None;
        self.load_editor(-1);
        self.status = self.tr("clear_status").to_string();
        self.status_kind = StatusKind::Info;
        self.touch();
        self.invalidate();
    }

    pub fn reset_zones(&mut self) {
        self.apply_editor();
        self.push_undo();
        self.zones = config::default_zones(self.mon_w, self.mon_h);
        self.grid_padding = 30;
        self.sel_zone = -1;
        self.sel_child = None;
        self.load_editor(-1);
        self.status = self.tr("reset_status").to_string();
        self.status_kind = StatusKind::Info;
        self.touch();
        self.invalidate();
    }

    pub fn set_density(&mut self, pad: i32) {
        self.apply_editor();
        self.push_undo();
        self.grid_padding = pad;
        self.zones = config::default_zones_with_padding(self.mon_w, self.mon_h, pad);
        self.sel_zone = -1;
        self.sel_child = None;
        self.load_editor(-1);
        let key = match pad {
            10 => "density_compact",
            30 => "density_standard",
            60 => "density_loose",
            _ => "density_wide",
        };
        self.status = self.trf2("density_status", self.tr(key), pad);
        self.status_kind = StatusKind::Info;
        self.touch();
        self.invalidate();
    }

    pub fn add_child(&mut self) {
        if self.sel_zone < 0 || (self.sel_zone as usize) >= self.zones.len() {
            return;
        }
        self.apply_editor();
        self.push_undo();
        let zi = self.sel_zone as usize;
        let child_num = self.zones[zi].children.len() + 1;
        let mut child = Zone {
            name: self.trf1("child_default", child_num),
            file_types: vec![],
            icon_spacing_x: 30,
            icon_spacing_y: 30,
            enabled: true,
            x: 10, y: 10,
            width: 80, height: 80,
            sort_mode: "none".into(),
            is_other: false,
            children: vec![],
            shape: ShapeMode::Rectangle,
            shape_text: String::new(),
        };
        {
            let p = &self.zones[zi];
            Self::clamp_child_zone(&mut child, p.width, p.height);
        }
        let parent_name = crate::i18n::translate_zone_name(&self.zones[zi].name, self.lang);
        self.zones[zi].children.push(child);
        self.layout_scroll += 28;
        self.status = self.trf2("add_child_status", child_num, parent_name);
        self.status_kind = StatusKind::Info;
        self.touch();
        self.invalidate();
    }

    pub fn delete_child(&mut self, ci: usize) {
        if self.sel_zone < 0 || (self.sel_zone as usize) >= self.zones.len() {
            return;
        }
        let zi = self.sel_zone as usize;
        if ci < self.zones[zi].children.len() {
            self.push_undo();
            self.zones[zi].children.remove(ci);
            self.layout_scroll = (self.layout_scroll - 28).max(0);
            if self.sel_child == Some(ci) {
                self.sel_child = None;
                self.load_editor(self.sel_zone);
            }
            self.touch();
            self.invalidate();
        }
    }

    pub fn select_zone(&mut self, idx: usize) {
        if idx >= self.zones.len() {
            return;
        }
        self.apply_editor();
        self.sel_zone = idx as i32;
        self.scroll_selected_into_view = true;
        self.layout_scroll = 0;
        self.load_editor(idx as i32);
        self.drawing = None;
        self.invalidate();
    }

    pub fn select_child(&mut self, ci: usize) {
        self.apply_editor();
        let was_parent = self.sel_child.is_none();
        self.load_child_editor(ci);
        if was_parent {
            self.layout_scroll += 30;
        }
        self.drawing = None;
        self.invalidate();
    }

    pub fn back_to_parent(&mut self) {
        self.apply_editor();
        if self.sel_child.is_some() {
            self.layout_scroll = (self.layout_scroll - 30).max(0);
        }
        self.sel_child = None;
        self.load_editor(self.sel_zone);
        self.invalidate();
    }

    pub fn set_lang(&mut self, lang: Lang) {
        if self.lang == lang {
            return;
        }
        self.lang = lang;
        self.config.lang = lang.code().to_string();
        self.gfx.recreate_fonts(self.ui_scale, lang);
        crate::ui::apply_edit_font(self);
        self.last_edit_rects.clear();
        self.touch();
        self.invalidate();
    }

    pub fn set_auto_start(&mut self, enabled: bool) {
        self.config.auto_start = enabled;
        if let Err(e) = crate::autostart::set_enabled(enabled) {
            self.set_status(&self.trf1("autostart_failed", e), StatusKind::Error);
            return;
        }
        self.touch();
        self.invalidate();
    }

    pub fn set_auto_restore(&mut self, enabled: bool) {
        self.config.auto_restore = enabled;
        self.touch();
        self.invalidate();
    }

    pub fn set_auto_organize(&mut self, enabled: bool) {
        self.config.auto_organize = enabled;
        self.touch();
        self.save_now();
        self.invalidate();
    }

    pub fn set_minimize_on_close(&mut self, enabled: bool) {
        self.config.minimize_on_close = enabled;
        self.touch();
        self.save_now();
        self.invalidate();
    }

    /// Hide the window to the system tray (no taskbar button). Safe to call while hidden.
    pub fn minimize_to_tray(&mut self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            let _ = windows::Win32::System::Threading::SetProcessWorkingSetSize(
                windows::Win32::System::Threading::GetCurrentProcess(),
                usize::MAX,
                usize::MAX,
            );
        }
        let msg = self.tr("minimized_to_tray").to_string();
        self.status = msg;
        self.status_kind = StatusKind::Info;
    }

    pub fn export_zones(&mut self) {
        self.apply_editor();
        let title = self.tr("export_title").to_string();
        let Some(path) = crate::filedlg::pick_json_file(self.hwnd, &title, Some("desktop_zones.json"), true) else {
            return;
        };
        #[derive(serde::Serialize)]
        struct ExportedZonesFile<'a> {
            version: u32,
            width: i32,
            height: i32,
            zones: &'a [Zone],
        }
        let file = ExportedZonesFile {
            version: 1,
            width: self.mon_w,
            height: self.mon_h,
            zones: &self.zones,
        };
        match serde_json::to_string_pretty(&file) {
            Ok(json) => match std::fs::write(&path, json) {
                Ok(()) => {
                    let msg = self.trf1("export_status", path.display());
                    self.set_status(&msg, StatusKind::Success);
                }
                Err(e) => {
                    let msg = self.trf1("export_error", e);
                    self.set_status(&msg, StatusKind::Error);
                }
            },
            Err(e) => {
                let msg = self.trf1("export_error", e);
                self.set_status(&msg, StatusKind::Error);
            }
        }
    }

    pub fn import_zones(&mut self) {
        // Accept the current wrapper `{ version, width, height, zones }`, legacy config
        // wrappers `{ version, monitor_index, zones }`, and old plain `Vec<Zone>` exports.
        #[derive(serde::Deserialize)]
        struct LegacyZonesFile {
            #[serde(default)]
            width: Option<i32>,
            #[serde(default)]
            height: Option<i32>,
            zones: Option<Vec<Zone>>,
        }
        let title = self.tr("import_title").to_string();
        let Some(path) = crate::filedlg::pick_json_file(self.hwnd, &title, None, false) else {
            return;
        };
        let result = std::fs::read_to_string(&path)
            .map_err(|e| e.to_string())
            .and_then(|json| match serde_json::from_str::<Vec<Zone>>(&json) {
                Ok(zones) => Ok((zones, 0i32, 0i32)),
                Err(export_err) => match serde_json::from_str::<LegacyZonesFile>(&json) {
                    Ok(LegacyZonesFile { width, height, zones: Some(zones) }) => {
                        Ok((zones, width.unwrap_or(0), height.unwrap_or(0)))
                    }
                    _ => Err(export_err.to_string()),
                },
            });
        match result {
            Ok((mut zones, src_w, src_h)) => {
                // Auto-match the imported layout to the current monitor resolution.
                config::fit_zones_to_monitor(&mut zones, src_w, src_h, self.mon_w, self.mon_h);
                self.apply_editor();
                self.push_undo();
                self.zones = zones;
                self.sel_zone = -1;
                self.sel_child = None;
                self.load_editor(-1);
                self.touch();
                self.preview_dirty = true;
                let msg = self.trf1("import_status", path.display());
                self.set_status(&msg, StatusKind::Success);
                self.invalidate();
            }
            Err(e) => {
                let msg = self.trf1("import_error", e);
                self.set_status(&msg, StatusKind::Error);
            }
        }
    }

    // ── Preview ──────────────────────────────────────────────

    pub fn refresh_preview(&mut self) {
        self.preview_icons.clear();
        self.thumb_cache.clear();
        if self.mon_w <= 0 || self.mon_h <= 0 {
            return;
        }
        match unsafe { desktop::classify_icons_for_monitor(self.mon_x, self.mon_y) } {
            Ok(icons) => {
                // Extract icons/thumbnails for every entry (files, folders, images,
                // system icons) in a short-lived helper process so shell extensions
                // never bloat the main process memory.
                let tasks: Vec<crate::thumbs::IconTask> = icons
                    .iter()
                    .map(|ic| crate::thumbs::IconTask {
                        path: ic.full_path.clone(),
                        name: ic.name.clone(),
                        category: ic.category.clone(),
                    })
                    .collect();
                let results = crate::thumbs::request_thumbnails(&tasks);
                for (ic, res) in icons.iter().zip(results.into_iter()) {
                    if let Some(rgba) = res {
                        if let Some(dib) = icons::rgba_to_dib(&rgba, crate::thumbs::THUMB_SIZE, crate::thumbs::THUMB_SIZE) {
                            self.thumb_cache.insert(
                                icon_thumb_key(ic),
                                Thumb { w: crate::thumbs::THUMB_SIZE, h: crate::thumbs::THUMB_SIZE, dib },
                            );
                        }
                    }
                }
                self.preview_icons = icons;
            }
            Err(e) => {
                self.status = self.trf1("preview_fail", &e);
                self.status_kind = StatusKind::Error;
            }
        }
        self.preview_dirty = false;
    }

    // ── Organize / restore ───────────────────────────────────

    pub fn organize_selected(&mut self) {
        self.apply_editor();
        self.sync_current_profile();
        self.save_now();

        if self.sel_mons.is_empty() {
            let msg = self.tr("no_monitor_selected").to_string();
            self.set_status(&msg, StatusKind::Error);
            return;
        }
        let mut msgs: Vec<String> = Vec::new();
        let mut any_error = false;
        let ids = self.sel_mons.clone();
        let total = ids.len();
        for (i, id) in ids.iter().enumerate() {
            let Some(mon_idx) = self.monitors.iter().position(|m| &m.id == id) else { continue };
            let m = self.monitors[mon_idx].clone();
            self.status = self.trf3("organizing", i + 1, total, &self.monitor_label(mon_idx));
            self.invalidate();
            let zones = if mon_idx == self.cur_mon {
                self.zones.clone()
            } else {
                self.config.zones_for(&m)
            };
            let zone_count = zones.iter().filter(|z| z.enabled).count();
            let total_zones = zones.len();
            let res = unsafe { desktop::organize_icons(&zones, m.x, m.y, self.spacing_pct as f32 / 100.0) };
            match res {
                Ok(r) => {
                    self.config.set_placements(&m, r.placements);
                    self.config.update_geometry(&m);
                    let child_count: usize = zones.iter().map(|z| z.children.iter().filter(|c| c.enabled).count()).sum();
                    let detail = if child_count > 0 {
                        format!(
                            "[{}] {}",
                            self.monitor_label(mon_idx),
                            self.trf5("organize_msg", r.moved, zone_count, total_zones, zone_count, child_count)
                        )
                    } else {
                        format!(
                            "[{}] {}",
                            self.monitor_label(mon_idx),
                            self.trf4("organize_msg_simple", r.moved, zone_count, total_zones, total_zones)
                        )
                    };
                    msgs.push(detail);
                }
                Err(e) => {
                    any_error = true;
                    msgs.push(format!("[{}] {}", self.monitor_label(mon_idx), self.trf1("organize_error", e)));
                }
            }
        }
        let joined = msgs.join("   |   ");
        self.set_status(&joined, if any_error { StatusKind::Error } else { StatusKind::Success });
        self.config_dirty = true;
        self.save_now();
        self.invalidate();
    }

    pub fn schedule_restore(&mut self, delay_ms: u64, silent: bool) {
        let at = Instant::now() + Duration::from_millis(delay_ms);
        self.pending_restore = Some(PendingRestore { at, attempts: 0, silent });
        unsafe {
            SetTimer(self.hwnd, TIMER_RESTORE, 400, None);
        }
    }

    /// Apply saved icon placements for every monitor. Returns true when complete
    /// (including when there was nothing to restore), false when a retry is useful.
    pub fn apply_restore_once(&mut self, silent: bool) -> bool {
        if !self.config.has_placements() {
            if !silent {
                let msg = self.tr("restore_none").to_string();
                self.set_status(&msg, StatusKind::Info);
            }
            return true;
        }
        if !silent {
            let msg = self.tr("restore_running").to_string();
            self.set_status(&msg, StatusKind::Info);
        }
        let monitors = self.monitors.clone();
        let mut total = 0usize;
        let mut errors: Vec<String> = Vec::new();
        for m in &monitors {
            let placements = self
                .config
                .profile(&m.id)
                .map(|p| p.placements.clone())
                .unwrap_or_else(BTreeMap::new);
            if placements.is_empty() {
                continue;
            }
            let label = self.monitor_label_by_id(&m.id);
            match unsafe { desktop::restore_placements(&placements, m.x, m.y) } {
                Ok(n) => total += n,
                Err(e) => errors.push(format!("[{}] {}", label, e)),
            }
        }
        if !errors.is_empty() {
            if let Some(pr) = &mut self.pending_restore {
                pr.attempts += 1;
                if pr.attempts >= 12 {
                    let msg = self.trf1("restore_failed", errors.join("; "));
                    self.pending_restore = None;
                    self.set_status(&msg, StatusKind::Error);
                    unsafe {
                        let _ = KillTimer(self.hwnd, TIMER_RESTORE);
                    }
                    return true;
                } else {
                    pr.at = Instant::now() + Duration::from_millis(1500);
                }
            } else if !silent {
                let msg = self.trf1("restore_failed", errors.join("; "));
                self.set_status(&msg, StatusKind::Error);
            }
            return false;
        }
        if !silent {
            let msg = self.trf1("restore_done", total);
            self.set_status(&msg, StatusKind::Success);
        }
        true
    }

    pub fn tick_restore(&mut self) {
        let should_run = match &self.pending_restore {
            Some(pr) => Instant::now() >= pr.at,
            None => false,
        };
        if !should_run {
            return;
        }
        let silent = self.pending_restore.as_ref().map(|p| p.silent).unwrap_or(false);
        let done = self.apply_restore_once(silent);
        if done {
            self.pending_restore = None;
            unsafe {
                let _ = KillTimer(self.hwnd, TIMER_RESTORE);
            }
        } else {
            unsafe {
                SetTimer(self.hwnd, TIMER_RESTORE, 500, None);
            }
        }
    }

    pub fn restore_now(&mut self) {
        self.pending_restore = None;
        unsafe {
            let _ = KillTimer(self.hwnd, TIMER_RESTORE);
        }
        let _ = self.apply_restore_once(false);
        self.invalidate();
    }

    pub fn monitor_label_by_id(&self, id: &str) -> String {
        if let Some(idx) = self.monitors.iter().position(|m| m.id == id) {
            self.monitor_label(idx)
        } else {
            id.to_string()
        }
    }

    /// Handle display topology changes (monitor plugged/unplugged/reordered).
    pub fn on_display_change(&mut self) {
        self.apply_editor();
        self.sync_current_profile();
        let old_id = self.monitors.get(self.cur_mon).map(|m| m.id.clone());
        self.monitors = monitor::enumerate();
        for m in &self.monitors {
            self.config.ensure_profile(m);
        }
        let new_cur = old_id
            .as_ref()
            .and_then(|id| self.monitors.iter().position(|m| &m.id == id))
            .or_else(|| self.monitors.iter().position(|m| m.primary))
            .unwrap_or(0);
        let monitor_missing = old_id
            .as_ref()
            .map(|id| !self.monitors.iter().any(|m| &m.id == id))
            .unwrap_or(false);
        self.cur_mon = new_cur;
        if let Some(m) = self.monitors.get(new_cur).cloned() {
            self.mon_x = m.x;
            self.mon_y = m.y;
            self.mon_w = m.w;
            self.mon_h = m.h;
            if monitor_missing {
                self.zones = self.config.zones_for(&m);
                self.sel_zone = -1;
                self.sel_child = None;
                self.load_editor(-1);
            }
        }
        let valid_ids: Vec<String> = self.monitors.iter().map(|m| m.id.clone()).collect();
        self.sel_mons.retain(|id| valid_ids.contains(id));
        if let Some(m) = self.monitors.get(self.cur_mon) {
            if !self.sel_mons.contains(&m.id) {
                self.sel_mons.push(m.id.clone());
            }
        }
        self.preview_dirty = true;
        self.touch();
        if self.config.auto_restore && self.config.has_placements() {
            self.schedule_restore(1500, false);
            let msg = self.tr("restore_scheduled").to_string();
            self.set_status(&msg, StatusKind::Info);
        }
        self.invalidate();
    }

    // ── Edit controls ────────────────────────────────────────

    pub fn create_edit_controls(&mut self) {
        unsafe {
            let hinstance = windows::Win32::System::LibraryLoader::GetModuleHandleW(None)
                .map(|h| windows::Win32::Foundation::HINSTANCE(h.0))
                .unwrap_or_default();
            for field in EDIT_FIELDS {
                let style = WINDOW_STYLE(WS_CHILD.0 | ES_AUTOHSCROLL);
                if let Ok(hwnd) = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("EDIT"),
                    w!(""),
                    style,
                    0, 0, 10, 10,
                    HWND(self.hwnd.0),
                    HMENU::default(),
                    hinstance,
                    None,
                ) {
                    SendMessageW(hwnd, WM_SETFONT, WPARAM(self.gfx.font_edit.0 as usize), LPARAM(1));
                    self.edit_controls.push(EditCtl { field, hwnd });
                }
            }
        }
        self.sync_edit_controls();
    }

    pub fn field_text(&self, f: EditField) -> &String {
        match f {
            EditField::Name => &self.edit_name,
            EditField::Types => &self.edit_types,
            EditField::Spx => &self.edit_spx,
            EditField::Spy => &self.edit_spy,
            EditField::X => &self.edit_x,
            EditField::Y => &self.edit_y,
            EditField::W => &self.edit_w,
            EditField::H => &self.edit_h,
            EditField::ShapeText => &self.edit_shape_text,
        }
    }

    pub fn set_field_text(&mut self, f: EditField, s: String) {
        match f {
            EditField::Name => self.edit_name = s,
            EditField::Types => self.edit_types = s,
            EditField::Spx => self.edit_spx = s,
            EditField::Spy => self.edit_spy = s,
            EditField::X => self.edit_x = s,
            EditField::Y => self.edit_y = s,
            EditField::W => self.edit_w = s,
            EditField::H => self.edit_h = s,
            EditField::ShapeText => self.edit_shape_text = s,
        }
    }

    pub fn sync_edit_controls(&mut self) {
        if self.edit_controls.is_empty() {
            return;
        }
        self.syncing_edits = true;
        unsafe {
            for ctl in &self.edit_controls {
                let s = self.field_text(ctl.field).clone();
                let wide: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
                let _ = SetWindowTextW(ctl.hwnd, PCWSTR(wide.as_ptr()));
            }
        }
        self.syncing_edits = false;
    }

    pub fn on_edit_changed(&mut self, field: EditField, text: String) {
        if self.syncing_edits {
            return;
        }
        self.set_field_text(field, text);
        self.apply_editor();
    }

    pub fn sync_edit_visibility(&mut self, slots: &[(EditField, Option<RectI>)]) {
        if self.last_edit_rects.iter().len() == slots.len()
            && self.last_edit_rects.iter().zip(slots.iter()).all(|(a, b)| a == b)
        {
            return;
        }
        self.last_edit_rects = slots.to_vec();
        let s = self.ui_scale;
        for (field, rect) in slots {
            let Some(ctl) = self.edit_controls.iter().find(|c| c.field == *field) else { continue };
            unsafe {
                if let Some(r) = rect {
                    let x = (r.x as f32 * s).round() as i32;
                    let y = (r.y as f32 * s).round() as i32;
                    let w = (r.w as f32 * s).round() as i32;
                    let h = (r.h as f32 * s).round() as i32;
                    let _ = MoveWindow(ctl.hwnd, x, y, w.max(8), h.max(8), true);
                    let _ = ShowWindow(ctl.hwnd, SW_SHOW);
                } else {
                    let _ = ShowWindow(ctl.hwnd, SW_HIDE);
                }
            }
        }
    }

}

pub fn palette_colors() -> &'static [(u8, u8, u8)] {
    // Deliberately no purple / magenta hues.
    &[
        (249, 115, 22),  // orange
        (59, 130, 246),  // blue
        (34, 197, 94),   // green
        (234, 179, 8),   // amber
        (6, 182, 212),   // cyan
        (239, 68, 68),   // red
        (20, 184, 166),  // teal
        (132, 204, 22),  // lime
        (14, 165, 233),  // sky
        (245, 158, 11),  // gold
        (100, 116, 139), // slate
        (16, 185, 129),  // emerald
    ]
}

pub fn shape_preview_positions(z: &Zone, count: usize, spacing_scale: f32) -> Vec<(i32, i32)> {
    let sp = shapes::ShapeParams {
        icon_count: count,
        zone_w: z.width,
        zone_h: z.height,
        spacing_x: z.icon_spacing_x,
        spacing_y: z.icon_spacing_y,
        spacing_scale,
    };
    shapes::generate_positions(&z.shape, &z.shape_text, &sp)
}

/// Thumbnail cache key: on-disk path, or a synthetic key for path-less icons
/// (system CLSID items, network locations).
pub fn icon_thumb_key(icon: &crate::desktop::IconClass) -> String {
    match &icon.full_path {
        Some(p) => p.clone(),
        None => format!("!{}|{}", icon.category, icon.name),
    }
}

pub fn config_file_display() -> String {
    let full = config::config_path().to_string_lossy().to_string();
    if let Ok(appdata) = std::env::var("APPDATA") {
        if !appdata.is_empty() {
            if let Some(rest) = full.strip_prefix(&appdata) {
                return format!("%APPDATA%{}", rest);
            }
        }
    }
    full
}
