//! Native GDI user interface: painting, layout, hit-testing and mouse/keyboard handling.
//! No GPU / egui dependency, keeping runtime memory tiny.

use std::collections::BTreeMap;

use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::*;
use crate::config::{ShapeMode, FILE_TYPE_PRESETS};
use crate::i18n::Lang;

// ── Theme ───────────────────────────────────────────────────

type Rgb = (u8, u8, u8);

const C_BG: Rgb = (19, 21, 26);
const C_PANEL: Rgb = (27, 30, 37);
const C_PANEL2: Rgb = (35, 39, 48);
const C_PANEL3: Rgb = (45, 50, 62);
const C_BORDER: Rgb = (46, 51, 63);
const C_BORDER_HI: Rgb = (70, 78, 94);
const C_TEXT: Rgb = (233, 236, 242);
const C_MUTED: Rgb = (150, 158, 173);
const C_FAINT: Rgb = (96, 104, 120);
const C_ACCENT: Rgb = (59, 130, 246);
const C_ACCENT_HI: Rgb = (96, 165, 250);
const C_ACCENT_DIM: Rgb = (34, 68, 128);
const C_SUCCESS: Rgb = (74, 222, 128);
const C_WARN: Rgb = (251, 191, 36);
const C_DANGER: Rgb = (248, 113, 113);
const C_DANGER_BG: Rgb = (90, 36, 40);
const C_WHITE: Rgb = (255, 255, 255);

fn cr(c: Rgb) -> COLORREF {
    COLORREF(c.0 as u32 | ((c.1 as u32) << 8) | ((c.2 as u32) << 16))
}

fn blend(a: Rgb, b: Rgb, t: f32) -> Rgb {
    (
        (a.0 as f32 * (1.0 - t) + b.0 as f32 * t).round() as u8,
        (a.1 as f32 * (1.0 - t) + b.1 as f32 * t).round() as u8,
        (a.2 as f32 * (1.0 - t) + b.2 as f32 * t).round() as u8,
    )
}

// ── Gfx: fonts, brushes, back buffer ────────────────────────

pub struct Gfx {
    pub scale: f32,
    pub font_body: HFONT,
    pub font_small: HFONT,
    pub font_bold: HFONT,
    pub font_title: HFONT,
    /// Scaled font for native child EDIT controls (they don't use our mapped DC).
    pub font_edit: HFONT,
    pub edit_brush: HBRUSH,
    pub scratch_dc: HDC,
    back_dc: HDC,
    back_bmp: HBITMAP,
    back_w: i32,
    back_h: i32,
}

/// Pick a system font family with good coverage for the active UI language.
/// Windows ships all of these; no font file needs to be bundled.
fn font_face(lang: Lang) -> PCWSTR {
    match lang {
        Lang::Zh | Lang::En => w!("Microsoft YaHei UI"),
        Lang::Ja => w!("Yu Gothic UI"),
        Lang::Ko => w!("Malgun Gothic"),
        Lang::Hi => w!("Nirmala UI"),
    }
}

/// Font size is in logical units; the paint DC maps logical units to physical pixels
/// through MM_ANISOTROPIC, so text stays crisp at any DPI scale.
fn make_font(px: f32, weight: i32, face: PCWSTR) -> HFONT {
    unsafe {
        CreateFontW(
            -(px.round().max(6.0) as i32),
            0, 0, 0, weight, 0, 0, 0,
            1, // DEFAULT_CHARSET
            0, // OUT_DEFAULT_PRECIS
            0, // CLIP_DEFAULT_PRECIS
            5, // CLEARTYPE_QUALITY
            0, // DEFAULT_PITCH
            face,
        )
    }
}

fn make_font_scaled(px: f32, weight: i32, scale: f32, face: PCWSTR) -> HFONT {
    unsafe {
        CreateFontW(
            -((px * scale).round().max(6.0) as i32),
            0, 0, 0, weight, 0, 0, 0,
            1, 0, 0, 5, 0,
            face,
        )
    }
}

impl Gfx {
    pub fn new(scale: f32, lang: Lang) -> Self {
        let face = font_face(lang);
        let font_body = make_font(13.0, 400, face);
        let font_small = make_font(11.5, 400, face);
        let font_bold = make_font(13.0, 700, face);
        let font_title = make_font(17.0, 700, face);
        let font_edit = make_font_scaled(13.0, 400, scale, face);
        let edit_brush = unsafe { CreateSolidBrush(cr((32, 36, 44))) };
        let scratch_dc = unsafe { CreateCompatibleDC(HDC::default()) };
        Self {
            scale,
            font_body,
            font_small,
            font_bold,
            font_title,
            font_edit,
            edit_brush,
            scratch_dc,
            back_dc: HDC::default(),
            back_bmp: HBITMAP::default(),
            back_w: 0,
            back_h: 0,
        }
    }

    pub fn recreate_fonts(&mut self, scale: f32, lang: Lang) {
        unsafe {
            let _ = DeleteObject(HGDIOBJ(self.font_body.0));
            let _ = DeleteObject(HGDIOBJ(self.font_small.0));
            let _ = DeleteObject(HGDIOBJ(self.font_bold.0));
            let _ = DeleteObject(HGDIOBJ(self.font_title.0));
            let _ = DeleteObject(HGDIOBJ(self.font_edit.0));
        }
        self.scale = scale;
        let face = font_face(lang);
        self.font_body = make_font(13.0, 400, face);
        self.font_small = make_font(11.5, 400, face);
        self.font_bold = make_font(13.0, 700, face);
        self.font_title = make_font(17.0, 700, face);
        self.font_edit = make_font_scaled(13.0, 400, scale, face);
    }

    unsafe fn ensure_back(&mut self, ref_dc: HDC, w: i32, h: i32) -> HDC {
        if !self.back_dc.is_invalid() && self.back_w == w && self.back_h == h {
            return self.back_dc;
        }
        if !self.back_dc.is_invalid() {
            let _ = DeleteDC(self.back_dc);
            let _ = DeleteObject(HGDIOBJ(self.back_bmp.0));
        }
        let dc = CreateCompatibleDC(ref_dc);
        let bmp = CreateCompatibleBitmap(ref_dc, w.max(1), h.max(1));
        SelectObject(dc, HGDIOBJ(bmp.0));
        self.back_dc = dc;
        self.back_bmp = bmp;
        self.back_w = w;
        self.back_h = h;
        dc
    }
}

impl Drop for Gfx {
    fn drop(&mut self) {
        unsafe {
            if !self.back_dc.is_invalid() {
                let _ = DeleteDC(self.back_dc);
            }
            if !self.back_bmp.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(self.back_bmp.0));
            }
            if !self.scratch_dc.is_invalid() {
                let _ = DeleteDC(self.scratch_dc);
            }
            let _ = DeleteObject(HGDIOBJ(self.font_body.0));
            let _ = DeleteObject(HGDIOBJ(self.font_small.0));
            let _ = DeleteObject(HGDIOBJ(self.font_bold.0));
            let _ = DeleteObject(HGDIOBJ(self.font_title.0));
            let _ = DeleteObject(HGDIOBJ(self.font_edit.0));
            let _ = DeleteObject(HGDIOBJ(self.edit_brush.0));
        }
    }
}

// ── GDI primitives ──────────────────────────────────────────

unsafe fn fill_rect(dc: HDC, r: &RectI, color: Rgb) {
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    let brush = CreateSolidBrush(cr(color));
    let rc = RECT { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() };
    FillRect(dc, &rc, brush);
    let _ = DeleteObject(HGDIOBJ(brush.0));
}

unsafe fn fill_round(dc: HDC, r: &RectI, radius: i32, color: Rgb) {
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    let brush = CreateSolidBrush(cr(color));
    let old_brush = SelectObject(dc, HGDIOBJ(brush.0));
    let old_pen = SelectObject(dc, GetStockObject(NULL_PEN));
    let d = (radius * 2).min(r.w).min(r.h);
    let _ = RoundRect(dc, r.x, r.y, r.right(), r.bottom(), d, d);
    SelectObject(dc, old_pen);
    SelectObject(dc, old_brush);
    let _ = DeleteObject(HGDIOBJ(brush.0));
}

unsafe fn stroke_round(dc: HDC, r: &RectI, radius: i32, color: Rgb, width: i32) {
    if r.w <= 0 || r.h <= 0 {
        return;
    }
    let pen = CreatePen(PEN_STYLE(0), width.max(1), cr(color));
    let old_pen = SelectObject(dc, HGDIOBJ(pen.0));
    let old_brush = SelectObject(dc, GetStockObject(NULL_BRUSH));
    let d = (radius * 2).min(r.w).min(r.h);
    let _ = RoundRect(dc, r.x, r.y, r.right(), r.bottom(), d, d);
    SelectObject(dc, old_brush);
    SelectObject(dc, old_pen);
    let _ = DeleteObject(HGDIOBJ(pen.0));
}

unsafe fn fill_circle(dc: HDC, cx: i32, cy: i32, radius: i32, color: Rgb) {
    let brush = CreateSolidBrush(cr(color));
    let old_brush = SelectObject(dc, HGDIOBJ(brush.0));
    let old_pen = SelectObject(dc, GetStockObject(NULL_PEN));
    let _ = Ellipse(dc, cx - radius, cy - radius, cx + radius + 1, cy + radius + 1);
    SelectObject(dc, old_pen);
    SelectObject(dc, old_brush);
    let _ = DeleteObject(HGDIOBJ(brush.0));
}

unsafe fn draw_line_dashed(dc: HDC, x1: i32, y1: i32, x2: i32, y2: i32, color: Rgb) {
    let pen = CreatePen(PEN_STYLE(2), 1, cr(color));
    let old_pen = SelectObject(dc, HGDIOBJ(pen.0));
    let _ = MoveToEx(dc, x1, y1, None);
    let _ = LineTo(dc, x2, y2);
    SelectObject(dc, old_pen);
    let _ = DeleteObject(HGDIOBJ(pen.0));
}

unsafe fn stroke_polyline(dc: HDC, pts: &[(i32, i32)], color: Rgb, width: i32, closed: bool) {
    if pts.len() < 2 {
        return;
    }
    let mut points: Vec<POINT> = pts.iter().map(|&(x, y)| POINT { x, y }).collect();
    if closed {
        points.push(POINT { x: pts[0].0, y: pts[0].1 });
    }
    let pen = CreatePen(PEN_STYLE(0), width.max(1), cr(color));
    let old_pen = SelectObject(dc, HGDIOBJ(pen.0));
    let old_brush = SelectObject(dc, GetStockObject(NULL_BRUSH));
    let _ = Polyline(dc, &points);
    SelectObject(dc, old_brush);
    SelectObject(dc, old_pen);
    let _ = DeleteObject(HGDIOBJ(pen.0));
}

const DT_SINGLE: u32 = 0x20 | 0x4 | 0x800; // singleline | vcenter | noprefix
const DT_ELLIPSIS: u32 = 0x8000;
const DT_WORD_BREAK: u32 = 0x10;
const DT_CALCRECT: u32 = 0x400;
const ALIGN_LEFT: u32 = 0;
const ALIGN_CENTER: u32 = 1;
const ALIGN_RIGHT: u32 = 2;

unsafe fn draw_text(dc: HDC, r: RectI, text: &str, font: HFONT, color: Rgb, align: u32) {
    if text.is_empty() || r.w <= 2 || r.h <= 2 {
        return;
    }
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    let mut rc = RECT { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() };
    let old = SelectObject(dc, HGDIOBJ(font.0));
    SetTextColor(dc, cr(color));
    SetBkMode(dc, TRANSPARENT);
    let flags = DT_SINGLE | DT_ELLIPSIS | align;
    DrawTextW(dc, &mut wide, &mut rc, DRAW_TEXT_FORMAT(flags));
    SelectObject(dc, old);
}

/// Draw wrapped text, returns used height.
unsafe fn draw_wrapped(dc: HDC, r: RectI, text: &str, font: HFONT, color: Rgb) -> i32 {
    if text.is_empty() || r.w <= 2 {
        return 0;
    }
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    let mut rc = RECT { left: r.x, top: r.y, right: r.right(), bottom: r.y + 2000 };
    let old = SelectObject(dc, HGDIOBJ(font.0));
    SetTextColor(dc, cr(color));
    SetBkMode(dc, TRANSPARENT);
    let flags = DT_WORD_BREAK | 0x800 | ALIGN_LEFT;
    DrawTextW(dc, &mut wide, &mut rc, DRAW_TEXT_FORMAT(flags));
    SelectObject(dc, old);
    rc.bottom - r.y
}

unsafe fn measure_wrapped(dc: HDC, width: i32, text: &str, font: HFONT) -> i32 {
    if text.is_empty() || width <= 2 {
        return 0;
    }
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    let mut rc = RECT { left: 0, top: 0, right: width, bottom: 0 };
    let old = SelectObject(dc, HGDIOBJ(font.0));
    DrawTextW(dc, &mut wide, &mut rc, DRAW_TEXT_FORMAT(DT_CALCRECT | DT_WORD_BREAK | 0x800));
    SelectObject(dc, old);
    rc.bottom - rc.top
}

unsafe fn text_w(dc: HDC, text: &str, font: HFONT) -> i32 {
    if text.is_empty() {
        return 0;
    }
    let wide: Vec<u16> = text.encode_utf16().collect();
    let mut sz = SIZE::default();
    let old = SelectObject(dc, HGDIOBJ(font.0));
    let _ = GetTextExtentPoint32W(dc, &wide, &mut sz);
    SelectObject(dc, old);
    sz.cx
}

