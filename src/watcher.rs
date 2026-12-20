//! Event-driven desktop folder watcher (ReadDirectoryChangesW).
//! Zero CPU when idle; posts a message to the main window when icons are added/renamed.

use std::ffi::c_void;
use std::time::Duration;

use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

pub const WM_APP_DESKTOP_CHANGED: u32 = 0x8004;
pub const WM_APP_WATCH_FAILED: u32 = 0x8005;

pub fn start(hwnd: HWND) {
    let hwnd_val = hwnd.0 as isize;
    let _ = std::thread::Builder::new()
        .name("desktop-watcher".into())
        .spawn(move || unsafe {
            watch_loop(HWND(hwnd_val as *mut c_void));
        });
}

unsafe fn notify(hwnd: HWND, msg: u32) {
    let _ = PostMessageW(hwnd, msg, WPARAM(0), LPARAM(0));
}

unsafe fn watch_loop(hwnd: HWND) {
    let desktop = match dirs::desktop_dir() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => {
            notify(hwnd, WM_APP_WATCH_FAILED);
            return;
        }
    };
    let path_wide: Vec<u16> = desktop
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let handle = match CreateFileW(
        PCWSTR(path_wide.as_ptr()),
        FILE_LIST_DIRECTORY.0,
        FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
        None,
        OPEN_EXISTING,
        FILE_FLAG_BACKUP_SEMANTICS,
        None,
    ) {
        Ok(h) if h.0 != INVALID_HANDLE_VALUE.0 => h,
        _ => {
            notify(hwnd, WM_APP_WATCH_FAILED);
            return;
        }
    };

    let mut buf = vec![0u8; 4096];
    loop {
        let mut bytes: u32 = 0;
        let res = ReadDirectoryChangesW(
            handle,
            buf.as_mut_ptr() as *mut c_void,
            buf.len() as u32,
            false,
            FILE_NOTIFY_CHANGE_FILE_NAME,
            Some(&mut bytes),
            None,
            None,
        );
        if res.is_err() {
            notify(hwnd, WM_APP_WATCH_FAILED);
            break;
        }
        let bytes = (bytes as usize).min(buf.len());
        let mut offset: usize = 0;
        let mut changed = false;
        while offset + std::mem::size_of::<FILE_NOTIFY_INFORMATION>() <= bytes {
            let fni = &*(buf.as_ptr().add(offset) as *const FILE_NOTIFY_INFORMATION);
            if fni.Action == FILE_ACTION_ADDED || fni.Action == FILE_ACTION_RENAMED_NEW_NAME {
                changed = true;
                break;
            }
            if fni.NextEntryOffset == 0 {
                break;
            }
            offset += fni.NextEntryOffset as usize;
        }
        if changed {
            notify(hwnd, WM_APP_DESKTOP_CHANGED);
        }
        // Small pause to coalesce bursts of filesystem notifications.
        std::thread::sleep(Duration::from_millis(120));
    }
    let _ = CloseHandle(handle);
}
