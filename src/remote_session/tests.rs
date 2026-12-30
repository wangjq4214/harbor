use std::collections::HashSet;

use harbor_app::tab_model::PaneId;
use harbor_ipc::protocol::{PaneIdDto, SearchStatusDto};

use super::file_drop::{FileDropState, PendingFileDrop};
use super::search::{RemoteSearchState, SEARCH_BUSY_DELAY, SearchBusyState};
use super::server_events::map_config_diagnostics;
use super::*;

#[test]
fn map_config_diagnostics_preserves_error_and_warning_levels() {
    let mapped = map_config_diagnostics(&[
        harbor_config::Diagnostic {
            level: harbor_config::DiagnosticLevel::Error,
            message: "bad font".to_owned(),
        },
        harbor_config::Diagnostic {
            level: harbor_config::DiagnosticLevel::Warning,
            message: "fallback applied".to_owned(),
        },
    ]);
    assert_eq!(mapped.len(), 2);
    assert_eq!(mapped[0].level, "error");
    assert_eq!(mapped[0].message, "bad font");
    assert_eq!(mapped[1].level, "warning");
    assert_eq!(mapped[1].message, "fallback applied");
}

#[test]
fn file_drop_state_coalesces_batches_gates_modals_and_clears_highlights() {
    let drag = harbor_app::pane::drag::PaneDragController::new();
    let mut state = FileDropState::default();

    // 1. Hover sets highlight when unblocked, clears when blocked or outside panes.
    assert!(state.hover(false, Some(PaneId(2)), &drag));
    assert_eq!(*drag.file_drop_pane().read(), Some(PaneId(2)));
    assert!(state.hover(true, Some(PaneId(2)), &drag));
    assert_eq!(*drag.file_drop_pane().read(), None);
    assert!(state.hover(false, Some(PaneId(1)), &drag));
    assert!(state.hover(false, None, &drag));
    assert_eq!(*drag.file_drop_pane().read(), None);

    // 2. Modal-blocked and outside-pane drops produce no batch.
    assert!(!state.drop_file(true, Some(PaneId(2)), PathBuf::from(r"C:\a.txt"), &drag));
    assert_eq!(state.take_batch(), None);
    assert!(!state.drop_file(false, None, PathBuf::from(r"C:\a.txt"), &drag));
    assert_eq!(state.take_batch(), None);

    // 3. Same-pump multi-file drops coalesce onto the initial target pane and clear highlight.
    assert!(state.hover(false, Some(PaneId(2)), &drag));
    assert!(state.drop_file(false, Some(PaneId(2)), PathBuf::from(r"C:\a b.txt"), &drag));
    assert_eq!(*drag.file_drop_pane().read(), None);
    assert!(!state.drop_file(false, Some(PaneId(1)), PathBuf::from(r"C:\c.txt"), &drag));
    assert_eq!(
        state.take_batch(),
        Some(PendingFileDrop {
            pane_id: PaneIdDto(2),
            paths: vec![r"C:\a b.txt".to_owned(), r"C:\c.txt".to_owned()],
        })
    );
    assert_eq!(state.take_batch(), None);

    // 4. Cancel clears highlight and drops any pending batch.
    state.hover(false, Some(PaneId(3)), &drag);
    state.drop_file(false, Some(PaneId(3)), PathBuf::from(r"C:\d.txt"), &drag);
    state.hover(false, Some(PaneId(3)), &drag);
    assert!(state.cancel(&drag));
    assert_eq!(*drag.file_drop_pane().read(), None);
    assert_eq!(state.take_batch(), None);
}

#[test]
fn system_font_reload_updates_text_metrics_without_gpu() {
    use harbor_config::FontSettings;
    let small = harbor_terminal::render::load_system_fonts(&FontSettings {
        family: None,
        size: 12.0,
        ..FontSettings::default()
    })
    .expect("load 12pt fonts");
    let large = harbor_terminal::render::load_system_fonts(&FontSettings {
        family: None,
        size: 24.0,
        ..FontSettings::default()
    })
    .expect("load 24pt fonts");
    let m1 = harbor_terminal::render::TextMetrics::from_font_metrics(small.font_metrics());
    let m2 = harbor_terminal::render::TextMetrics::from_font_metrics(large.font_metrics());
    assert!(m2.line_height > m1.line_height);
}

