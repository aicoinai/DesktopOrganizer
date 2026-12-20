//! Preview thumbnail extraction.
//!
//! Icons/thumbnails for every file type are fetched in a short-lived helper process
//! (`--extract-icons <tasks.json> <result.bin>`). Windows shell icon/thumbnail handlers
//! and third-party shell extensions allocate a lot of memory, so keeping them out of the
//! long-running UI process preserves the tiny native footprint.

use std::ffi::c_void;
use std::path::Path;

use serde::{Deserialize, Serialize};
use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;
use windows::Win32::System::Com::{CoInitializeEx, IBindCtx, COINIT_APARTMENTTHREADED};
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::DestroyIcon;

use crate::icons;

pub const THUMB_SIZE: u32 = 32;
const RGBA_LEN: usize = (THUMB_SIZE * THUMB_SIZE * 4) as usize;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct IconTask {
    pub path: Option<String>,
    pub name: String,
    pub category: String,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Helper-process entry point.
pub fn run_cli(args: &[String]) -> Option<i32> {
    if args.get(1).map(|s| s.as_str()) != Some("--extract-icons") {
        return None;
    }
    let in_path = args.get(2)?;
    let out_path = args.get(3)?;
    let tasks: Vec<IconTask> = std::fs::read_to_string(in_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    let results = unsafe { extract_batch(&tasks) };
    let mut buf = Vec::with_capacity(tasks.len() * (1 + RGBA_LEN));
    for r in results {
        match r {
            Some(rgba) if rgba.len() == RGBA_LEN => {
                buf.push(1u8);
                buf.extend_from_slice(&rgba);
            }
            _ => buf.push(0u8),
        }
    }
    let _ = std::fs::write(out_path, buf);
    Some(0)
}

/// Called by the main UI process: runs the helper and returns one optional 32x32 RGBA
/// buffer per task.
pub fn request_thumbnails(tasks: &[IconTask]) -> Vec<Option<Vec<u8>>> {
    let n = tasks.len();
    let mut out: Vec<Option<Vec<u8>>> = vec![None; n];
    if tasks.is_empty() {
        return out;
    }
    let Ok(exe) = std::env::current_exe() else { return out };
    let Ok(json) = serde_json::to_string(tasks) else { return out };
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let tmp = std::env::temp_dir();
    let pid = std::process::id();
    let in_path = tmp.join(format!("DO_icons_{}_{}.json", pid, stamp));
    let out_path = tmp.join(format!("DO_icons_{}_{}.bin", pid, stamp));
    if std::fs::write(&in_path, json).is_err() {
        return out;
    }
    let _ = std::process::Command::new(exe)
        .arg("--extract-icons")
        .arg(&in_path)
        .arg(&out_path)
        .status();
    if let Ok(data) = std::fs::read(&out_path) {
        let stride = 1 + RGBA_LEN;
        let mut off = 0usize;
        for slot in out.iter_mut().take(n) {
            if off + stride > data.len() {
                break;
            }
            if data[off] == 1 {
                slot.replace(data[off + 1..off + stride].to_vec());
            }
            off += stride;
        }
    }
    let _ = std::fs::remove_file(&in_path);
    let _ = std::fs::remove_file(&out_path);
    out
}

unsafe fn extract_batch(tasks: &[IconTask]) -> Vec<Option<Vec<u8>>> {
    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    tasks.iter().map(|t| extract_task(t)).collect()
}

fn is_local_path(path: &str) -> bool {
    !(path.starts_with("\\\\") || path.starts_with("//") || path.contains("://"))
}

fn is_pe_icon(path: &str) -> bool {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    matches!(ext.as_str(), "exe" | "dll" | "ico" | "com" | "cpl" | "scr" | "msc")
}

fn is_image(path: &str) -> bool {
    let ext = Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "bmp" | "gif" | "webp" | "tif" | "tiff" | "ico")
}

unsafe fn extract_task(task: &IconTask) -> Option<Vec<u8>> {
    if let Some(ref path) = task.path {
        if is_local_path(path) && Path::new(path).exists() {
            // 1) PE resources: fast, exact, no shell involvement.
            if is_pe_icon(path) {
                if let Some((w, h, rgba)) = icons::extract_icon_rgba(path) {
                    if w == THUMB_SIZE && h == THUMB_SIZE {
                        return Some(rgba);
                    }
                }
            }
            // 2) Images: try a real Shell thumbnail first.
            if is_image(path) && !Path::new(path).is_dir() {
                if let Some(rgba) = shell_image_rgba(path) {
                    return Some(rgba);
                }
            }
            // 3) Folders / documents / archives / shortcuts: Shell file-type icon.
            if let Some(rgba) = sh_file_icon_rgba(path) {
                return Some(rgba);
            }
            // 4) Last Shell attempt: image factory (may provide a thumbnail/icon).
            if let Some(rgba) = shell_image_rgba(path) {
                return Some(rgba);
            }
        }
    }
    // 5) Deterministic fallback based on icon name/category, so no category is left blank.
    fallback_icon(task)
}

unsafe fn shell_image_rgba(path: &str) -> Option<Vec<u8>> {
    let w = wide(path);
    let factory: IShellItemImageFactory =
        SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None::<&IBindCtx>).ok()?;
    let hbmp = factory
        .GetImage(SIZE { cx: THUMB_SIZE as i32, cy: THUMB_SIZE as i32 }, SIIGBF(0))
        .ok()?;
    let rgba = hbmp_to_rgba(hbmp);
    let _ = DeleteObject(HGDIOBJ(hbmp.0));
    rgba
}

