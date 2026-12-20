// Icon extraction from Windows executable resources (windows 0.58 API)
#![cfg(windows)]

use windows::Win32::UI::Shell::ExtractIconExW;
use windows::Win32::UI::WindowsAndMessaging::{
    DrawIconEx, DestroyIcon, GetIconInfo, DI_NORMAL, HICON, ICONINFO,
};
use windows::Win32::Graphics::Gdi::{
    CreateCompatibleDC, DeleteDC, CreateDIBSection, DeleteObject, SelectObject,
    BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HBITMAP, HDC, HGDIOBJ, HBRUSH,
};
use windows::core::PCWSTR;

const ICON_SIZE: u32 = 32;

fn get_icon_bits(hicon: HICON) -> Option<(HBITMAP, HDC, HGDIOBJ, *mut std::ffi::c_void)> {
    unsafe {
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: ICON_SIZE as i32,
                biHeight: -(ICON_SIZE as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(HDC::default(), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        if bits.is_null() {
            let _ = DeleteObject(HGDIOBJ(dib.0));
            return None;
        }
        let dc = CreateCompatibleDC(HDC::default());
        if dc.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(dib.0));
            return None;
        }
        let old = SelectObject(dc, HGDIOBJ(dib.0));
        let _ = DrawIconEx(
            dc, 0, 0, hicon,
            ICON_SIZE as i32, ICON_SIZE as i32,
            0,
            HBRUSH::default(),
            DI_NORMAL,
        );
        Some((dib, dc, old, bits))
    }
}

/// Convert an HICON to a 32x32 straight-alpha RGBA buffer (does NOT destroy the icon).
pub fn icon_to_rgba(hicon: HICON) -> Option<Vec<u8>> {
    unsafe {
        let mut rgba = extract_from_hicon(hicon);
        if rgba.is_none() {
            // Legacy icon without alpha channel: fall back to the icon's color bitmap.
            let mut info = ICONINFO::default();
            if GetIconInfo(hicon, &mut info).is_ok() {
                rgba = extract_from_iconinfo(&info);
            }
            if !info.hbmColor.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(info.hbmColor.0));
            }
            if !info.hbmMask.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(info.hbmMask.0));
            }
        }
        rgba.map(|mut pixels| {
            // DIB is BGRA; convert to straight RGBA.
            for chunk in pixels.chunks_exact_mut(4) {
                chunk.swap(0, 2);
            }
            pixels
        })
    }
}

/// Extract a 32x32 RGBA icon from an executable / dll / ico path.
pub fn extract_icon_rgba(path: &str) -> Option<(u32, u32, Vec<u8>)> {
    unsafe {
        let wide: Vec<u16> = path.encode_utf16().chain(std::iter::once(0)).collect();
        let mut hicon = HICON::default();
        let count = ExtractIconExW(PCWSTR::from_raw(wide.as_ptr()), 0, Some(&mut hicon), None, 1);
        if count == 0 || hicon.is_invalid() {
            return None;
        }
        let rgba = icon_to_rgba(hicon);
        let _ = DestroyIcon(hicon);
        rgba.map(|pixels| (ICON_SIZE, ICON_SIZE, pixels))
    }
}

unsafe fn extract_from_hicon(hicon: HICON) -> Option<Vec<u8>> {
    let (dib, dc, old, bits) = get_icon_bits(hicon)?;
    let raw = std::slice::from_raw_parts(bits as *const u8, (ICON_SIZE * ICON_SIZE * 4) as usize).to_vec();
    SelectObject(dc, old);
    let _ = DeleteDC(dc);
    let _ = DeleteObject(HGDIOBJ(dib.0));

    let any_alpha = raw.chunks_exact(4).any(|c| c[3] != 0);
    if !any_alpha {
        return None;
    }
    // Some icons come back premultiplied; un-premultiply so AlphaBlend gets straight alpha.
    let mut out = raw;
    for c in out.chunks_exact_mut(4) {
        let a = c[3] as u32;
        if a > 0 && a < 255 {
            c[0] = ((c[0] as u32 * 255) / a).min(255) as u8;
            c[1] = ((c[1] as u32 * 255) / a).min(255) as u8;
            c[2] = ((c[2] as u32 * 255) / a).min(255) as u8;
        }
    }
    Some(out)
}

/// Fallback for legacy icons: read the 32bpp color bitmap and build alpha from the AND mask.
unsafe fn extract_from_iconinfo(info: &ICONINFO) -> Option<Vec<u8>> {
    if info.hbmColor.is_invalid() {
        return None;
    }
    let header = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: ICON_SIZE as i32,
        biHeight: -(ICON_SIZE as i32),
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    let mut bmi = BITMAPINFO { bmiHeader: header, ..Default::default() };
    let mut color = vec![0u8; (ICON_SIZE * ICON_SIZE * 4) as usize];
    let dc = CreateCompatibleDC(HDC::default());
    if dc.is_invalid() {
        return None;
    }
    let lines = windows::Win32::Graphics::Gdi::GetDIBits(
        dc, info.hbmColor, 0, ICON_SIZE,
        Some(color.as_mut_ptr() as *mut _), &mut bmi, DIB_RGB_COLORS,
    );
    let _ = DeleteDC(dc);
    if lines == 0 {
        return None;
    }
    // Legacy icons may have zero alpha channel; use the monochrome mask as fallback.
    let any_alpha = color.chunks_exact(4).any(|c| c[3] != 0);
    if !any_alpha {
        for c in color.chunks_exact_mut(4) {
            c[3] = 255;
        }
    }
    Some(color)
}

/// Convert straight-alpha RGBA pixels to a premultiplied 32bpp top-down DIB
/// suitable for AlphaBlend.
pub fn rgba_to_dib(rgba: &[u8], w: u32, h: u32) -> Option<HBITMAP> {
    unsafe {
        let header = BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w as i32,
            biHeight: -(h as i32),
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        };
        let bmi = BITMAPINFO { bmiHeader: header, ..Default::default() };
        let mut bits: *mut std::ffi::c_void = std::ptr::null_mut();
        let dib = CreateDIBSection(HDC::default(), &bmi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
        if bits.is_null() {
            let _ = DeleteObject(HGDIOBJ(dib.0));
            return None;
        }
        let dst = std::slice::from_raw_parts_mut(bits as *mut u8, (w * h * 4) as usize);
        let n = (w * h) as usize;
        for i in 0..n {
            let r = rgba[i * 4] as u32;
            let g = rgba[i * 4 + 1] as u32;
            let b = rgba[i * 4 + 2] as u32;
            let a = rgba[i * 4 + 3] as u32;
            // BGRA premultiplied
            dst[i * 4] = ((b * a) / 255) as u8;
            dst[i * 4 + 1] = ((g * a) / 255) as u8;
            dst[i * 4 + 2] = ((r * a) / 255) as u8;
            dst[i * 4 + 3] = a as u8;
        }
        Some(dib)
    }
}