#[test]
fn confirmation_state_clear_releases_input_gate_and_pending_payload() {
    use std::sync::atomic::Ordering;
    let mut state = ConfirmationState::new();
    let gate = state.input_gate();
    assert!(!gate.load(Ordering::Acquire));

    state.open_paste(7, SessionIdDto(1), "line1\nline2".into(), true);
    assert!(gate.load(Ordering::Acquire));
    assert!(state.take_if_matching(6).is_none());
    assert!(gate.load(Ordering::Acquire));

    // Opening an update confirmation replaces paste cleanly and keeps input gated.
    state.open_update(8, 42);
    assert!(gate.load(Ordering::Acquire));
    assert!(state.take_if_matching(7).is_none());

    let ui = WorkspaceUiController::new(Vec::new(), None, 800.0);
    state.clear(&ui);
    assert!(!gate.load(Ordering::Acquire));
    assert!(state.take_if_matching(8).is_none());

    // Resolving an update confirmation releases the gate and yields server_generation.
    state.open_update(9, 77);
    assert!(gate.load(Ordering::Acquire));
    match state.take_if_matching(9) {
        Some(PendingConfirmation::Update {
            ui_generation: 9,
            server_generation: 77,
        }) => {}
        _ => panic!("expected matching update confirmation"),
    }
    assert!(!gate.load(Ordering::Acquire));
}

#[test]
fn remote_search_state_clear_resets_pending_navigation() {
    let mut search = RemoteSearchState::default();
    search.mark_pending_navigation();
    assert!(search.take_pending_navigation());
    assert!(!search.take_pending_navigation());

    search.mark_pending_navigation();
    search.apply_matches(
        SearchStatusDto::Complete,
        Some(0),
        1,
        HashSet::new(),
        Instant::now(),
    );
    let cleared = search.clear();
    assert!(cleared.is_empty());
    assert!(!search.take_pending_navigation());
}

#[test]
fn host_effects_apply_in_order_requests_focus_before_invalidate_external() {
    let focus = FocusHandle::new();
    let mut steps = Vec::new();
    let effects = HostEffects {
        focus: Some(focus),
        invalidate_external: true,
        request_frame: true,
        ..HostEffects::default()
    };
    effects.apply_in_order(|step| steps.push(step));
    assert_eq!(
        steps,
        [
            HostEffectStep::RequestFocus(focus),
            HostEffectStep::InvalidateExternal,
            HostEffectStep::RequestFrame,
        ]
    );
}

#[test]
fn remote_search_state_publishes_busy_status_once_per_delay_window() {
    let start = Instant::now();
    let mut search = RemoteSearchState::default();

    let (_, label) =
        search.apply_matches(SearchStatusDto::Searching, None, 0, HashSet::new(), start);
    assert_eq!(label, "No Result");
    assert_eq!(search.busy, SearchBusyState::Pending(start));

    let (busy, next_deadline) = search.advance_busy_timer(start + Duration::from_millis(50));
    assert_eq!(busy, None);
    assert_eq!(next_deadline, Some(start + SEARCH_BUSY_DELAY));

    let (busy, next_deadline) = search.advance_busy_timer(start + SEARCH_BUSY_DELAY);
    assert_eq!(busy.as_deref(), Some("Searching…"));
    assert_eq!(next_deadline, None);
    assert_eq!(search.busy, SearchBusyState::Published);

    // Subsequent timer ticks must not re-publish "Searching…".
    let (busy, next_deadline) = search.advance_busy_timer(start + Duration::from_secs(1));
    assert_eq!(busy, None);
    assert_eq!(next_deadline, None);

    // Completion resets the state to Idle.
    let (_, label) = search.apply_matches(
        SearchStatusDto::Complete,
        Some(0),
        2,
        HashSet::new(),
        start + Duration::from_secs(2),
    );
    assert_eq!(label, "1 / 2");
    assert_eq!(search.busy, SearchBusyState::Idle);
}
