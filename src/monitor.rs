//! Monitor enumeration with stable hardware identity.
//!
//! Windows enumerates monitors in connection / power-on order, so `HMONITOR` order
//! (and `\\.\DISPLAYn` numbering) can change between boots. Layouts must be keyed by
//! the monitor device interface id (`EnumDisplayDevicesW` DeviceID), which is derived
//! from the monitor's EDID / hardware path and stays stable regardless of order.

use windows::core::PCWSTR;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;

#[derive(Debug, Clone)]
pub struct MonitorInfo {
    /// Stable hardware/interface identity (DeviceID from EnumDisplayDevicesW).
    pub id: String,
    /// `\\.\DISPLAYn` (may change with enumeration order; diagnostic only).
    pub device_name: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
    pub primary: bool,
}

fn utf16_to_string(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len])
}

fn monitor_hardware_id(device_name: &str) -> String {
    if device_name.is_empty() {
        return String::new();
    }
    let wide: Vec<u16> = device_name.encode_utf16().chain(std::iter::once(0)).collect();
    let mut dd = DISPLAY_DEVICEW::default();
    dd.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
    // EDD_GET_DEVICE_INTERFACE_NAME
    let ok = unsafe { EnumDisplayDevicesW(PCWSTR(wide.as_ptr()), 0, &mut dd, 0x0000_0001) };
    if ok.as_bool() {
        let id = utf16_to_string(&dd.DeviceID);
        let id = id.trim().to_string();
        if !id.is_empty() {
            return id;
        }
    }
    format!("display:{}", device_name)
}

pub fn enumerate() -> Vec<MonitorInfo> {
    let mut out: Vec<MonitorInfo> = Vec::new();
    struct Ctx { out: *mut Vec<MonitorInfo> }
    unsafe extern "system" fn enum_proc(
        hmon: HMONITOR, _hdc: HDC, _rc: *mut RECT, lp: LPARAM,
    ) -> BOOL {
        unsafe {
            let ctx = &mut *(lp.0 as *mut Ctx);
            let list = &mut *ctx.out;
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(hmon, &mut info as *mut _ as *mut MONITORINFO).as_bool() {
                let rc = info.monitorInfo.rcMonitor;
                let device_name = utf16_to_string(&info.szDevice);
                let id = monitor_hardware_id(&device_name);
                let primary = (info.monitorInfo.dwFlags & 1) != 0;
                list.push(MonitorInfo {
                    id,
                    device_name,
                    x: rc.left,
                    y: rc.top,
                    w: rc.right - rc.left,
                    h: rc.bottom - rc.top,
                    primary,
                });
            }
            BOOL(1)
        }
    }
    let mut ctx = Ctx { out: &mut out };
    unsafe {
        let _ = EnumDisplayMonitors(
            HDC::default(),
            None,
            Some(enum_proc),
            LPARAM(&mut ctx as *mut Ctx as isize),
        );
    }
    // Stable display order for the UI: primary first, then by hardware id.
    out.sort_by(|a, b| {
        b.primary.cmp(&a.primary)
            .then_with(|| a.id.cmp(&b.id))
    });
    out
}
