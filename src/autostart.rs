//! Windows login auto-start (HKCU\Software\Microsoft\Windows\CurrentVersion\Run).

use windows::core::*;
use windows::Win32::System::Registry::*;

const RUN_KEY: PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE_NAME: PCWSTR = w!("DesktopOrganizer");

/// Register / unregister the app to start in background at login.
pub fn set_enabled(enabled: bool) -> std::result::Result<(), String> {
    unsafe {
        if !enabled {
            let mut key = HKEY::default();
            let rc = RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, 0, KEY_SET_VALUE, &mut key);
            if rc.is_ok() {
                let _ = RegDeleteValueW(key, VALUE_NAME);
                let _ = RegCloseKey(key);
            }
            return Ok(());
        }
        let exe = std::env::current_exe().map_err(|e| format!("无法获取程序路径: {}", e))?;
        let cmd = format!("\"{}\" --background", exe.to_string_lossy());
        let bytes: Vec<u8> = cmd
            .encode_utf16()
            .chain(std::iter::once(0))
            .flat_map(|c| c.to_le_bytes())
            .collect();
        let mut key = HKEY::default();
        let rc = RegOpenKeyExW(HKEY_CURRENT_USER, RUN_KEY, 0, KEY_SET_VALUE, &mut key);
        if rc.is_err() {
            return Err(format!("无法打开开机启动注册表项: {:?}", rc));
        }
        let rc = RegSetValueExW(key, VALUE_NAME, 0, REG_SZ, Some(&bytes));
        let _ = RegCloseKey(key);
        if rc.is_err() {
            return Err(format!("写入开机启动项失败: {:?}", rc));
        }
        Ok(())
    }
}
