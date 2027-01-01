//! In-window Vi / Copy mode modal input router and minimalist typographic status pill.

use crate::appearance::{GlassAppearance, design_system::ProductTokens};
use harbor_app::{
    command::{AppCommand, AppCommandRequest},
    overlay::copy_mode::{
        CopyModeKey, CopyModeOverlayState, CopyModePendingOperator, CopyModeProjection,
        CopyModeVisualKind,
    },
    overlay::popups::Popup,
    workspace::{ResolvedAppearance, WorkspaceUiController},
};
use harbor_widget::ext::Key;
use harbor_widget::prelude::*;

pub(crate) fn render_with_appearance(
    _cx: &mut BuildCx,
    ui: &WorkspaceUiController,
    overlay: &CopyModeOverlayState,
    generation: u64,
    appearance: ResolvedAppearance,
) -> View {
    let overlay = overlay.clone();
    let ui = ui.clone();
    (move |cx: &mut BuildCx| panel(&overlay, cx, &ui, generation, appearance))
        .keyed(format!("copy-mode-owner-{generation}"))
        .into_child_view()
}

fn copy_mode_shortcuts() -> ShortcutMap<CopyModeKey> {
    let none = Modifiers::default();
    let shift = Modifiers {
        shift: true,
        ..Modifiers::default()
    };
    let ctrl = Modifiers {
        ctrl: true,
        ..Modifiers::default()
    };

    let mut map = ShortcutMap::new()
        // Basic directional motions.
        .bind(KeyChord::new(Key::Character('h'), none), CopyModeKey::Left)
        .bind(KeyChord::new(Key::ArrowLeft, none), CopyModeKey::Left)
        .bind(KeyChord::new(Key::Character('j'), none), CopyModeKey::Down)
        .bind(KeyChord::new(Key::ArrowDown, none), CopyModeKey::Down)
        .bind(KeyChord::new(Key::Character('k'), none), CopyModeKey::Up)
        .bind(KeyChord::new(Key::ArrowUp, none), CopyModeKey::Up)
        .bind(KeyChord::new(Key::Character('l'), none), CopyModeKey::Right)
        .bind(KeyChord::new(Key::ArrowRight, none), CopyModeKey::Right)
        // Line motions.
        .bind(KeyChord::new(Key::Home, none), CopyModeKey::LineStart)
        .bind(
            KeyChord::new(Key::Character('^'), none),
            CopyModeKey::FirstNonBlank,
        )
        .bind(
            KeyChord::new(Key::Character('^'), shift),
            CopyModeKey::FirstNonBlank,
        )
        .bind(
            KeyChord::new(Key::Character('6'), shift),
            CopyModeKey::FirstNonBlank,
        )
        .bind(
            KeyChord::new(Key::Character('$'), none),
            CopyModeKey::LineEnd,
        )
        .bind(
            KeyChord::new(Key::Character('$'), shift),
            CopyModeKey::LineEnd,
        )
        .bind(
            KeyChord::new(Key::Character('4'), shift),
            CopyModeKey::LineEnd,
        )
        .bind(KeyChord::new(Key::End, none), CopyModeKey::LineEnd)
        // Word and WORD motions.
        .bind(
            KeyChord::new(Key::Character('w'), none),
            CopyModeKey::WordForward,
        )
        .bind(
            KeyChord::new(Key::Character('b'), none),
            CopyModeKey::WordBackward,
        )
        .bind(
            KeyChord::new(Key::Character('e'), none),
            CopyModeKey::WordEnd,
        )
        .bind(
            KeyChord::new(Key::Character('w'), shift),
            CopyModeKey::BigWordForward,
        )
        .bind(
            KeyChord::new(Key::Character('b'), shift),
            CopyModeKey::BigWordBackward,
        )
        .bind(
            KeyChord::new(Key::Character('e'), shift),
            CopyModeKey::BigWordEnd,
        )
        // Viewport jumps.
        .bind(
            KeyChord::new(Key::Character('h'), shift),
            CopyModeKey::ViewportTop,
        )
        .bind(
            KeyChord::new(Key::Character('m'), shift),
            CopyModeKey::ViewportMiddle,
        )
        .bind(
            KeyChord::new(Key::Character('l'), shift),
            CopyModeKey::ViewportBottom,
        )
        // Scrollback and page motions.
        .bind(
            KeyChord::new(Key::Character('g'), none),
            CopyModeKey::PendingG,
        )
        .bind(
            KeyChord::new(Key::Character('g'), shift),
            CopyModeKey::BottomOrLine,
        )
        .bind(
            KeyChord::new(Key::Character('u'), ctrl),
            CopyModeKey::HalfPageUp,
        )
        .bind(
            KeyChord::new(Key::Character('d'), ctrl),
            CopyModeKey::HalfPageDown,
        )
        .bind(
            KeyChord::new(Key::Character('b'), ctrl),
            CopyModeKey::PageUp,
        )
        .bind(KeyChord::new(Key::PageUp, none), CopyModeKey::PageUp)
        .bind(
            KeyChord::new(Key::Character('f'), ctrl),
            CopyModeKey::PageDown,
        )
        .bind(KeyChord::new(Key::PageDown, none), CopyModeKey::PageDown)
        // Visual selection, swap, yank, cancel, exit.
        .bind(
            KeyChord::new(Key::Character('v'), none),
            CopyModeKey::ToggleVisualChar,
        )
        .bind(
            KeyChord::new(Key::Character('v'), shift),
            CopyModeKey::ToggleVisualLine,
        )
        .bind(
            KeyChord::new(Key::Character('v'), ctrl),
            CopyModeKey::ToggleVisualBlock,
        )
        .bind(
            KeyChord::new(Key::Character('o'), none),
            CopyModeKey::SwapAnchor,
        )
        .bind(KeyChord::new(Key::Character('y'), none), CopyModeKey::Yank)
        .bind(KeyChord::new(Key::Enter, none), CopyModeKey::ConfirmYank)
        .bind(KeyChord::new(Key::Escape, none), CopyModeKey::Escape)
        .bind(KeyChord::new(Key::Character('q'), none), CopyModeKey::Exit)
        .bind(KeyChord::new(Key::Character('c'), ctrl), CopyModeKey::Exit);

    for d in 0u8..=9 {
        let ch = char::from(b'0' + d);
        map = map.bind(
            KeyChord::new(Key::Character(ch), none),
            CopyModeKey::Digit(d),
        );
    }
    map
}

