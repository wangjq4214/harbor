#[path = "tests/architecture.rs"]
mod architecture;

use super::*;

#[test]
#[allow(clippy::arc_with_non_send_sync)]
fn startup_terminal_focus_routes_the_first_key_without_a_native_focus_event() {
    use harbor_app::{
        tab_manager::{TabManager, TerminalTabResources},
        terminal_view::TerminalWidgetBridge,
        workspace::WorkspaceUiController,
    };
    use harbor_terminal::Terminal;
    use harbor_widget::{
        input::event::{Key, KeyboardEvent, UiEvent},
        renderer::Viewport,
        runtime::Runtime,
    };
    use std::sync::{Arc, Mutex, atomic::AtomicBool};

    let pty = tempfile::NamedTempFile::new().unwrap();
    let mut tabs = TabManager::new();
    tabs.create_tab(|_, draw| {
        let terminal = Arc::new(Mutex::new(Terminal::new_headless_with_io(
            8,
            40,
            std::io::empty(),
            pty.reopen().unwrap(),
            || true,
        )));
        let bridge =
            TerminalWidgetBridge::new(draw, terminal.clone(), Arc::new(AtomicBool::new(false)));
        Ok(TerminalTabResources::new(terminal, bridge, "startup"))
    })
    .unwrap();
    let ui = WorkspaceUiController::new(tabs.snapshots(), tabs.active_bridge(), 1000.0);
    ui.publish_panes(&tabs);
    let mut runtime = Runtime::new();
    runtime.set_viewport(Viewport::new(1000, 500, 1.0));
    runtime.set_root(harbor_app_ui::workspace::tab_workspace(ui.clone(), false));
    runtime.update(Instant::now());

    // On Windows the main HWND may already have focus without a Focused(true)
    // event. Route the first key using the same logical target as Shell startup.
    runtime.request_focus(&ui.terminal_focus());
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Character('x'),
        Default::default(),
    )));
    assert_eq!(std::fs::read(pty.path()).unwrap(), b"x");
}

#[test]
fn presented_frame_shows_only_a_pending_window() {
    let outcome = HostFrameOutcome::Presented { wait: None };
    assert_eq!(
        main_frame_policy(&outcome, true),
        MainFramePolicy {
            presented: true,
            show_window: true,
            schedule_hidden_retry: false,
            fatal: false,
        }
    );
    assert!(!main_frame_policy(&outcome, false).show_window);
}

#[test]
fn skipped_hidden_frame_retries_without_showing() {
    let outcome = HostFrameOutcome::Skipped { wait: None };
    let policy = main_frame_policy(&outcome, true);
    assert!(!policy.presented);
    assert!(!policy.show_window);
    assert!(policy.schedule_hidden_retry);
    assert!(!policy.fatal);
}

#[test]
fn recovery_waits_for_host_and_fatal_is_delegated_to_shell() {
    let recovery = HostFrameOutcome::RecoveryScheduled { wait: None };
    assert_eq!(
        main_frame_policy(&recovery, true),
        MainFramePolicy::default()
    );

    let fatal = HostFrameOutcome::Fatal {
        error: harbor_widget::winit::FrameError::out_of_memory(),
        wait: None,
    };
    assert!(main_frame_policy(&fatal, true).fatal);
}
