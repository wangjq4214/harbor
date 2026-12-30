use super::*;
use std::sync::mpsc;

#[test]
fn tray_menu_ids_map_to_expected_actions() {
    assert_eq!(
        TrayAction::from_menu_id(IDM_OPEN_FOCUS),
        Some(TrayAction::OpenOrFocus)
    );
    assert_eq!(
        TrayAction::from_menu_id(IDM_NEW_TAB),
        Some(TrayAction::NewTab)
    );
    assert_eq!(
        TrayAction::from_menu_id(IDM_CHECK_UPDATES),
        Some(TrayAction::CheckForUpdates)
    );
    assert_eq!(
        TrayAction::from_menu_id(IDM_SWITCH_STABLE),
        Some(TrayAction::SwitchToStable)
    );
    assert_eq!(
        TrayAction::from_menu_id(IDM_SWITCH_NIGHTLY),
        Some(TrayAction::SwitchToNightly)
    );
    assert_eq!(
        TrayAction::from_menu_id(IDM_QUIT_HARBOR),
        Some(TrayAction::Quit)
    );
    assert_eq!(TrayAction::from_menu_id(9999), None);
}

#[test]
fn tray_handle_starts_dispatches_click_and_shuts_down_cleanly() {
    use std::time::Duration;
    let (tx, rx) = mpsc::channel();
    let mut handle = TrayHandle::start(tx, "Harbor (Dev)").expect("start tray handle");
    assert_ne!(handle.hwnd_raw, 0);

    let hwnd = HWND(handle.hwnd_raw as *mut c_void);
    // Simulate a tray icon left-click callback and TaskbarCreated broadcast.
    let taskbar_msg = unsafe {
        let name = to_wide_null("TaskbarCreated");
        RegisterWindowMessageW(PCWSTR(name.as_ptr()))
    };
    unsafe {
        let _ = PostMessageW(
            Some(hwnd),
            WM_TRAY_CALLBACK,
            WPARAM(TRAY_ICON_ID as usize),
            LPARAM(WM_LBUTTONUP as isize),
        );
        if taskbar_msg != 0 {
            let _ = PostMessageW(Some(hwnd), taskbar_msg, WPARAM(0), LPARAM(0));
        }
    }

    let action = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("receive TrayOpenOrFocus from tray click");
    assert!(matches!(action, ServerControl::TrayOpenOrFocus));

    handle.shutdown();
}

#[test]
fn tray_handle_dispatches_shutdown_on_wm_close() {
    use std::time::Duration;

    let (tx, rx) = mpsc::channel();
    let mut handle = TrayHandle::start(tx, "Harbor (Test Close)").expect("start tray handle");
    let hwnd = HWND(handle.hwnd_raw as *mut c_void);

    // Windows Installer Restart Manager and OS close requests send WM_CLOSE to top-level windows.
    unsafe {
        let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
    }

    let action = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("receive TrayQuit from WM_CLOSE");
    assert!(matches!(action, ServerControl::TrayQuit));

    handle.shutdown();
}

#[test]
fn tray_handle_handles_restart_manager_query_and_end_session() {
    use std::time::Duration;
    use windows::Win32::UI::WindowsAndMessaging::SendMessageW;

    let (tx, rx) = mpsc::channel();
    let mut handle = TrayHandle::start(tx, "Harbor (Test RM)").expect("start tray handle");
    let hwnd = HWND(handle.hwnd_raw as *mut c_void);

    let query = unsafe { SendMessageW(hwnd, WM_QUERYENDSESSION, Some(WPARAM(0)), Some(LPARAM(0))) };
    assert_eq!(query.0, 1);

    // Cancelled end-session (wparam == 0) must not terminate the resident daemon.
    let cancelled = unsafe { SendMessageW(hwnd, WM_ENDSESSION, Some(WPARAM(0)), Some(LPARAM(0))) };
    assert_eq!(cancelled.0, 0);
    assert!(rx.try_recv().is_err());

    // Confirmed end-session (wparam != 0) must dispatch TrayQuit cleanly.
    let ended = unsafe { SendMessageW(hwnd, WM_ENDSESSION, Some(WPARAM(1)), Some(LPARAM(0))) };
    assert_eq!(ended.0, 0);
    let action = rx
        .recv_timeout(Duration::from_secs(2))
        .expect("receive TrayQuit from WM_ENDSESSION");
    assert!(matches!(action, ServerControl::TrayQuit));

    handle.shutdown();
}

#[test]
fn build_notify_icon_data_writes_distinct_tooltip_text() {
    let nid = build_notify_icon_data(HWND::default(), HICON::default(), "Harbor (dev-debug-1)");
    let len = nid
        .szTip
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(nid.szTip.len());
    let decoded = String::from_utf16_lossy(&nid.szTip[..len]);
    assert_eq!(decoded, "Harbor (dev-debug-1)");
}
