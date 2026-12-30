//! Live frontend window/action helpers shared by `Shell` and `RemoteSessionCoordinator`.

use harbor_app::workspace::SystemAppearanceSignals;
#[cfg(target_os = "windows")]
use winit::event_loop::EventLoopProxy;
use winit::window::Window;

#[cfg(target_os = "windows")]
use crate::event::AppEvent;

pub(crate) fn format_window_title(title: &str) -> String {
    format!("{title} — Harbor")
}

pub(crate) fn focus_and_raise_window(window: &Window) {
    window.set_minimized(false);
    window.set_visible(true);
    window.focus_window();
    #[cfg(windows)]
    if let Some(hwnd) = crate::chrome::win32_hwnd(window) {
        // SAFETY: `hwnd` is obtained from the live `window`.
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(
                windows::Win32::Foundation::HWND(hwnd as *mut std::ffi::c_void),
            );
        }
    }
}

pub(crate) fn logical_window_width(window: &Window) -> f64 {
    logical_width_from_physical(window.inner_size().width, window.scale_factor())
}

/// Returns the current OS pointer position in window-client logical dp coordinates.
pub(crate) fn cursor_logical_position(window: &Window) -> Option<harbor_widget::prelude::Point> {
    #[cfg(target_os = "windows")]
    {
        use windows::Win32::Foundation::{HWND, POINT};
        use windows::Win32::Graphics::Gdi::ScreenToClient;
        use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

        let hwnd = crate::chrome::win32_hwnd(window)?;
        let mut pt = POINT::default();
        // SAFETY: `pt` is a valid writable `POINT`; `hwnd` belongs to the live `window`.
        unsafe {
            GetCursorPos(&mut pt).ok()?;
            if !ScreenToClient(HWND(hwnd as *mut core::ffi::c_void), &mut pt).as_bool() {
                return None;
            }
        }
        let scale = window.scale_factor();
        if !scale.is_finite() || scale <= 0.0 {
            return None;
        }
        Some(harbor_widget::prelude::Point {
            x: (pt.x as f64 / scale) as f32,
            y: (pt.y as f64 / scale) as f32,
        })
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = window;
        None
    }
}

pub(crate) fn logical_width_from_physical(width: u32, scale: f64) -> f64 {
    if scale.is_finite() && scale > 0.0 {
        f64::from(width) / scale
    } else {
        0.0
    }
}

/// Pure mapper from raw Windows theme/accessibility queries into `SystemAppearanceSignals`.
pub(crate) fn signals_from_windows_flags(
    apps_use_light_theme: Option<u32>,
    high_contrast_on: bool,
    enable_transparency: Option<u32>,
    client_area_animation: Option<bool>,
) -> SystemAppearanceSignals {
    SystemAppearanceSignals {
        dark_mode: apps_use_light_theme.is_none_or(|v| v == 0),
        high_contrast: high_contrast_on,
        transparency_enabled: enable_transparency.is_none_or(|v| v != 0),
        reduced_motion: client_area_animation == Some(false),
    }
}

/// Queries current Windows appearance and accessibility preferences.
pub(crate) fn query_system_appearance() -> SystemAppearanceSignals {
    #[cfg(target_os = "windows")]
    {
        query_windows_system_appearance()
    }
    #[cfg(not(target_os = "windows"))]
    {
        SystemAppearanceSignals::default()
    }
}

#[cfg(target_os = "windows")]
fn query_windows_system_appearance() -> SystemAppearanceSignals {
    use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
        SystemParametersInfoW,
    };
    use windows_core::w;

    let apps_use_light_theme = read_hkcu_dword(
        w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
        w!("AppsUseLightTheme"),
    );
    let enable_transparency = read_hkcu_dword(
        w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
        w!("EnableTransparency"),
    );

    let mut hc = HIGHCONTRASTW {
        cbSize: std::mem::size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    let high_contrast_on = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cbSize,
            Some((&mut hc as *mut HIGHCONTRASTW).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
    } && (hc.dwFlags & HCF_HIGHCONTRASTON) == HCF_HIGHCONTRASTON;

    let mut animation_enabled: i32 = 1;
    let client_area_animation = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some((&mut animation_enabled as *mut i32).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
        .is_ok()
    }
    .then_some(animation_enabled != 0);

    signals_from_windows_flags(
        apps_use_light_theme,
        high_contrast_on,
        enable_transparency,
        client_area_animation,
    )
}

