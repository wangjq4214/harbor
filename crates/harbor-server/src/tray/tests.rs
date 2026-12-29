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
