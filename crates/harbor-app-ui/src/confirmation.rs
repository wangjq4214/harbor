//! Shared application confirmation presentation for paste and clipboard-write requests.

use crate::appearance::{
    GlassAppearance, SurfaceTier,
    design_system::{self as design, ControlRole, ProductTokens, TextRole},
};
use harbor_app::command::{AppCommand, AppCommandRequest, ConfirmationCommand};
use harbor_app::overlay::confirmation::ConfirmationOverlayState;
use harbor_app::workspace::{ResolvedAppearance, WorkspaceUiController};
use harbor_widget::ext::Key;
#[cfg(test)]
use harbor_widget::ext::{Primitive, UiEvent};
use harbor_widget::prelude::*;
use std::sync::Arc;

#[cfg(test)]
mod preview;

pub(crate) fn render_with_appearance(
    _cx: &mut BuildCx,
    ui: &WorkspaceUiController,
    overlay: &ConfirmationOverlayState,
    generation: u64,
    appearance: ResolvedAppearance,
) -> View {
    let overlay = overlay.clone();
    let ui = ui.clone();
    (move |cx: &mut BuildCx| panel(&overlay, cx, &ui, generation, appearance))
        .keyed(format!("confirmation-owner-{generation}"))
        .into_child_view()
}

fn panel(
    overlay: &ConfirmationOverlayState,
    cx: &mut BuildCx,
    ui: &WorkspaceUiController,
    generation: u64,
    resolved_appearance: ResolvedAppearance,
) -> View {
    let dispatcher = ui.dispatcher();
    let cancel_dispatch = dispatcher.clone();
    let confirm_dispatch = dispatcher.clone();
    let tokens = ProductTokens::resolve(resolved_appearance);
    let glass = GlassAppearance::for_tier(SurfaceTier::ModalDialog, resolved_appearance);
    let row_height = LineNumberedTextView::default_row_height();
    let cancel_style = design::control_with_tokens(cx, ControlRole::Secondary, &tokens);
    let confirm_style = design::control_with_tokens(cx, ControlRole::Primary, &tokens);

    let preview_content = LineNumberedTextView::new(
        Arc::clone(overlay.escaped_lines()),
        overlay.scroll_controller(),
        tokens.foreground,
        tokens.preview_gutter,
        tokens.divider,
        tokens.preview_row_alt,
    );

    let scroll = overlay.scroll_controller();
    let action_dispatch = dispatcher;
    let actions = ActionHandler::new(move |action: OverlayShortcut| {
        match action {
            OverlayShortcut::Cancel => {
                action_dispatch.dispatch(AppCommandRequest::popup(
                    AppCommand::Confirmation(ConfirmationCommand::Cancel),
                    generation,
                ));
            }
            OverlayShortcut::Confirm => {
                action_dispatch.dispatch(AppCommandRequest::popup(
                    AppCommand::Confirmation(ConfirmationCommand::Confirm),
                    generation,
                ));
            }
            OverlayShortcut::ScrollLines(lines) => {
                scroll.scroll_by(lines * row_height);
            }
            OverlayShortcut::ScrollPage(direction) => {
                let viewport = scroll.metrics().viewport_extent();
                let step = if viewport > 0.0 {
                    (viewport - row_height).max(row_height)
                } else {
                    row_height * 8.0
                };
                scroll.scroll_by(direction * step);
            }
        }
        ActionOutcome::Consumed
    });

    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let shortcuts = ShortcutMap::new()
        .bind(
            KeyChord::new(Key::Escape, Modifiers::default()),
            OverlayShortcut::Cancel,
        )
        .bind(
            KeyChord::new(Key::Character('n'), Modifiers::default()),
            OverlayShortcut::Cancel,
        )
        .bind(
            KeyChord::new(Key::Character('n'), shift),
            OverlayShortcut::Cancel,
        )
        .bind(
            KeyChord::new(Key::Character('y'), Modifiers::default()),
            OverlayShortcut::Confirm,
        )
        .bind(
            KeyChord::new(Key::Character('y'), shift),
            OverlayShortcut::Confirm,
        )
        .bind(
            KeyChord::new(Key::ArrowUp, Modifiers::default()),
            OverlayShortcut::ScrollLines(-1.0),
        )
        .bind(
            KeyChord::new(Key::ArrowDown, Modifiers::default()),
            OverlayShortcut::ScrollLines(1.0),
        )
        .bind(
            KeyChord::new(Key::PageUp, Modifiers::default()),
            OverlayShortcut::ScrollPage(-1.0),
        )
        .bind(
            KeyChord::new(Key::PageDown, Modifiers::default()),
            OverlayShortcut::ScrollPage(1.0),
        );

    let content = harbor_widget::view! {
        actions
            => shortcuts
            => Column::new()
                .shrink_wrap(true)
                .cross_axis_alignment(CrossAxisAlignment::Stretch)
                .gap(design::FIELD_GAP) => {
                Row::new()
                    .cross_axis_alignment(CrossAxisAlignment::Center)
                    .gap(design::FIELD_GAP)
                    .unwrap()
                    .keyed("confirmation-header") => {
                    Icon::new(LucideIcon::TriangleAlert)
                        .size(20.0)
                        .expect("valid warning icon size")
                        .foreground(tokens.warning)
                        .expect("valid warning color")
                        .keyed("confirmation-warning-icon");
                    Expanded::new() => design::text_with_tokens(
                        overlay.title().to_owned(),
                        TextRole::Title,
                        &tokens,
                    )
                    .keyed("confirmation-title");
                }
                Flexible::new()
                    // Keep `ClipBehavior::None` on the outer border box so the glass panel
                    // (clip 0) and `ScrollView` (clip 1) stay within the 2-clip exact GPU budget.
                    => DecoratedBox::new(glass.input())
                        .clip_behavior(ClipBehavior::None)
                        .keyed("confirmation-preview-frame")
                    => Padding::symmetric(design::BORDER_HAIRLINE, design::SPACE_1)
                    => ScrollView::new()
                        .controller(overlay.scroll_controller())
                        .line_step(row_height)
                        .shrink_wrap(true)
                        .keyed("confirmation-preview-scroll")
                    => preview_content;
                Column::new()
                    .cross_axis_alignment(CrossAxisAlignment::Stretch)
                    .gap(design::FIELD_GAP)
                    .unwrap()
                    .keyed("confirmation-footer") => {
                    Separator::horizontal().color(tokens.divider);
                    Row::new()
                        .wrap(true)
                        .main_axis_alignment(MainAxisAlignment::End)
                        .gap(design::SPACE_2) => {
                        Button::text(overlay.cancel_label())
                            .style(cancel_style)
                            .unwrap()
                            .focus_handle(overlay.cancel_focus())
                            .on_click(move |_| {
                                cancel_dispatch.dispatch(AppCommandRequest::popup(
                                    AppCommand::Confirmation(ConfirmationCommand::Cancel),
                                    generation,
                                ));
                            })
                            .keyed("confirmation-cancel");
                        Button::text(overlay.confirm_label())
                            .style(confirm_style)
                            .unwrap()
                            .focus_handle(overlay.confirm_focus())
                            .on_click(move |_| {
                                confirm_dispatch.dispatch(AppCommandRequest::popup(
                                    AppCommand::Confirmation(ConfirmationCommand::Confirm),
                                    generation,
                                ));
                            })
                            .keyed("confirmation-confirm");
                    }
                }
            }
    };
    crate::appearance::modal_dialog_with_appearance(
        format!("confirmation-{generation}"),
        600.0,
        Some(520.0),
        design::FIELD_GAP,
        resolved_appearance,
        content,
    )
}