unsafe fn draw_checkbox(dc: HDC, r: RectI, checked: bool, hovered: bool) {
    let bg = if checked { C_ACCENT } else if hovered { C_PANEL3 } else { C_PANEL2 };
    fill_round(dc, &r, 4, bg);
    stroke_round(dc, &r, 4, if checked { C_ACCENT_HI } else { C_BORDER_HI }, 1);
    if checked {
        let cx = r.x + r.w / 2;
        let cy = r.y + r.h / 2;
        let pts = [
            (cx - 4, cy),
            (cx - 1, cy + 3),
            (cx + 4, cy - 3),
        ];
        stroke_polyline(dc, &pts, C_WHITE, 2, false);
    }
}

unsafe fn draw_scrollbar(dc: HDC, view: RectI, content_h: i32, scroll: i32) {
    if content_h <= view.h || view.h <= 0 {
        return;
    }
    let track_x = view.right() - 7;
    let track = RectI::new(track_x, view.y, 4, view.h);
    fill_round(dc, &track, 2, (38, 42, 52));
    let thumb_h = ((view.h as f32) * (view.h as f32 / content_h as f32)).max(24.0) as i32;
    let max_scroll = (content_h - view.h).max(1);
    let t = (scroll as f32 / max_scroll as f32).clamp(0.0, 1.0);
    let thumb_y = view.y + ((view.h - thumb_h) as f32 * t) as i32;
    fill_round(dc, &RectI::new(track_x, thumb_y, 4, thumb_h), 2, (88, 96, 112));
}

// ── Layout helpers / canvas mapping ─────────────────────────

fn monitor_fit(app: &App, cr: RectI) -> (f32, i32, i32) {
    let inner = cr.inset(16);
    let mw = app.mon_w.max(1) as f32;
    let mh = app.mon_h.max(1) as f32;
    let s = (inner.w as f32 / mw).min(inner.h as f32 / mh).max(0.01);
    let dw = (mw * s).round() as i32;
    let dh = (mh * s).round() as i32;
    let ox = inner.x + (inner.w - dw) / 2;
    let oy = inner.y + (inner.h - dh) / 2;
    (s, ox, oy)
}

pub fn canvas_to_desktop(app: &App, lx: i32, ly: i32) -> Option<(i32, i32)> {
    if !app.canvas_rect.contains(lx, ly) {
        return None;
    }
    let (s, ox, oy) = monitor_fit(app, app.canvas_rect);
    let dx = ((lx - ox) as f32 / s).round() as i32;
    let dy = ((ly - oy) as f32 / s).round() as i32;
    if dx < 0 || dy < 0 || dx > app.mon_w || dy > app.mon_h {
        None
    } else {
        Some((dx, dy))
    }
}

pub fn desktop_to_canvas(app: &App, dx: i32, dy: i32) -> (i32, i32) {
    let (s, ox, oy) = monitor_fit(app, app.canvas_rect);
    ((ox as f32 + dx as f32 * s).round() as i32, (oy as f32 + dy as f32 * s).round() as i32)
}

pub fn hit_at(app: &App, lx: i32, ly: i32) -> Option<Hit> {
    app.ui
        .hits
        .iter()
        .rev()
        .find(|(r, _)| r.contains(lx, ly))
        .map(|(_, h)| h.clone())
}

// ── Paint entry ─────────────────────────────────────────────

pub fn paint(app: &mut App, hwnd: HWND) {
    if app.preview_dirty {
        app.refresh_preview();
    }
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let screen_dc = BeginPaint(hwnd, &mut ps);
        let mut rc = RECT::default();
        let _ = GetClientRect(hwnd, &mut rc);
        let cw = (rc.right - rc.left).max(1);
        let ch = (rc.bottom - rc.top).max(1);
        let dc = app.gfx.ensure_back(screen_dc, cw, ch);
        let scale = app.gfx.scale.max(0.01);
        let lw = ((cw as f32) / scale).round().max(1.0) as i32;
        let lh = ((ch as f32) / scale).round().max(1.0) as i32;
        // Map logical UI coordinates onto the physical back buffer.
        SetMapMode(dc, MM_ANISOTROPIC);
        let _ = SetWindowExtEx(dc, lw, lh, None);
        let _ = SetViewportExtEx(dc, cw, ch, None);
        paint_all(app, dc, cw, ch);
        SetMapMode(dc, MM_TEXT);
        let _ = BitBlt(screen_dc, 0, 0, cw, ch, dc, 0, 0, SRCCOPY);
        let _ = EndPaint(hwnd, &ps);
    }
    unsafe {
        let cursor = match app.cursor_kind {
            CursorKind::Arrow => LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            CursorKind::Hand => LoadCursorW(None, IDC_HAND).unwrap_or_default(),
            CursorKind::SizeWE => LoadCursorW(None, IDC_SIZEWE).unwrap_or_default(),
            CursorKind::SizeNS => LoadCursorW(None, IDC_SIZENS).unwrap_or_default(),
            CursorKind::SizeNWSE => LoadCursorW(None, IDC_SIZENWSE).unwrap_or_default(),
            CursorKind::SizeNESW => LoadCursorW(None, IDC_SIZENESW).unwrap_or_default(),
        };
        SetCursor(cursor);
    }
}

fn paint_all(app: &mut App, dc: HDC, cw: i32, ch: i32) {
    let s = app.gfx.scale;
    let w = ((cw as f32) / s).round() as i32;
    let h = ((ch as f32) / s).round() as i32;
    let font_body = app.gfx.font_body;
    let font_small = app.gfx.font_small;
    let font_bold = app.gfx.font_bold;
    let font_title = app.gfx.font_title;

    let mut hits: Vec<(RectI, Hit)> = Vec::new();
    let mut tooltips: Vec<(RectI, String)> = Vec::new();
    let mut slots: Vec<(EditField, Option<RectI>)> = EDIT_FIELDS.iter().map(|f| (*f, None)).collect();

    unsafe {
        fill_rect(dc, &RectI::new(0, 0, w, h), C_BG);

        let header_h = 56;
        let toolbar_y = header_h;
        let toolbar_h = 48;
        let status_h = 30;
        let content_y = toolbar_y + toolbar_h;
        let pad = 14;
        let sidebar_w = 360;
        let sidebar = RectI::new(w - pad - sidebar_w, content_y + pad, sidebar_w, (h - status_h - content_y - pad * 2).max(100));
        let canvas = RectI::new(pad, content_y + pad, (sidebar.x - pad * 2).max(100), sidebar.h);
        app.sidebar_rect = sidebar;
        app.canvas_rect = canvas;

        // ── Header ──
        fill_rect(dc, &RectI::new(0, 0, w, header_h), C_BG);
        fill_rect(dc, &RectI::new(0, header_h - 1, w, 1), C_BORDER);

        // logo tile
        let logo = RectI::new(18, 14, 28, 28);
        fill_round(dc, &logo, 7, C_ACCENT);
        for gy in 0..2 {
            for gx in 0..2 {
                fill_round(dc, &RectI::new(logo.x + 7 + gx * 8, logo.y + 7 + gy * 8, 6, 6), 1, C_WHITE);
            }
        }
        let title = app.tr("app_title").to_string();
        let title_w = text_w(dc, &title, font_title);
        draw_text(dc, RectI::new(56, 0, title_w + 24, header_h), &title, font_title, C_TEXT, ALIGN_LEFT);

        // monitor combo
        let combo_x = (56 + title_w + 28).max(190);
        let combo = RectI::new(combo_x, 12, 232, 32);
        app.monitor_combo_rect = combo;
        let combo_hover = combo.contains(app.mouse.0, app.mouse.1);
        let open = app.dropdown == Some(Dropdown::Monitor);
        fill_round(dc, &combo, 7, if combo_hover || open { C_PANEL3 } else { C_PANEL2 });
        stroke_round(dc, &combo, 7, if open { C_ACCENT_HI } else if combo_hover { C_BORDER_HI } else { C_BORDER }, 1);
        let mon_label = app.monitor_label(app.cur_mon);
        draw_text(dc, RectI::new(combo.x + 12, combo.y, combo.w - 40, combo.h), &mon_label, font_body, C_TEXT, ALIGN_LEFT);
        draw_chevron(dc, combo.right() - 20, combo.y + combo.h / 2, C_MUTED, open);
        hits.push((combo, Hit::MonitorCombo));

        // auto-save indicator + reset + organize (right aligned)
        let organize_rect = RectI::new(w - 18 - 108, 12, 108, 32);
        let reset_rect = RectI::new(organize_rect.x - 10 - 76, 12, 76, 32);
        let saved_text = if app.saved_at.is_some() { app.tr("auto_saved") } else { app.tr("auto_save_on") }.to_string();
        let saved_w = text_w(dc, &saved_text, font_small);
        let saved_x = reset_rect.x - 16 - saved_w - 14;
        fill_circle(dc, saved_x + 4, 28, 3, if app.config_dirty { C_WARN } else { C_SUCCESS });
        draw_text(dc, RectI::new(saved_x + 14, 0, saved_w + 8, header_h), &saved_text, font_small, C_MUTED, ALIGN_LEFT);

        // organize button (primary)
        let org_hover = organize_rect.contains(app.mouse.0, app.mouse.1);
        fill_round(dc, &organize_rect, 7, if org_hover { C_ACCENT_HI } else { C_ACCENT });
        draw_text(dc, organize_rect, app.tr("organize_btn"), font_bold, C_WHITE, ALIGN_CENTER);
        hits.push((organize_rect, Hit::Organize));

        // reset button (ghost)
        let reset_hover = reset_rect.contains(app.mouse.0, app.mouse.1);
        fill_round(dc, &reset_rect, 7, if reset_hover { C_PANEL3 } else { C_PANEL2 });
        stroke_round(dc, &reset_rect, 7, if reset_hover { C_BORDER_HI } else { C_BORDER }, 1);
        draw_text(dc, reset_rect, app.tr("reset_btn"), font_body, C_TEXT, ALIGN_CENTER);
        hits.push((reset_rect, Hit::ResetZones));

        // ── Toolbar ──
        fill_rect(dc, &RectI::new(0, toolbar_y, w, toolbar_h), (23, 25, 31));
        fill_rect(dc, &RectI::new(0, toolbar_y + toolbar_h - 1, w, 1), C_BORDER);
        let ty = toolbar_y + 9;
        let bh = 30;
        let cy = toolbar_y + toolbar_h / 2;
        let mut x = 18;

        // grid density
        let grid_label = app.tr("grid_label");
        let grid_label_w = text_w(dc, grid_label, font_small);
        draw_text(dc, RectI::new(x, toolbar_y, grid_label_w + 8, toolbar_h), grid_label, font_small, C_MUTED, ALIGN_LEFT);
        x += grid_label_w + 10;
        let densities: [(i32, &str); 4] = [(10, "density_compact"), (30, "density_standard"), (60, "density_loose"), (100, "density_wide")];
        for (pad_v, key) in densities {
            let label = app.tr(key);
            let bw = (text_w(dc, label, font_body) + 22).max(50);
            let r = RectI::new(x, ty, bw, bh);
            let hov = r.contains(app.mouse.0, app.mouse.1);
            let sel = app.grid_padding == pad_v;
            fill_round(dc, &r, 6, if sel { C_ACCENT_DIM } else if hov { C_PANEL3 } else { C_PANEL2 });
            stroke_round(dc, &r, 6, if sel { C_ACCENT } else if hov { C_BORDER_HI } else { C_BORDER }, 1);
            draw_text(dc, r, label, font_body, if sel { C_WHITE } else { C_TEXT }, ALIGN_CENTER);
            hits.push((r, Hit::Density(pad_v)));
            x += bw + 4;
        }
        x += 4;
        x = draw_vsep(dc, x, cy);

        // spacing slider (percent, integer)
        let sp_label = app.tr("spacing_label");
        let sp_label_w = text_w(dc, sp_label, font_small);
        draw_text(dc, RectI::new(x, toolbar_y, sp_label_w + 8, toolbar_h), sp_label, font_small, C_MUTED, ALIGN_LEFT);
        x += sp_label_w + 10;
        let track = RectI::new(x, cy - 3, 112, 6);
        let track_hit = RectI::new(x - 6, cy - 13, 124, 26);
        app.slider_rect = track_hit;
        fill_round(dc, &track, 3, (58, 64, 78));
        let t = ((app.spacing_pct - 50) as f32 / 350.0).clamp(0.0, 1.0);
        let fill_w = ((track.w as f32) * t).round() as i32;
        if fill_w > 0 {
            fill_round(dc, &RectI::new(track.x, track.y, fill_w.max(4), track.w.min(6)), 3, C_ACCENT);
        }
        let knob_x = track.x + fill_w;
        fill_circle(dc, knob_x, cy, 7, C_WHITE);
        fill_circle(dc, knob_x, cy, 5, C_ACCENT);
        hits.push((track_hit, Hit::SpacingSlider));
        x += 124;
        let pct_text = format!("{}%", app.spacing_pct);
        draw_text(dc, RectI::new(x, toolbar_y, 46, toolbar_h), &pct_text, font_small, C_TEXT, ALIGN_LEFT);
        x += 50;
        x = draw_vsep(dc, x, cy);

        // add / delete / clear
        let add_label = app.tr("add_btn").to_string();
        let add_w = (text_w(dc, &add_label, font_body) + 24).max(72);
        let add_r = RectI::new(x, ty, add_w, bh);
        paint_button(dc, add_r, &add_label, font_body, ButtonKind::Ghost, add_r.contains(app.mouse.0, app.mouse.1), true);
        hits.push((add_r, Hit::AddZone));
        x += add_w + 8;

        let del_label = app.tr("del_btn").to_string();
        let del_w = (text_w(dc, &del_label, font_body) + 24).max(60);
        let del_r = RectI::new(x, ty, del_w, bh);
        paint_button(dc, del_r, &del_label, font_body, ButtonKind::Ghost, del_r.contains(app.mouse.0, app.mouse.1), app.sel_zone >= 0);
        if app.sel_zone >= 0 {
            hits.push((del_r, Hit::DeleteZone));
        }
        x += del_w + 8;

        let clear_label = app.tr("clear_btn").to_string();
        let clear_w = (text_w(dc, &clear_label, font_body) + 24).max(76);
        let clear_r = RectI::new(x, ty, clear_w, bh);
        paint_button(dc, clear_r, &clear_label, font_body, ButtonKind::DangerGhost, clear_r.contains(app.mouse.0, app.mouse.1), !app.zones.is_empty());
        if !app.zones.is_empty() {
            hits.push((clear_r, Hit::ClearZones));
        }

        // right: undo / redo
        let redo_label = app.tr("redo_btn").to_string();
        let undo_label = app.tr("undo_btn").to_string();
        let redo_w = (text_w(dc, &redo_label, font_body) + 22).max(58);
        let undo_w = (text_w(dc, &undo_label, font_body) + 22).max(58);
        let redo_r = RectI::new(w - 18 - redo_w, ty, redo_w, bh);
        let undo_r = RectI::new(redo_r.x - 8 - undo_w, ty, undo_w, bh);
        let undo_enabled = !app.undo_stack.is_empty();
        let redo_enabled = !app.redo_stack.is_empty();
        paint_button(dc, undo_r, &undo_label, font_body, ButtonKind::Ghost, undo_r.contains(app.mouse.0, app.mouse.1), undo_enabled);
        paint_button(dc, redo_r, &redo_label, font_body, ButtonKind::Ghost, redo_r.contains(app.mouse.0, app.mouse.1), redo_enabled);
        if undo_enabled { hits.push((undo_r, Hit::Undo)); }
        if redo_enabled { hits.push((redo_r, Hit::Redo)); }

        // ── Canvas ──
        paint_canvas(app, dc, canvas, font_body, font_small, font_bold);

        // ── Sidebar ──
        paint_sidebar(app, dc, sidebar, font_body, font_small, font_bold, &mut hits, &mut tooltips, &mut slots);

        // ── Status bar ──
        let status_y = h - status_h;
        fill_rect(dc, &RectI::new(0, status_y, w, status_h), (17, 19, 23));
        fill_rect(dc, &RectI::new(0, status_y, w, 1), C_BORDER);
        let (msg, color) = if app.status.is_empty() {
            (app.tr("status_hint").to_string(), C_MUTED)
        } else {
            let color = match app.status_kind {
                StatusKind::Info => C_TEXT,
                StatusKind::Success => C_SUCCESS,
                StatusKind::Error => C_DANGER,
            };
            (app.status.clone(), color)
        };
        fill_circle(dc, 20, status_y + status_h / 2, 3, color);
        draw_text(dc, RectI::new(30, status_y, w - 250, status_h), &msg, font_small, color, ALIGN_LEFT);
        let mon_count = format!("{} / {}", app.sel_mons.len(), app.monitors.len());
        draw_text(dc, RectI::new(w - 160, status_y, 144, status_h), &mon_count, font_small, C_FAINT, ALIGN_RIGHT);

        // hover info
        let hover = hits.iter().rev().find(|(r, _)| r.contains(app.mouse.0, app.mouse.1)).map(|(_, h)| h.clone());
        app.ui.hover = hover;

        // tooltips (hidden while a dropdown overlay is open)
        if app.dropdown.is_none() {
            for (r, tip) in &tooltips {
                if r.contains(app.mouse.0, app.mouse.1) {
                    draw_tooltip(dc, app, tip, font_small, w, h);
                }
            }
        }

        // ── Dropdown overlays ──
        if let Some(dd) = app.dropdown.clone() {
            paint_dropdown(app, dc, dd, font_body, font_small, w, h, &mut hits);
        }

        // Child EDIT controls paint above the parent window; hide them while a dropdown
        // overlay is open so they don't show through the menu.
        if app.dropdown.is_some() {
            for s in slots.iter_mut() {
                s.1 = None;
            }
        }

        // update cursor + persistent UI state
        update_cursor_kind(app);
        app.ui.hits = hits;
        app.ui.tooltips = tooltips;
        app.ui.edit_slots = slots.clone();

        let _ = (&slots, s);
    }
    app.sync_edit_visibility(&slots);
}

