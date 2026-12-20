//! Native Windows open/save file dialogs for zone config import/export.
//!
//! The dialog itself runs in a short-lived helper process (`--filedlg ...`) so the
//! Windows common dialog never loads third-party shell extension DLLs into the
//! long-running UI process (which can permanently balloon its memory footprint).

use std::ffi::c_void;
use std::path::PathBuf;

use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Controls::Dialogs::*;

fn encode_wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn build_filter() -> Vec<u16> {
    // Double-null-terminated filter pairs: "JSON\0*.json\0All Files\0*.*\0\0"
    let mut v: Vec<u16> = Vec::new();
    for part in ["JSON", "*.json", "All Files", "*.*"] {
        v.extend(part.encode_utf16());
        v.push(0);
    }
    v.push(0);
    v
}

unsafe fn run_dialog(hwnd: HWND, title: &str, default_name: Option<&str>, save: bool) -> Option<PathBuf> {
    let filter = build_filter();
    let title_w = encode_wide(title);
    let mut file_buf = vec![0u16; 1024];
    if let Some(name) = default_name {
        for (i, ch) in name.encode_utf16().enumerate() {
            if i + 1 >= file_buf.len() {
                break;
            }
            file_buf[i] = ch;
        }
    }
    let mut ofn = OPENFILENAMEW::default();
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = hwnd;
    ofn.lpstrFilter = PCWSTR(filter.as_ptr());
    ofn.nFilterIndex = 1;
    ofn.lpstrFile = PWSTR(file_buf.as_mut_ptr());
    ofn.nMaxFile = file_buf.len() as u32;
    ofn.lpstrTitle = PCWSTR(title_w.as_ptr());
    ofn.lpstrDefExt = w!("json");
    let mut flags = OFN_EXPLORER.0 | OFN_PATHMUSTEXIST.0 | OFN_NOCHANGEDIR.0 | OFN_HIDEREADONLY.0;
    if save {
        flags |= OFN_OVERWRITEPROMPT.0;
    } else {
        flags |= OFN_FILEMUSTEXIST.0;
    }
    ofn.Flags = OPEN_FILENAME_FLAGS(flags);
    let ok = if save {
        GetSaveFileNameW(&mut ofn).as_bool()
    } else {
        GetOpenFileNameW(&mut ofn).as_bool()
    };
    if !ok {
        return None;
    }
    let len = file_buf.iter().position(|&c| c == 0).unwrap_or(file_buf.len());
    if len == 0 {
        return None;
    }
    Some(PathBuf::from(String::from_utf16_lossy(&file_buf[..len])))
}

/// Helper-process entry point: `exe --filedlg <open|save> <hwnd> <title> <default|-> <result_file>`.
pub fn run_cli(args: &[String]) -> Option<i32> {
    if args.get(1).map(|s| s.as_str()) != Some("--filedlg") {
        return None;
    }
    let save = args.get(2).map(|s| s == "save").unwrap_or(false);
    let hwnd_val: isize = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(0);
    let title = args.get(4).cloned().unwrap_or_default();
    let default_name = args.get(5).filter(|s| s.as_str() != "-").cloned();
    let result_path = args.get(6).cloned().unwrap_or_default();
    let hwnd = HWND(hwnd_val as *mut c_void);
    let picked = unsafe { run_dialog(hwnd, &title, default_name.as_deref(), save) };
    let content = picked.map(|p| p.to_string_lossy().to_string()).unwrap_or_default();
    if !result_path.is_empty() {
        let _ = std::fs::write(result_path, content);
    }
    Some(0)
}

/// Open/save a JSON file via a short-lived helper process so shell extensions stay out
/// of the main app process.
pub fn pick_json_file(_hwnd: HWND, title: &str, default_name: Option<&str>, save: bool) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let result_path = std::env::temp_dir().join(format!("DesktopOrganizer_filedlg_{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&result_path);
    let status = std::process::Command::new(exe)
        .arg("--filedlg")
        .arg(if save { "save" } else { "open" })
        // Cross-process owner HWND makes the common dialog hang invisibly; use no owner.
        .arg("0")
        .arg(title)
        .arg(default_name.unwrap_or("-"))
        .arg(result_path.to_string_lossy().to_string())
        .status()
        .ok()?;
    let text = std::fs::read_to_string(&result_path).unwrap_or_default();
    let _ = std::fs::remove_file(&result_path);
    if !status.success() && text.is_empty() {
        return None;
    }
    let path = text.trim();
    if path.is_empty() {
        None
    } else {
        Some(PathBuf::from(path))
    }
}
