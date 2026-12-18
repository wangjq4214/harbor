//! Tab rail presentation and tab-specific controls.

use crate::appearance::design_system::{self as design, ProductTokens};
use harbor_app::{
    command::{AppCommand, AppCommandRequest},
    tab_manager::{CommandStatus, TabSnapshot},
    tab_view::{RailPresentation, TabCommand, TabUiController, TabUiState},
    workspace::{ResolvedAppearance, ResolvedAppearancePreset},
};
use harbor_widget::{
    Align, Alignment2D, Axis, Border, BorderRadius, BoxDecoration, ClipBehavior, Column,
    ComponentExt as _, ConstrainedBox, ControlColors, ControlStyle, CrossAxisAlignment,
    DecoratedBox, Dispatcher, Expanded, Flex, FlexOptions, Icon, IconButton, Insets,
    InteractionState, InteractiveRegion, LucideIcon, Row, ScrollView, Separator, SizedBox, Stack,
    layout::Size,
    scene::primitive::Color,
    view::{BuildCx, Component, View},
    widgets::{Tooltip, padding::Padding, text_label::TextLabel},
};

pub(crate) fn tab_rail(
    cx: &mut BuildCx,
    state: &TabUiState,
    controller: &TabUiController,
    dispatcher: Dispatcher<AppCommandRequest>,
    appearance: ResolvedAppearance,
) -> View {
    let tokens = ProductTokens::resolve(appearance);
    let compact = state.presentation == RailPresentation::Compact;
    let actions = [
        (
            LucideIcon::Plus,
            "New terminal",
            AppCommandRequest::rail(TabCommand::New),
            "new-terminal",
        ),
        (
            LucideIcon::ChevronDown,
            "New from profile",
            AppCommandRequest::shortcut(AppCommand::OpenProfileChooser),
            "new-profile",
        ),
        (
            LucideIcon::Check,
            "Save preset",
            AppCommandRequest::shortcut(AppCommand::SaveCurrentSession),
            "save-profile",
        ),
    ]
    .map(|(icon, label, request, key)| {
        rail_action(cx, icon, label, request, dispatcher.clone(), &tokens).keyed(key)
    });
    let action_options = FlexOptions {
        gap: 4.0,
        cross_axis_alignment: CrossAxisAlignment::Center,
        ..Default::default()
    };
    harbor_widget::view! { SizedBox::width(state.presentation.width()) => {
        Column::with_options(FlexOptions { cross_axis_alignment: CrossAxisAlignment::Stretch, ..Default::default() }) => {
            Expanded::new() => {
                ScrollView::new().controller(controller.scroll().clone()) => {
                    Padding::new(Insets { top: 0.0, right: 6.0, bottom: 4.0, left: 6.0 }) => {
                        Column::with_options(FlexOptions { gap: 4.0, cross_axis_alignment: CrossAxisAlignment::Stretch, ..Default::default() }) => {
                            for snapshot in state.snapshots.iter() {
                                tab_row(cx, snapshot, state.presentation, controller, dispatcher.clone(), &tokens);
                            }
                        }
                    }
                }
            }
            Padding::new(Insets { top: 0.0, right: 6.0, bottom: 0.0, left: 6.0 }) => {
                Separator::horizontal().color(tokens.divider).expect("valid separator color");
            }
            Padding::all(6.0) => {
                // Keep the same keyed controls mounted when only orientation changes.
                Flex::with_options(if compact { Axis::Vertical } else { Axis::Horizontal }, action_options).expect("valid action layout") => {
                    for action in actions { action; }
                }
            }
        }
    } }
}