enum ButtonKind { Ghost, DangerGhost }

unsafe fn paint_button(dc: HDC, r: RectI, label: &str, font: HFONT, kind: ButtonKind, hovered: bool, enabled: bool) {
    if !enabled {
        fill_round(dc, &r, 7, blend(C_PANEL2, C_BG, 0.35));
        draw_text(dc, r, label, font, C_FAINT, ALIGN_CENTER);
        return;
    }
    match kind {
        ButtonKind::Ghost => {
            fill_round(dc, &r, 7, if hovered { C_PANEL3 } else { C_PANEL2 });
            stroke_round(dc, &r, 7, if hovered { C_BORDER_HI } else { C_BORDER }, 1);
            draw_text(dc, r, label, font, C_TEXT, ALIGN_CENTER);
        }
        ButtonKind::DangerGhost => {
            fill_round(dc, &r, 7, if hovered { C_DANGER_BG } else { C_PANEL2 });
            stroke_round(dc, &r, 7, if hovered { C_DANGER } else { C_BORDER }, 1);
            draw_text(dc, r, label, font, if hovered { C_WHITE } else { C_TEXT }, ALIGN_CENTER);
        }
    }
}

unsafe fn paint_outline_button(dc: HDC, r: RectI, label: &str, font: HFONT, hovered: bool) {
    fill_round(dc, &r, 7, if hovered { C_ACCENT_DIM } else { C_PANEL2 });
    stroke_round(dc, &r, 7, if hovered { C_ACCENT_HI } else { C_BORDER_HI }, 1);
    draw_text(dc, r, label, font, C_TEXT, ALIGN_CENTER);
}

fn hit_if_visible(view: RectI, r: RectI, hit: Hit, hits: &mut Vec<(RectI, Hit)>) {
    if view.contains(r.x + r.w / 2, r.y + r.h / 2) {
        hits.push((r, hit));
    }
}

unsafe fn draw_chevron(dc: HDC, cx: i32, cy: i32, color: Rgb, up: bool) {
    let pts = if up {
        [(cx - 4, cy + 2), (cx, cy - 2), (cx + 4, cy + 2)]
    } else {
        [(cx - 4, cy - 2), (cx, cy + 2), (cx + 4, cy - 2)]
    };
    stroke_polyline(dc, &pts, color, 1, false);
}

unsafe fn draw_vsep(dc: HDC, x: i32, cy: i32) -> i32 {
    fill_rect(dc, &RectI::new(x + 8, cy - 11, 1, 22), C_BORDER);
    x + 17
}

unsafe fn draw_tooltip(dc: HDC, app: &mut App, text: &str, font: HFONT, w: i32, h: i32) {
    let tw = text_w(dc, text, font);
    let bw = tw + 18;
    let bh = 24;
    let mut x = app.mouse.0 + 14;
    let mut y = app.mouse.1 + 20;
    if x + bw > w - 8 {
        x = w - bw - 8;
    }
    if y + bh > h - 8 {
        y = app.mouse.1 - bh - 10;
    }
    let r = RectI::new(x, y, bw, bh);
    fill_round(dc, &r, 5, (46, 52, 66));
    stroke_round(dc, &r, 5, C_BORDER_HI, 1);
    draw_text(dc, r, text, font, C_TEXT, ALIGN_CENTER);
}

// ── Canvas painting ─────────────────────────────────────────

fn paint_canvas(app: &mut App, dc: HDC, canvas: RectI, font_body: HFONT, font_small: HFONT, font_bold: HFONT) {
    unsafe {
        fill_round(dc, &canvas, 10, C_PANEL);
        stroke_round(dc, &canvas, 10, C_BORDER, 1);

        if app.monitors.is_empty() {
            draw_text(dc, canvas, "No monitor", font_body, C_DANGER, ALIGN_CENTER);
            return;
        }
        let (s, ox, oy) = monitor_fit(app, canvas);
        let mrect = RectI::new(ox, oy, (app.mon_w as f32 * s).round() as i32, (app.mon_h as f32 * s).round() as i32);
        fill_round(dc, &mrect, 6, (31, 35, 43));
        stroke_round(dc, &mrect, 6, (56, 63, 78), 1);

        // current monitor caption
        let caption = app.monitor_label(app.cur_mon);
        draw_text(dc, RectI::new(canvas.x + 16, canvas.y + 10, canvas.w - 32, 20), &caption, font_small, C_FAINT, ALIGN_LEFT);

        let save = SaveDC(dc);
        let _ = IntersectClipRect(dc, canvas.x + 1, canvas.y + 1, canvas.right() - 1, canvas.bottom() - 1);

        if app.zones.is_empty() {
            let hint_key = "status_hint";
            let hint = app.tr(hint_key).to_string();
            let tw = (mrect.w - 80).max(120);
            let hh = measure_wrapped(dc, tw, &hint, font_body);
            draw_wrapped(dc, RectI::new(mrect.x + 40, mrect.y + (mrect.h - hh) / 2, tw, hh + 4), &hint, font_body, C_MUTED);
        }

        let palette = palette_colors();
        for (i, z) in app.zones.iter().enumerate() {
            let col = palette[i % palette.len()];
            let zmin = desktop_to_canvas(app, z.x, z.y);
            let zmax = desktop_to_canvas(app, z.x + z.width, z.y + z.height);
            let zr = RectI::new(zmin.0, zmin.1, (zmax.0 - zmin.0).max(2), (zmax.1 - zmin.1).max(2));
            let selected = i as i32 == app.sel_zone && app.sel_child.is_none();
            let fill_col = if z.enabled { blend(col, (27, 31, 39), 0.78) } else { (29, 33, 40) };
            fill_round(dc, &zr, 5, fill_col);
            let border_col = if selected {
                C_WHITE
            } else if z.enabled {
                blend(col, (255, 255, 255), 0.18)
            } else {
                (62, 68, 82)
            };
            stroke_round(dc, &zr, 5, border_col, if selected { 2 } else { 1 });

            if selected {
                // subtle center guides for the selected zone
                let cx = zr.x + zr.w / 2;
                let cy = zr.y + zr.h / 2;
                draw_line_dashed(dc, cx, zr.y + 20, cx, zr.bottom() - 2, (92, 102, 122));
                draw_line_dashed(dc, zr.x + 2, cy, zr.right() - 2, cy, (92, 102, 122));
            }

            // children
            for (ci, child) in z.children.iter().enumerate() {
                if !child.enabled {
                    continue;
                }
                let cmin = desktop_to_canvas(app, z.x + child.x, z.y + child.y);
                let cmax = desktop_to_canvas(app, z.x + child.x + child.width, z.y + child.y + child.height);
                let cr = RectI::new(cmin.0, cmin.1, (cmax.0 - cmin.0).max(2), (cmax.1 - cmin.1).max(2));
                fill_round(dc, &cr, 4, blend(col, (27, 31, 39), 0.68));
                let csel = i as i32 == app.sel_zone && app.sel_child == Some(ci);
                stroke_round(dc, &cr, 4, if csel { C_WHITE } else { blend(col, (255, 255, 255), 0.10) }, if csel { 2 } else { 1 });
                let label = format!("└ {}", crate::i18n::translate_zone_name(&child.name, app.lang));
                draw_text(dc, RectI::new(cr.x + 5, cr.y + 2, (cr.w - 10).max(10), 16), &label, font_small, C_TEXT, ALIGN_LEFT);
            }
        }

        // Snap grid: mirrors the GRID_SNAP lattice used when zones are dragged/resized.
        // Drawn above zone fills so alignment lines stay visible across the whole screen;
        // stronger while moving/resizing/drawing.
        {
            let grid_active = app.zone_drag.is_some() || app.resize_drag.is_some() || app.drawing.is_some();
            let grid_col = if grid_active { (116, 130, 156) } else { (72, 80, 98) };
            let save_grid = SaveDC(dc);
            let _ = IntersectClipRect(dc, mrect.x, mrect.y, mrect.right(), mrect.bottom());
            let pen = CreatePen(PEN_STYLE(2), 1, cr(grid_col));
            let old_pen = SelectObject(dc, HGDIOBJ(pen.0));
            let step = GRID_SNAP.max(10) as usize;
            let mut gx = step;
            while gx < app.mon_w as usize {
                let x = ox + (gx as f32 * s).round() as i32;
                let _ = MoveToEx(dc, x, mrect.y, None);
                let _ = LineTo(dc, x, mrect.bottom());
                gx += step;
            }
            let mut gy = step;
            while gy < app.mon_h as usize {
                let y = oy + (gy as f32 * s).round() as i32;
                let _ = MoveToEx(dc, mrect.x, y, None);
                let _ = LineTo(dc, mrect.right(), y);
                gy += step;
            }
            SelectObject(dc, old_pen);
            let _ = DeleteObject(HGDIOBJ(pen.0));
            let _ = RestoreDC(dc, save_grid);
        }

        // canvas icon thumbnails
        if !app.preview_icons.is_empty() {
            let icon_size = 22;
            let scale_sp = app.spacing_pct as f32 / 100.0;
            for z in app.zones.iter() {
                if !z.enabled { continue; }
                let matched: Vec<&crate::desktop::IconClass>;
                if z.is_other {
                    let non_other: Vec<&crate::config::Zone> = app
                        .zones
                        .iter()
                        .filter(|zz| !zz.is_other && zz.enabled && !zz.file_types.is_empty())
                        .collect();
                    matched = app
                        .preview_icons
                        .iter()
                        .filter(|c| {
                            !non_other
                                .iter()
                                .any(|zz| zz.file_types.iter().any(|t| t.to_lowercase() == c.category.to_lowercase()))
                        })
                        .collect();
                } else if z.file_types.is_empty() {
                    continue;
                } else {
                    matched = app
                        .preview_icons
                        .iter()
                        .filter(|c| z.file_types.iter().any(|t| t.to_lowercase() == c.category.to_lowercase()))
                        .collect();
                }
                if matched.is_empty() { continue; }
                // Reserve a header strip for the zone label and lay icons out inside the
                // remaining content area. Previously positions were computed for the full
                // zone and the clip skipped the top 22px, which dropped every first row and
                // emptied short zones (e.g. the image zone).
                let header_ui = 22;
                let header_desktop = ((header_ui as f32) / s).round() as i32;
                let mut content_zone = z.clone();
                content_zone.height = (z.height - header_desktop).max(1);
                let positions = shape_preview_positions(&content_zone, matched.len(), scale_sp);
                let zmin = desktop_to_canvas(app, z.x, z.y);
                let zmax = desktop_to_canvas(app, z.x + z.width, z.y + z.height);
                let clip_rect = RectI::new(
                    zmin.0 + 1,
                    zmin.1 + header_ui + 1,
                    (zmax.0 - zmin.0 - 2).max(0),
                    (zmax.1 - zmin.1 - header_ui - 2).max(0),
                );
                let save_zone = SaveDC(dc);
                let _ = IntersectClipRect(dc, clip_rect.x, clip_rect.y, clip_rect.right(), clip_rect.bottom());
                for (idx, cls) in matched.iter().enumerate() {
                    let Some(&(px, py)) = positions.get(idx) else { break };
                    let cp = desktop_to_canvas(app, z.x + px, z.y + header_desktop + py);
                    let ix = cp.0 - icon_size / 2;
                    let iy = cp.1 - icon_size / 2 + 4;
                    if ix + icon_size <= clip_rect.x || iy + icon_size <= clip_rect.y || ix >= clip_rect.right() || iy >= clip_rect.bottom() {
                        continue;
                    }
                    let mut drawn = false;
                    let thumb_key = crate::app::icon_thumb_key(cls);
                    if let Some(thumb) = app.thumb_cache.get(&thumb_key) {
                        let old = SelectObject(app.gfx.scratch_dc, HGDIOBJ(thumb.dib.0));
                        let ftn = BLENDFUNCTION {
                            BlendOp: AC_SRC_OVER as u8,
                            BlendFlags: 0,
                            SourceConstantAlpha: 220,
                            AlphaFormat: AC_SRC_ALPHA as u8,
                        };
                        let _ = AlphaBlend(dc, ix, iy, icon_size, icon_size, app.gfx.scratch_dc, 0, 0, thumb.w as i32, thumb.h as i32, ftn);
                        SelectObject(app.gfx.scratch_dc, old);
                        drawn = true;
                    }
                    if !drawn {
                        fill_round(dc, &RectI::new(ix, iy, icon_size, icon_size), 4, (78, 84, 98));
                    }
                }
                let _ = RestoreDC(dc, save_zone);
            }
        }

        // Zone labels on top of preview icons so they stay readable.
        for (i, z) in app.zones.iter().enumerate() {
            let col = palette[i % palette.len()];
            let zmin = desktop_to_canvas(app, z.x, z.y);
            let zmax = desktop_to_canvas(app, z.x + z.width, z.y + z.height);
            let zr = RectI::new(zmin.0, zmin.1, (zmax.0 - zmin.0).max(2), (zmax.1 - zmin.1).max(2));
            let fill_col = if z.enabled { blend(col, (27, 31, 39), 0.78) } else { (29, 33, 40) };
            let name_col = if z.enabled { C_WHITE } else { C_FAINT };
            let z_display = crate::i18n::translate_zone_name(&z.name, app.lang);
            let label_w = text_w(dc, &z_display, font_small);
            let pill_w = (label_w + 26).min((zr.w - 8).max(0));
            if pill_w > 8 && zr.h >= 24 {
                fill_round(dc, &RectI::new(zr.x + 4, zr.y + 3, pill_w, 18), 4, fill_col);
                if z.enabled {
                    fill_circle(dc, zr.x + 12, zr.y + 12, 3, col);
                } else {
                    fill_circle(dc, zr.x + 12, zr.y + 12, 3, (82, 88, 102));
                }
                draw_text(
                    dc,
                    RectI::new(zr.x + 20, zr.y + 3, (zr.w - 26).max(10), 18),
                    &z_display,
                    font_small,
                    name_col,
                    ALIGN_LEFT,
                );
            }
        }

        // drawing preview (rectangular zone)
        if let Some(d) = &app.drawing {
            let accent = C_ACCENT_HI;
            let a = desktop_to_canvas(app, d.start.0, d.start.1);
            let b = desktop_to_canvas(app, d.current.0, d.current.1);
            let r = RectI::new(a.0.min(b.0), a.1.min(b.1), (a.0 - b.0).abs().max(4), (a.1 - b.1).abs().max(4));
            fill_round(dc, &r, 4, blend(accent, C_PANEL, 0.82));
            stroke_round(dc, &r, 4, accent, 2);
        }

        let _ = RestoreDC(dc, save);
        let _ = font_bold;
    }
}

