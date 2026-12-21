//! Platform window chrome: application icon, Win32 titlebar customization, GDI fallback.

use winit::window::Icon;
#[cfg(target_os = "windows")]
use winit::window::Window;

/// Decodes the 256×256 PNG produced by the build script for the native window icon.
pub(crate) fn harbor_window_icon() -> Option<Icon> {
    let image = match image::load_from_memory(include_bytes!(concat!(
        env!("OUT_DIR"),
        "/harbor-window.png"
    ))) {
        Ok(image) => image.into_rgba8(),
        Err(error) => {
            tracing::warn!(%error, "failed to decode bundled application icon");
            return None;
        }
    };
    let (width, height) = image.dimensions();
    match Icon::from_rgba(image.into_raw(), width, height) {
        Ok(icon) => Some(icon),
        Err(error) => {
            tracing::warn!(%error, "failed to create application window icon");
            None
        }
    }
}

/// Resource ID for the multi-resolution icon embedded by `build.rs` via `winresource`.
#[cfg(target_os = "windows")]
const EMBEDDED_APP_ICON_RESOURCE_ID: u16 = 1;

#[cfg(target_os = "windows")]
fn window_dpi(window: Option<&Window>) -> Option<u32> {
    window.map(|window| (window.scale_factor() * 96.0).round().max(96.0) as u32)
}

#[cfg(target_os = "windows")]
fn system_icon_size(is_small: bool, dpi: Option<u32>) -> winit::dpi::PhysicalSize<u32> {
    use windows::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXICON, SM_CXSMICON, SM_CYICON, SM_CYSMICON,
    };

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetSystemMetricsForDpi(n_index: i32, dpi: u32) -> i32;
    }

    let (cx_metric, cy_metric, fallback) = if is_small {
        (SM_CXSMICON, SM_CYSMICON, (16u32, 16u32))
    } else {
        (SM_CXICON, SM_CYICON, (32u32, 32u32))
    };

    let (width, height) = unsafe {
        match dpi {
            Some(dpi) => (
                GetSystemMetricsForDpi(cx_metric.0, dpi),
                GetSystemMetricsForDpi(cy_metric.0, dpi),
            ),
            None => (GetSystemMetrics(cx_metric), GetSystemMetrics(cy_metric)),
        }
    };

    if width > 0 && height > 0 {
        winit::dpi::PhysicalSize::new(width as u32, height as u32)
    } else {
        winit::dpi::PhysicalSize::new(fallback.0, fallback.1)
    }
}

#[cfg(target_os = "windows")]
fn load_embedded_window_icon(is_small: bool, dpi: Option<u32>) -> Option<Icon> {
    use winit::platform::windows::IconExtWindows;

    let size = system_icon_size(is_small, dpi);
    match Icon::from_resource(EMBEDDED_APP_ICON_RESOURCE_ID, Some(size)) {
        Ok(icon) => Some(icon),
        Err(error) => {
            tracing::warn!(
                %error,
                is_small,
                ?dpi,
                width = size.width,
                height = size.height,
                "failed to load embedded window icon resource; falling back to PNG icon"
            );
            harbor_window_icon()
        }
    }
}

/// Loads the DPI-matched small icon (`ICON_SMALL`) from the embedded Win32 icon resource.
#[cfg(target_os = "windows")]
pub(crate) fn harbor_small_window_icon(window: Option<&Window>) -> Option<Icon> {
    load_embedded_window_icon(true, window_dpi(window))
}

/// Loads the DPI-matched big icon (`ICON_BIG`) from the embedded Win32 icon resource.
#[cfg(target_os = "windows")]
pub(crate) fn harbor_big_window_icon(window: Option<&Window>) -> Option<Icon> {
    load_embedded_window_icon(false, window_dpi(window))
}

/// uxtheme `WTA_NONCLIENT` attribute type for non-client theme options.
#[cfg(target_os = "windows")]
const WTA_NONCLIENT: u32 = 1;
/// Do not draw caption text in the title bar.
#[cfg(target_os = "windows")]
const WTNCA_NODRAWCAPTION: u32 = 0x1;
/// Do not draw the window icon in the title bar.
#[cfg(target_os = "windows")]
const WTNCA_NODRAWICON: u32 = 0x2;

/// Pure packing of undrawn-caption theme flags for `WTA_OPTIONS`.
///
/// Returns `(dwFlags, dwMask)` both set to `NODRAWCAPTION | NODRAWICON`.
#[cfg(target_os = "windows")]
fn caption_nodraw_flags() -> (u32, u32) {
    let flags = WTNCA_NODRAWCAPTION | WTNCA_NODRAWICON;
    (flags, flags)
}

#[cfg(target_os = "windows")]
pub(crate) fn win32_hwnd(window: &Window) -> Option<isize> {
    use winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let handle = window.window_handle().ok()?;
    let RawWindowHandle::Win32(handle) = handle.as_raw() else {
        return None;
    };
    Some(handle.hwnd.get())
}

/// Suppresses caption text and the visible caption icon on `window`.
///
/// System min/max/close buttons stay DWM-drawn. Missing HWND or a uxtheme API
/// failure is logged and ignored so startup still proceeds.
#[cfg(target_os = "windows")]
pub(crate) fn suppress_caption_title_and_icon(window: &Window) {
    #[repr(C)]
    struct WtaOptions {
        dw_flags: u32,
        dw_mask: u32,
    }

    #[link(name = "uxtheme")]
    unsafe extern "system" {
        fn SetWindowThemeAttribute(
            hwnd: isize,
            e_attribute: u32,
            pv_attribute: *const WtaOptions,
            cb_attribute: u32,
        ) -> i32;
    }

    let Some(hwnd) = win32_hwnd(window) else {
        tracing::warn!("caption theme skipped: Win32 window handle unavailable");
        return;
    };

    let (flags, mask) = caption_nodraw_flags();
    let options = WtaOptions {
        dw_flags: flags,
        dw_mask: mask,
    };
    let hr = unsafe {
        SetWindowThemeAttribute(
            hwnd,
            WTA_NONCLIENT,
            &options,
            std::mem::size_of::<WtaOptions>() as u32,
        )
    };
    if hr < 0 {
        tracing::warn!(hr, "SetWindowThemeAttribute failed for caption nodraw");
    }
}

