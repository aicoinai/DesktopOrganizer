#![windows_subsystem = "windows"]

mod app;
mod autostart;
mod config;
mod desktop;
mod filedlg;
mod i18n;
mod icons;
mod monitor;
mod shapes;
mod shortcut;
mod thumbs;
mod ui;
mod watcher;

use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};

use windows::core::*;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateMutexW, GetCurrentProcess, SetProcessWorkingSetSize};
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::VK_ESCAPE;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;

use app::{App, CursorKind, StatusKind, TIMER_AUTO_ORG, TIMER_RESTORE, TIMER_SAVE};

const CLASS_NAME: PCWSTR = w!("DesktopOrganizerNativeWindow");
const APP_TITLE: PCWSTR = w!("Desktop Organizer");

const WM_APP_BASE: u32 = 0x8000;
const WM_TRAY: u32 = WM_APP_BASE + 1;
const WM_APP_SHOW: u32 = WM_APP_BASE + 2;
const WM_APP_REFRESH: u32 = WM_APP_BASE + 3;

const TIMER_TRIM: usize = 3;

const ID_TRAY_OPEN: u32 = 1;
const ID_TRAY_RESTORE: u32 = 2;
const ID_TRAY_EXIT: u32 = 3;
const ID_TRAY_ORGANIZE: u32 = 4;
const ID_TRAY_TOGGLE_MINIMIZE: u32 = 5;
const ID_TRAY_TOGGLE_AUTO: u32 = 6;

static BACKGROUND_MODE: AtomicBool = AtomicBool::new(false);
static FORCE_EXIT: AtomicBool = AtomicBool::new(false);
static TASKBAR_CREATED_MSG: AtomicU32 = AtomicU32::new(0);
static APP_ICON: AtomicIsize = AtomicIsize::new(0);
static TRAY_ADDED: AtomicBool = AtomicBool::new(false);

const MIN_W: f32 = 1300.0;
const MIN_H: f32 = 700.0;
const DEFAULT_W: f32 = 1360.0;
const DEFAULT_H: f32 = 880.0;

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn lparam_xy(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xFFFF) as u16 as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
    (x, y)
}

unsafe fn app_from_hwnd(hwnd: HWND) -> Option<&'static mut App> {
    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
    if ptr.is_null() {
        None
    } else {
        Some(&mut *ptr)
    }
}

unsafe fn app_icon() -> HICON {
    let v = APP_ICON.load(Ordering::Relaxed);
    if v != 0 {
        return HICON(v as *mut std::ffi::c_void);
    }
    let icon = create_app_icon().unwrap_or_default();
    APP_ICON.store(icon.0 as isize, Ordering::Relaxed);
    icon
}

unsafe fn create_app_icon() -> Option<HICON> {
    let size = 32i32;
    let header = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: size,
        biHeight: -size,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    let bmi = BITMAPINFO { bmiHeader: header, ..Default::default() };
    let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
    let color = CreateDIBSection(HDC::default(), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
    if bits.is_null() {
        return None;
    }
    let px = std::slice::from_raw_parts_mut(bits as *mut u8, (size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            // rounded corners
            let cxn = if x < 6 { 5 - x } else if x > 25 { x - 26 } else { 0 };
            let cyn = if y < 6 { 5 - y } else if y > 25 { y - 26 } else { 0 };
            if cxn > 0 && cyn > 0 && cxn * cxn + cyn * cyn > 36 {
                continue;
            }
            let white = ((9..=15).contains(&x) || (17..=23).contains(&x))
                && ((9..=15).contains(&y) || (17..=23).contains(&y));
            let (r, g, b) = if white { (255u8, 255u8, 255u8) } else { (59u8, 130u8, 246u8) };
            let i = ((y * size + x) * 4) as usize;
            px[i] = b;
            px[i + 1] = g;
            px[i + 2] = r;
            px[i + 3] = 255;
        }
    }
    let mask = CreateBitmap(size, size, 1, 1, None);
    let info = ICONINFO {
        fIcon: BOOL(1),
        xHotspot: 0,
        yHotspot: 0,
        hbmMask: mask,
        hbmColor: color,
    };
    let icon = CreateIconIndirect(&info).ok();
    let _ = DeleteObject(HGDIOBJ(mask.0));
    let _ = DeleteObject(HGDIOBJ(color.0));
    icon
}

// ── Tray icon ───────────────────────────────────────────────

unsafe fn tray_data(hwnd: HWND, tip: &str) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW::default();
    nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
    nid.hWnd = hwnd;
    nid.uID = 1;
    nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    nid.uCallbackMessage = WM_TRAY;
    nid.hIcon = app_icon();
    for (i, ch) in tip.encode_utf16().take(127).enumerate() {
        nid.szTip[i] = ch;
    }
    nid
}