fn tab_row(
    cx: &mut BuildCx,
    snapshot: &TabSnapshot,
    presentation: RailPresentation,
    controller: &TabUiController,
    dispatcher: Dispatcher<AppCommandRequest>,
    tokens: &ProductTokens,
) -> impl Component + use<> {
    let id = snapshot.id;
    let title = snapshot.title.clone();
    let compact = presentation == RailPresentation::Compact;
    let unread = snapshot.unread;
    let command_status = snapshot.command_status;
    let icon = if unread {
        LucideIcon::Dot
    } else {
        LucideIcon::Terminal
    };
    let select_dispatcher = dispatcher.clone();
    let style = rail_style(cx, compact, tokens);
    let tokens_copy = *tokens;
    let region = InteractiveRegion::new()
        .style(style.clone()).expect("valid control style")
        .selected(snapshot.active)
        .focus_handle(controller.tab_focus(id).expect("live tab has a focus handle"))
        .on_activate(move |_| {
            select_dispatcher.dispatch(AppCommandRequest::rail(TabCommand::Activate(id)));
        })
        .child_with(move |cx, state| {
            let color = style.resolve_state(&state).foreground;
            if compact {
                return harbor_widget::view! {
                    Align::new(Alignment2D::CENTER) => {
                        SizedBox::new(Size::new(24.0, 24.0)) => {
                            Stack::new() => {
                                Icon::new(LucideIcon::Terminal).size(20.0).expect("valid icon size").foreground(color).expect("valid color");
                                if unread {
                                    Padding::new(Insets { top: 0.0, right: 0.0, bottom: 12.0, left: 12.0 }) => {
                                        Icon::new(LucideIcon::Dot).size(12.0).expect("valid icon size").foreground(color).expect("valid color");
                                    }
                                }
                                if let Some(status) = command_status {
                                    Padding::new(Insets { top: 12.0, right: 0.0, bottom: 0.0, left: 12.0 }) => {
                                        Icon::new(LucideIcon::Dot).size(10.0).expect("valid icon size").foreground(command_status_color(status, color, &tokens_copy)).expect("valid color");
                                    }
                                }
                            }
                        }
                    }
                };
            }
            harbor_widget::view! {
                Row::with_options(FlexOptions { gap: 8.0, cross_axis_alignment: CrossAxisAlignment::Center, ..Default::default() }) => {
                    SizedBox::width(24.0) => {
                        Icon::new(icon).size(20.0).expect("valid icon size").foreground(color).expect("valid color");
                    }
                    Expanded::new() => {
                        Row::with_options(FlexOptions { gap: 4.0, cross_axis_alignment: CrossAxisAlignment::Center, ..Default::default() }) => {
                            Expanded::new() => {
                                DecoratedBox::new(BoxDecoration::new()).clip_behavior(ClipBehavior::HardEdge) => {
                                    TextLabel::new(title.clone()).foreground(color).expect("valid color").ellipsis();
                                }
                            }
                            if let Some(status) = command_status {
                                command_status_badge(status, color, &tokens_copy);
                            }
                        }
                    }
                    close_tab_button(cx, id, state, dispatcher.clone(), &tokens_copy);
                }
            }
        });
    Tooltip::new(snapshot.title.clone())
        .child(region)
        .keyed(format!("terminal-tab-{id}"))
}

fn rail_style(cx: &BuildCx, compact: bool, tokens: &ProductTokens) -> ControlStyle {
    let mut style = cx.theme().button.clone();
    let foreground = tokens.foreground;
    let is_hc = tokens.appearance.preset == ResolvedAppearancePreset::HighContrast;
    let tint = |alpha| Color {
        a: alpha,
        ..foreground
    };
    let colors = |alpha, border| ControlColors {
        background: if is_hc && alpha > 0.0 {
            Color {
                a: alpha,
                ..tokens.accent
            }
        } else {
            tint(alpha)
        },
        border,
        foreground,
    };
    style.min_height = 34.0;
    style.horizontal_padding = if compact { 3.0 } else { 6.0 };
    style.border_width = if is_hc { 1.5 } else { 0.0 };
    style.radius = design::RAIL_ROW_RADIUS;
    style.normal_backdrop = None;
    style.selected_backdrop = None;
    style.hovered_backdrop = None;
    style.normal = colors(0.0, Color::TRANSPARENT);
    style.hovered = colors(
        tokens.rail_hover_alpha,
        if is_hc {
            tokens.border_subtle
        } else {
            Color::TRANSPARENT
        },
    );
    style.pressed = colors(
        tokens.rail_pressed_alpha,
        if is_hc {
            tokens.border_strong
        } else {
            Color::TRANSPARENT
        },
    );
    style.selected = colors(
        tokens.rail_selected_alpha,
        if is_hc {
            tokens.border_strong
        } else {
            Color::TRANSPARENT
        },
    );
    style.focus_ring = tokens.focus_ring;
    style.pressed_feedback = !tokens.appearance.reduced_motion;
    style
}

