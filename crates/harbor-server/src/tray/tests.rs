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
        Some(TrayAction::SelectStable)
    );
    assert_eq!(
        TrayAction::from_menu_id(IDM_SWITCH_NIGHTLY),
        Some(TrayAction::SelectNightly)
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
    let mut handle = TrayHandle::start(
        tx,
        "Harbor (Dev)",
        "Harbor (Dev) v0.2.6",
        UpdateChannelDto::Stable,
    )
    .expect("start tray handle");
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
    let mut handle = TrayHandle::start(
        tx,
        "Harbor (Test Close)",
        "Harbor (Test Close) v0.2.6",
        UpdateChannelDto::Stable,
    )
    .expect("start tray handle");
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
    let mut handle = TrayHandle::start(
        tx,
        "Harbor (Test RM)",
        "Harbor (Test RM) v0.2.6",
        UpdateChannelDto::Stable,
    )
    .expect("start tray handle");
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

#[test]
fn format_tray_header_includes_channel_when_present() {
    assert_eq!(
        format_tray_header("Harbor", "0.2.6", Some(UpdateChannelDto::Stable)),
        "Harbor v0.2.6 (Stable)"
    );
    assert_eq!(
        format_tray_header("Harbor", "0.2.6", Some(UpdateChannelDto::Nightly)),
        "Harbor v0.2.6 (Nightly)"
    );
    assert_eq!(
        format_tray_header("Harbor (Dev)", "0.2.6", None),
        "Harbor (Dev) v0.2.6"
    );
}

#[test]
fn tray_active_channel_atomic_round_trip() {
    assert_eq!(
        decode_channel(encode_channel(UpdateChannelDto::Stable)),
        UpdateChannelDto::Stable
    );
    assert_eq!(
        decode_channel(encode_channel(UpdateChannelDto::Nightly)),
        UpdateChannelDto::Nightly
    );

    let (tx, rx) = mpsc::channel();
    let mut handle = TrayHandle::start(
        tx,
        "Harbor (Test Ch)",
        "Harbor v0.2.6",
        UpdateChannelDto::Stable,
    )
    .expect("start tray handle");
    assert_eq!(
        decode_channel(handle.active_channel.load(Ordering::Acquire)),
        UpdateChannelDto::Stable
    );
    handle.set_active_channel(UpdateChannelDto::Nightly);
    assert_eq!(
        decode_channel(handle.active_channel.load(Ordering::Acquire)),
        UpdateChannelDto::Nightly
    );
    handle.set_active_channel(UpdateChannelDto::Stable);
    assert_eq!(
        decode_channel(handle.active_channel.load(Ordering::Acquire)),
        UpdateChannelDto::Stable
    );

    handle.shutdown();
    assert!(rx.try_recv().is_err());
}

#[test]
fn tray_channel_selection_dispatches_select_control() {
    let (tx, rx) = mpsc::channel();
    let state = TrayWindowState {
        control_tx: tx,
        taskbar_created_msg: 0,
        icon: HICON::default(),
        tooltip: String::new(),
        header_label: String::new(),
        active_channel: Arc::new(AtomicU8::new(CHANNEL_STABLE)),
        icon_registered: false,
        notifications: Arc::new(Mutex::new(VecDeque::new())),
        last_notified_session: None,
    };
    state.dispatch(TrayAction::SelectNightly);
    assert!(matches!(
        rx.try_recv().expect("receive select nightly"),
        ServerControl::TraySelectChannel(UpdateChannelDto::Nightly)
    ));
    state.dispatch(TrayAction::SelectStable);
    assert!(matches!(
        rx.try_recv().expect("receive select stable"),
        ServerControl::TraySelectChannel(UpdateChannelDto::Stable)
    ));
}

#[test]
fn build_tray_popup_menu_has_expected_structure_and_radio_state() {
    use windows::Win32::UI::WindowsAndMessaging::{
        GET_MENU_DEFAULT_ITEM_FLAGS, GetMenuDefaultItem, GetMenuItemCount, GetMenuState,
        GetSubMenu, MF_BYPOSITION, MF_CHECKED, MF_GRAYED,
    };

    for active in [UpdateChannelDto::Stable, UpdateChannelDto::Nightly] {
        // SAFETY: Test creates and destroys a detached popup menu on the current thread.
        unsafe {
            let menu = build_tray_popup_menu("Harbor v0.2.6 (Stable)", active)
                .expect("build tray popup menu");
            // Header, Sep, Open, New Tab, Sep, Updates, Sep, Quit
            assert_eq!(GetMenuItemCount(Some(menu)), 8);

            let header_state = GetMenuState(menu, 0, MF_BYPOSITION);
            assert_ne!(header_state & MF_GRAYED.0, 0, "header must be grayed");

            assert_eq!(
                GetMenuDefaultItem(menu, 0, GET_MENU_DEFAULT_ITEM_FLAGS(0)),
                IDM_OPEN_FOCUS
            );

            let updates_sub = GetSubMenu(menu, 5);
            assert!(!updates_sub.is_invalid(), "Updates submenu must exist");
            // Check for Updates..., Sep, Stable, Nightly
            assert_eq!(GetMenuItemCount(Some(updates_sub)), 4);

            let stable_checked =
                (GetMenuState(updates_sub, IDM_SWITCH_STABLE, MF_BYCOMMAND) & MF_CHECKED.0) != 0;
            let nightly_checked =
                (GetMenuState(updates_sub, IDM_SWITCH_NIGHTLY, MF_BYCOMMAND) & MF_CHECKED.0) != 0;
            assert_eq!(stable_checked, active == UpdateChannelDto::Stable);
            assert_eq!(nightly_checked, active == UpdateChannelDto::Nightly);

            let _ = DestroyMenu(menu);
        }
    }
}

#[test]
fn dpi_and_dark_mode_helpers_do_not_panic() {
    enable_process_dpi_awareness();
    enable_tray_dark_mode();
    flush_menu_themes();
}