unsafe fn add_tray(hwnd: HWND) {
    let nid = tray_data(hwnd, "Desktop Organizer");
    let ok = Shell_NotifyIconW(NIM_ADD, &nid);
    if ok.as_bool() {
        TRAY_ADDED.store(true, Ordering::Relaxed);
    }
}

unsafe fn remove_tray(hwnd: HWND) {
    if TRAY_ADDED.swap(false, Ordering::Relaxed) {
        let mut nid = NOTIFYICONDATAW::default();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = 1;
        let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
    }
}

unsafe fn restore_window(hwnd: HWND) {
    let _ = ShowWindow(hwnd, SW_SHOW);
    let _ = ShowWindow(hwnd, SW_RESTORE);
    let _ = SetForegroundWindow(hwnd);
    let _ = InvalidateRect(hwnd, None, false);
}

fn trim_working_set() {
    unsafe {
        let _ = SetProcessWorkingSetSize(GetCurrentProcess(), usize::MAX, usize::MAX);
    }
}

unsafe fn minimize_to_tray(hwnd: HWND) {
    // Hide the window entirely: a hidden window has no taskbar button, so it
    // cannot linger in the taskbar after minimizing to tray.
    if let Some(app) = app_from_hwnd(hwnd) {
        app.minimize_to_tray();
    } else {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
    trim_working_set();
}

unsafe fn append_menu_item(menu: HMENU, flags: MENU_ITEM_FLAGS, id: u32, text: &str) {
    let w = wide(text);
    let _ = AppendMenuW(menu, flags, id as usize, PCWSTR(w.as_ptr()));
}

unsafe fn show_tray_menu(hwnd: HWND, app: &App) {
    let Ok(menu) = CreatePopupMenu() else { return };
    append_menu_item(menu, MF_STRING, ID_TRAY_OPEN, app.tr("tray_open"));
    append_menu_item(menu, MF_STRING, ID_TRAY_ORGANIZE, app.tr("tray_organize_now"));
    append_menu_item(menu, MF_STRING, ID_TRAY_RESTORE, app.tr("tray_restore"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    let close_flags = if app.config.minimize_on_close { MF_STRING | MF_CHECKED } else { MF_STRING };
    append_menu_item(menu, close_flags, ID_TRAY_TOGGLE_MINIMIZE, app.tr("close_to_tray_label"));
    let auto_flags = if app.config.auto_organize { MF_STRING | MF_CHECKED } else { MF_STRING };
    append_menu_item(menu, auto_flags, ID_TRAY_TOGGLE_AUTO, app.tr("auto_organize_label"));
    let _ = AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null());
    append_menu_item(menu, MF_STRING, ID_TRAY_EXIT, app.tr("tray_exit"));
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let _ = TrackPopupMenu(menu, TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, None);
    let _ = DestroyMenu(menu);
    let _ = PostMessageW(hwnd, 0, WPARAM(0), LPARAM(0));
}

/// Right-click context menu for a zone/child row in the sidebar list.
unsafe fn show_list_context_menu(hwnd: HWND, app: &mut App, is_child: bool) {
    let Ok(menu) = CreatePopupMenu() else { return };
    let label = if is_child { app.tr("del_child_btn") } else { app.tr("del_btn") };
    append_menu_item(menu, MF_STRING, 1, label);
    let mut pt = POINT::default();
    let _ = GetCursorPos(&mut pt);
    let _ = SetForegroundWindow(hwnd);
    let cmd = TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, None);
    let _ = DestroyMenu(menu);
    let _ = PostMessageW(hwnd, 0, WPARAM(0), LPARAM(0));
    if cmd.0 == 1 {
        app.delete_selected();
        app.invalidate();
    }
}

// ── Cursor ──────────────────────────────────────────────────

unsafe fn apply_cursor(kind: CursorKind) {
    let id = match kind {
        CursorKind::Arrow => IDC_ARROW,
        CursorKind::Hand => IDC_HAND,
        CursorKind::SizeWE => IDC_SIZEWE,
        CursorKind::SizeNS => IDC_SIZENS,
        CursorKind::SizeNWSE => IDC_SIZENWSE,
        CursorKind::SizeNESW => IDC_SIZENESW,
    };
    if let Ok(c) = LoadCursorW(None, id) {
        SetCursor(c);
    }
}

// ── Window procedure ────────────────────────────────────────

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    let taskbar_msg = TASKBAR_CREATED_MSG.load(Ordering::Relaxed);
    if msg == taskbar_msg && taskbar_msg != 0 {
        add_tray(hwnd);
        return LRESULT(0);
    }
    match msg {
        WM_CREATE => {
            let background = BACKGROUND_MODE.load(Ordering::Relaxed);
            let mut app = Box::new(App::new(hwnd, background));
            app.create_edit_controls();
            let ptr = Box::into_raw(app);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, ptr as isize);
            // dark title bar on Windows 11
            let dark: i32 = 1;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_USE_IMMERSIVE_DARK_MODE,
                &dark as *const i32 as *const std::ffi::c_void,
                std::mem::size_of::<i32>() as u32,
            );
            LRESULT(0)
        }
        WM_PAINT => {
            if let Some(app) = app_from_hwnd(hwnd) {
                ui::paint(app, hwnd);
                LRESULT(0)
            } else {
                DefWindowProcW(hwnd, msg, wparam, lparam)
            }
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_SYSCOMMAND => {
            let cmd = (wparam.0 & 0xFFF0) as u32;
            if cmd == SC_MINIMIZE {
                minimize_to_tray(hwnd);
                return LRESULT(0);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_SIZE => {
            if wparam.0 == SIZE_MINIMIZED as usize {
                minimize_to_tray(hwnd);
                return LRESULT(0);
            }
            if let Some(app) = app_from_hwnd(hwnd) {
                app.invalidate();
            }
            LRESULT(0)
        }
        WM_GETMINMAXINFO => {
            let mmi = &mut *(lparam.0 as *mut MINMAXINFO);
            let scale = app_from_hwnd(hwnd)
                .map(|a| a.ui_scale)
                .unwrap_or_else(|| {
                    let dpi = GetDpiForWindow(hwnd);
                    if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 }
                });
            mmi.ptMinTrackSize.x = (MIN_W * scale).round() as i32;
            mmi.ptMinTrackSize.y = (MIN_H * scale).round() as i32;
            LRESULT(0)
        }
        WM_DPICHANGED => {
            if let Some(app) = app_from_hwnd(hwnd) {
                let dpi = ((wparam.0 >> 16) & 0xFFFF) as u32;
                let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
                app.ui_scale = scale;
                app.gfx.recreate_fonts(scale, app.lang);
                ui::apply_edit_font(app);
                app.last_edit_rects.clear();
                let suggested = &*(lparam.0 as *const RECT);
                let _ = SetWindowPos(
                    hwnd,
                    HWND::default(),
                    suggested.left,
                    suggested.top,
                    suggested.right - suggested.left,
                    suggested.bottom - suggested.top,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                app.invalidate();
            }
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            if let Some(app) = app_from_hwnd(hwnd) {
                let hdc = HDC(wparam.0 as *mut std::ffi::c_void);
                SetTextColor(hdc, COLORREF(0x00F2ECE9)); // C_TEXT (233,236,242)
                SetBkColor(hdc, COLORREF(0x002C2420)); // edit field background (32,36,44)
                SetBkMode(hdc, OPAQUE);
                return LRESULT(app.gfx.edit_brush.0 as isize);
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_COMMAND => {
            if let Some(app) = app_from_hwnd(hwnd) {
                let code = ((wparam.0 >> 16) & 0xFFFF) as u32;
                if lparam.0 != 0 {
                    if code == EN_CHANGE {
                        ui::on_edit_en_change(app, HWND(lparam.0 as *mut std::ffi::c_void));
                    }
                } else {
                    match (wparam.0 & 0xFFFF) as u32 {
                        ID_TRAY_OPEN => restore_window(hwnd),
                        ID_TRAY_ORGANIZE => {
                            app.organize_selected();
                            app.invalidate();
                        }
                        ID_TRAY_RESTORE => {
                            app.restore_now();
                            app.invalidate();
                        }
                        ID_TRAY_TOGGLE_MINIMIZE => {
                            let v = !app.config.minimize_on_close;
                            app.set_minimize_on_close(v);
                        }
                        ID_TRAY_TOGGLE_AUTO => {
                            let v = !app.config.auto_organize;
                            app.set_auto_organize(v);
                        }
                        ID_TRAY_EXIT => {
                            FORCE_EXIT.store(true, Ordering::Relaxed);
                            let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                        }
                        _ => {}
                    }
                }
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if let Some(app) = app_from_hwnd(hwnd) {
                let id = wparam.0;
                if id == TIMER_SAVE {
                    if app.config_dirty {
                        app.save_now();
                        app.invalidate();
                    }
                } else if id == TIMER_RESTORE {
                    app.tick_restore();
                    app.invalidate();
                } else if id == TIMER_AUTO_ORG {
                    let _ = KillTimer(hwnd, TIMER_AUTO_ORG);
                    if app.config.auto_organize {
                        if app.sel_mons.is_empty() {
                            let msg = app.tr("no_monitor_selected").to_string();
                            app.set_status(&msg, StatusKind::Error);
                        } else {
                            app.organize_selected();
                            if app.status_kind == StatusKind::Success {
                                let msg = app.tr("tray_auto_organized").to_string();
                                app.set_status(&msg, StatusKind::Success);
                            }
                        }
                        app.invalidate();
                    }
                } else if id == TIMER_TRIM {
                    let _ = KillTimer(hwnd, TIMER_TRIM);
                    trim_working_set();
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            if let Some(app) = app_from_hwnd(hwnd) {
                let (px, py) = lparam_xy(lparam);
                let s = app.ui_scale;
                let lx = (px as f32 / s).round() as i32;
                let ly = (py as f32 / s).round() as i32;
                ui::on_mouse_move(app, lx, ly);
                apply_cursor(app.cursor_kind);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            if let Some(app) = app_from_hwnd(hwnd) {
                let (px, py) = lparam_xy(lparam);
                let s = app.ui_scale;
                let lx = (px as f32 / s).round() as i32;
                let ly = (py as f32 / s).round() as i32;
                ui::on_lbutton_down(app, lx, ly);
                apply_cursor(app.cursor_kind);
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            if let Some(app) = app_from_hwnd(hwnd) {
                let (px, py) = lparam_xy(lparam);
                let s = app.ui_scale;
                let lx = (px as f32 / s).round() as i32;
                let ly = (py as f32 / s).round() as i32;
                ui::on_lbutton_up(app, lx, ly);
                apply_cursor(app.cursor_kind);
            }
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            if let Some(app) = app_from_hwnd(hwnd) {
                let (px, py) = lparam_xy(lparam);
                let s = app.ui_scale;
                let lx = (px as f32 / s).round() as i32;
                let ly = (py as f32 / s).round() as i32;
                if app.dropdown.is_some() || app.drawing.is_some() {
                    ui::on_rbutton_down(app, lx, ly);
                } else if let Some(hit) = ui::hit_at(app, lx, ly) {
                    match hit {
                        app::Hit::ZoneRow(i) => {
                            app.select_zone(i);
                            show_list_context_menu(hwnd, app, false);
                        }
                        app::Hit::ChildRow(ci) => {
                            app.select_child(ci);
                            show_list_context_menu(hwnd, app, true);
                        }
                        _ => ui::on_rbutton_down(app, lx, ly),
                    }
                } else {
                    ui::on_rbutton_down(app, lx, ly);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            if let Some(app) = app_from_hwnd(hwnd) {
                let delta = ((wparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
                let (mut px, mut py) = lparam_xy(lparam);
                let mut pt = POINT { x: px, y: py };
                let _ = ScreenToClient(hwnd, &mut pt);
                px = pt.x;
                py = pt.y;
                let s = app.ui_scale;
                let lx = (px as f32 / s).round() as i32;
                let ly = (py as f32 / s).round() as i32;
                ui::on_wheel(app, delta, lx, ly);
            }
            LRESULT(0)
        }
        WM_SETCURSOR => {
            if (lparam.0 & 0xFFFF) as u32 == HTCLIENT {
                if let Some(app) = app_from_hwnd(hwnd) {
                    apply_cursor(app.cursor_kind);
                    return LRESULT(1);
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_KEYDOWN => {
            if let Some(app) = app_from_hwnd(hwnd) {
                let vk = wparam.0 as u32;
                if vk == VK_ESCAPE.0 as u32 && app.dropdown.is_some() {
                    app.dropdown = None;
                    app.invalidate();
                    return LRESULT(0);
                }
                if ui::on_key(app, vk) {
                    return LRESULT(0);
                }
            }
            DefWindowProcW(hwnd, msg, wparam, lparam)
        }
        WM_TRAY => {
            let ev = (lparam.0 as u32) & 0xFFFF;
            if ev == WM_LBUTTONUP || ev == WM_LBUTTONDBLCLK {
                restore_window(hwnd);
            } else if ev == WM_RBUTTONUP {
                if let Some(app) = app_from_hwnd(hwnd) {
                    show_tray_menu(hwnd, app);
                }
            }
            LRESULT(0)
        }
        WM_APP_SHOW => {
            restore_window(hwnd);
            let _ = PostMessageW(hwnd, WM_APP_REFRESH, WPARAM(0), LPARAM(0));
            LRESULT(0)
        }
        WM_APP_REFRESH => {
            if let Some(app) = app_from_hwnd(hwnd) {
                app.invalidate();
            }
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            if let Some(app) = app_from_hwnd(hwnd) {
                app.on_display_change();
                app.invalidate();
            }
            LRESULT(0)
        }
        watcher::WM_APP_DESKTOP_CHANGED => {
            if let Some(app) = app_from_hwnd(hwnd) {
                if app.config.auto_organize {
                    // Debounce bursts of filesystem events.
                    SetTimer(hwnd, TIMER_AUTO_ORG, 800, None);
                }
            }
            LRESULT(0)
        }
        watcher::WM_APP_WATCH_FAILED => {
            if let Some(app) = app_from_hwnd(hwnd) {
                let msg = app.trf1("tray_watch_failed", "desktop");
                app.set_status(&msg, StatusKind::Error);
            }
            LRESULT(0)
        }
        WM_QUERYENDSESSION => {
            FORCE_EXIT.store(true, Ordering::Relaxed);
            LRESULT(1)
        }
        WM_CLOSE => {
            if let Some(app) = app_from_hwnd(hwnd) {
                app.apply_editor();
                app.sync_current_profile();
                app.save_now();
                if app.config.minimize_on_close && !FORCE_EXIT.load(Ordering::Relaxed) {
                    app.minimize_to_tray();
                    return LRESULT(0);
                }
            }
            remove_tray(hwnd);
            let _ = DestroyWindow(hwnd);
            LRESULT(0)
        }
        WM_ENDSESSION => {
            FORCE_EXIT.store(true, Ordering::Relaxed);
            if wparam.0 != 0 {
                if let Some(app) = app_from_hwnd(hwnd) {
                    app.apply_editor();
                    app.sync_current_profile();
                    app.flush_if_dirty();
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            remove_tray(hwnd);
            let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut App;
            if !ptr.is_null() {
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(ptr));
            }
            PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

// ── Entry point ─────────────────────────────────────────────

fn main() -> std::result::Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().collect();
    // Helper modes: run icon extraction or a native file dialog in a detached process.
    if let Some(code) = thumbs::run_cli(&args) {
        std::process::exit(code);
    }
    if let Some(code) = filedlg::run_cli(&args) {
        std::process::exit(code);
    }
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let background = args.iter().any(|a| a == "--background");
    BACKGROUND_MODE.store(background, Ordering::Relaxed);

    // single instance: bring the existing window forward instead of starting twice
    let _mutex = unsafe {
        let m = CreateMutexW(None, false, w!("DesktopOrganizerSingleInstance"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            if let Ok(existing) = FindWindowW(CLASS_NAME, PCWSTR::null()) {
                let _ = PostMessageW(existing, WM_APP_SHOW, WPARAM(0), LPARAM(0));
            }
            return Ok(());
        }
        m
    };

    unsafe {
        TASKBAR_CREATED_MSG.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::Relaxed);

        let hmodule = GetModuleHandleW(None)?;
        let hinstance = HINSTANCE(hmodule.0);
        let icon = create_app_icon().unwrap_or_default();
        if !icon.is_invalid() {
            APP_ICON.store(icon.0 as isize, Ordering::Relaxed);
        }
        let bg_brush = CreateSolidBrush(COLORREF(0x001A1513)); // C_BG (19,21,26)
        let cursor = LoadCursorW(None, IDC_ARROW)?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: WNDCLASS_STYLES(CS_HREDRAW.0 | CS_VREDRAW.0 | CS_DBLCLKS.0),
            lpfnWndProc: Some(wndproc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: app_icon(),
            hCursor: cursor,
            hbrBackground: bg_brush,
            lpszMenuName: PCWSTR::null(),
            lpszClassName: CLASS_NAME,
            hIconSm: app_icon(),
        };
        let atom = RegisterClassExW(&wc);
        if atom == 0 {
            return Err("RegisterClassExW failed".into());
        }

        let dpi = GetDpiForSystem();
        let scale = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let win_w = (DEFAULT_W * scale).round() as i32;
        let win_h = (DEFAULT_H * scale).round() as i32;
        let screen_w = GetSystemMetrics(SM_CXSCREEN);
        let screen_h = GetSystemMetrics(SM_CYSCREEN);
        let x = ((screen_w - win_w) / 2).max(0);
        let y = ((screen_h - win_h) / 2).max(0);

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(WS_EX_APPWINDOW.0 | WS_EX_CONTROLPARENT.0),
            CLASS_NAME,
            APP_TITLE,
            WINDOW_STYLE(WS_OVERLAPPEDWINDOW.0 | WS_CLIPCHILDREN.0),
            x,
            y,
            win_w,
            win_h,
            HWND::default(),
            HMENU::default(),
            hinstance,
            None,
        )?;

        add_tray(hwnd);
        watcher::start(hwnd);
        // Trim the idle working set shortly after startup (keeps idle footprint tiny).
        SetTimer(hwnd, TIMER_TRIM, 1500, None);

        if !background {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = InvalidateRect(hwnd, None, false);
            let _ = UpdateWindow(hwnd);
            let _ = SetForegroundWindow(hwnd);
            // Guarantee at least one paint after the message loop starts, so hit-testing
            // data is populated before the first user interaction.
            let _ = PostMessageW(hwnd, WM_APP_REFRESH, WPARAM(0), LPARAM(0));
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, HWND::default(), 0, 0).0 > 0 {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        let _ = DeleteObject(HGDIOBJ(bg_brush.0));
    }
    Ok(())
}