/// Paints the opaque backdrop fallback into the window using GDI, before the
/// wgpu surface is ready.
#[cfg(target_os = "windows")]
pub(crate) fn paint_gdi_background(window: &Window, fallback: [f32; 3]) {
    #[repr(C)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    unsafe extern "system" {
        fn GetDC(hwnd: isize) -> isize;
        fn ReleaseDC(hwnd: isize, hdc: isize) -> i32;
        fn CreateSolidBrush(color: u32) -> isize;
        fn FillRect(hdc: isize, rect: *const Rect, brush: isize) -> i32;
        fn DeleteObject(obj: isize) -> i32;
    }

    let Some(hwnd) = win32_hwnd(window) else {
        return;
    };
    let size = window.inner_size();
    let to_byte = |channel: f32| (channel.clamp(0.0, 1.0) * 255.0).round() as u32;
    let color: u32 =
        to_byte(fallback[0]) | (to_byte(fallback[1]) << 8) | (to_byte(fallback[2]) << 16);
    let rect = Rect {
        left: 0,
        top: 0,
        right: size.width as i32,
        bottom: size.height as i32,
    };

    unsafe {
        let hdc = GetDC(hwnd);
        if hdc != 0 {
            let brush = CreateSolidBrush(color);
            FillRect(hdc, &rect, brush);
            ReleaseDC(hwnd, hdc);
            DeleteObject(brush);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_window_icon_decodes() {
        assert!(harbor_window_icon().is_some());
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn embedded_small_and_big_window_icons_load() {
        assert!(harbor_small_window_icon(None).is_some());
        assert!(harbor_big_window_icon(None).is_some());
        assert_eq!(
            system_icon_size(true, Some(96)),
            winit::dpi::PhysicalSize::new(16, 16)
        );
        assert_eq!(
            system_icon_size(false, Some(96)),
            winit::dpi::PhysicalSize::new(32, 32)
        );
        assert_eq!(
            system_icon_size(true, Some(144)),
            winit::dpi::PhysicalSize::new(24, 24)
        );
        assert_eq!(
            system_icon_size(false, Some(144)),
            winit::dpi::PhysicalSize::new(48, 48)
        );
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn generated_ico_uses_bmp_for_small_sizes_and_png_for_256() {
        const PNG_SIGNATURE: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
        let bytes = include_bytes!(concat!(env!("OUT_DIR"), "/harbor.ico"));
        assert!(bytes.len() >= 6, "ICO header truncated");
        let reserved = u16::from_le_bytes([bytes[0], bytes[1]]);
        let resource_type = u16::from_le_bytes([bytes[2], bytes[3]]);
        let count = u16::from_le_bytes([bytes[4], bytes[5]]) as usize;
        assert_eq!(reserved, 0);
        assert_eq!(resource_type, 1);
        assert_eq!(count, 8);

        let expected_sizes = [16u32, 20, 24, 32, 40, 48, 64, 256];
        let mut actual_sizes = Vec::with_capacity(count);
        for i in 0..count {
            let entry_offset = 6 + i * 16;
            let entry = &bytes[entry_offset..entry_offset + 16];
            let width = if entry[0] == 0 { 256 } else { entry[0] as u32 };
            let height = if entry[1] == 0 { 256 } else { entry[1] as u32 };
            assert_eq!(width, height, "ICO entry {i} must be square");
            let size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
            let offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
            let payload = &bytes[offset..offset + size];
            if width < 256 {
                assert!(
                    !payload.starts_with(PNG_SIGNATURE),
                    "ICO entry {width}x{height} should be BMP/DIB, not PNG"
                );
                let header_size =
                    u32::from_le_bytes([payload[0], payload[1], payload[2], payload[3]]);
                assert_eq!(
                    header_size, 40,
                    "ICO entry {width}x{height} must start with 40-byte BITMAPINFOHEADER"
                );
            } else {
                assert!(
                    payload.starts_with(PNG_SIGNATURE),
                    "ICO entry 256x256 should be PNG"
                );
            }
            actual_sizes.push(width);
        }
        assert_eq!(actual_sizes, expected_sizes);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn should_pack_nodraw_caption_and_icon_flags() {
        // Arrange / Act
        let (flags, mask) = caption_nodraw_flags();

        // Assert — both caption and icon nodraw bits are set for WTA_OPTIONS
        assert_eq!(flags, WTNCA_NODRAWCAPTION | WTNCA_NODRAWICON);
        assert_eq!(flags & WTNCA_NODRAWCAPTION, WTNCA_NODRAWCAPTION);
        assert_eq!(flags & WTNCA_NODRAWICON, WTNCA_NODRAWICON);
        assert_eq!(mask, flags);
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn should_return_exact_win32_nodraw_bitmask() {
        // Arrange — documented WTNCA values: NODRAWCAPTION=0x1, NODRAWICON=0x2
        // Act
        let (flags, mask) = caption_nodraw_flags();

        // Assert — ABI-stable packing with no extra bits
        assert_eq!(flags, 0x3);
        assert_eq!(mask, 0x3);
        assert_eq!(flags & !0x3, 0);
    }
}