fn rail_action(
    cx: &BuildCx,
    icon: LucideIcon,
    label: &'static str,
    request: AppCommandRequest,
    dispatcher: Dispatcher<AppCommandRequest>,
    tokens: &ProductTokens,
) -> impl Component + use<> {
    let mut style = rail_style(cx, true, tokens);
    style.min_height = 32.0;
    style.horizontal_padding = 0.0;
    Tooltip::new(label).child(
        SizedBox::new(Size::new(32.0, 32.0))
            .expect("valid action size")
            .child(
                IconButton::new(icon, label)
                    .style(style)
                    .expect("valid control style")
                    .icon_size(18.0)
                    .expect("valid icon size")
                    .on_click(move |_| dispatcher.dispatch(request)),
            ),
    )
}

fn close_tab_button(
    cx: &mut BuildCx,
    id: harbor_app::tab_manager::TabId,
    row_state: InteractionState,
    dispatcher: Dispatcher<AppCommandRequest>,
    tokens: &ProductTokens,
) -> impl Component + use<> {
    let mut style = rail_style(cx, true, tokens);
    style.min_height = 24.0;
    style.horizontal_padding = 0.0;
    style.radius = 4.0;
    let foreground = style.normal.foreground;
    let visible = row_state.selected || row_state.hovered || row_state.focused;
    // Width is fixed; height remains a cap, not a second fixed dimension.
    ConstrainedBox::new()
        .min_width(20.0)
        .max_width(20.0)
        .max_height(24.0)
        .child(
            IconButton::new(LucideIcon::X, "Close tab")
                .style(style)
                .expect("valid control style")
                .icon_size(16.0)
                .expect("valid size")
                .foreground_with(move |state| {
                    if visible || state.focused {
                        foreground
                    } else {
                        Color::TRANSPARENT
                    }
                })
                .on_click(move |_| dispatcher.dispatch(AppCommandRequest::close_rail(id))),
        )
}

fn command_status_color(
    status: CommandStatus,
    base_foreground: Color,
    tokens: &ProductTokens,
) -> Color {
    match status {
        CommandStatus::Running => tokens.status_running,
        CommandStatus::Finished(Some(0)) => tokens.status_success,
        CommandStatus::Finished(Some(_)) => tokens.status_error,
        CommandStatus::Finished(None) => Color {
            a: 0.72,
            ..base_foreground
        },
    }
}

fn command_status_badge(
    status: CommandStatus,
    base_foreground: Color,
    tokens: &ProductTokens,
) -> View {
    let fg = command_status_color(status, base_foreground, tokens);
    let mut decoration = BoxDecoration::new()
        .try_color(Color { a: 0.14, ..fg })
        .expect("valid status badge color")
        .border_radius(BorderRadius::all(4.0).expect("valid status badge radius"));
    if tokens.appearance.preset == ResolvedAppearancePreset::HighContrast {
        decoration = decoration
            .border(Border::all(fg, 1.0).expect("valid high-contrast status badge border"));
    }
    let label = match status {
        CommandStatus::Running => Some("…".to_owned()),
        CommandStatus::Finished(Some(0)) => None,
        CommandStatus::Finished(Some(code)) => Some(code.to_string()),
        CommandStatus::Finished(None) => Some("•".to_owned()),
    };
    harbor_widget::view! {
        DecoratedBox::new(decoration) => {
            Padding::new(Insets { top: 1.0, right: 4.0, bottom: 1.0, left: 4.0 }) => {
                if let Some(text) = label {
                    TextLabel::new(text).foreground(fg).expect("valid status badge color");
                } else {
                    Icon::new(LucideIcon::Check).size(12.0).expect("valid status icon size").foreground(fg).expect("valid status badge color");
                }
            }
        }
    }
}