#[derive(Clone, Copy)]
enum OverlayShortcut {
    Cancel,
    Confirm,
    ScrollLines(f32),
    ScrollPage(f32),
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::tab_workspace;
    use harbor_app::overlay::confirmation::ConfirmationRequest;
    use harbor_app::tab_model::{PaneBinding, PaneId, SessionId, TabId, TabSnapshot};
    use harbor_app::terminal_view::TerminalWidgetBridge;
    use harbor_widget::{
        ext::{
            ExternalDrawId, Key, KeyboardEvent, Modifiers, PointerButton, PointerEvent,
            PointerPhase, Viewport,
        },
        fiber::FiberId,
        runtime::Runtime,
    };
    use std::sync::atomic::AtomicBool;
    use std::time::Instant;

    #[allow(clippy::arc_with_non_send_sync)]
    fn mounted_workspace(width: u32, height: u32) -> (WorkspaceUiController, Runtime) {
        let snapshots = vec![TabSnapshot {
            id: TabId(1),
            group_id: None,
            binding: PaneBinding {
                workspace: TabId(1),
                pane: PaneId(1),
                session: SessionId(1),
            },
            title: "Terminal 1".into(),
            custom_title: None,
            color_tag: None,
            pinned: false,
            unread: false,
            draw_id: ExternalDrawId::new(1),
            working_directory: None,
            shell_integration: None,
            command_status: None,
            command_duration_ms: None,
            progress: harbor_app::tab_model::ProgressState::Hidden,
            program_status: None,
            pending_command_status: None,
            pending_program_status: None,
            needs_attention: false,
            active: true,
            pane_count: 1,
            maximized: false,
            broadcast_input: false,
            focused_pane_exited: false,
        }];
        let (bridge, _handle) = TerminalWidgetBridge::new_remote(
            ExternalDrawId::new(1),
            None,
            Arc::new(AtomicBool::new(false)),
            Arc::new(|_| {}),
            Arc::new(|_| {}),
            Arc::new(|| {}),
        );
        let ui = WorkspaceUiController::new(snapshots, Some(bridge), width as f64);
        let mut runtime = Runtime::new();
        runtime.set_viewport(Viewport::new(width, height, 1.0));
        runtime.set_root(tab_workspace(ui.clone(), false));
        runtime.update(Instant::now());
        (ui, runtime)
    }

