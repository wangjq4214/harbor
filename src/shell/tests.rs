#[path = "tests/architecture.rs"]
mod architecture;

use super::*;

#[test]
#[allow(clippy::arc_with_non_send_sync)]
fn startup_terminal_focus_routes_the_first_key_without_a_native_focus_event() {
    use harbor_app::{
        tab_model::{PaneBinding, PaneId, ProgressState, SessionId, TabId, TabSnapshot},
        terminal_view::TerminalWidgetBridge,
        workspace::WorkspaceUiController,
    };
    use harbor_terminal::input::{TerminalEvent, TerminalKey, TerminalKeyboardEvent};
    use harbor_widget::{
        ext::{ExternalDrawId, Key, KeyboardEvent, UiEvent, Viewport},
        runtime::Runtime,
    };
    use std::sync::{Arc, Mutex, atomic::AtomicBool};

    let events = Arc::new(Mutex::new(Vec::new()));
    let captured = Arc::clone(&events);
    let draw_id = ExternalDrawId::new(1);
    let (bridge, _handle) = TerminalWidgetBridge::new_remote(
        draw_id,
        None,
        Arc::new(AtomicBool::new(false)),
        Arc::new(move |ev| captured.lock().unwrap().push(ev)),
        Arc::new(|_| {}),
        Arc::new(|| {}),
    );
    let snapshot = TabSnapshot {
        id: TabId(1),
        group_id: None,
        binding: PaneBinding {
            workspace: TabId(1),
            pane: PaneId(1),
            session: SessionId(1),
        },
        title: "startup".into(),
        custom_title: None,
        color_tag: None,
        pinned: false,
        working_directory: None,
        shell_integration: None,
        command_status: None,
        command_duration_ms: None,
        progress: ProgressState::Hidden,
        program_status: None,
        pending_command_status: None,
        pending_program_status: None,
        needs_attention: false,
        unread: false,
        draw_id,
        active: true,
        pane_count: 1,
        maximized: false,
        broadcast_input: false,
        focused_pane_exited: false,
    };
    let ui = WorkspaceUiController::new(vec![snapshot], Some(bridge), 1000.0);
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
    let captured = events.lock().unwrap();
    assert!(
        matches!(
            captured.as_slice(),
            [
                TerminalEvent::Focus(harbor_terminal::input::TerminalFocusEvent::Gained),
                TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
                    key: TerminalKey::Character('x'),
                    ..
                })
            ] | [TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
                key: TerminalKey::Character('x'),
                ..
            })]
        ),
        "unexpected events: {captured:?}"
    );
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

#[test]
fn resolve_gpu_preference_applies_env_over_config_and_falls_back_on_invalid() {
    use harbor_config::GpuPreference as ConfigPref;
    use harbor_widget::winit::GpuPreference as HostPref;

    assert_eq!(
        resolve_gpu_preference(None, ConfigPref::Auto),
        HostPref::Auto
    );
    assert_eq!(
        resolve_gpu_preference(None, ConfigPref::LowPower),
        HostPref::LowPower
    );
    assert_eq!(
        resolve_gpu_preference(None, ConfigPref::HighPerformance),
        HostPref::HighPerformance
    );

    // Env overrides config regardless of casing or surrounding whitespace.
    assert_eq!(
        resolve_gpu_preference(Some("  HIGH-PERFORMANCE "), ConfigPref::LowPower),
        HostPref::HighPerformance
    );
    assert_eq!(
        resolve_gpu_preference(Some("Low-Power"), ConfigPref::HighPerformance),
        HostPref::LowPower
    );
    assert_eq!(
        resolve_gpu_preference(Some("AUTO"), ConfigPref::HighPerformance),
        HostPref::Auto
    );

    // Empty or invalid env falls back to config preference.
    assert_eq!(
        resolve_gpu_preference(Some("   "), ConfigPref::HighPerformance),
        HostPref::HighPerformance
    );
    assert_eq!(
        resolve_gpu_preference(Some("discrete"), ConfigPref::LowPower),
        HostPref::LowPower
    );
}