fn panel(
    overlay: &CopyModeOverlayState,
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
    let palette = ui.terminal_palette();
    let accent_rgb = match overlay.projection().visual {
        Some(CopyModeVisualKind::Block) => palette.normal[5].components(),
        Some(CopyModeVisualKind::Line | CopyModeVisualKind::Character) => {
            palette.normal[6].components()
        }
        None => palette.normal[3].components(),
    };
    let accent_color = Color::from_srgb(accent_rgb[0], accent_rgb[1], accent_rgb[2], 1.0);
    let dispatcher = ui.dispatcher();

    let action_dispatch = dispatcher.clone();
    let actions = ActionHandler::new(move |key: CopyModeKey| {
        action_dispatch.dispatch(AppCommandRequest::popup(
            AppCommand::CopyModeKey(key),
            generation,
        ));
        ActionOutcome::Consumed
    });

    let pane_rect = overlay.pane_rect();
    let pane_size = pane_rect.size();
    let pane_w = pane_size.width.max(1.0);
    let pane_h = pane_size.height.max(1.0);
    let offset_x = pane_rect.min.x.max(0.0);
    let offset_y = pane_rect.min.y.max(0.0);

    let status_pill = status_pill_view(overlay.projection(), &tokens, &glass, accent_color);
    let dismiss_dispatch = dispatcher;
    let body = harbor_widget::view! {
        actions
            => copy_mode_shortcuts()
            => Focus::new()
                .focus_handle(overlay.focus())
                .keyed("copy-mode-focus-anchor")
            => Padding::new(Insets {
                left: offset_x,
                top: offset_y,
                right: 0.0,
                bottom: 0.0,
            })
            .expect("valid copy mode pane offset")
            => SizedBox::new(Size::new(pane_w, pane_h))
                .expect("valid copy mode pane size")
                .keyed("copy-mode-pane-box")
            => Align::new(Alignment2D::BOTTOM_RIGHT)
                .loose()
                .insets(Insets::all(12.0))
                .expect("valid copy mode status insets")
                => status_pill;
    };

    harbor_widget::view! {
        ModalOverlay::new()
            .alignment(Alignment2D::TOP_LEFT)
            .insets(Insets::all(0.0))
            .expect("valid copy mode zero modal insets")
            .barrier(true)
            .barrier_color(Color::TRANSPARENT)
            .expect("valid barrier color")
            .block_scroll(true)
            .dismiss_on_escape(false)
            .on_dismiss(move || {
                dismiss_dispatch.dispatch(AppCommandRequest::popup(
                    AppCommand::CopyModeExit,
                    generation,
                ));
            })
            .keyed(format!("copy-mode-modal-{generation}")) => {
            body;
        }
    }
}