unsafe fn hbmp_to_rgba(hbmp: HBITMAP) -> Option<Vec<u8>> {
    if hbmp.is_invalid() {
        return None;
    }
    let mut bm = BITMAP::default();
    if GetObjectW(
        HGDIOBJ(hbmp.0),
        std::mem::size_of::<BITMAP>() as i32,
        Some(&mut bm as *mut _ as *mut c_void),
    ) == 0
    {
        return None;
    }
    let w = bm.bmWidth.max(1);
    let h = bm.bmHeight.abs().max(1);
    let header = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w,
        biHeight: -h,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    let mut bmi = BITMAPINFO { bmiHeader: header, ..Default::default() };
    let mut buf = vec![0u8; (w * h * 4) as usize];
    let dc = CreateCompatibleDC(HDC::default());
    if dc.is_invalid() {
        return None;
    }
    let lines = GetDIBits(
        dc,
        hbmp,
        0,
        h as u32,
        Some(buf.as_mut_ptr() as *mut c_void),
        &mut bmi,
        DIB_RGB_COLORS,
    );
    let _ = DeleteDC(dc);
    if lines == 0 {
        return None;
    }
    let any_alpha = buf.chunks_exact(4).any(|c| c[3] != 0);
    if !any_alpha {
        for c in buf.chunks_exact_mut(4) {
            c[3] = 255;
        }
    }
    // Shell thumbnails are usually premultiplied BGRA. Un-premultiply (and convert to RGBA)
    // only when the data looks premultiplied (no channel exceeds alpha).
    let premultiplied = buf
        .chunks_exact(4)
        .all(|c| c[3] == 0 || (c[0] <= c[3] && c[1] <= c[3] && c[2] <= c[3]));
    let mut out = vec![0u8; RGBA_LEN];
    for y in 0..THUMB_SIZE {
        let sy = ((y as u64 * h as u64) / THUMB_SIZE as u64) as i32;
        for x in 0..THUMB_SIZE {
            let sx = ((x as u64 * w as u64) / THUMB_SIZE as u64) as i32;
            let si = ((sy * w + sx) * 4) as usize;
            let di = ((y * THUMB_SIZE + x) * 4) as usize;
            if si + 3 >= buf.len() {
                continue;
            }
            let b = buf[si] as u32;
            let g = buf[si + 1] as u32;
            let r = buf[si + 2] as u32;
            let a = buf[si + 3] as u32;
            let (rr, gg, bb) = if premultiplied && a > 0 && a < 255 {
                (((r * 255) / a).min(255), ((g * 255) / a).min(255), ((b * 255) / a).min(255))
            } else {
                (r, g, b)
            };
            out[di] = rr as u8;
            out[di + 1] = gg as u8;
            out[di + 2] = bb as u8;
            out[di + 3] = a as u8;
        }
    }
    Some(out)
}

unsafe fn sh_file_icon_rgba(path: &str) -> Option<Vec<u8>> {
    let w = wide(path);
    let mut info = SHFILEINFOW::default();
    let r = SHGetFileInfoW(
        PCWSTR(w.as_ptr()),
        FILE_FLAGS_AND_ATTRIBUTES(0),
        Some(&mut info),
        std::mem::size_of::<SHFILEINFOW>() as u32,
        SHGFI_ICON | SHGFI_LARGEICON,
    );
    if r == 0 || info.hIcon.is_invalid() {
        return None;
    }
    let rgba = icons::icon_to_rgba(info.hIcon);
    let _ = DestroyIcon(info.hIcon);
    rgba
}

