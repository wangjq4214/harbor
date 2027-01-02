//! In-window Vi / Copy mode modal input router and minimalist typographic status pill.

use crate::appearance::{
    GlassAppearance, SurfaceTier,
    design_system::{self as design, ProductTokens},
};
use harbor_app::{
    command::{AppCommand, AppCommandRequest, CopyModeCommand},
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
    let glass = GlassAppearance::for_tier(SurfaceTier::CompactHud, effective_appearance);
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
            AppCommand::CopyMode(CopyModeCommand::Key(key)),
            generation,
        ));
        ActionOutcome::Consumed
    });

    let status_pill = status_pill_view(overlay.projection(), &tokens, &glass, accent_color);
    let dismiss_dispatch = dispatcher;
    let shortcuts = copy_mode_shortcuts();
    crate::pane_modal::pane_modal_overlay(
        crate::pane_modal::PaneModalOverlayProps {
            key_prefix: "copy-mode",
            generation,
            pane_rect: overlay.pane_rect(),
            focus_handle: overlay.focus(),
            dismiss_on_escape: false,
            status_pill,
        },
        move |inner| {
            harbor_widget::view! {
                actions => shortcuts => inner;
            }
        },
        move || {
            dismiss_dispatch.dispatch(AppCommandRequest::popup(
                AppCommand::CopyMode(CopyModeCommand::Exit),
                generation,
            ));
        },
    )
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
    let badge = (!pending.is_empty()).then_some((pending, design::TextRole::Caption.scale()));
    let line_label = Some(format!(
        "L{}/{}",
        projection.cursor_line_1based,
        projection.total_lines.max(1)
    ));
    crate::pane_modal::typographic_status_pill(
        glass,
        tokens,
        crate::pane_modal::StatusPillProps {
            key: "copy-mode-status-pill",
            title: mode_label,
            accent,
            badge,
            line_label,
            hints: &[
                ("hjkl", "move"),
                ("v/V/^V", "select"),
                ("y", "yank"),
                ("q", "exit"),
            ],
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane_modal::test_support::{find_keyed_rect, mounted_workspace, press};
    use harbor_app::tab_model::SessionId;
    use std::time::Instant;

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
            assert_eq!(
                actions[0].command,
                AppCommand::CopyMode(CopyModeCommand::Key(expected))
            );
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
