//! In-window Quick Select / Hints modal input router and typographic status pill.

use crate::appearance::{GlassAppearance, design_system::ProductTokens};
use harbor_app::{
    command::{AppCommand, AppCommandRequest},
    overlay::popups::Popup,
    overlay::quick_select::QuickSelectOverlayState,
    workspace::{ResolvedAppearance, WorkspaceUiController},
};
use harbor_widget::ext::Key;
use harbor_widget::prelude::*;

#[derive(Clone, Copy)]
enum QuickSelectShortcut {
    Key { ch: char, paste: bool },
    Backspace,
    Cancel,
}

pub(crate) fn render_with_appearance(
    _cx: &mut BuildCx,
    ui: &WorkspaceUiController,
    overlay: &QuickSelectOverlayState,
    generation: u64,
    appearance: ResolvedAppearance,
) -> View {
    let overlay = overlay.clone();
    let ui = ui.clone();
    (move |cx: &mut BuildCx| panel(&overlay, cx, &ui, generation, appearance))
        .keyed(format!("quick-select-owner-{generation}"))
        .into_child_view()
}

fn panel(
    overlay: &QuickSelectOverlayState,
    _cx: &mut BuildCx,
    ui: &WorkspaceUiController,
    generation: u64,
    resolved_appearance: ResolvedAppearance,
) -> View {
    let effective_appearance = crate::appearance::terminal_overlay_appearance(
        resolved_appearance,
        ui.terminal_palette().background,
    );
    let tokens = ProductTokens::resolve(effective_appearance);
    let glass = GlassAppearance::for_appearance(effective_appearance, false);
    let accent = ui.terminal_palette().normal[3].components();
    let accent_color = Color::from_srgb(accent[0], accent[1], accent[2], 1.0);
    let dispatcher = ui.dispatcher();

    let action_dispatch = dispatcher.clone();
    let actions = ActionHandler::new(move |action: QuickSelectShortcut| {
        let command = match action {
            QuickSelectShortcut::Key { ch, paste } => AppCommand::QuickSelectKey { ch, paste },
            QuickSelectShortcut::Backspace => AppCommand::QuickSelectBackspace,
            QuickSelectShortcut::Cancel => AppCommand::QuickSelectCancel,
        };
        action_dispatch.dispatch(AppCommandRequest::popup(command, generation));
        ActionOutcome::Consumed
    });

    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };
    let mut shortcuts = ShortcutMap::new()
        .bind(
            KeyChord::new(Key::Backspace, Modifiers::default()),
            QuickSelectShortcut::Backspace,
        )
        .bind(
            KeyChord::new(Key::Backspace, shift),
            QuickSelectShortcut::Backspace,
        )
        .bind(
            KeyChord::new(Key::Escape, Modifiers::default()),
            QuickSelectShortcut::Cancel,
        )
        .bind(
            KeyChord::new(Key::Character('c'), ctrl),
            QuickSelectShortcut::Cancel,
        );
    for ch in 'a'..='z' {
        shortcuts = shortcuts
            .bind(
                KeyChord::new(Key::Character(ch), Modifiers::default()),
                QuickSelectShortcut::Key { ch, paste: false },
            )
            .bind(
                KeyChord::new(Key::Character(ch), shift),
                QuickSelectShortcut::Key { ch, paste: true },
            );
    }

    let pane_rect = overlay.pane_rect();
    let pane_size = pane_rect.size();
    let pane_w = pane_size.width.max(1.0);
    let pane_h = pane_size.height.max(1.0);
    let offset_x = pane_rect.min.x.max(0.0);
    let offset_y = pane_rect.min.y.max(0.0);

    let status_pill = status_pill_view(overlay.prefix(), &tokens, &glass, accent_color);

    let dismiss_dispatch = dispatcher;
    let body = harbor_widget::view! {
        actions
            => shortcuts
            => Focus::new()
                .focus_handle(overlay.focus())
                .keyed("quick-select-focus-anchor")
            => Padding::new(Insets {
                left: offset_x,
                top: offset_y,
                right: 0.0,
                bottom: 0.0,
            })
            .expect("valid quick select pane offset")
            => SizedBox::new(Size::new(pane_w, pane_h))
                .expect("valid quick select pane size")
                .keyed("quick-select-pane-box")
            => Align::new(Alignment2D::BOTTOM_RIGHT)
                .loose()
                .insets(Insets::all(12.0))
                .expect("valid quick select status insets")
                => status_pill;
    };

    harbor_widget::view! {
        ModalOverlay::new()
            .alignment(Alignment2D::TOP_LEFT)
            .insets(Insets::all(0.0))
            .expect("valid quick select zero modal insets")
            .barrier(true)
            .barrier_color(Color::TRANSPARENT)
            .expect("valid barrier color")
            .block_scroll(true)
            .dismiss_on_escape(true)
            .on_dismiss(move || {
                dismiss_dispatch.dispatch(AppCommandRequest::popup(
                    AppCommand::QuickSelectCancel,
                    generation,
                ));
            })
            .keyed(format!("quick-select-modal-{generation}")) => {
            body;
        }
    }
}