unsafe fn stock_icon_rgba(siid: SHSTOCKICONID) -> Option<Vec<u8>> {
    let mut sii = SHSTOCKICONINFO {
        cbSize: std::mem::size_of::<SHSTOCKICONINFO>() as u32,
        ..Default::default()
    };
    SHGetStockIconInfo(siid, SHGSI_ICON | SHGSI_LARGEICON, &mut sii).ok()?;
    if sii.hIcon.is_invalid() {
        return None;
    }
    let rgba = icons::icon_to_rgba(sii.hIcon);
    let _ = DestroyIcon(sii.hIcon);
    rgba
}

/// Generic file-type icon for an extension (uses shell, with USEFILEATTRIBUTES so no
/// actual file access is needed).
unsafe fn generic_ext_icon_rgba(ext: &str) -> Option<Vec<u8>> {
    let fake = format!("file{}", if ext.starts_with('.') { ext.to_string() } else { format!(".{}", ext) });
    let w = wide(&fake);
    let mut info = SHFILEINFOW::default();
    let r = SHGetFileInfoW(
        PCWSTR(w.as_ptr()),
        FILE_FLAGS_AND_ATTRIBUTES(0x80), // FILE_ATTRIBUTE_NORMAL
        Some(&mut info),
        std::mem::size_of::<SHFILEINFOW>() as u32,
        SHGFI_ICON | SHGFI_LARGEICON | SHGFI_USEFILEATTRIBUTES,
    );
    if r == 0 || info.hIcon.is_invalid() {
        return None;
    }
    let rgba = icons::icon_to_rgba(info.hIcon);
    let _ = DestroyIcon(info.hIcon);
    rgba
}

unsafe fn fallback_icon(task: &IconTask) -> Option<Vec<u8>> {
    let lower_name = task.name.to_lowercase();
    let cat = task.category.as_str();

    // System CLSID items (no path on disk)
    if lower_name.contains("回收站") || lower_name.contains("recycle") {
        if let Some(rgba) = stock_icon_rgba(SIID_RECYCLER) {
            return Some(rgba);
        }
    }
    if lower_name.contains("控制面板") || lower_name.contains("control panel") {
        // SHGetStockIconInfo(SIID_SETTINGS) returns a blank black icon on some builds;
        // ask the shell for the real Control Panel CLSID icon first.
        if let Some(rgba) = shell_image_rgba("::{26EE0668-A00A-44D7-9371-BEB064C98683}") {
            return Some(rgba);
        }
        if let Some(rgba) = stock_icon_rgba(SIID_SETTINGS) {
            return Some(rgba);
        }
    }
    if lower_name.contains("用户") || lower_name.contains("user") {
        if let Some(rgba) = stock_icon_rgba(SIID_USERS) {
            return Some(rgba);
        }
    }
    if lower_name.contains("此电脑") || lower_name.contains("我的电脑") || lower_name.contains("this pc")
        || lower_name.contains("computer")
    {
        if let Some(rgba) = stock_icon_rgba(SIID_DESKTOPPC) {
            return Some(rgba);
        }
    }
    if lower_name.contains("网络") || lower_name.contains("network") || cat == "网络位置" {
        if let Some(rgba) = stock_icon_rgba(SIID_WORLD) {
            return Some(rgba);
        }
    }
    if cat == "文件夹" {
        if let Some(rgba) = stock_icon_rgba(SIID_FOLDER) {
            return Some(rgba);
        }
    }

    // Extension-based generic icon (covers images/videos/documents/archives/shortcuts/etc.)
    if cat.starts_with('.') {
        if let Some(rgba) = generic_ext_icon_rgba(cat) {
            return Some(rgba);
        }
    }

    // Keyword / remaining categories
    if cat == "系统图标" {
        if let Some(rgba) = stock_icon_rgba(SIID_DESKTOPPC) {
            return Some(rgba);
        }
    }
    if cat == "图片" {
        if let Some(rgba) = stock_icon_rgba(SIID_IMAGEFILES) {
            return Some(rgba);
        }
    }
    if cat == "影音娱乐" || cat == "视频" {
        if let Some(rgba) = stock_icon_rgba(SIID_VIDEOFILES) {
            return Some(rgba);
        }
    }
    if cat == "音频" {
        if let Some(rgba) = stock_icon_rgba(SIID_AUDIOFILES) {
            return Some(rgba);
        }
    }
    if cat == "其他文件" || cat == "其他" || cat.is_empty() {
        if let Some(rgba) = stock_icon_rgba(SIID_DOCNOASSOC) {
            return Some(rgba);
        }
    }
    if let Some(rgba) = stock_icon_rgba(SIID_APPLICATION) {
        return Some(rgba);
    }
    stock_icon_rgba(SIID_DOCNOASSOC)
}