// ── Sidebar painting ────────────────────────────────────────

fn paint_sidebar(
    app: &mut App,
    dc: HDC,
    sidebar: RectI,
    font_body: HFONT,
    font_small: HFONT,
    font_bold: HFONT,
    hits: &mut Vec<(RectI, Hit)>,
    tooltips: &mut Vec<(RectI, String)>,
    slots: &mut Vec<(EditField, Option<RectI>)>,
) {
    unsafe {
        fill_round(dc, &sidebar, 10, C_PANEL);
        stroke_round(dc, &sidebar, 10, C_BORDER, 1);

        // tabs
        let tabs: [(SidebarTab, &str); 3] = [
            (SidebarTab::Layout, "tab_layout"),
            (SidebarTab::Preview, "tab_preview"),
            (SidebarTab::Settings, "tab_settings"),
        ];
        let tab_w = (sidebar.w - 24) / 3;
        let tab_y = sidebar.y + 10;
        let tab_h = 32;
        for (i, (tab, key)) in tabs.iter().enumerate() {
            let r = RectI::new(sidebar.x + 12 + i as i32 * tab_w, tab_y, tab_w, tab_h);
            let active = app.sidebar_tab == *tab;
            let hov = r.contains(app.mouse.0, app.mouse.1);
            if hov && !active {
                fill_round(dc, &r, 6, C_PANEL2);
            }
            draw_text(dc, r, app.tr(key), if active { font_bold } else { font_body }, if active { C_TEXT } else { C_MUTED }, ALIGN_CENTER);
            if active {
                fill_round(dc, &RectI::new(r.x + tab_w / 2 - 18, tab_y + tab_h - 3, 36, 3), 2, C_ACCENT);
            }
            hits.push((r, Hit::Tab(*tab)));
        }
        fill_rect(dc, &RectI::new(sidebar.x + 12, tab_y + tab_h + 6, sidebar.w - 24, 1), C_BORDER);
        let content_x = sidebar.x + 16;
        let content_w = sidebar.w - 32;
        let content_top = tab_y + tab_h + 16;
        let content_bottom = sidebar.bottom() - 12;

        match app.sidebar_tab {
            SidebarTab::Layout => {
                paint_layout_tab(app, dc, sidebar, content_x, content_w, content_top, content_bottom, font_body, font_small, font_bold, hits, tooltips, slots);
            }
            SidebarTab::Preview => {
                paint_preview_tab(app, dc, content_x, content_w, content_top, content_bottom, font_body, font_small, font_bold, hits, tooltips);
            }
            SidebarTab::Settings => {
                paint_settings_tab(app, dc, content_x, content_w, content_top, content_bottom, font_body, font_small, font_bold, hits);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_layout_tab(
    app: &mut App,
    dc: HDC,
    _sidebar: RectI,
    cx: i32,
    cw: i32,
    top: i32,
    bottom: i32,
    font_body: HFONT,
    font_small: HFONT,
    font_bold: HFONT,
    hits: &mut Vec<(RectI, Hit)>,
    _tooltips: &mut Vec<(RectI, String)>,
    slots: &mut Vec<(EditField, Option<RectI>)>,
) {
    unsafe {
        // ── Zone list ──
        let list_h = 160.min(((bottom - top) * 42 / 100).max(96));
        let header_y = top;
        let count_text = format!("{}", app.zones.len());
        draw_text(dc, RectI::new(cx, header_y, cw, 18), app.tr("zones_section"), font_small, C_FAINT, ALIGN_LEFT);
        draw_text(dc, RectI::new(cx, header_y, cw, 18), &count_text, font_small, C_FAINT, ALIGN_RIGHT);
        let list_view = RectI::new(cx, header_y + 22, cw, list_h);
        app.zone_list_view_rect = list_view;
        let row_h = 30;
        let total_h = (app.zones.len() as i32 * row_h).max(0);
        let max_scroll = (total_h - list_view.h).max(0);
        if app.scroll_selected_into_view && app.sel_zone >= 0 {
            let row_y = app.sel_zone * row_h;
            if row_y < app.zone_list_scroll {
                app.zone_list_scroll = row_y.max(0);
            } else if row_y + row_h > app.zone_list_scroll + list_view.h {
                app.zone_list_scroll = (row_y + row_h - list_view.h).min(max_scroll);
            }
            app.scroll_selected_into_view = false;
        }
        app.zone_list_scroll = app.zone_list_scroll.clamp(0, max_scroll);
        let palette = palette_colors();
        let save = SaveDC(dc);
        let _ = IntersectClipRect(dc, list_view.x, list_view.y, list_view.right() - 8, list_view.bottom());
        if app.zones.is_empty() {
            draw_text(dc, RectI::new(list_view.x + 8, list_view.y, list_view.w - 16, list_view.h), app.tr("props_empty"), font_small, C_FAINT, ALIGN_LEFT);
        }
        for (i, z) in app.zones.iter().enumerate() {
            let y = list_view.y - app.zone_list_scroll + i as i32 * row_h;
            let r = RectI::new(list_view.x, y, list_view.w - 10, row_h - 2);
            if r.bottom() < list_view.y || r.y > list_view.bottom() {
                continue;
            }
            let sel = i as i32 == app.sel_zone && app.sel_child.is_none();
            let hov = r.contains(app.mouse.0, app.mouse.1);
            if sel {
                fill_round(dc, &r, 5, blend(C_ACCENT, C_PANEL, 0.78));
                fill_round(dc, &RectI::new(r.x, r.y + 5, 3, r.h - 10), 2, C_ACCENT_HI);
            } else if hov {
                fill_round(dc, &r, 5, C_PANEL2);
            }
            let col = palette[i % palette.len()];
            if z.enabled {
                fill_circle(dc, r.x + 14, r.y + r.h / 2, 3, col);
            } else {
                fill_circle(dc, r.x + 14, r.y + r.h / 2, 3, (86, 92, 106));
            }
            let name_col = if z.enabled { C_TEXT } else { C_FAINT };
            let dims = format!("{},{}  {}×{}", z.x, z.y, z.width, z.height);
            let dims_w = text_w(dc, &dims, font_small);
            let z_display = crate::i18n::translate_zone_name(&z.name, app.lang);
            draw_text(dc, RectI::new(r.x + 24, r.y, (r.w - 32 - dims_w).max(20), r.h), &z_display, font_body, name_col, ALIGN_LEFT);
            draw_text(dc, RectI::new(r.x + r.w - dims_w - 6, r.y, dims_w + 4, r.h), &dims, font_small, C_FAINT, ALIGN_RIGHT);
            hits.push((r, Hit::ZoneRow(i)));
        }
        let _ = RestoreDC(dc, save);
        draw_scrollbar(dc, list_view, total_h, app.zone_list_scroll);

        // ── Properties ──
        let props_top = list_view.bottom() + 10;
        let props_view = RectI::new(cx, props_top, cw, (bottom - props_top).max(60));
        app.props_view_rect = props_view;
        let props_header = app.tr("props_section").to_string();
        draw_text(dc, RectI::new(cx, props_top, cw, 18), &props_header, font_small, C_FAINT, ALIGN_LEFT);
        let fields_top = props_top + 24;
        let fields_view = RectI::new(cx, fields_top, cw, (bottom - fields_top).max(40));
        app.props_view_rect = fields_view;

        let save2 = SaveDC(dc);
        let _ = IntersectClipRect(dc, fields_view.x, fields_view.y, fields_view.right(), fields_view.bottom());

        if app.sel_zone < 0 || (app.sel_zone as usize) >= app.zones.len() {
            let msg = app.tr("props_empty").to_string();
            draw_wrapped(dc, RectI::new(fields_view.x, fields_view.y + 4, fields_view.w - 8, 80), &msg, font_small, C_FAINT);
            app.props_content_h = 0;
            let _ = RestoreDC(dc, save2);
        } else {
            let mut y = fields_view.y - app.layout_scroll;
            let well_h = 28;
            let label_w = 70;
            let fields_x = cx + label_w + 2;

            // Name
            draw_text(dc, RectI::new(cx, y, label_w, 28), app.tr("name_label"), font_small, C_MUTED, ALIGN_LEFT);
            let well = RectI::new(fields_x, y, cw - label_w - 2, well_h);
            draw_edit_well(dc, well);
            set_slot(slots, EditField::Name, well);
            y += well_h + 8;

            // Match type presets
            draw_text(dc, RectI::new(cx, y, cw, 18), app.tr("type_label"), font_small, C_MUTED, ALIGN_LEFT);
            y += 20;
            let chip_h = 22;
            let chip_gap = 5;
            let mut chip_x = cx;
            let now_types: Vec<String> = app.edit_types.split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
            for (pi, (name, types)) in FILE_TYPE_PRESETS.iter().enumerate() {
                let pname = crate::i18n::preset_name(app.lang, name);
                let tw = text_w(dc, pname, font_small) + 14;
                let w_chip = tw.max(44);
                if chip_x + w_chip > cx + cw - 2 {
                    chip_x = cx;
                    y += chip_h + chip_gap;
                }
                let r = RectI::new(chip_x, y, w_chip, chip_h);
                let active = !types.is_empty() && types.iter().all(|t| now_types.iter().any(|s| s == t));
                let hov = r.contains(app.mouse.0, app.mouse.1);
                fill_round(dc, &r, 11, if active { C_ACCENT } else if hov { C_PANEL3 } else { C_PANEL2 });
                if !active {
                    stroke_round(dc, &r, 11, if hov { C_BORDER_HI } else { C_BORDER }, 1);
                }
                draw_text(dc, r, pname, font_small, if active { C_WHITE } else { C_TEXT }, ALIGN_CENTER);
                hits.push((r, Hit::Preset(pi)));
                chip_x += w_chip + chip_gap;
            }
            y += chip_h + 8;

            // Custom types
            draw_text(dc, RectI::new(cx, y, label_w, 28), app.tr("custom_label"), font_small, C_MUTED, ALIGN_LEFT);
            let well = RectI::new(fields_x, y, cw - label_w - 2, well_h);
            draw_edit_well(dc, well);
            set_slot(slots, EditField::Types, well);
            y += well_h + 8;

            // Spacing row
            draw_text(dc, RectI::new(cx, y, label_w, 28), app.tr("spx_label"), font_small, C_MUTED, ALIGN_LEFT);
            let w1 = RectI::new(fields_x, y, 54, well_h);
            draw_edit_well(dc, w1);
            set_slot(slots, EditField::Spx, w1);
            draw_text(dc, RectI::new(cx + 132, y, 24, 28), app.tr("spy_label"), font_small, C_MUTED, ALIGN_LEFT);
            let w2 = RectI::new(cx + 156, y, 54, well_h);
            draw_edit_well(dc, w2);
            set_slot(slots, EditField::Spy, w2);
            y += well_h + 8;

            // Position row
            draw_text(dc, RectI::new(cx, y, label_w, 28), app.tr("position_label"), font_small, C_MUTED, ALIGN_LEFT);
            draw_text(dc, RectI::new(cx + 72, y, 12, 28), "X", font_small, C_FAINT, ALIGN_LEFT);
            let w1 = RectI::new(cx + 86, y, 52, well_h);
            draw_edit_well(dc, w1);
            set_slot(slots, EditField::X, w1);
            draw_text(dc, RectI::new(cx + 144, y, 12, 28), "Y", font_small, C_FAINT, ALIGN_LEFT);
            let w2 = RectI::new(cx + 158, y, 52, well_h);
            draw_edit_well(dc, w2);
            set_slot(slots, EditField::Y, w2);
            y += well_h + 8;

            // Size row
            draw_text(dc, RectI::new(cx, y, label_w, 28), app.tr("size_label"), font_small, C_MUTED, ALIGN_LEFT);
            draw_text(dc, RectI::new(cx + 72, y, 24, 28), app.tr("size_w_label"), font_small, C_FAINT, ALIGN_LEFT);
            let w1 = RectI::new(cx + 98, y, 52, well_h);
            draw_edit_well(dc, w1);
            set_slot(slots, EditField::W, w1);
            draw_text(dc, RectI::new(cx + 156, y, 24, 28), app.tr("size_h_label"), font_small, C_FAINT, ALIGN_LEFT);
            let w2 = RectI::new(cx + 182, y, 52, well_h);
            draw_edit_well(dc, w2);
            set_slot(slots, EditField::H, w2);
            y += well_h + 10;

            // checkboxes: enabled + other
            let cb1 = RectI::new(cx, y + 4, 18, 18);
            let hov1 = cb1.contains(app.mouse.0, app.mouse.1);
            draw_checkbox(dc, cb1, app.edit_enabled, hov1);
            draw_text(dc, RectI::new(cx + 26, y, 66, 26), app.tr("enabled_label"), font_body, C_TEXT, ALIGN_LEFT);
            hits.push((RectI::new(cx, y, 100, 26), Hit::CheckEnabled));
            if app.sel_child.is_none() {
                let cb2 = RectI::new(cx + 124, y + 4, 18, 18);
                let hov2 = cb2.contains(app.mouse.0, app.mouse.1);
                draw_checkbox(dc, cb2, app.edit_is_other, hov2);
                draw_text(dc, RectI::new(cx + 150, y, cw - 150, 26), app.tr("other_label"), font_body, C_TEXT, ALIGN_LEFT);
                hits.push((RectI::new(cx + 124, y, cw - 124, 26), Hit::CheckOther));
            }
            y += 34;

            // sort row
            draw_text(dc, RectI::new(cx, y, label_w, 28), app.tr("sort_label"), font_small, C_MUTED, ALIGN_LEFT);
            let sort_rect = RectI::new(fields_x, y, cw - label_w - 2, well_h);
            app.sort_combo_rect = sort_rect;
            let sort_label = app.tr(match app.edit_sort_mode.as_str() {
                "name" => "sort_name",
                "type" => "sort_type",
                _ => "sort_none",
            });
            draw_combo_box(dc, sort_rect, sort_label, font_body, sort_rect.contains(app.mouse.0, app.mouse.1), app.dropdown == Some(Dropdown::Sort));
            hits.push((sort_rect, Hit::SortCombo));
            y += well_h + 8;

            // shape row
            draw_text(dc, RectI::new(cx, y, label_w, 28), app.tr("shape_layout_label"), font_small, C_MUTED, ALIGN_LEFT);
            let shape_rect = RectI::new(fields_x, y, cw - label_w - 2, well_h);
            app.shape_combo_rect = shape_rect;
            let shape_label = crate::i18n::shape_mode_label(app.lang, &app.edit_shape);
            draw_combo_box(dc, shape_rect, shape_label, font_body, shape_rect.contains(app.mouse.0, app.mouse.1), app.dropdown == Some(Dropdown::ShapeMode));
            hits.push((shape_rect, Hit::ShapeModeCombo));
            y += well_h + 8;

            if app.edit_shape == ShapeMode::Text {
                draw_text(dc, RectI::new(cx, y, label_w, 28), app.tr("text_label"), font_small, C_MUTED, ALIGN_LEFT);
                let well = RectI::new(fields_x, y, cw - label_w - 2, well_h);
                draw_edit_well(dc, well);
                set_slot(slots, EditField::ShapeText, well);
                y += well_h + 8;
            }

            // children (only for parent selection)
            if app.sel_zone >= 0 && (app.sel_zone as usize) < app.zones.len() {
                let zi = app.sel_zone as usize;
                let children = app.zones[zi].children.clone();
                y += 2;
                fill_rect(dc, &RectI::new(cx, y, cw, 1), C_BORDER);
                y += 10;
                draw_text(dc, RectI::new(cx, y, 90, 24), app.tr("child_label"), font_small, C_MUTED, ALIGN_LEFT);
                let add_child_label = app.tr("add_child_btn").to_string();
                let ac_w = text_w(dc, &add_child_label, font_small) + 20;
                let ac_r = RectI::new(cx + cw - ac_w, y - 1, ac_w, 24);
                paint_button(dc, ac_r, &add_child_label, font_small, ButtonKind::Ghost, ac_r.contains(app.mouse.0, app.mouse.1), true);
                hits.push((ac_r, Hit::AddChild));
                y += 28;

                if app.sel_child.is_some() {
                    let back_label = app.tr("back_parent_btn").to_string();
                    let bw = text_w(dc, &back_label, font_small) + 20;
                    let br = RectI::new(cx, y, bw, 24);
                    paint_button(dc, br, &back_label, font_small, ButtonKind::Ghost, br.contains(app.mouse.0, app.mouse.1), true);
                    hits.push((br, Hit::BackParent));
                    y += 30;
                }
                for (ci, child) in children.iter().enumerate() {
                    let r = RectI::new(cx, y, cw, 26);
                    let sel = app.sel_child == Some(ci);
                    let hov = r.contains(app.mouse.0, app.mouse.1);
                    if sel {
                        fill_round(dc, &r, 5, blend(C_ACCENT, C_PANEL, 0.78));
                    } else if hov {
                        fill_round(dc, &r, 5, C_PANEL2);
                    }
                    let dims = format!("{},{} {}×{}", child.x, child.y, child.width, child.height);
                    let del_r = RectI::new(r.right() - 24, r.y + 2, 22, 22);
                    let dims_w = if sel { 0 } else { text_w(dc, &dims, font_small) + 8 };
                    let label = format!("└ {}", crate::i18n::translate_zone_name(&child.name, app.lang));
                    draw_text(dc, RectI::new(r.x + 8, r.y, (r.w - 40 - dims_w).max(20), r.h), &label, font_body, if child.enabled { C_TEXT } else { C_FAINT }, ALIGN_LEFT);
                    if !sel && dims_w > 0 {
                        draw_text(dc, RectI::new(del_r.x - dims_w, r.y, dims_w, r.h), &dims, font_small, C_FAINT, ALIGN_RIGHT);
                    }
                    // delete child "x"
                    stroke_polyline(dc, &[(del_r.x + 6, del_r.y + 6), (del_r.x + 16, del_r.y + 16)], C_FAINT, 1, false);
                    stroke_polyline(dc, &[(del_r.x + 16, del_r.y + 6), (del_r.x + 6, del_r.y + 16)], C_FAINT, 1, false);
                    hits.push((r, Hit::ChildRow(ci)));
                    hits.push((del_r, Hit::DeleteChild(ci)));
                    y += 28;
                }
            }

            let content_bottom = y + app.layout_scroll;
            let content_h = (content_bottom - fields_view.y).max(0);
            app.props_content_h = content_h;
            let max_props_scroll = (content_h - fields_view.h).max(0);
            if app.layout_scroll > max_props_scroll {
                app.layout_scroll = max_props_scroll;
            }
            // Native EDIT controls can't be clipped by our custom paint clip region,
            // so hide any field that is scrolled outside the visible property area.
            for s in slots.iter_mut() {
                if let Some(r) = s.1 {
                    if r.y < fields_view.y + 1 || r.bottom() > fields_view.bottom() - 1 {
                        s.1 = None;
                    }
                }
            }
            let _ = RestoreDC(dc, save2);
            draw_scrollbar(dc, fields_view, content_h, app.layout_scroll);
        }
        let _ = (font_bold, font_body);
    }
}

unsafe fn draw_edit_well(dc: HDC, r: RectI) {
    fill_round(dc, &r, 6, (32, 36, 44));
    stroke_round(dc, &r, 6, (80, 90, 108), 1);
}

unsafe fn draw_combo_box(dc: HDC, r: RectI, text: &str, font: HFONT, hovered: bool, open: bool) {
    fill_round(dc, &r, 6, if hovered || open { C_PANEL3 } else { C_PANEL2 });
    stroke_round(dc, &r, 6, if open { C_ACCENT_HI } else if hovered { C_BORDER_HI } else { C_BORDER }, 1);
    draw_text(dc, RectI::new(r.x + 10, r.y, r.w - 30, r.h), text, font, C_TEXT, ALIGN_LEFT);
    draw_chevron(dc, r.right() - 14, r.y + r.h / 2, C_MUTED, open);
}

fn set_slot(slots: &mut Vec<(EditField, Option<RectI>)>, field: EditField, well: RectI) {
    let inner = RectI::new(well.x + 6, well.y + 3, (well.w - 12).max(8), (well.h - 6).max(8));
    for s in slots.iter_mut() {
        if s.0 == field {
            s.1 = Some(inner);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_preview_tab(
    app: &mut App,
    dc: HDC,
    cx: i32,
    cw: i32,
    top: i32,
    bottom: i32,
    font_body: HFONT,
    font_small: HFONT,
    font_bold: HFONT,
    hits: &mut Vec<(RectI, Hit)>,
    tooltips: &mut Vec<(RectI, String)>,
) {
    unsafe {
        // header
        draw_text(dc, RectI::new(cx, top, cw - 80, 24), app.tr("preview_label"), font_body, C_TEXT, ALIGN_LEFT);
        let refresh_label = app.tr("refresh_btn").to_string();
        let rw = text_w(dc, &refresh_label, font_small) + 20;
        let rr = RectI::new(cx + cw - rw, top, rw, 24);
        paint_button(dc, rr, &refresh_label, font_small, ButtonKind::Ghost, rr.contains(app.mouse.0, app.mouse.1), true);
        hits.push((rr, Hit::RefreshPreview));

        let summary_y = top + 30;
        let Some(zi) = (app.sel_zone >= 0 && (app.sel_zone as usize) < app.zones.len()).then_some(app.sel_zone as usize) else {
            let msg = app.tr("select_zone_for_preview").to_string();
            draw_wrapped(dc, RectI::new(cx, summary_y, cw, 60), &msg, font_small, C_FAINT);
            return;
        };
        let zone = app.zones[zi].clone();
        let matched: Vec<&crate::desktop::IconClass>;
        if zone.is_other {
            let non_other: Vec<&crate::config::Zone> = app
                .zones
                .iter()
                .filter(|z| !z.is_other && z.enabled && !z.file_types.is_empty())
                .collect();
            matched = app
                .preview_icons
                .iter()
                .filter(|c| {
                    !non_other
                        .iter()
                        .any(|z| z.file_types.iter().any(|t| t.to_lowercase() == c.category.to_lowercase()))
                })
                .collect();
        } else if zone.file_types.is_empty() {
            matched = app.preview_icons.iter().collect();
        } else {
            matched = app
                .preview_icons
                .iter()
                .filter(|c| zone.file_types.iter().any(|t| t.to_lowercase() == c.category.to_lowercase()))
                .collect();
        }
        let summary = if zone.is_other {
            app.trf1("other_collect", matched.len())
        } else {
            app.trf1("match_count", matched.len())
        };
        draw_text(dc, RectI::new(cx, summary_y, cw, 20), &summary, font_small, C_MUTED, ALIGN_LEFT);
        if matched.is_empty() {
            let msg = if app.preview_icons.is_empty() { app.tr("no_icons").to_string() } else { app.tr("no_icons").to_string() };
            draw_wrapped(dc, RectI::new(cx, summary_y + 28, cw, 60), &msg, font_small, C_FAINT);
            return;
        }

        let view = RectI::new(cx, summary_y + 26, cw, (bottom - summary_y - 26).max(60));
        app.preview_view_rect = view;
        let save = SaveDC(dc);
        let _ = IntersectClipRect(dc, view.x, view.y, view.right() - 8, view.bottom());
        let mut y = view.y - app.preview_scroll;
        let mut cats: BTreeMap<&str, Vec<&crate::desktop::IconClass>> = BTreeMap::new();
        for cls in &matched {
            cats.entry(cls.category.as_str()).or_default().push(cls);
        }
        let cell_w = 74;
        let cell_h = 82;
        let cols = ((view.w - 12) / cell_w).max(1);
        for (cat, icons) in &cats {
            if y > view.y - 24 {
                let cat_label = format!("▸ {}", crate::i18n::preset_name(app.lang, cat));
                draw_text(dc, RectI::new(view.x, y, view.w - 12, 18), &cat_label, font_small, C_FAINT, ALIGN_LEFT);
            }
            y += 22;
            for (idx, cls) in icons.iter().enumerate() {
                let col = idx as i32 % cols;
                let row = idx as i32 / cols;
                let cell = RectI::new(view.x + col * cell_w, y + row * cell_h, cell_w - 4, cell_h - 4);
                if cell.bottom() > view.y && cell.y < view.bottom() {
                    let hov = cell.contains(app.mouse.0, app.mouse.1);
                    if hov {
                        fill_round(dc, &cell, 6, C_PANEL2);
                    }
                    let icon_r = RectI::new(cell.x + (cell.w - 32) / 2, cell.y + 6, 32, 32);
                    let mut drawn = false;
                    let thumb_key = crate::app::icon_thumb_key(cls);
                    if let Some(thumb) = app.thumb_cache.get(&thumb_key) {
                        let old = SelectObject(app.gfx.scratch_dc, HGDIOBJ(thumb.dib.0));
                        let ftn = BLENDFUNCTION {
                            BlendOp: AC_SRC_OVER as u8,
                            BlendFlags: 0,
                            SourceConstantAlpha: 255,
                            AlphaFormat: AC_SRC_ALPHA as u8,
                        };
                        let _ = AlphaBlend(dc, icon_r.x, icon_r.y, icon_r.w, icon_r.h, app.gfx.scratch_dc, 0, 0, thumb.w as i32, thumb.h as i32, ftn);
                        SelectObject(app.gfx.scratch_dc, old);
                        drawn = true;
                    }
                    if !drawn {
                        fill_round(dc, &icon_r, 6, (58, 64, 78));
                        draw_text(dc, icon_r, "?", font_body, C_MUTED, ALIGN_CENTER);
                    }
                    draw_text(dc, RectI::new(cell.x + 2, cell.y + 42, cell.w - 4, 16), &cls.name, font_small, C_TEXT, ALIGN_CENTER);
                    if hov {
                        let tip = format!("{} · {}", cls.name, app.trf1("category_type", &cls.category));
                        tooltips.push((cell, tip));
                    }
                }
            }
            let rows = (icons.len() as i32 + cols - 1) / cols;
            y += rows * cell_h;
        }
        let content_h = (y + app.preview_scroll - view.y).max(0);
        app.preview_content_h = content_h;
        let max_s = (content_h - view.h).max(0);
        if app.preview_scroll > max_s {
            app.preview_scroll = max_s;
        }
        let _ = RestoreDC(dc, save);
        draw_scrollbar(dc, view, content_h, app.preview_scroll);
        let _ = font_bold;
    }
}

fn paint_settings_tab(
    app: &mut App,
    dc: HDC,
    cx: i32,
    cw: i32,
    top: i32,
    bottom: i32,
    font_body: HFONT,
    font_small: HFONT,
    font_bold: HFONT,
    hits: &mut Vec<(RectI, Hit)>,
) {
    unsafe {
        let view = RectI::new(cx, top, cw, (bottom - top).max(60));
        app.settings_view_rect = view;
        let save = SaveDC(dc);
        let _ = IntersectClipRect(dc, view.x, view.y, view.right() - 8, view.bottom());

        let mut y = top - app.settings_scroll;

        // ── Automation ──
        draw_text(dc, RectI::new(cx, y, cw, 20), app.tr("settings_auto_section"), font_small, C_FAINT, ALIGN_LEFT);
        y += 26;
        let check_rows: [(bool, &str, Hit); 4] = [
            (app.config.auto_start, "auto_start_label", Hit::ToggleAutoStart),
            (app.config.auto_restore, "auto_restore_label", Hit::ToggleAutoRestore),
            (app.config.minimize_on_close, "close_to_tray_label", Hit::ToggleMinimizeOnClose),
            (app.config.auto_organize, "auto_organize_label", Hit::ToggleAutoOrganize),
        ];
        for (checked, key, hit) in check_rows {
            let cb = RectI::new(cx, y + 2, 18, 18);
            draw_checkbox(dc, cb, checked, cb.contains(app.mouse.0, app.mouse.1));
            draw_text(dc, RectI::new(cx + 26, y, cw - 26, 24), app.tr(key), font_body, C_TEXT, ALIGN_LEFT);
            hit_if_visible(view, RectI::new(cx, y, cw, 24), hit, hits);
            y += 30;
        }

        let hint = app.tr("auto_hint").to_string();
        let hh = measure_wrapped(dc, cw, &hint, font_small);
        draw_wrapped(dc, RectI::new(cx, y, cw, hh + 4), &hint, font_small, C_MUTED);
        y += hh + 14;

        // action buttons row (wraps if narrow)
        let mut bx = cx;
        let buttons: [(&str, Hit); 2] = [
            ("restore_now_btn", Hit::RestoreNow),
            ("minimize_to_tray_btn", Hit::MinimizeToTray),
        ];
        for (key, hit) in buttons {
            let label = app.tr(key).to_string();
            let bw = text_w(dc, &label, font_body) + 28;
            if bx > cx && bx + bw > cx + cw {
                bx = cx;
                y += 38;
            }
            let r = RectI::new(bx, y, bw, 30);
            paint_outline_button(dc, r, &label, font_body, r.contains(app.mouse.0, app.mouse.1));
            hit_if_visible(view, r, hit, hits);
            bx += bw + 8;
        }
        y += 46;

        fill_rect(dc, &RectI::new(cx, y, cw, 1), C_BORDER);
        y += 12;

        // ── Zone layout import / export ──
        draw_text(dc, RectI::new(cx, y, cw, 20), app.tr("settings_io_section"), font_small, C_FAINT, ALIGN_LEFT);
        y += 26;
        let io_hint = app.tr("io_hint").to_string();
        let ihh = measure_wrapped(dc, cw, &io_hint, font_small);
        draw_wrapped(dc, RectI::new(cx, y, cw, ihh + 4), &io_hint, font_small, C_MUTED);
        y += ihh + 10;
        let mut ix = cx;
        let io_buttons: [(&str, Hit); 2] = [("import_btn", Hit::ImportZones), ("export_btn", Hit::ExportZones)];
        for (key, hit) in io_buttons {
            let label = app.tr(key).to_string();
            let bw = text_w(dc, &label, font_body) + 28;
            if ix > cx && ix + bw > cx + cw {
                ix = cx;
                y += 38;
            }
            let r = RectI::new(ix, y, bw, 30);
            paint_outline_button(dc, r, &label, font_body, r.contains(app.mouse.0, app.mouse.1));
            hit_if_visible(view, r, hit, hits);
            ix += bw + 8;
        }
        y += 44;

        fill_rect(dc, &RectI::new(cx, y, cw, 1), C_BORDER);
        y += 12;

        // ── Language ──
        draw_text(dc, RectI::new(cx, y, cw, 20), app.tr("settings_lang_section"), font_small, C_FAINT, ALIGN_LEFT);
        y += 26;
        let mut lx = cx;
        for (li, lang) in Lang::all().iter().enumerate() {
            let label = lang.label();
            let lw = text_w(dc, label, font_small) + 22;
            if lx + lw > cx + cw {
                lx = cx;
                y += 32;
            }
            let r = RectI::new(lx, y, lw, 26);
            let active = app.lang == *lang;
            let hov = r.contains(app.mouse.0, app.mouse.1);
            fill_round(dc, &r, 12, if active { C_ACCENT } else if hov { C_PANEL3 } else { C_PANEL2 });
            if !active {
                stroke_round(dc, &r, 12, if hov { C_BORDER_HI } else { C_BORDER }, 1);
            }
            draw_text(dc, r, label, font_small, if active { C_WHITE } else { C_TEXT }, ALIGN_CENTER);
            hit_if_visible(view, r, Hit::LangPick(li), hits);
            lx += lw + 6;
        }
        y += 26 + 16;

        fill_rect(dc, &RectI::new(cx, y, cw, 1), C_BORDER);
        y += 12;

        // ── Shortcuts ──
        draw_text(dc, RectI::new(cx, y, cw, 20), app.tr("settings_shortcuts_section"), font_small, C_FAINT, ALIGN_LEFT);
        y += 26;
        let cb3 = RectI::new(cx, y + 2, 18, 18);
        draw_checkbox(dc, cb3, app.keybinds_enabled, cb3.contains(app.mouse.0, app.mouse.1));
        draw_text(dc, RectI::new(cx + 26, y, cw - 26, 24), app.tr("shortcuts_label"), font_body, C_TEXT, ALIGN_LEFT);
        hit_if_visible(view, RectI::new(cx, y, cw, 24), Hit::ToggleKeybinds, hits);
        y += 32;

        let undo_label = app.tr("undo_btn").to_string();
        let redo_label = app.tr("redo_btn").to_string();
        let uw = text_w(dc, &undo_label, font_body) + 26;
        let rw2 = text_w(dc, &redo_label, font_body) + 26;
        let ur = RectI::new(cx, y, uw, 28);
        let rr2 = RectI::new(cx + uw + 8, y, rw2, 28);
        paint_button(dc, ur, &undo_label, font_body, ButtonKind::Ghost, ur.contains(app.mouse.0, app.mouse.1), !app.undo_stack.is_empty());
        paint_button(dc, rr2, &redo_label, font_body, ButtonKind::Ghost, rr2.contains(app.mouse.0, app.mouse.1), !app.redo_stack.is_empty());
        if !app.undo_stack.is_empty() { hit_if_visible(view, ur, Hit::Undo, hits); }
        if !app.redo_stack.is_empty() { hit_if_visible(view, rr2, Hit::Redo, hits); }
        y += 36;
        for key in ["key_ctrlz", "key_del", "key_arrow", "key_f5", "key_f2", "key_tray"] {
            draw_text(dc, RectI::new(cx, y, cw, 18), app.tr(key), font_small, C_MUTED, ALIGN_LEFT);
            y += 20;
        }
        y += 8;

        fill_rect(dc, &RectI::new(cx, y, cw, 1), C_BORDER);
        y += 12;
        draw_text(dc, RectI::new(cx, y, cw, 20), app.tr("settings_about_section"), font_small, C_FAINT, ALIGN_LEFT);
        y += 24;
        draw_text(dc, RectI::new(cx, y, cw, 18), app.tr("version_label"), font_small, C_TEXT, ALIGN_LEFT);
        y += 22;
        let cfg_path = config_file_display();
        let cfg_text = app.trf1("config_path_label", &cfg_path);
        let hh2 = measure_wrapped(dc, cw, &cfg_text, font_small);
        draw_wrapped(dc, RectI::new(cx, y, cw, hh2 + 2), &cfg_text, font_small, C_FAINT);
        y += hh2 + 6;

        let content_h = (y + app.settings_scroll - top).max(0);
        app.settings_content_h = content_h;
        let max_s = (content_h - view.h).max(0);
        if app.settings_scroll > max_s {
            app.settings_scroll = max_s;
        }
        let _ = RestoreDC(dc, save);
        draw_scrollbar(dc, view, content_h, app.settings_scroll);
        let _ = font_bold;
    }
}

// ── Dropdown overlay ────────────────────────────────────────

fn dropdown_rect(anchor: RectI, w: i32, rows: i32, row_h: i32, screen_w: i32, screen_h: i32) -> RectI {
    let h = rows * row_h + 8;
    let x = anchor.x.min(screen_w - w - 8).max(8);
    let mut y = anchor.bottom() + 4;
    if y + h > screen_h - 34 {
        y = (anchor.y - h - 4).max(8);
    }
    let _ = screen_w;
    RectI::new(x, y, w, h)
}

fn paint_dropdown(
    app: &mut App,
    dc: HDC,
    dd: Dropdown,
    font_body: HFONT,
    font_small: HFONT,
    w: i32,
    h: i32,
    hits: &mut Vec<(RectI, Hit)>,
) {
    unsafe {
        match dd {
            Dropdown::Monitor => {
                let anchor = app.monitor_combo_rect;
                let rows = app.monitors.len() as i32;
                let r = dropdown_rect(anchor, anchor.w.max(272), rows, 42, w, h);
                fill_round(dc, &r, 8, C_PANEL2);
                stroke_round(dc, &r, 8, C_BORDER_HI, 1);
                for i in 0..app.monitors.len() {
                    let row = RectI::new(r.x + 4, r.y + 4 + i as i32 * 42, r.w - 8, 40);
                    let hov = row.contains(app.mouse.0, app.mouse.1);
                    if hov {
                        fill_round(dc, &row, 6, C_PANEL3);
                    }
                    if i == app.cur_mon {
                        fill_round(dc, &RectI::new(row.x, row.y + 8, 3, row.h - 16), 2, C_ACCENT_HI);
                    }
                    let cb = RectI::new(row.x + 12, row.y + 11, 18, 18);
                    let checked = app.is_monitor_selected(i);
                    draw_checkbox(dc, cb, checked, cb.contains(app.mouse.0, app.mouse.1));
                    hits.push((cb, Hit::MonitorCheck(i)));
                    let label = app.monitor_label(i);
                    draw_text(dc, RectI::new(row.x + 40, row.y, row.w - 48, row.h), &label, font_body, C_TEXT, ALIGN_LEFT);
                    let pick = RectI::new(row.x + 34, row.y, row.w - 34, row.h);
                    hits.push((pick, Hit::MonitorPick(i)));
                }
            }
            Dropdown::Sort => {
                let anchor = app.sort_combo_rect;
                let opts = [("none", "sort_none"), ("name", "sort_name"), ("type", "sort_type")];
                let r = dropdown_rect(anchor, anchor.w.max(140), opts.len() as i32, 32, w, h);
                fill_round(dc, &r, 8, C_PANEL2);
                stroke_round(dc, &r, 8, C_BORDER_HI, 1);
                for (i, (val, key)) in opts.iter().enumerate() {
                    let row = RectI::new(r.x + 4, r.y + 4 + i as i32 * 32, r.w - 8, 30);
                    let hov = row.contains(app.mouse.0, app.mouse.1);
                    if hov {
                        fill_round(dc, &row, 6, C_PANEL3);
                    }
                    let active = app.edit_sort_mode == *val;
                    draw_text(dc, RectI::new(row.x + 10, row.y, row.w - 20, row.h), app.tr(key), font_body, if active { C_ACCENT_HI } else { C_TEXT }, ALIGN_LEFT);
                    hits.push((row, Hit::SortPick((*val).to_string())));
                }
            }
            Dropdown::ShapeMode => {
                let anchor = app.shape_combo_rect;
                let all = ShapeMode::all();
                let r = dropdown_rect(anchor, anchor.w.max(170), all.len() as i32, 30, w, h);
                fill_round(dc, &r, 8, C_PANEL2);
                stroke_round(dc, &r, 8, C_BORDER_HI, 1);
                for (i, mode) in all.iter().enumerate() {
                    let row = RectI::new(r.x + 4, r.y + 4 + i as i32 * 30, r.w - 8, 28);
                    let hov = row.contains(app.mouse.0, app.mouse.1);
                    if hov {
                        fill_round(dc, &row, 6, C_PANEL3);
                    }
                    let active = app.edit_shape == *mode;
                    draw_text(dc, RectI::new(row.x + 10, row.y, row.w - 20, row.h), crate::i18n::shape_mode_label(app.lang, mode), font_small, if active { C_ACCENT_HI } else { C_TEXT }, ALIGN_LEFT);
                    hits.push((row, Hit::ShapeModePick(i)));
                }
            }
        }
    }
}

// ── Input handling ──────────────────────────────────────────

fn update_cursor_kind(app: &mut App) {
    if app.slider_drag {
        app.cursor_kind = CursorKind::SizeWE;
        return;
    }
    if app.resize_drag.is_some() || app.zone_drag.is_some() || app.drawing.is_some() {
        if app.resize_drag.is_some() {
            app.cursor_kind = match app.resize_drag.as_ref().map(|d| d.edge) {
                Some(0) | Some(1) => CursorKind::SizeNS,
                Some(2) | Some(3) => CursorKind::SizeWE,
                Some(4) | Some(7) => CursorKind::SizeNESW,
                Some(5) | Some(6) => CursorKind::SizeNWSE,
                _ => CursorKind::Arrow,
            };
        } else {
            app.cursor_kind = CursorKind::Hand;
        }
        return;
    }
    if let Some(h) = &app.ui.hover {
        app.cursor_kind = match h {
            Hit::SpacingSlider => CursorKind::SizeWE,
            _ => CursorKind::Hand,
        };
        return;
    }
    if let Some((dx, dy)) = canvas_to_desktop(app, app.mouse.0, app.mouse.1) {
        if let Some((_, _, edge)) = app.resize_edge_at(dx, dy) {
            app.cursor_kind = match edge {
                0 | 1 => CursorKind::SizeNS,
                2 | 3 => CursorKind::SizeWE,
                4 | 7 => CursorKind::SizeNESW,
                _ => CursorKind::SizeNWSE,
            };
            return;
        }
        if app.zone_at(dx, dy).is_some() {
            app.cursor_kind = CursorKind::Hand;
            return;
        }
    }
    app.cursor_kind = CursorKind::Arrow;
}

pub fn apply_hit(app: &mut App, hit: Hit) {
    match hit {
        Hit::Tab(t) => {
            app.sidebar_tab = t;
            app.invalidate();
        }
        Hit::MonitorCombo => {
            app.dropdown = if app.dropdown == Some(Dropdown::Monitor) { None } else { Some(Dropdown::Monitor) };
            app.invalidate();
        }
        Hit::SortCombo => {
            app.dropdown = if app.dropdown == Some(Dropdown::Sort) { None } else { Some(Dropdown::Sort) };
            app.invalidate();
        }
        Hit::ShapeModeCombo => {
            app.dropdown = if app.dropdown == Some(Dropdown::ShapeMode) { None } else { Some(Dropdown::ShapeMode) };
            app.invalidate();
        }
        Hit::MonitorPick(i) => {
            app.dropdown = None;
            app.switch_to_monitor(i);
            app.invalidate();
        }
        Hit::MonitorCheck(i) => {
            app.toggle_monitor_selected(i);
            app.invalidate();
        }
        Hit::LangPick(i) => {
            if let Some(&lang) = Lang::all().get(i) {
                app.set_lang(lang);
            }
        }
        Hit::Density(p) => app.set_density(p),
        Hit::AddZone => app.add_zone(),
        Hit::DeleteZone => app.delete_selected(),
        Hit::ClearZones => app.clear_zones(),
        Hit::ResetZones => app.reset_zones(),
        Hit::Organize => app.organize_selected(),
        Hit::Undo => app.undo(),
        Hit::Redo => app.redo(),
        Hit::ZoneRow(i) => app.select_zone(i),
        Hit::ChildRow(ci) => app.select_child(ci),
        Hit::DeleteChild(ci) => app.delete_child(ci),
        Hit::AddChild => app.add_child(),
        Hit::BackParent => app.back_to_parent(),
        Hit::Preset(pi) => {
            if let Some((_, types)) = FILE_TYPE_PRESETS.get(pi) {
                let current: Vec<&str> = app.edit_types.split(',').map(|s| s.trim()).filter(|s| !s.is_empty()).collect();
                let active = !types.is_empty() && types.iter().all(|t| current.contains(t));
                if active {
                    app.edit_types.clear();
                } else {
                    app.edit_types = types.join(", ");
                }
                app.apply_editor();
                app.sync_edit_controls();
                app.invalidate();
            }
        }
        Hit::SortPick(v) => {
            app.edit_sort_mode = v;
            app.apply_editor();
            app.dropdown = None;
            app.invalidate();
        }
        Hit::ShapeModePick(i) => {
            if let Some(mode) = ShapeMode::all().get(i) {
                app.edit_shape = mode.clone();
                app.apply_editor();
                app.dropdown = None;
                app.dropdown = None;
                app.invalidate();
            }
        }
        Hit::RefreshPreview => {
            app.refresh_preview();
            app.status = app.tr("refresh_status").to_string();
            app.status_kind = StatusKind::Info;
            app.invalidate();
        }
        Hit::ToggleAutoStart => {
            let v = !app.config.auto_start;
            app.set_auto_start(v);
        }
        Hit::ToggleAutoRestore => {
            let v = !app.config.auto_restore;
            app.set_auto_restore(v);
        }
        Hit::ToggleAutoOrganize => {
            let v = !app.config.auto_organize;
            app.set_auto_organize(v);
        }
        Hit::ToggleMinimizeOnClose => {
            let v = !app.config.minimize_on_close;
            app.set_minimize_on_close(v);
        }
        Hit::MinimizeToTray => app.minimize_to_tray(),
        Hit::ImportZones => app.import_zones(),
        Hit::ExportZones => app.export_zones(),
        Hit::ToggleKeybinds => {
            app.keybinds_enabled = !app.keybinds_enabled;
            app.invalidate();
        }
        Hit::RestoreNow => app.restore_now(),
        Hit::CheckEnabled => {
            app.edit_enabled = !app.edit_enabled;
            app.apply_editor();
            app.invalidate();
        }
        Hit::CheckOther => {
            app.edit_is_other = !app.edit_is_other;
            app.apply_editor();
            app.invalidate();
        }
        Hit::SpacingSlider => {}
    }
}

pub fn on_mouse_move(app: &mut App, lx: i32, ly: i32) {
    app.mouse = (lx, ly);
    if app.slider_drag {
        let r = app.slider_rect;
        let t = ((lx - r.x) as f32 / r.w.max(1) as f32).clamp(0.0, 1.0);
        let pct = 50 + (t * 350.0 / 10.0).round() as i32 * 10;
        app.spacing_pct = pct.clamp(50, 400);
    } else if app.resize_drag.is_some() {
        if let Some((dx, dy)) = canvas_to_desktop(app, lx, ly) {
            let rd = app.resize_drag.as_ref().unwrap().clone();
            let (max_w, max_h) = if let Some(ci) = rd.child_idx {
                app.zones.get(rd.zone_idx).and_then(|p| p.children.get(ci).map(|_| (p.width, p.height))).unwrap_or((app.mon_w, app.mon_h))
            } else {
                (app.mon_w, app.mon_h)
            };
            let max_w = max_w.max(1);
            let max_h = max_h.max(1);
            let min_w = GRID_SNAP.min(max_w);
            let min_h = GRID_SNAP.min(max_h);
            let delta_x = dx - rd.start_dx;
            let delta_y = dy - rd.start_dy;
            let mut nx = rd.orig_x;
            let mut ny = rd.orig_y;
            let mut nw = rd.orig_w;
            let mut nh = rd.orig_h;
            // Dragging an edge past the screen boundary snaps that edge to the boundary
            // instead of letting the frame extend outside the monitor.
            let east = |delta: i32| -> i32 {
                let limit = (max_w - rd.orig_x).clamp(min_w, max_w);
                (rd.orig_w + delta).clamp(min_w, limit)
            };
            let west = |delta: i32| -> (i32, i32) {
                let right = (rd.orig_x + rd.orig_w).clamp(min_w, max_w);
                let nx = (rd.orig_x + delta).clamp(0, (right - min_w).max(0));
                (nx, right - nx)
            };
            let south = |delta: i32| -> i32 {
                let limit = (max_h - rd.orig_y).clamp(min_h, max_h);
                (rd.orig_h + delta).clamp(min_h, limit)
            };
            let north = |delta: i32| -> (i32, i32) {
                let bottom = (rd.orig_y + rd.orig_h).clamp(min_h, max_h);
                let ny = (rd.orig_y + delta).clamp(0, (bottom - min_h).max(0));
                (ny, bottom - ny)
            };
            match rd.edge {
                2 => { nw = east(delta_x); }
                3 => { let (x, w) = west(delta_x); nx = x; nw = w; }
                1 => { nh = south(delta_y); }
                0 => { let (y, h) = north(delta_y); ny = y; nh = h; }
                4 => { nw = east(delta_x); let (y, h) = north(delta_y); ny = y; nh = h; }
                5 => { let (x, w) = west(delta_x); nx = x; nw = w; let (y, h) = north(delta_y); ny = y; nh = h; }
                6 => { nw = east(delta_x); nh = south(delta_y); }
                7 => { let (x, w) = west(delta_x); nx = x; nw = w; nh = south(delta_y); }
                _ => {}
            }
            if rd.zone_idx < app.zones.len() {
                let (mon_w, mon_h) = (app.mon_w, app.mon_h);
                if let Some(ci) = rd.child_idx {
                    let (pw, ph) = {
                        let p = &app.zones[rd.zone_idx];
                        (p.width, p.height)
                    };
                    if let Some(c) = app.zones[rd.zone_idx].children.get_mut(ci) {
                        c.x = nx;
                        c.y = ny;
                        c.width = nw;
                        c.height = nh;
                        App::clamp_child_zone(c, pw, ph);
                        app.edit_x = c.x.to_string();
                        app.edit_y = c.y.to_string();
                        app.edit_w = c.width.to_string();
                        app.edit_h = c.height.to_string();
                    }
                } else {
                    let z = &mut app.zones[rd.zone_idx];
                    z.x = nx;
                    z.y = ny;
                    z.width = nw;
                    z.height = nh;
                    App::clamp_zone_to_bounds(z, mon_w, mon_h);
                    app.edit_x = z.x.to_string();
                    app.edit_y = z.y.to_string();
                    app.edit_w = z.width.to_string();
                    app.edit_h = z.height.to_string();
                }
                app.sync_edit_controls();
            }
        }
    } else if app.zone_drag.is_some() {
        if let Some((dx, dy)) = canvas_to_desktop(app, lx, ly) {
            let zd = app.zone_drag.as_ref().unwrap().clone();
            let nx = zd.orig_x + (dx - zd.start_dx);
            let ny = zd.orig_y + (dy - zd.start_dy);
            if let Some(ci) = zd.child_idx {
                let (pw, ph) = {
                    let p = &app.zones[zd.zone_idx];
                    (p.width, p.height)
                };
                if let Some(c) = app.zones[zd.zone_idx].children.get_mut(ci) {
                    c.x = nx.clamp(0, (pw - c.width).max(0));
                    c.y = ny.clamp(0, (ph - c.height).max(0));
                    app.edit_x = c.x.to_string();
                    app.edit_y = c.y.to_string();
                }
            } else {
                let z = &mut app.zones[zd.zone_idx];
                z.x = nx.clamp(0, (app.mon_w - z.width).max(0));
                z.y = ny.clamp(0, (app.mon_h - z.height).max(0));
                app.edit_x = z.x.to_string();
                app.edit_y = z.y.to_string();
            }
            app.sync_edit_controls();
        }
    } else if app.drawing.is_some() {
        let dp = canvas_to_desktop(app, lx, ly);
        if let (Some(d), Some((dx, dy))) = (app.drawing.as_mut(), dp) {
            d.current = (dx, dy);
        }
    }
    let hover = hit_at(app, lx, ly);
    app.ui.hover = hover;
    update_cursor_kind(app);
    app.invalidate();
}

pub fn on_lbutton_down(app: &mut App, lx: i32, ly: i32) {
    app.mouse = (lx, ly);
    unsafe {
        let _ = SetFocus(app.hwnd);
    }
    if app.dropdown.is_some() {
        if let Some(hit) = hit_at(app, lx, ly) {
            match hit {
                Hit::MonitorPick(_) | Hit::MonitorCheck(_) | Hit::SortPick(_) | Hit::ShapeModePick(_) | Hit::MonitorCombo | Hit::SortCombo | Hit::ShapeModeCombo => {
                    apply_hit(app, hit);
                    return;
                }
                _ => {
                    app.dropdown = None;
                    app.invalidate();
                }
            }
        } else {
            // Click outside: close dropdown, and continue with normal handling below.
            app.dropdown = None;
            app.invalidate();
        }
    }
    if let Some(hit) = hit_at(app, lx, ly) {
        if hit == Hit::SpacingSlider {
            app.slider_drag = true;
            let r = app.slider_rect;
            let t = ((lx - r.x) as f32 / r.w.max(1) as f32).clamp(0.0, 1.0);
            let pct = 50 + (t * 350.0 / 10.0).round() as i32 * 10;
            app.spacing_pct = pct.clamp(50, 400);
            unsafe { SetCapture(app.hwnd); }
            app.invalidate();
            return;
        }
        apply_hit(app, hit);
        return;
    }
    // Canvas interaction
    if !app.canvas_rect.contains(lx, ly) {
        return;
    }
    unsafe {
        let _ = SetFocus(app.hwnd);
    }
    let Some((dx, dy)) = canvas_to_desktop(app, lx, ly) else {
        return;
    };
    if app.resize_edge_at(dx, dy).is_some() {
        let (zi, ci, edge) = app.resize_edge_at(dx, dy).unwrap();
        app.apply_editor();
        app.sel_zone = zi as i32;
        if let Some(c) = ci {
            app.load_child_editor(c);
        } else {
            app.load_editor(zi as i32);
        }
        app.drawing = None;
        app.push_undo();
        let (ox, oy, ow, oh) = if let Some(c) = ci {
            let ch = &app.zones[zi].children[c];
            (ch.x, ch.y, ch.width, ch.height)
        } else {
            let z = &app.zones[zi];
            (z.x, z.y, z.width, z.height)
        };
        app.resize_drag = Some(ResizeDrag {
            zone_idx: zi, child_idx: ci, edge,
            orig_x: ox, orig_y: oy, orig_w: ow, orig_h: oh,
            start_dx: dx, start_dy: dy,
        });
        unsafe { SetCapture(app.hwnd); }
        app.invalidate();
        return;
    }
    if let Some((zi, ci)) = app.zone_at(dx, dy) {
        app.apply_editor();
        app.sel_zone = zi as i32;
        if let Some(c) = ci {
            app.load_child_editor(c);
        } else {
            app.load_editor(zi as i32);
        }
        app.drawing = None;
        app.push_undo();
        let (ox, oy) = if let Some(c) = ci {
            let ch = &app.zones[zi].children[c];
            (ch.x, ch.y)
        } else {
            let z = &app.zones[zi];
            (z.x, z.y)
        };
        app.zone_drag = Some(ZoneDrag {
            zone_idx: zi, child_idx: ci,
            orig_x: ox, orig_y: oy,
            start_dx: dx, start_dy: dy,
        });
        unsafe { SetCapture(app.hwnd); }
        app.invalidate();
        return;
    }
    // empty canvas: drag to create a rectangular zone
    app.apply_editor();
    app.sel_zone = -1;
    app.load_editor(-1);
    app.drawing = Some(Drawing { start: (dx, dy), current: (dx, dy) });
    unsafe { SetCapture(app.hwnd); }
    app.invalidate();
}

pub fn on_lbutton_up(app: &mut App, lx: i32, ly: i32) {
    app.mouse = (lx, ly);
    if app.slider_drag {
        app.slider_drag = false;
        unsafe { let _ = ReleaseCapture(); }
        app.invalidate();
        return;
    }
    let release_pos = canvas_to_desktop(app, lx, ly);
    let snap1 = |v: i32| -> i32 {
        ((v as f32 / GRID_SNAP as f32).round() as i32 * GRID_SNAP).max(0)
    };
    if app.resize_drag.is_some() {
        if let Some(rd) = app.resize_drag.take() {
            let moved = release_pos
                .map(|(dx, dy)| (dx - rd.start_dx).abs() > 2 || (dy - rd.start_dy).abs() > 2)
                .unwrap_or(false);
            if moved && rd.zone_idx < app.zones.len() {
                let e = rd.edge;
                if let Some(ci) = rd.child_idx {
                    let (pw, ph) = {
                        let p = &app.zones[rd.zone_idx];
                        (p.width, p.height)
                    };
                    if let Some(c) = app.zones[rd.zone_idx].children.get_mut(ci) {
                        let (mut l, mut t, mut r, mut b) = (c.x, c.y, c.x + c.width, c.y + c.height);
                        if matches!(e, 3 | 5 | 7) { l = snap1(l); }
                        if matches!(e, 2 | 4 | 6) { r = snap1(r); }
                        if matches!(e, 0 | 4 | 5) { t = snap1(t); }
                        if matches!(e, 1 | 6 | 7) { b = snap1(b); }
                        if r < l + GRID_SNAP { r = l + GRID_SNAP; }
                        if b < t + GRID_SNAP { b = t + GRID_SNAP; }
                        c.x = l;
                        c.y = t;
                        c.width = r - l;
                        c.height = b - t;
                        App::clamp_child_zone(c, pw, ph);
                    }
                } else {
                    let (mon_w, mon_h) = (app.mon_w, app.mon_h);
                    let z = &mut app.zones[rd.zone_idx];
                    let (mut l, mut t, mut r, mut b) = (z.x, z.y, z.x + z.width, z.y + z.height);
                    if matches!(e, 3 | 5 | 7) { l = snap1(l); }
                    if matches!(e, 2 | 4 | 6) { r = snap1(r); }
                    if matches!(e, 0 | 4 | 5) { t = snap1(t); }
                    if matches!(e, 1 | 6 | 7) { b = snap1(b); }
                    if r < l + GRID_SNAP { r = l + GRID_SNAP; }
                    if b < t + GRID_SNAP { b = t + GRID_SNAP; }
                    z.x = l;
                    z.y = t;
                    z.width = r - l;
                    z.height = b - t;
                    App::clamp_zone_to_bounds(z, mon_w, mon_h);
                }
                app.load_editor(app.sel_zone);
            }
            unsafe { let _ = ReleaseCapture(); }
            if moved { app.touch(); }
            app.invalidate();
        }
        return;
    }
    if app.zone_drag.is_some() {
        if let Some(zd) = app.zone_drag.take() {
            let moved = release_pos
                .map(|(dx, dy)| (dx - zd.start_dx).abs() > 2 || (dy - zd.start_dy).abs() > 2)
                .unwrap_or(false);
            if moved && zd.zone_idx < app.zones.len() {
                let (mon_w, mon_h) = (app.mon_w, app.mon_h);
                if let Some(ci) = zd.child_idx {
                    let (pw, ph) = {
                        let p = &app.zones[zd.zone_idx];
                        (p.width, p.height)
                    };
                    if let Some(c) = app.zones[zd.zone_idx].children.get_mut(ci) {
                        let (sx, sy) = App::snap_to_grid(c.x, c.y);
                        c.x = sx;
                        c.y = sy;
                        App::clamp_child_zone(c, pw, ph);
                    }
                } else {
                    let z = &mut app.zones[zd.zone_idx];
                    let (sx, sy) = App::snap_to_grid(z.x, z.y);
                    z.x = sx;
                    z.y = sy;
                    App::clamp_zone_to_bounds(z, mon_w, mon_h);
                }
                app.load_editor(app.sel_zone);
            }
            unsafe { let _ = ReleaseCapture(); }
            if moved { app.touch(); }
            app.invalidate();
        }
        return;
    }
    if let Some(d) = app.drawing.clone() {
        app.drawing = None;
        unsafe { let _ = ReleaseCapture(); }
        let start_c = desktop_to_canvas(app, d.start.0, d.start.1);
        let end_c = desktop_to_canvas(app, d.current.0, d.current.1);
        let moved = (start_c.0 - end_c.0).abs() + (start_c.1 - end_c.1).abs();
        if moved < 10 {
            // treated as a plain click on empty canvas: keep deselected
            app.invalidate();
            return;
        }
        let min_d = (d.start.0.min(d.current.0), d.start.1.min(d.current.1));
        let max_d = (d.start.0.max(d.current.0), d.start.1.max(d.current.1));
        let (sx, sy) = App::snap_to_grid(min_d.0, min_d.1);
        let (ex, ey) = App::snap_to_grid(max_d.0, max_d.1);
        let w = (ex - sx).max(GRID_SNAP);
        let h = (ey - sy).max(GRID_SNAP);
        let name = app.trf1("zone_default", app.zones.len() + 1);
        let mut z = crate::config::Zone {
            name,
            x: sx, y: sy, width: w, height: h,
            file_types: vec![],
            icon_spacing_x: 80, icon_spacing_y: 80,
            enabled: true,
            sort_mode: "none".into(),
            is_other: false,
            children: vec![],
            shape: ShapeMode::Rectangle,
            shape_text: String::new(),
        };
        App::clamp_zone_to_bounds(&mut z, app.mon_w, app.mon_h);
        app.push_undo();
        app.zones.push(z);
        app.sel_zone = app.zones.len() as i32 - 1;
        app.scroll_selected_into_view = true;
        app.layout_scroll = 0;
        app.load_editor(app.sel_zone);
        app.touch();
        app.invalidate();
    }
}

pub fn on_rbutton_down(app: &mut App, lx: i32, ly: i32) {
    app.mouse = (lx, ly);
    if app.dropdown.is_some() {
        app.dropdown = None;
        app.invalidate();
    }
}

pub fn on_wheel(app: &mut App, delta: i32, lx: i32, ly: i32) {
    if !app.sidebar_rect.contains(lx, ly) {
        return;
    }
    let step = if delta > 0 { -48 } else { 48 };
    match app.sidebar_tab {
        SidebarTab::Layout => {
            if app.zone_list_view_rect.contains(lx, ly) {
                let total = app.zones.len() as i32 * 30;
                let max_s = (total - app.zone_list_view_rect.h).max(0);
                app.zone_list_scroll = (app.zone_list_scroll + step).clamp(0, max_s);
            } else if app.props_view_rect.contains(lx, ly) {
                let max_s = (app.props_content_h - app.props_view_rect.h).max(0);
                app.layout_scroll = (app.layout_scroll + step).clamp(0, max_s);
            }
        }
        SidebarTab::Preview => {
            if app.preview_view_rect.contains(lx, ly) || app.sidebar_rect.contains(lx, ly) {
                let max_s = (app.preview_content_h - app.preview_view_rect.h).max(0);
                app.preview_scroll = (app.preview_scroll + step).clamp(0, max_s);
            }
        }
        SidebarTab::Settings => {
            let max_s = (app.settings_content_h - app.settings_view_rect.h).max(0);
            app.settings_scroll = (app.settings_scroll + step).clamp(0, max_s);
        }
    }
    app.invalidate();
}

pub fn on_key(app: &mut App, vk: u32) -> bool {
    if !app.keybinds_enabled {
        return false;
    }
    let ctrl = unsafe { (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 };
    let shift = unsafe { (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 };
    let alt = unsafe { (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0 };
    if ctrl && alt && vk == 0x4F { // Ctrl+Alt+O → minimize to tray
        app.minimize_to_tray();
        return true;
    }
    if ctrl && vk == 0x5A { // Z
        if shift { app.redo(); } else { app.undo(); }
        return true;
    }
    if ctrl && vk == 0x59 { // Y
        app.redo();
        return true;
    }
    match vk {
        0x2E => { app.delete_selected(); true } // Delete
        0x25 => { app.nudge_zone(-GRID_SNAP, 0); true } // Left
        0x26 => { app.nudge_zone(0, -GRID_SNAP); true } // Up
        0x27 => { app.nudge_zone(GRID_SNAP, 0); true } // Right
        0x28 => { app.nudge_zone(0, GRID_SNAP); true } // Down
        0x74 => { // F5
            app.refresh_preview();
            app.status = app.tr("refresh_status").to_string();
            app.status_kind = StatusKind::Info;
            app.invalidate();
            true
        }
        0x71 => { // F2
            app.organize_selected();
            true
        }
        _ => false,
    }
}

pub fn on_edit_en_change(app: &mut App, control: HWND) {
    if app.syncing_edits {
        return;
    }
    let Some(ctl) = app.edit_controls.iter().find(|c| c.hwnd == control) else { return };
    let field = ctl.field;
    let mut buf = vec![0u16; 2048];
    let n = unsafe { GetWindowTextW(control, &mut buf) };
    if n < 0 {
        return;
    }
    let text = String::from_utf16_lossy(&buf[..n as usize]);
    app.on_edit_changed(field, text);
    app.invalidate();
}

pub fn apply_edit_font(app: &App) {
    unsafe {
        for ctl in &app.edit_controls {
            SendMessageW(ctl.hwnd, WM_SETFONT, WPARAM(app.gfx.font_edit.0 as usize), LPARAM(1));
        }
    }
}
