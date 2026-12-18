//! Tab rail presentation and tab-specific controls.

use std::time::Instant;

use crate::appearance::design_system::{self as design, ProductTokens};
use harbor_app::{
    command::{AppCommand, AppCommandRequest, CommandSource, TabGroupCommand},
    tab_drag::{TabDragVisual, TabDropTarget},
    tab_manager::{CommandStatus, RailItem, TabGroupId, TabGroupSnapshot, TabSnapshot},
    tab_view::{RailPresentation, TabCommand, TabFocusPolicy, TabUiController, TabUiState},
    workspace::{ResolvedAppearance, ResolvedAppearancePreset},
};
use harbor_widget::{
    Align, Alignment2D, Axis, Border, BorderRadius, BoxDecoration, ClipBehavior, Column,
    ComponentExt as _, ConstrainedBox, ControlColors, ControlStyle, CrossAxisAlignment,
    DecoratedBox, Dispatcher, Expanded, Flex, FlexOptions, Icon, IconButton, Insets,
    InteractionState, InteractiveRegion, LayoutObserver, LucideIcon, PointerListener, Row,
    ScrollView, Separator, SizedBox, Stack,
    input::{
        event::{PointerButton, PointerPhase},
        event_ctx::EventHandled,
    },
    layout::{Point, Rect, Size},
    scene::primitive::{Color, Primitive},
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
    cx.track(controller.drag().visual());
    let drag_visual = *controller.drag().visual().read();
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
    let drag_listener = rail_drag_listener(controller.clone(), dispatcher.clone(), tokens.accent);
    harbor_widget::view! { SizedBox::width(state.presentation.width()) => {
        Column::with_options(FlexOptions { cross_axis_alignment: CrossAxisAlignment::Stretch, ..Default::default() }) => {
            Expanded::new() => {
                drag_listener => {
                    ScrollView::new().controller(controller.scroll().clone()) => {
                        Padding::new(Insets { top: 0.0, right: 6.0, bottom: 4.0, left: 6.0 }) => {
                            Column::with_options(FlexOptions { gap: 4.0, cross_axis_alignment: CrossAxisAlignment::Stretch, ..Default::default() }) => {
                                for item in state.rail_order.iter() {
                                    match *item {
                                        RailItem::Tab(tab_id) => {
                                            if let Some(snapshot) = state.snapshots.iter().find(|s| s.id == tab_id) {
                                                tab_row(cx, snapshot, state.presentation, drag_visual, controller, dispatcher.clone(), &tokens);
                                            }
                                        }
                                        RailItem::Group(group_id) => {
                                            if let Some(group) = state.groups.iter().find(|g| g.id == group_id) {
                                                group_section(cx, group, &state.snapshots, state.presentation, drag_visual, controller, dispatcher.clone(), &tokens);
                                            }
                                        }
                                    }
                                }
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
    drag_visual: Option<TabDragVisual>,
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
    let is_merge_target =
        drag_visual.is_some_and(|v| v.target == TabDropTarget::MergeWithTab { target_tab: id });
    let is_dragged = drag_visual.is_some_and(|v| v.dragged_tab == id);
    let mut style = rail_style(cx, compact, tokens);
    if is_merge_target {
        style.border_width = 2.0;
        style.normal.background = Color {
            a: 0.18,
            ..tokens.accent
        };
        style.normal.border = tokens.accent;
        style.hovered = style.normal;
        style.pressed = style.normal;
    } else if is_dragged {
        style.normal.foreground.a *= 0.55;
        style.selected.foreground.a *= 0.55;
    }
    let tokens_copy = *tokens;
    let drag_for_obs = controller.drag().clone();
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
        .child(LayoutObserver::new(move |rect| drag_for_obs.set_tab_rect(id, rect)).child(region))
        .keyed(format!("terminal-tab-{id}"))
}

#[allow(clippy::too_many_arguments)]
fn group_section(
    cx: &mut BuildCx,
    group: &TabGroupSnapshot,
    snapshots: &[TabSnapshot],
    presentation: RailPresentation,
    drag_visual: Option<TabDragVisual>,
    controller: &TabUiController,
    dispatcher: Dispatcher<AppCommandRequest>,
    tokens: &ProductTokens,
) -> View {
    let members: Vec<&TabSnapshot> = snapshots
        .iter()
        .filter(|s| s.group_id == Some(group.id))
        .collect();
    let any_unread = members.iter().any(|s| s.unread);
    let any_active = members.iter().any(|s| s.active);
    let rolled_status = roll_up_command_status(&members);
    let compact = presentation == RailPresentation::Compact;
    let indent = if compact { 4.0 } else { 10.0 };

    harbor_widget::view! {
        Column::with_options(FlexOptions {
            gap: 2.0,
            cross_axis_alignment: CrossAxisAlignment::Stretch,
            ..Default::default()
        })
        .expect("valid group column")
        .keyed(format!("tab-group-section-{}", group.id)) => {
            group_header_row(
                cx,
                group,
                any_unread,
                any_active,
                rolled_status,
                presentation,
                drag_visual,
                controller,
                dispatcher.clone(),
                tokens,
            );
            if !group.collapsed {
                for member in members {
                    Padding::new(Insets {
                        top: 0.0,
                        right: 0.0,
                        bottom: 0.0,
                        left: indent,
                    })
                    .expect("valid indent")
                    .keyed(format!("terminal-tab-group-indent-{}", member.id)) => {
                        tab_row(cx, member, presentation, drag_visual, controller, dispatcher.clone(), tokens);
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn group_header_row(
    cx: &mut BuildCx,
    group: &TabGroupSnapshot,
    any_unread: bool,
    any_active: bool,
    rolled_status: Option<CommandStatus>,
    presentation: RailPresentation,
    drag_visual: Option<TabDragVisual>,
    controller: &TabUiController,
    dispatcher: Dispatcher<AppCommandRequest>,
    tokens: &ProductTokens,
) -> impl Component + use<> {
    let gid = group.id;
    let name = group.name.clone();
    let compact = presentation == RailPresentation::Compact;
    let collapsed = group.collapsed;
    let persistent = group.persistent;
    let has_dir = group.default_directory.is_some();

    let mut tooltip = name.clone();
    if let Some(dir) = &group.default_directory {
        tooltip.push_str(&format!(" — {dir}"));
    }
    if persistent {
        tooltip.push_str(" (persisted)");
    }

    let is_drop_target = drag_visual.is_some_and(|v| {
        matches!(
            v.target,
            TabDropTarget::GroupInsert {
                group_id,
                index: None
            } if group_id == gid
        )
    });
    let mut style = group_header_style(cx, compact, tokens);
    if is_drop_target {
        style.border_width = 1.5;
        style.normal.background = Color {
            a: 0.16,
            ..tokens.accent
        };
        style.normal.border = tokens.accent;
    }
    let tokens_copy = *tokens;
    let drag_for_obs = controller.drag().clone();
    let toggle_dispatcher = dispatcher.clone();
    let menu_dispatcher = dispatcher.clone();
    let add_dispatcher = dispatcher;

    let mut region = InteractiveRegion::new()
        .style(style.clone())
        .expect("valid group header style")
        .selected(collapsed && any_active)
        .on_activate(move |_| {
            toggle_dispatcher.dispatch(AppCommandRequest {
                command: AppCommand::Group(TabGroupCommand::ToggleCollapse(Some(gid))),
                focus: TabFocusPolicy::PreserveRail,
                source: CommandSource::Direct,
            });
        })
        .on_secondary_click(move |_, pos| {
            menu_dispatcher.dispatch(AppCommandRequest {
                command: AppCommand::Group(TabGroupCommand::OpenContextMenu {
                    group_id: gid,
                    x: pos.x.round() as i32,
                    y: pos.y.round() as i32,
                }),
                focus: TabFocusPolicy::PreserveRail,
                source: CommandSource::Direct,
            });
        });
    if let Some(handle) = controller.group_focus(gid) {
        region = region.focus_handle(handle);
    }

    let region = region.child_with(move |cx, _state| {
        let chevron = if collapsed {
            LucideIcon::ChevronUp
        } else {
            LucideIcon::ChevronDown
        };
        let fg = tokens_copy.foreground;
        let muted = tokens_copy.secondary;
        if compact {
            let initial = compact_group_initial(&name);
            return harbor_widget::view! {
                Align::new(Alignment2D::CENTER) => {
                    Row::with_options(FlexOptions {
                        gap: 2.0,
                        cross_axis_alignment: CrossAxisAlignment::Center,
                        ..Default::default()
                    }) => {
                        Icon::new(chevron).size(12.0).expect("valid icon size").foreground(muted).expect("valid color");
                        TextLabel::new(initial).foreground(fg).expect("valid color");
                        if collapsed && (any_unread || rolled_status.is_some()) {
                            Icon::new(LucideIcon::Dot)
                                .size(10.0)
                                .expect("valid icon size")
                                .foreground(
                                    rolled_status
                                        .map(|s| command_status_color(s, fg, &tokens_copy))
                                        .unwrap_or(tokens_copy.accent),
                                )
                                .expect("valid color");
                        }
                    }
                }
            };
        }

        harbor_widget::view! {
            Row::with_options(FlexOptions {
                gap: 6.0,
                cross_axis_alignment: CrossAxisAlignment::Center,
                ..Default::default()
            }) => {
                Icon::new(chevron).size(16.0).expect("valid icon size").foreground(muted).expect("valid color");
                Expanded::new() => {
                    Row::with_options(FlexOptions {
                        gap: 4.0,
                        cross_axis_alignment: CrossAxisAlignment::Center,
                        ..Default::default()
                    }) => {
                        Expanded::new() => {
                            DecoratedBox::new(BoxDecoration::new()).clip_behavior(ClipBehavior::HardEdge) => {
                                TextLabel::new(name.clone()).foreground(fg).expect("valid color").ellipsis();
                            }
                        }
                        if persistent || has_dir {
                            Icon::new(LucideIcon::Dot)
                                .size(8.0)
                                .expect("valid icon size")
                                .foreground(if persistent { tokens_copy.accent } else { tokens_copy.muted })
                                .expect("valid color");
                        }
                        if collapsed && any_unread {
                            Icon::new(LucideIcon::Dot)
                                .size(12.0)
                                .expect("valid icon size")
                                .foreground(fg)
                                .expect("valid color");
                        }
                        if collapsed && let Some(status) = rolled_status {
                            command_status_badge(status, fg, &tokens_copy);
                        }
                    }
                }
                group_add_button(cx, gid, add_dispatcher.clone(), &tokens_copy)
                    .keyed(format!("tab-group-add-{gid}"));
            }
        }
    });

    Tooltip::new(tooltip)
        .child(
            LayoutObserver::new(move |rect| drag_for_obs.set_group_header_rect(gid, rect))
                .child(region),
        )
        .keyed(format!("tab-group-header-{gid}"))
}

fn group_add_button(
    cx: &BuildCx,
    gid: TabGroupId,
    dispatcher: Dispatcher<AppCommandRequest>,
    tokens: &ProductTokens,
) -> impl Component + use<> {
    let mut style = rail_style(cx, true, tokens);
    style.min_height = 24.0;
    style.horizontal_padding = 0.0;
    style.radius = 4.0;
    ConstrainedBox::new()
        .min_width(20.0)
        .max_width(20.0)
        .max_height(24.0)
        .child(
            IconButton::new(LucideIcon::Plus, "New tab in group")
                .style(style)
                .expect("valid control style")
                .icon_size(14.0)
                .expect("valid size")
                .on_click(move |_| {
                    dispatcher.dispatch(AppCommandRequest::rail(TabCommand::NewInGroup(gid)));
                }),
        )
}

fn group_header_style(cx: &BuildCx, compact: bool, tokens: &ProductTokens) -> ControlStyle {
    let mut style = rail_style(cx, compact, tokens);
    style.min_height = 30.0;
    if tokens.appearance.preset != ResolvedAppearancePreset::HighContrast {
        style.normal.background = Color {
            a: tokens.rail_hover_alpha * 0.55,
            ..tokens.foreground
        };
    } else {
        style.normal.border = tokens.border_subtle;
    }
    style
}

fn compact_group_initial(name: &str) -> String {
    name.trim()
        .chars()
        .next()
        .map(|ch| ch.to_uppercase().collect())
        .unwrap_or_else(|| "G".to_owned())
}

fn roll_up_command_status(members: &[&TabSnapshot]) -> Option<CommandStatus> {
    let mut has_running = false;
    let mut finished_ok = false;
    let mut finished_none = false;
    for member in members {
        match member.command_status {
            Some(CommandStatus::Finished(Some(0))) => finished_ok = true,
            Some(CommandStatus::Finished(Some(code))) => {
                return Some(CommandStatus::Finished(Some(code)));
            }
            Some(CommandStatus::Running) => has_running = true,
            Some(CommandStatus::Finished(None)) => finished_none = true,
            None => {}
        }
    }
    if has_running {
        Some(CommandStatus::Running)
    } else if finished_ok {
        Some(CommandStatus::Finished(Some(0)))
    } else if finished_none {
        Some(CommandStatus::Finished(None))
    } else {
        None
    }
}

fn rail_drag_listener(
    controller: TabUiController,
    dispatcher: Dispatcher<AppCommandRequest>,
    accent_color: Color,
) -> PointerListener {
    let pointer_controller = controller.clone();
    let paint_controller = controller;
    PointerListener::new()
        .on_pointer(move |pointer, ctx, _rect| {
            let drag = pointer_controller.drag();
            match pointer.phase {
                PointerPhase::Down
                    if pointer.button == PointerButton::Left && !ctx.is_capture_phase() =>
                {
                    if drag.take_captured_pointer(pointer.pointer_id) {
                        ctx.release_pointer(pointer.pointer_id);
                    }
                    EventHandled::Ignored
                }
                PointerPhase::Down
                    if pointer.button == PointerButton::Left && ctx.is_capture_phase() =>
                {
                    let state = pointer_controller.state().read().clone();
                    if let Some((tab_id, tab_rect, is_ungrouped)) =
                        drag.tab_at_point(pointer.position, &state)
                    {
                        let in_close_zone = state.presentation == RailPresentation::Expanded
                            && pointer.position.x >= tab_rect.max.x - 28.0;
                        if !in_close_zone {
                            drag.begin_press(
                                pointer.pointer_id,
                                tab_id,
                                is_ungrouped,
                                pointer.position,
                            );
                        }
                    }
                    EventHandled::Ignored
                }
                PointerPhase::Move => {
                    if drag.has_press(pointer.pointer_id) {
                        let state = pointer_controller.state().read().clone();
                        let was_dragging = drag.is_dragging();
                        let _ = drag.update_move(
                            pointer.pointer_id,
                            pointer.position,
                            &state,
                            Instant::now(),
                        );
                        if drag.is_dragging() {
                            if !was_dragging {
                                drag.set_captured_pointer(pointer.pointer_id);
                                ctx.capture_pointer(pointer.pointer_id);
                            }
                            ctx.invalidate_paint();
                            return EventHandled::Handled;
                        }
                    }
                    EventHandled::Ignored
                }
                PointerPhase::Up if pointer.button == PointerButton::Left => {
                    if drag.is_dragging_pointer(pointer.pointer_id) {
                        let state = pointer_controller.state().read().clone();
                        let cmd = drag.finish_release(
                            pointer.pointer_id,
                            pointer.position,
                            &state,
                            Instant::now(),
                        );
                        ctx.release_pointer(pointer.pointer_id);
                        ctx.invalidate_paint();
                        if let Some(cmd) = cmd {
                            dispatcher.dispatch(AppCommandRequest {
                                command: AppCommand::Group(cmd),
                                focus: TabFocusPolicy::PreserveRail,
                                source: CommandSource::Direct,
                            });
                        }
                        EventHandled::Handled
                    } else {
                        if drag.has_press(pointer.pointer_id) {
                            drag.cancel();
                        }
                        if drag.take_captured_pointer(pointer.pointer_id) {
                            ctx.release_pointer(pointer.pointer_id);
                            ctx.invalidate_paint();
                            return EventHandled::Handled;
                        }
                        EventHandled::Ignored
                    }
                }
                PointerPhase::Cancel => {
                    let captured = drag.take_captured_pointer(pointer.pointer_id);
                    if drag.has_press(pointer.pointer_id) || captured {
                        let was_active = drag.cancel();
                        ctx.release_pointer(pointer.pointer_id);
                        if was_active || captured {
                            ctx.invalidate_paint();
                        }
                        EventHandled::Handled
                    } else {
                        EventHandled::Ignored
                    }
                }
                _ => EventHandled::Ignored,
            }
        })
        .paint_after_children(move |rect, _metrics| {
            let Some(visual) = *paint_controller.drag().visual().read() else {
                return Vec::new();
            };
            let Some(y) = visual.indicator_y else {
                return Vec::new();
            };
            let min_x = rect.min.x + 6.0;
            let max_x = (rect.max.x - 6.0).max(min_x);
            let min_y = (y - 1.0).max(rect.min.y);
            let max_y = (y + 1.0).min(rect.max.y).max(min_y);
            vec![Primitive::Quad {
                rect: Rect {
                    min: Point::new(min_x, min_y),
                    max: Point::new(max_x, max_y),
                },
                color: accent_color,
                corner_radius: 1.0,
            }]
        })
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