fn status_pill_view(
    projection: CopyModeProjection,
    tokens: &ProductTokens,
    glass: &GlassAppearance,
    accent: Color,
) -> View {
    let mode_label = match projection.visual {
        None => "COPY",
        Some(CopyModeVisualKind::Character) => "VISUAL",
        Some(CopyModeVisualKind::Line) => "V-LINE",
        Some(CopyModeVisualKind::Block) => "V-BLOCK",
    };

    let mut pending = String::new();
    if let Some(count) = projection.pending_count {
        pending.push_str(&count.to_string());
    }
    match projection.pending_operator {
        Some(CopyModePendingOperator::G) => pending.push('g'),
        Some(CopyModePendingOperator::Y) => pending.push('y'),
        None => {}
    }
    let pending_label = (!pending.is_empty()).then_some(pending);
    let line_label = format!(
        "L{}/{}",
        projection.cursor_line_1based,
        projection.total_lines.max(1)
    );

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
            .keyed("copy-mode-status-pill")
            => Row::new()
                .cross_axis_alignment(CrossAxisAlignment::Center)
                .gap(10.0)
                .expect("valid copy mode status pill gap") => {
                TextLabel::new(mode_label)
                    .scale(0.86)
                    .expect("valid copy mode title scale")
                    .foreground(accent)
                    .expect("valid copy mode title fg");
                if let Some(pending_text) = pending_label {
                    TextLabel::new(pending_text)
                        .scale(0.86)
                        .expect("valid copy mode pending scale")
                        .foreground(accent)
                        .expect("valid copy mode pending fg");
                }
                TextLabel::new(line_label)
                    .scale(0.84)
                    .expect("valid copy mode line scale")
                    .foreground(tokens.secondary)
                    .expect("valid copy mode line fg");
                hint_pair("hjkl", "move");
                TextLabel::new("·")
                    .scale(0.84)
                    .expect("valid separator scale")
                    .foreground(tokens.muted)
                    .expect("valid separator fg");
                hint_pair("v/V/^V", "select");
                TextLabel::new("·")
                    .scale(0.84)
                    .expect("valid separator scale")
                    .foreground(tokens.muted)
                    .expect("valid separator fg");
                hint_pair("y", "yank");
                TextLabel::new("·")
                    .scale(0.84)
                    .expect("valid separator scale")
                    .foreground(tokens.muted)
                    .expect("valid separator fg");
                hint_pair("q", "exit");
            }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::tab_workspace;
    use harbor_app::tab_model::{PaneBinding, PaneId, SessionId, TabId, TabSnapshot};
    use harbor_app::terminal_view::TerminalWidgetBridge;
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
    fn copy_mode_overlay_routes_motions_visual_modes_shifted_symbols_and_escape() {
        let (ui, mut runtime) = mounted_workspace(900, 600);
        let pane_rect = Rect::from_min_size(Point::new(220.0, 10.0), Size::new(660.0, 560.0));
        let proj = CopyModeProjection {
            visual: None,
            cursor_col: 0,
            cursor_row: 0,
            pending_count: None,
            pending_operator: None,
            cursor_line_1based: 1,
            total_lines: 10,
        };
        let (_gen, focus) = ui.open_copy_mode(SessionId(1), pane_rect, proj);
        runtime.request_focus(&focus);
        runtime.update(Instant::now());

        assert!(find_keyed_rect(&runtime, "copy-mode-pane-box").is_some());
        assert!(find_keyed_rect(&runtime, "copy-mode-status-pill").is_some());

        let none = Modifiers::default();
        let shift = Modifiers {
            shift: true,
            ..Modifiers::default()
        };
        let ctrl = Modifiers {
            ctrl: true,
            ..Modifiers::default()
        };

        let cases = [
            (Key::Character('h'), none, CopyModeKey::Left),
            (Key::Character('j'), none, CopyModeKey::Down),
            (Key::Character('k'), none, CopyModeKey::Up),
            (Key::Character('l'), none, CopyModeKey::Right),
            (Key::Character('v'), none, CopyModeKey::ToggleVisualChar),
            (Key::Character('V'), shift, CopyModeKey::ToggleVisualLine),
            (Key::Character('v'), ctrl, CopyModeKey::ToggleVisualBlock),
            (Key::Character('^'), shift, CopyModeKey::FirstNonBlank),
            (Key::Character('6'), shift, CopyModeKey::FirstNonBlank),
            (Key::Character('$'), shift, CopyModeKey::LineEnd),
            (Key::Character('4'), shift, CopyModeKey::LineEnd),
            (Key::Character('0'), none, CopyModeKey::Digit(0)),
            (Key::Character('5'), none, CopyModeKey::Digit(5)),
            (Key::Escape, none, CopyModeKey::Escape),
            (Key::Character('q'), none, CopyModeKey::Exit),
            (Key::Character('c'), ctrl, CopyModeKey::Exit),
        ];

        for (key, mods, expected) in cases {
            press(&mut runtime, key, mods);
            let actions = ui.drain_actions();
            assert_eq!(actions.len(), 1, "expected 1 action for {expected:?}");
            assert_eq!(actions[0].command, AppCommand::CopyModeKey(expected));
            assert!(ui.popup_request_is_current(actions[0]));
        }

        // Modal stays open on Escape until server confirms exit.
        assert!(ui.copy_mode_is_open());
    }

    #[test]
    fn inactive_copy_mode_does_not_intercept_normal_keys() {
        let (ui, mut runtime) = mounted_workspace(900, 600);
        runtime.request_focus(&ui.terminal_focus());
        runtime.update(Instant::now());

        assert!(!ui.copy_mode_is_open());
        for ch in ['h', 'j', 'k', 'l', 'v', 'y', 'o', 'q'] {
            press(&mut runtime, Key::Character(ch), Modifiers::default());
        }
        assert!(ui.drain_actions().is_empty());
    }
}