    fn press(runtime: &mut Runtime, key: Key, modifiers: Modifiers) {
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(key, modifiers)));
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_up(key, modifiers)));
        runtime.update(Instant::now());
    }

    fn fiber_ids(runtime: &Runtime) -> Vec<FiberId> {
        let mut pending = vec![runtime.root_id().unwrap()];
        let mut ids = Vec::new();
        while let Some(id) = pending.pop() {
            let fiber = runtime.arena().get(id).unwrap();
            pending.extend_from_slice(fiber.children());
            ids.push(id);
        }
        ids
    }

    fn keyed_rect(runtime: &Runtime, key: &str) -> Rect {
        fiber_ids(runtime)
            .into_iter()
            .find_map(|id| {
                let fiber = runtime.arena().get(id).unwrap();
                fiber
                    .key()
                    .is_some_and(|candidate| candidate.text() == key)
                    .then(|| fiber.layout_rect().unwrap())
            })
            .unwrap_or_else(|| panic!("missing keyed node {key}"))
    }

    #[test]
    fn overlay_defaults_focus_to_cancel_or_deny_and_preserves_shortcuts_and_generation() {
        for request in [
            ConfirmationRequest::paste(3, "one\ntwo\nthree".into()),
            ConfirmationRequest::clipboard_write(
                "Tab 1 requests clipboard write (5 bytes)".into(),
                "hello".into(),
            ),
            ConfirmationRequest::update(
                "Downgrade Harbor to 0.2.2 (stable)?".into(),
                "Current: 0.2.3-nightly\nTarget: 0.2.2\nSHA-256: abcdef".into(),
                "Downgrade & Restart",
            ),
        ] {
            let expected_kind = request.kind;
            let (ui, mut runtime) = mounted_workspace(900, 600);
            let (generation, focus) = ui.open_confirmation(request);
            assert_eq!(ui.confirmation_kind(), Some(expected_kind));
            assert_eq!(ui.confirmation_generation(), Some(generation));
            runtime.request_focus(&focus);
            runtime.update(Instant::now());

            // Enter initially triggers Cancel/Deny, never Confirm/Allow.
            press(&mut runtime, Key::Enter, Modifiers::default());
            let actions = ui.drain_actions();
            assert_eq!(actions.len(), 1);
            assert_eq!(
                actions[0].command,
                AppCommand::Confirmation(ConfirmationCommand::Cancel)
            );
            assert!(ui.popup_request_is_current(actions[0]));

            // Space initially triggers Cancel/Deny too.
            press(&mut runtime, Key::Space, Modifiers::default());
            let actions = ui.drain_actions();
            assert_eq!(actions.len(), 1);
            assert_eq!(
                actions[0].command,
                AppCommand::Confirmation(ConfirmationCommand::Cancel)
            );

            // Tab moves focus to Paste/Allow; Enter triggers Confirm.
            press(&mut runtime, Key::Tab, Modifiers::default());
            press(&mut runtime, Key::Enter, Modifiers::default());
            let actions = ui.drain_actions();
            assert_eq!(actions.len(), 1);
            assert_eq!(
                actions[0].command,
                AppCommand::Confirmation(ConfirmationCommand::Confirm)
            );

            // Shift+Tab returns to Cancel/Deny.
            press(
                &mut runtime,
                Key::Tab,
                Modifiers {
                    shift: true,
                    ..Modifiers::default()
                },
            );
            press(&mut runtime, Key::Enter, Modifiers::default());
            assert_eq!(
                ui.drain_actions()[0].command,
                AppCommand::Confirmation(ConfirmationCommand::Cancel)
            );

            // Escape, n, N cancel; y, Y confirm.
            for (key, shift, expected) in [
                (
                    Key::Escape,
                    false,
                    AppCommand::Confirmation(ConfirmationCommand::Cancel),
                ),
                (
                    Key::Character('n'),
                    false,
                    AppCommand::Confirmation(ConfirmationCommand::Cancel),
                ),
                (
                    Key::Character('n'),
                    true,
                    AppCommand::Confirmation(ConfirmationCommand::Cancel),
                ),
                (
                    Key::Character('y'),
                    false,
                    AppCommand::Confirmation(ConfirmationCommand::Confirm),
                ),
                (
                    Key::Character('y'),
                    true,
                    AppCommand::Confirmation(ConfirmationCommand::Confirm),
                ),
            ] {
                press(
                    &mut runtime,
                    key,
                    Modifiers {
                        shift,
                        ..Modifiers::default()
                    },
                );
                let actions = ui.drain_actions();
                assert_eq!(
                    actions.len(),
                    1,
                    "expected action for {key:?} shift={shift}"
                );
                assert_eq!(actions[0].command, expected);
            }

            // Workspace shortcuts are suppressed while confirmation is active.
            press(
                &mut runtime,
                Key::Character('t'),
                Modifiers {
                    ctrl: true,
                    ..Modifiers::default()
                },
            );
            assert!(
                ui.drain_actions().is_empty(),
                "blocks_shortcuts must suppress workspace bindings"
            );

            // Stale generation actions are rejected after replacement.
            let stale_action = AppCommandRequest::popup(
                AppCommand::Confirmation(ConfirmationCommand::Confirm),
                generation,
            );
            let (next_gen, next_focus) =
                ui.open_confirmation(ConfirmationRequest::paste(1, "x".into()));
            assert_ne!(next_gen, generation);
            assert!(!ui.popup_request_is_current(stale_action));
            assert!(!ui.close_confirmation(generation));
            assert!(ui.is_confirmation_current(next_gen));
            runtime.request_focus(&next_focus);
            runtime.update(Instant::now());
            assert!(ui.close_confirmation(next_gen));
            assert!(!ui.confirmation_is_open());
        }
    }

    #[test]
    fn overlay_displaces_search_and_scrolls_long_wrapped_preview_via_keys_and_wheel() {
        let (ui, mut runtime) = mounted_workspace(800, 480);
        ui.open_search(SessionId(1));
        runtime.request_focus(&ui.search_focus());
        runtime.update(Instant::now());
        assert!(ui.search_query().is_some());

        let long_text = (1..=40)
            .map(|i| format!("line-{i:02}-{}", "x".repeat(90)))
            .collect::<Vec<_>>()
            .join("\n");
        let (generation, focus) = ui.open_confirmation(ConfirmationRequest::paste(40, long_text));
        assert!(
            ui.search_query().is_none(),
            "opening confirmation closes Search"
        );
        runtime.request_focus(&focus);
        runtime.update(Instant::now());

        let scroll_rect = keyed_rect(&runtime, "confirmation-preview-scroll");
        let frame_rect = keyed_rect(&runtime, "confirmation-preview-frame");
        let header_rect = keyed_rect(&runtime, "confirmation-header");
        let footer_rect = keyed_rect(&runtime, "confirmation-footer");
        assert!(header_rect.max.y <= frame_rect.min.y);
        assert!(frame_rect.max.y <= footer_rect.min.y);

        // Verify ScrollView scrollbar thumb appears and wheel / keyboard scroll change offset.
        let scroll_controller = {
            let delta = runtime.pending_delta().unwrap();
            assert!(
                delta.added.iter().chain(&delta.modified).any(|item| {
                    matches!(
                        item.primitive,
                        Primitive::Icon {
                            icon: LucideIcon::TriangleAlert,
                            ..
                        }
                    )
                }),
                "warning icon must render in header"
            );
            assert!(
                delta.added.iter().chain(&delta.modified).any(|item| {
                    matches!(item.primitive, Primitive::Border { rect, .. } if rect == frame_rect)
                }),
                "preview must render inside an inset rounded border"
            );
            ui.confirmation_scroll_controller().unwrap()
        };
        assert!(
            scroll_controller.metrics().max_scroll_extent() > 0.0,
            "40 wrapped lines must overflow preview viewport"
        );
        assert_eq!(scroll_controller.metrics().offset(), 0.0);

        press(&mut runtime, Key::ArrowDown, Modifiers::default());
        assert!(scroll_controller.metrics().offset() > 0.0);
        let after_down = scroll_controller.metrics().offset();

        press(&mut runtime, Key::PageDown, Modifiers::default());
        assert!(scroll_controller.metrics().offset() > after_down);

        press(&mut runtime, Key::PageUp, Modifiers::default());
        press(&mut runtime, Key::ArrowUp, Modifiers::default());

        // Pointer wheel inside preview scrolls; outside click does not steal focus or hit terminal.
        let before_wheel = scroll_controller.metrics().offset();
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(
                (scroll_rect.min.x + scroll_rect.max.x) / 2.0,
                (scroll_rect.min.y + scroll_rect.max.y) / 2.0,
            ),
            PointerPhase::WheelLine { dx: 0.0, dy: -2.0 },
            PointerButton::Left,
            1,
        )));
        runtime.update(Instant::now());
        assert!(scroll_controller.metrics().offset() > before_wheel);

        let focused_before = runtime.input().focused();
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(5.0, 5.0),
            PointerPhase::Down,
            PointerButton::Left,
            1,
        )));
        runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(5.0, 5.0),
            PointerPhase::Up,
            PointerButton::Left,
            1,
        )));
        runtime.update(Instant::now());
        assert_eq!(runtime.input().focused(), focused_before);
        assert!(ui.close_confirmation(generation));
    }

    #[test]
    fn overlay_fits_constrained_viewports_without_clipping_header_or_overlapping_buttons() {
        let long_text = (1..=20)
            .map(|i| format!("payload line {i} with enough text to wrap"))
            .collect::<Vec<_>>()
            .join("\n");
        let cases = [
            (320, 240, ConfirmationRequest::paste(20, long_text.clone())),
            (
                420,
                280,
                ConfirmationRequest::clipboard_write(
                    "Tab 1 requests clipboard write (500 bytes)".into(),
                    long_text.clone(),
                ),
            ),
            (
                280,
                320,
                ConfirmationRequest::clipboard_write(
                    "Tab 1 requests clipboard write (500 bytes)".into(),
                    long_text,
                ),
            ),
        ];
        for (width, height, request) in cases {
            let (ui, mut runtime) = mounted_workspace(width, height);
            let (_gen, focus) = ui.open_confirmation(request);
            runtime.request_focus(&focus);
            runtime.update(Instant::now());

            let header = keyed_rect(&runtime, "confirmation-header");
            let frame = keyed_rect(&runtime, "confirmation-preview-frame");
            let footer = keyed_rect(&runtime, "confirmation-footer");
            let cancel = keyed_rect(&runtime, "confirmation-cancel");
            let confirm = keyed_rect(&runtime, "confirmation-confirm");
            let viewport = Rect::from_min_size(Point::ZERO, Size::new(width as f32, height as f32));

            assert!(viewport.contains(header.min) && viewport.contains(header.max));
            assert!(viewport.contains(footer.min) && viewport.contains(footer.max));
            assert!(header.max.y <= frame.min.y);
            assert!(frame.max.y <= footer.min.y);
            assert!(
                cancel.max.x <= confirm.min.x || cancel.max.y <= confirm.min.y,
                "wrapped footer buttons must not overlap at {width}x{height}: cancel={cancel:?} confirm={confirm:?}"
            );
            // Buttons remain focusable and actionable under constrained viewports.
            assert!(cancel.size().width > 0.0 && cancel.size().height > 0.0);
            assert!(confirm.size().width > 0.0 && confirm.size().height > 0.0);
            press(&mut runtime, Key::Enter, Modifiers::default());
            assert_eq!(
                ui.drain_actions()[0].command,
                AppCommand::Confirmation(ConfirmationCommand::Cancel)
            );
            press(&mut runtime, Key::Tab, Modifiers::default());
            press(&mut runtime, Key::Enter, Modifiers::default());
            assert_eq!(
                ui.drain_actions()[0].command,
                AppCommand::Confirmation(ConfirmationCommand::Confirm)
            );
        }
    }
}