fn status_pill_view(
    prefix: &str,
    tokens: &ProductTokens,
    glass: &GlassAppearance,
    accent: Color,
) -> View {
    let prefix_label = (!prefix.is_empty()).then(|| format!("{prefix}_"));
    let hint_pair = |key: &str, action: &str| {
        let key_owned = key.to_owned();
        let action_owned = action.to_owned();
        harbor_widget::view! {
            Row::new()
                .cross_axis_alignment(CrossAxisAlignment::Center)
                .gap(4.0)
                .expect("valid hint pair gap") => {
                TextLabel::new(key_owned)
                    .scale(0.84)
                    .expect("valid hint key scale")
                    .foreground(tokens.foreground)
                    .expect("valid hint key fg");
                TextLabel::new(action_owned)
                    .scale(0.84)
                    .expect("valid hint action scale")
                    .foreground(tokens.secondary)
                    .expect("valid hint action fg");
            }
        }
    };

    harbor_widget::view! {
        (*glass)
            .glass_panel()
            .padding_symmetric(12.0, 6.0)
            .keyed("quick-select-status-pill")
            => Row::new()
                .cross_axis_alignment(CrossAxisAlignment::Center)
                .gap(10.0)
                .expect("valid status pill gap") => {
                TextLabel::new("Quick Select")
                    .scale(0.86)
                    .expect("valid status title scale")
                    .foreground(accent)
                    .expect("valid status title fg");
                if let Some(prefix_text) = prefix_label {
                    TextLabel::new(prefix_text)
                        .scale(0.88)
                        .expect("valid prefix scale")
                        .foreground(accent)
                        .expect("valid prefix fg");
                }
                hint_pair("a-z", "copy");
                TextLabel::new("·")
                    .scale(0.84)
                    .expect("valid separator scale")
                    .foreground(tokens.muted)
                    .expect("valid separator fg");
                hint_pair("Shift", "paste");
                TextLabel::new("·")
                    .scale(0.84)
                    .expect("valid separator scale")
                    .foreground(tokens.muted)
                    .expect("valid separator fg");
                hint_pair("Esc", "cancel");
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::tab_workspace;
    use harbor_app::overlay::quick_select::QuickSelectBadge;
    use harbor_app::tab_model::{PaneBinding, PaneId, SessionId, TabId, TabSnapshot};
    use harbor_app::terminal_view::TerminalWidgetBridge;
    use harbor_terminal::snapshot::DirtyRange;
    use harbor_widget::{
        ext::{ExternalDrawId, KeyboardEvent, UiEvent, Viewport},
        runtime::Runtime,
    };
    use std::sync::{Arc, atomic::AtomicBool};
    use std::time::Instant;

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
            unread: false,
            draw_id: ExternalDrawId::new(1),
            working_directory: None,
            shell_integration: None,
            command_status: None,
            command_duration_ms: None,
            progress: harbor_app::tab_model::ProgressState::Hidden,
            program_status: None,
            needs_attention: false,
            active: true,
            pane_count: 1,
            maximized: false,
            broadcast_input: false,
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

    fn find_keyed_rect(runtime: &Runtime, key: &str) -> Option<Rect> {
        let mut pending = vec![runtime.root_id().unwrap()];
        while let Some(id) = pending.pop() {
            let fiber = runtime.arena().get(id).unwrap();
            if fiber.key().is_some_and(|candidate| candidate.text() == key) {
                return fiber.layout_rect();
            }
            pending.extend_from_slice(fiber.children());
        }
        None
    }

    #[test]
    fn quick_select_overlay_mounts_typographic_pill_and_routes_copy_paste_backspace_and_cancel() {
        let (ui, mut runtime) = mounted_workspace(900, 600);
        let pane_rect = Rect::from_min_size(Point::new(220.0, 10.0), Size::new(660.0, 560.0));
        let badges = vec![
            QuickSelectBadge {
                label: "a".to_owned(),
                text: "https://example.test".to_owned(),
                spans: vec![DirtyRange {
                    row: 0,
                    start_col: 0,
                    end_col: 20,
                }],
            },
            QuickSelectBadge {
                label: "sa".to_owned(),
                text: "/tmp/file.rs".to_owned(),
                spans: vec![DirtyRange {
                    row: 1,
                    start_col: 0,
                    end_col: 12,
                }],
            },
        ];
        let (generation, focus) = ui.open_quick_select(SessionId(1), pane_rect, badges);
        runtime.request_focus(&focus);
        runtime.update(Instant::now());

        let pane_box_rect =
            find_keyed_rect(&runtime, "quick-select-pane-box").expect("pane box rect");
        assert!((pane_box_rect.min.x - 220.0).abs() < 0.5);
        assert!((pane_box_rect.min.y - 10.0).abs() < 0.5);
        assert!(find_keyed_rect(&runtime, "quick-select-status-pill").is_some());

        // Lowercase 'a' dispatches QuickSelectKey { ch: 'a', paste: false }.
        press(&mut runtime, Key::Character('a'), Modifiers::default());
        let actions = ui.drain_actions();
        assert_eq!(actions.len(), 1);
        assert_eq!(
            actions[0].command,
            AppCommand::QuickSelectKey {
                ch: 'a',
                paste: false,
            }
        );
        assert!(ui.popup_request_is_current(actions[0]));

        // Shift+'a' (or uppercase 'A' with shift) dispatches paste=true.
        press(
            &mut runtime,
            Key::Character('A'),
            Modifiers {
                shift: true,
                ..Modifiers::default()
            },
        );
        let actions = ui.drain_actions();
        assert_eq!(actions.len(), 1);
        assert_eq!(
            actions[0].command,
            AppCommand::QuickSelectKey {
                ch: 'a',
                paste: true,
            }
        );

        // Backspace dispatches QuickSelectBackspace.
        press(&mut runtime, Key::Backspace, Modifiers::default());
        let actions = ui.drain_actions();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].command, AppCommand::QuickSelectBackspace);

        // Ctrl+C dispatches QuickSelectCancel.
        press(
            &mut runtime,
            Key::Character('c'),
            Modifiers {
                ctrl: true,
                ..Modifiers::default()
            },
        );
        let actions = ui.drain_actions();
        assert_eq!(actions.len(), 1);
        assert_eq!(actions[0].command, AppCommand::QuickSelectCancel);

        // Unmatched digit key does not dispatch any AppCommand and does not leak to terminal.
        press(&mut runtime, Key::Character('1'), Modifiers::default());
        assert!(ui.drain_actions().is_empty());

        let _ = generation;
    }

    #[test]
    fn inactive_quick_select_does_not_intercept_normal_keys() {
        let (ui, mut runtime) = mounted_workspace(900, 600);
        runtime.request_focus(&ui.terminal_focus());
        runtime.update(Instant::now());

        assert!(!ui.quick_select_is_open());
        press(&mut runtime, Key::Character('a'), Modifiers::default());
        press(
            &mut runtime,
            Key::Character('A'),
            Modifiers {
                shift: true,
                ..Modifiers::default()
            },
        );
        press(&mut runtime, Key::Backspace, Modifiers::default());
        assert!(ui.drain_actions().is_empty());
    }
}
