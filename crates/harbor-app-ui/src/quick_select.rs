//! In-window Quick Select / Hints modal input router and typographic status pill.

use crate::appearance::{
    GlassAppearance, SurfaceTier,
    design_system::{self as design, ProductTokens},
};
use harbor_app::{
    command::{AppCommand, AppCommandRequest, QuickSelectCommand},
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
    let glass = GlassAppearance::for_tier(SurfaceTier::CompactHud, effective_appearance);
    let accent = ui.terminal_palette().normal[3].components();
    let accent_color = Color::from_srgb(accent[0], accent[1], accent[2], 1.0);
    let dispatcher = ui.dispatcher();

    let action_dispatch = dispatcher.clone();
    let actions = ActionHandler::new(move |action: QuickSelectShortcut| {
        let command = match action {
            QuickSelectShortcut::Key { ch, paste } => {
                AppCommand::QuickSelect(QuickSelectCommand::Key { ch, paste })
            }
            QuickSelectShortcut::Backspace => {
                AppCommand::QuickSelect(QuickSelectCommand::Backspace)
            }
            QuickSelectShortcut::Cancel => AppCommand::QuickSelect(QuickSelectCommand::Cancel),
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

    let status_pill = status_pill_view(overlay.prefix(), &tokens, &glass, accent_color);
    let dismiss_dispatch = dispatcher;
    crate::pane_modal::pane_modal_overlay(
        crate::pane_modal::PaneModalOverlayProps {
            key_prefix: "quick-select",
            generation,
            pane_rect: overlay.pane_rect(),
            focus_handle: overlay.focus(),
            dismiss_on_escape: true,
            status_pill,
        },
        move |inner| {
            harbor_widget::view! {
                actions => shortcuts => inner;
            }
        },
        move || {
            dismiss_dispatch.dispatch(AppCommandRequest::popup(
                AppCommand::QuickSelect(QuickSelectCommand::Cancel),
                generation,
            ));
        },
    )
}

fn status_pill_view(
    prefix: &str,
    tokens: &ProductTokens,
    glass: &GlassAppearance,
    accent: Color,
) -> View {
    let badge =
        (!prefix.is_empty()).then(|| (format!("{prefix}_"), design::TextRole::Numeric.scale()));
    crate::pane_modal::typographic_status_pill(
        glass,
        tokens,
        crate::pane_modal::StatusPillProps {
            key: "quick-select-status-pill",
            title: "Quick Select",
            accent,
            badge,
            line_label: None,
            hints: &[("a-z", "copy"), ("Shift", "paste"), ("Esc", "cancel")],
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pane_modal::test_support::{find_keyed_rect, mounted_workspace, press};
    use harbor_app::overlay::quick_select::QuickSelectBadge;
    use harbor_app::tab_model::SessionId;
    use harbor_terminal::snapshot::DirtyRange;
    use std::time::Instant;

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
            AppCommand::QuickSelect(QuickSelectCommand::Key {
                ch: 'a',
                paste: false,
            })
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
            AppCommand::QuickSelect(QuickSelectCommand::Key {
                ch: 'a',
                paste: true,
            })
        );

        // Backspace dispatches QuickSelectBackspace.
        press(&mut runtime, Key::Backspace, Modifiers::default());
        let actions = ui.drain_actions();
        assert_eq!(actions.len(), 1);
        assert_eq!(
            actions[0].command,
            AppCommand::QuickSelect(QuickSelectCommand::Backspace)
        );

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
        assert_eq!(
            actions[0].command,
            AppCommand::QuickSelect(QuickSelectCommand::Cancel)
        );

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
