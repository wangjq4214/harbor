//! Shared pane-anchored transparent modal overlay and typographic status pill
//! helpers for in-pane modal modes (`copy_mode`, `quick_select`).

use crate::appearance::{
    GlassAppearance,
    design_system::{self as design, ProductTokens},
};
use harbor_widget::prelude::*;

pub(crate) struct PaneModalOverlayProps {
    pub(crate) key_prefix: &'static str,
    pub(crate) generation: u64,
    pub(crate) pane_rect: Rect,
    pub(crate) focus_handle: FocusHandle,
    pub(crate) dismiss_on_escape: bool,
    pub(crate) status_pill: View,
}

pub(crate) fn pane_modal_overlay(
    props: PaneModalOverlayProps,
    body_wrap: impl FnOnce(View) -> View,
    on_dismiss: impl Fn() + 'static,
) -> View {
    let PaneModalOverlayProps {
        key_prefix,
        generation,
        pane_rect,
        focus_handle,
        dismiss_on_escape,
        status_pill,
    } = props;
    let pane_size = pane_rect.size();
    let pane_w = pane_size.width.max(1.0);
    let pane_h = pane_size.height.max(1.0);
    let offset_x = pane_rect.min.x.max(0.0);
    let offset_y = pane_rect.min.y.max(0.0);
    let inner = harbor_widget::view! {
        Focus::new()
            .focus_handle(focus_handle)
            .keyed(format!("{key_prefix}-focus-anchor"))
            => Padding::new(Insets {
                left: offset_x,
                top: offset_y,
                right: 0.0,
                bottom: 0.0,
            })
            .expect("valid pane modal offset")
            => SizedBox::new(Size::new(pane_w, pane_h))
                .expect("valid pane modal size")
                .keyed(format!("{key_prefix}-pane-box"))
            => Align::new(Alignment2D::BOTTOM_RIGHT)
                .loose()
                .insets(Insets::all(design::SPACE_3))
                .expect("valid pane modal status insets")
                => status_pill;
    };
    let body = body_wrap(inner);

    harbor_widget::view! {
        ModalOverlay::new()
            .alignment(Alignment2D::TOP_LEFT)
            .insets(Insets::default())
            .expect("valid pane modal zero insets")
            .barrier(true)
            .barrier_color(Color::TRANSPARENT)
            .expect("valid barrier color")
            .block_scroll(true)
            .dismiss_on_escape(dismiss_on_escape)
            .on_dismiss(on_dismiss)
            .keyed(format!("{key_prefix}-modal-{generation}")) => {
            body;
        }
    }
}

pub(crate) struct StatusPillProps<'a> {
    pub(crate) key: &'static str,
    pub(crate) title: &'a str,
    pub(crate) accent: Color,
    pub(crate) badge: Option<(String, f32)>,
    pub(crate) line_label: Option<String>,
    pub(crate) hints: &'a [(&'static str, &'static str)],
}

pub(crate) fn typographic_status_pill(
    glass: &GlassAppearance,
    tokens: &ProductTokens,
    props: StatusPillProps<'_>,
) -> View {
    let mut row = Row::new()
        .cross_axis_alignment(CrossAxisAlignment::Center)
        .gap(design::SPACE_2)
        .expect("valid status pill gap")
        .push_child(
            TextLabel::new(props.title.to_owned())
                .scale(design::TextRole::Caption.scale())
                .expect("valid status title scale")
                .foreground(props.accent)
                .expect("valid status title fg"),
        );
    if let Some((badge_text, badge_scale)) = props.badge {
        row = row.push_child(
            TextLabel::new(badge_text)
                .scale(badge_scale)
                .expect("valid status badge scale")
                .foreground(props.accent)
                .expect("valid status badge fg"),
        );
    }
    if let Some(line_text) = props.line_label {
        row = row.push_child(
            TextLabel::new(line_text)
                .scale(design::TextRole::Caption.scale())
                .expect("valid status line scale")
                .foreground(tokens.secondary)
                .expect("valid status line fg"),
        );
    }
    for (idx, &(key_text, action_text)) in props.hints.iter().enumerate() {
        if idx > 0 {
            row = row.push_child(
                TextLabel::new("·")
                    .scale(design::TextRole::Caption.scale())
                    .expect("valid separator scale")
                    .foreground(tokens.muted)
                    .expect("valid separator fg"),
            );
        }
        let pair = harbor_widget::view! {
            Row::new()
                .cross_axis_alignment(CrossAxisAlignment::Center)
                .gap(design::SPACE_1)
                .expect("valid hint pair gap") => {
                TextLabel::new(key_text)
                    .scale(design::TextRole::Caption.scale())
                    .expect("valid hint key scale")
                    .foreground(tokens.foreground)
                    .expect("valid hint key fg");
                TextLabel::new(action_text)
                    .scale(design::TextRole::Caption.scale())
                    .expect("valid hint action scale")
                    .foreground(tokens.secondary)
                    .expect("valid hint action fg");
            }
        };
        row = row.push_child(pair);
    }

    harbor_widget::view! {
        (*glass)
            .glass_panel()
            .padding_symmetric(design::SPACE_3, 6.0)
            .keyed(props.key)
            => row;
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use crate::workspace::tab_workspace;
    use harbor_app::tab_model::{PaneBinding, PaneId, SessionId, TabId, TabSnapshot};
    use harbor_app::terminal_view::TerminalWidgetBridge;
    use harbor_app::workspace::WorkspaceUiController;
    use harbor_widget::{
        ext::{ExternalDrawId, Key, KeyboardEvent, Modifiers, UiEvent, Viewport},
        layout::Rect,
        runtime::Runtime,
    };
    use std::sync::{Arc, atomic::AtomicBool};
    use std::time::Instant;

    pub(crate) fn mounted_workspace(width: u32, height: u32) -> (WorkspaceUiController, Runtime) {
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

    pub(crate) fn press(runtime: &mut Runtime, key: Key, modifiers: Modifiers) {
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(key, modifiers)));
        runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_up(key, modifiers)));
        runtime.update(Instant::now());
    }

    pub(crate) fn find_keyed_rect(runtime: &Runtime, key: &str) -> Option<Rect> {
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
}