#[cfg(target_os = "windows")]
fn read_hkcu_dword(subkey: windows_core::PCWSTR, value_name: windows_core::PCWSTR) -> Option<u32> {
    const HKEY_CURRENT_USER: isize = 0x8000_0001_u32 as i32 as isize;
    const RRF_RT_REG_DWORD: u32 = 0x0000_0010;

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegGetValueW(
            hkey: isize,
            lp_sub_key: *const u16,
            lp_value: *const u16,
            dw_flags: u32,
            pdw_type: *mut u32,
            pv_data: *mut core::ffi::c_void,
            pcb_data: *mut u32,
        ) -> i32;
    }

    let mut data: u32 = 0;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    let status = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            subkey.as_ptr(),
            value_name.as_ptr(),
            RRF_RT_REG_DWORD,
            core::ptr::null_mut(),
            (&mut data as *mut u32).cast(),
            &mut size,
        )
    };
    (status == 0).then_some(data)
}

#[cfg(target_os = "windows")]
const SETTING_CHANGE_SUBCLASS_ID: usize = 0x4841_5242; // "HARB"

/// Installs a `WM_SETTINGCHANGE` Win32 subclass on `window` that wakes the event loop.
#[cfg(target_os = "windows")]
pub(crate) fn install_setting_change_hook(window: &Window, proxy: EventLoopProxy<AppEvent>) {
    type SubclassProc = unsafe extern "system" fn(
        hwnd: isize,
        msg: u32,
        wparam: usize,
        lparam: isize,
        uid_subclass: usize,
        dw_ref_data: usize,
    ) -> isize;

    #[link(name = "comctl32")]
    unsafe extern "system" {
        fn SetWindowSubclass(
            hwnd: isize,
            pfn_subclass: SubclassProc,
            uid_subclass: usize,
            dw_ref_data: usize,
        ) -> i32;
        fn DefSubclassProc(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn RemoveWindowSubclass(
            hwnd: isize,
            pfn_subclass: SubclassProc,
            uid_subclass: usize,
        ) -> i32;
    }

    unsafe extern "system" fn subclass_proc(
        hwnd: isize,
        msg: u32,
        wparam: usize,
        lparam: isize,
        uid_subclass: usize,
        dw_ref_data: usize,
    ) -> isize {
        const WM_SETTINGCHANGE: u32 = 0x001A;
        const WM_NCDESTROY: u32 = 0x0082;

        if msg == WM_SETTINGCHANGE && dw_ref_data != 0 {
            let proxy = unsafe { &*(dw_ref_data as *const EventLoopProxy<AppEvent>) };
            let _ = proxy.send_event(AppEvent::SystemAppearanceChanged);
        } else if msg == WM_NCDESTROY {
            unsafe {
                RemoveWindowSubclass(hwnd, subclass_proc, uid_subclass);
            }
            if dw_ref_data != 0 {
                let _ = unsafe { Box::from_raw(dw_ref_data as *mut EventLoopProxy<AppEvent>) };
            }
        }
        unsafe { DefSubclassProc(hwnd, msg, wparam, lparam) }
    }

    let Some(hwnd) = crate::chrome::win32_hwnd(window) else {
        return;
    };
    let boxed = Box::into_raw(Box::new(proxy));
    let ok = unsafe {
        SetWindowSubclass(
            hwnd,
            subclass_proc,
            SETTING_CHANGE_SUBCLASS_ID,
            boxed as usize,
        )
    };
    if ok == 0 {
        let _ = unsafe { Box::from_raw(boxed) };
        tracing::warn!("SetWindowSubclass failed; live WM_SETTINGCHANGE tracking disabled");
    }
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn install_setting_change_hook(
    _window: &Window,
    _proxy: winit::event_loop::EventLoopProxy<crate::event::AppEvent>,
) {
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_flags_map_cleanly_to_system_appearance_signals() {
        assert_eq!(
            signals_from_windows_flags(None, false, None, None),
            SystemAppearanceSignals {
                dark_mode: true,
                high_contrast: false,
                transparency_enabled: true,
                reduced_motion: false,
            }
        );
        assert_eq!(
            signals_from_windows_flags(Some(1), false, Some(0), Some(false)),
            SystemAppearanceSignals {
                dark_mode: false,
                high_contrast: false,
                transparency_enabled: false,
                reduced_motion: true,
            }
        );
        assert_eq!(
            signals_from_windows_flags(Some(0), true, Some(1), Some(true)),
            SystemAppearanceSignals {
                dark_mode: true,
                high_contrast: true,
                transparency_enabled: true,
                reduced_motion: false,
            }
        );
    }
}
