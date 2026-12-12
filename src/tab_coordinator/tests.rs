mod action_batch_tests;
mod configuration_reload_tests;
#[cfg(windows)]
mod pane_lifecycle_tests;

use super::*;

#[test]
fn logical_width_conversion_handles_dpi_zero_and_invalid_scale() {
    assert_eq!(logical_width_from_physical(1_350, 1.5), 900.0);
    assert_eq!(logical_width_from_physical(0, 2.0), 0.0);
    assert_eq!(logical_width_from_physical(900, 0.0), 0.0);
    assert_eq!(logical_width_from_physical(900, f64::NAN), 0.0);
    assert_eq!(logical_width_from_physical(900, f64::INFINITY), 0.0);
}

#[test]
fn native_window_title_appends_product_suffix() {
    assert_eq!(format_window_title("pwsh.exe"), "pwsh.exe — Harbor");
    assert_eq!(
        format_window_title("project — Harbor"),
        "project — Harbor — Harbor"
    );
}

#[test]
fn shell_exit_diagnostics_emits_notice_only_for_nonzero_exit_while_window_stays_open() {
    let mut tabs = TabManager::new();
    tabs.create_tab(|_, draw| {
        #[allow(clippy::arc_with_non_send_sync)]
        let terminal = Arc::new(Mutex::new(Terminal::new_headless_with_io(
            8,
            40,
            std::io::empty(),
            std::io::sink(),
            || true,
        )));
        let bridge = TerminalWidgetBridge::new(
            draw,
            terminal.clone(),
            Arc::new(std::sync::atomic::AtomicBool::new(false)),
        );
        Ok(TerminalTabResources::new(terminal, bridge, "cmd"))
    })
    .unwrap();
    let ui = WorkspaceUiController::new(tabs.snapshots(), tabs.active_bridge().unwrap(), 1000.0);
    let binding = tabs.active_binding();

    // Exit code 0 closes quietly with no notice.
    report_shell_exit_diagnostics(&ui, SessionId(1), binding, "cmd", Some(0), false);
    assert!(ui.store.state().read().notices.message().is_none());

    // Non-zero exit on the final tab does not emit a floating notice because the window closes.
    report_shell_exit_diagnostics(&ui, SessionId(1), binding, "cmd", Some(42), true);
    assert!(ui.store.state().read().notices.message().is_none());

    // Non-zero exit while another tab keeps the window open emits an actionable notice with code.
    report_shell_exit_diagnostics(&ui, SessionId(2), binding, "pwsh", Some(42), false);
    let notice = ui
        .store
        .state()
        .read()
        .notices
        .message()
        .expect("non-zero exit should publish a notice");
    assert!(notice.contains("42"));
    assert!(notice.contains("pwsh"));
    assert!(ui.store.state().read().notices.deadline().is_some());
}
