//! Tab rail presentation and tab-specific controls.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Snappy non-linear transition for transient tab rail floating overlays.
const RAIL_OVERLAY_TRANSITION: TransitionSpec =
    TransitionSpec::tween(Duration::from_millis(200), Curve::SNAPPY_EASE_OUT);

/// Smooth fade transition for the `Hidden` floating button idle ghost state.
const RAIL_GHOST_TRANSITION: TransitionSpec =
    TransitionSpec::tween(Duration::from_millis(220), Curve::EaseInOut);

const HIDDEN_BUTTON_HEIGHT_DP: f32 = 28.0;
const HIDDEN_BUTTON_WIDTH_DP: f32 = 32.0;
const HIDDEN_BUTTON_BADGE_WIDTH_DP: f32 = 58.0;

use crate::appearance::{
    GlassAppearance,
    design_system::{self as design, InteractiveRowStyleSpec, ProductTokens},
    popup_icon_button_style,
};
use harbor_app::{
    command::{AppCommand, AppCommandRequest, CommandSource, TabGroupCommand},
    tab_drag::{TAB_DRAG_THRESHOLD_DP, TabDragVisual, TabDropTarget},
    tab_manager::{
        CommandStatus, ProgramStatusKind, ProgressState, RailItem, TabGroupId, TabGroupSnapshot,
        TabSnapshot,
    },
    tab_view::{RailPresentation, TabCommand, TabFocusPolicy, TabUiController, TabUiState},
    workspace::{ResolvedAppearance, ResolvedAppearancePreset, WorkspaceUiController},
};
use harbor_widget::{
    Align, Alignment2D, Axis, BackdropMaterial, BackdropRim, BackdropTone, Badge, Border,
    BoxDecoration, ClipBehavior, Column, ComponentExt as _, ConstrainedBox, ControlStyle,
    CrossAxisAlignment, Curve, DecoratedBox, Disclosure, Dispatcher, DragRecognizer,
    EdgeRefraction, Expanded, Flex, FlexOptions, GradientStop, Icon, IconButton, Insets,
    InteractionState, InteractiveRegion, LayoutObserver, LinearGradient, LucideIcon, MouseRegion,
    Paint, Portal, PositionAlignment, Presence, Row, ScrollController, ScrollView, Separator,
    SizedBox, Stack, TransitionSpec,
    layout::{Point, Rect, Size},
    scene::primitive::{Color, Primitive},
    signal::Signal,
    view::{BuildCx, Component, View},
    widgets::{Tooltip, padding::Padding, text_label::TextLabel},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum RailSurface {
    Docked,
    CompactFlyout,
    HiddenPopover,
}

impl RailSurface {
    fn key_prefix(self) -> &'static str {
        match self {
            Self::Docked => "",
            Self::CompactFlyout => "flyout-",
            Self::HiddenPopover => "popover-",
        }
    }
}

struct RailCtx<'a> {
    surface: RailSurface,
    presentation: RailPresentation,
    drag_visual: Option<TabDragVisual>,
    write_drag_rects: bool,
    controller: &'a TabUiController,
    dispatcher: Dispatcher<AppCommandRequest>,
    tokens: &'a ProductTokens,
}

impl<'a> RailCtx<'a> {
    fn key(&self, base: impl std::fmt::Display) -> String {
        format!("{}{base}", self.surface.key_prefix())
    }
}

fn rail_hold_open(ui: &WorkspaceUiController) -> bool {
    ui.tabs().drag().is_dragging() || ui.is_group_context_menu_open()
}

/// Shared transient glass/opaque surface for compact flyout and hidden popover.
pub(crate) fn rail_overlay_surface(appearance: ResolvedAppearance, content: View) -> View {
    let surface = GlassAppearance::for_appearance(appearance, false);
    harbor_widget::view! {
        surface.glass_panel() => {
            content;
        }
    }
}

fn scale_paint_alpha(paint: Paint, scale: f32) -> Paint {
    let s = scale.clamp(0.0, 1.0);
    match paint {
        Paint::Solid(mut color) => {
            color.a *= s;
            Paint::Solid(color)
        }
        Paint::LinearGradient(gradient) => {
            let stops: Vec<GradientStop> = gradient
                .stops()
                .iter()
                .map(|stop| {
                    let mut color = stop.color();
                    color.a *= s;
                    GradientStop::new(stop.offset(), color)
                })
                .collect();
            LinearGradient::new(gradient.start(), gradient.end(), &stops)
                .map(Paint::LinearGradient)
                .unwrap_or(paint)
        }
    }
}

/// Floating `Hidden` button surface interpolating between active glass and ultra-transparent ghost.
fn hidden_button_surface(
    appearance: ResolvedAppearance,
    ghost_progress: f32,
    content: View,
) -> View {
    let mut surface = GlassAppearance::for_appearance(appearance, false);
    let ghost = ghost_progress.clamp(0.0, 1.0);
    if appearance.opaque_surfaces() {
        surface.blur_sigma = 0.0;
        surface.material = None;
        if appearance.preset != ResolvedAppearancePreset::HighContrast && ghost > 0.0 {
            surface.panel_fill = scale_paint_alpha(surface.panel_fill, 1.0 - ghost * 0.35);
            let border_paint = scale_paint_alpha(surface.panel_border.paint(), 1.0 - ghost * 0.30);
            if let Ok(border) = Border::with_paint(border_paint, surface.panel_border.width()) {
                surface.panel_border = border;
            }
        }
    } else if ghost > 0.0 {
        let frost_scale = 1.0 - ghost * 0.55;
        surface.blur_sigma *= frost_scale;
        surface.refraction = EdgeRefraction::new(
            surface.refraction.width() * frost_scale,
            surface.refraction.displacement() * frost_scale,
        )
        .unwrap_or_default();
        if let Some(material) = surface.material {
            let frost = material.frost();
            let tone = material.tone();
            let rim = material.rim();
            surface.material = BackdropMaterial::new(
                frost[0] * frost_scale,
                frost[1] * frost_scale,
                BackdropTone {
                    offset: tone[0] * frost_scale,
                    slope: 1.0 + (tone[1] - 1.0) * frost_scale,
                    quadratic: tone[2] * frost_scale,
                    saturation: 1.0 + (tone[3] - 1.0) * frost_scale,
                },
                BackdropRim {
                    highlight: rim[0] * frost_scale,
                    shade: rim[1] * frost_scale,
                },
            )
            .ok();
        }
        surface.panel_fill = scale_paint_alpha(surface.panel_fill, 1.0 - ghost * 0.42);
        let border_paint = scale_paint_alpha(surface.panel_border.paint(), 1.0 - ghost * 0.30);
        if let Ok(border) = Border::with_paint(border_paint, surface.panel_border.width()) {
            surface.panel_border = border;
        }
    }
    harbor_widget::view! {
        surface.glass_panel() => {
            content;
        }
    }
}

struct GroupRollup {
    any_unread: bool,
    any_attention: bool,
    any_active: bool,
    rolled_status: Option<CommandStatus>,
    rolled_program_status: Option<ProgramStatusKind>,
}

fn status_dot(size: f32, color: Color) -> Icon {
    Icon::new(LucideIcon::Dot)
        .size(size)
        .expect("valid icon size")
        .foreground(color)
        .expect("valid color")
}

pub(crate) fn tab_rail(
    cx: &mut BuildCx,
    state: &TabUiState,
    ui: &WorkspaceUiController,
    dispatcher: Dispatcher<AppCommandRequest>,
    appearance: ResolvedAppearance,
) -> View {
    let controller = ui.tabs();
    cx.track(controller.hover().visible_signal());
    cx.track(controller.hover().idle_signal());
    cx.track(controller.drag().visual());
    let drag_visual = *controller.drag().visual().read();
    let tokens = ProductTokens::resolve(appearance);
    let overlay_scroll = cx.use_state(ScrollController::new).read().clone();
    // Keep hook order invariant across Expanded / Compact / Hidden; snap if the
    // rail presentation changed so a previous surface's progress never bleeds over.
    let last_presentation = cx
        .use_state(|| Rc::new(Cell::new(state.presentation)))
        .read()
        .clone();
    let presentation_changed = last_presentation.replace(state.presentation) != state.presentation;
    let overlay_open = matches!(
        state.presentation,
        RailPresentation::Compact | RailPresentation::Hidden
    ) && controller.hover().is_visible();
    let overlay_snap = presentation_changed
        || state.presentation == RailPresentation::Expanded
        || (!overlay_open && controller.hover().last_close_immediate());
    let overlay_presence =
        cx.use_presence_immediate(overlay_open, overlay_snap, RAIL_OVERLAY_TRANSITION);
    let attention_count = state.snapshots.iter().filter(|s| s.needs_attention).count();
    let portal_viewport = cx
        .use_state(|| Signal::new(Size::new(1000.0, 480.0)))
        .read()
        .clone();
    cx.track(&portal_viewport);
    let ghost_target = if state.presentation == RailPresentation::Hidden
        && !overlay_open
        && !overlay_presence.is_mounted()
        && controller.hover().is_idle()
        && attention_count == 0
    {
        1.0
    } else {
        0.0
    };
    let ghost_snap = presentation_changed || state.presentation != RailPresentation::Hidden;
    let ghost_progress = cx
        .use_animated_f32_immediate(ghost_target, ghost_snap, RAIL_GHOST_TRANSITION)
        .value()
        .clamp(0.0, 1.0);

    if state.presentation == RailPresentation::Hidden {
        return hidden_rail_portal(
            cx,
            state,
            ui,
            drag_visual,
            dispatcher,
            appearance,
            &tokens,
            overlay_scroll,
            overlay_presence,
            ghost_progress,
            portal_viewport,
        );
    }
    let compact = state.presentation == RailPresentation::Compact;
    let flyout_mounted = compact && overlay_presence.is_mounted();

    let docked = rail_contents(
        cx,
        state,
        RailCtx {
            surface: RailSurface::Docked,
            presentation: state.presentation,
            drag_visual,
            write_drag_rects: !flyout_mounted,
            controller,
            dispatcher: dispatcher.clone(),
            tokens: &tokens,
        },
        controller.scroll().clone(),
    );

    let ui_enter = ui.clone();
    let ui_exit = ui.clone();
    let flyout_portal = flyout_mounted.then(|| {
        let compact_w = RailPresentation::Compact.width();
        let expanded_w = RailPresentation::Expanded.width();
        let animated_width = (compact_w + (expanded_w - compact_w) * overlay_presence.progress())
            .clamp(compact_w, expanded_w);
        let flyout_contents = rail_contents(
            cx,
            state,
            RailCtx {
                surface: RailSurface::CompactFlyout,
                presentation: RailPresentation::Expanded,
                drag_visual,
                write_drag_rects: true,
                controller,
                dispatcher,
                tokens: &tokens,
            },
            overlay_scroll,
        );
        let flyout_panel = rail_overlay_surface(appearance, flyout_contents);
        let ui_ov_enter = ui.clone();
        let ui_ov_exit = ui.clone();
        harbor_widget::view! {
            Portal::new() => {
                Align::new(Alignment2D::new(
                    PositionAlignment::Start,
                    PositionAlignment::Start,
                ))
                .loose()
                .insets(Insets {
                    top: 4.0,
                    right: 4.0,
                    bottom: 4.0,
                    left: 4.0,
                })
                .expect("valid compact flyout insets") => {
                    MouseRegion::new()
                        .on_enter(move |_| {
                            let hold = rail_hold_open(&ui_ov_enter);
                            ui_ov_enter
                                .tabs()
                                .hover()
                                .set_overlay_hovered(true, Instant::now(), hold);
                        })
                        .on_exit(move |_| {
                            let hold = rail_hold_open(&ui_ov_exit);
                            ui_ov_exit
                                .tabs()
                                .hover()
                                .set_overlay_hovered(false, Instant::now(), hold);
                        })
                        .keyed("compact-rail-flyout") => {
                        SizedBox::width(animated_width).expect("valid animated flyout width") => {
                            flyout_panel;
                        }
                    }
                }
            }
        }
    });

    // Keep Stack -> MouseRegion -> docked topology stable across Expanded <-> Compact
    // so responsive breakpoint crossings never remount rail fibers or drop focus.
    harbor_widget::view! {
        Stack::new() => {
            MouseRegion::new()
                .on_enter(move |_| {
                    if ui_enter.tabs().state().read().presentation == RailPresentation::Compact {
                        let hold = rail_hold_open(&ui_enter);
                        ui_enter
                            .tabs()
                            .hover()
                            .set_trigger_hovered(true, Instant::now(), hold);
                    }
                })
                .on_exit(move |_| {
                    if ui_exit.tabs().state().read().presentation == RailPresentation::Compact {
                        let hold = rail_hold_open(&ui_exit);
                        ui_exit
                            .tabs()
                            .hover()
                            .set_trigger_hovered(false, Instant::now(), hold);
                    }
                }) => {
                docked;
            }
            if let Some(portal) = flyout_portal {
                portal;
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn hidden_rail_portal(
    cx: &mut BuildCx,
    state: &TabUiState,
    ui: &WorkspaceUiController,
    drag_visual: Option<TabDragVisual>,
    dispatcher: Dispatcher<AppCommandRequest>,
    appearance: ResolvedAppearance,
    tokens: &ProductTokens,
    overlay_scroll: ScrollController,
    popover_presence: Presence,
    ghost_progress: f32,
    portal_viewport: Signal<Size>,
) -> View {
    let controller = ui.tabs();
    let attention_count = state.snapshots.iter().filter(|s| s.needs_attention).count();
    let popover_mounted = popover_presence.is_mounted();

    let collapsed_w = if attention_count > 0 {
        HIDDEN_BUTTON_BADGE_WIDTH_DP
    } else {
        HIDDEN_BUTTON_WIDTH_DP
    };
    let collapsed_h = HIDDEN_BUTTON_HEIGHT_DP;
    let expanded_w = RailPresentation::Expanded.width();
    let avail_h = (portal_viewport.read().height - 16.0).max(collapsed_h);

    let surface_view = if popover_mounted {
        let progress = popover_presence.progress().clamp(0.0, 1.0);
        let morphed_w =
            (collapsed_w + (expanded_w - collapsed_w) * progress).clamp(collapsed_w, expanded_w);
        let morphed_h =
            (collapsed_h + (avail_h - collapsed_h) * progress).clamp(collapsed_h, avail_h);
        let pin_dispatcher = dispatcher.clone();
        let hover_for_pin = controller.hover().clone();
        let mut pin_style = rail_style(cx, true, tokens);
        pin_style.min_height = 24.0;
        pin_style.horizontal_padding = 4.0;
        pin_style.radius = 6.0;
        let popover_body = rail_contents(
            cx,
            state,
            RailCtx {
                surface: RailSurface::HiddenPopover,
                presentation: RailPresentation::Expanded,
                drag_visual,
                write_drag_rects: true,
                controller,
                dispatcher,
                tokens,
            },
            overlay_scroll,
        );
        let popover_column = harbor_widget::view! {
            SizedBox::new(Size::new(expanded_w, avail_h))
                .expect("valid expanded popover size") => {
                Column::with_options(FlexOptions {
                    cross_axis_alignment: CrossAxisAlignment::Stretch,
                    ..Default::default()
                }) => {
                    Padding::new(Insets {
                        top: 6.0,
                        right: 6.0,
                        bottom: 4.0,
                        left: 10.0,
                    })
                    .expect("valid popover header padding") => {
                        Row::with_options(FlexOptions {
                            gap: 4.0,
                            cross_axis_alignment: CrossAxisAlignment::Center,
                            ..Default::default()
                        }) => {
                            Expanded::new() => {
                                TextLabel::new("Tabs")
                                    .foreground(tokens.secondary)
                                    .expect("valid popover header color");
                            }
                            Tooltip::new("Pin tab rail") => {
                                IconButton::new(LucideIcon::Columns2, "Pin tab rail")
                                    .style(pin_style)
                                    .expect("valid pin button style")
                                    .icon_size(14.0)
                                    .expect("valid pin icon size")
                                    .on_click(move |_| {
                                        hover_for_pin.dismiss_immediately();
                                        pin_dispatcher.dispatch(AppCommandRequest {
                                            command: AppCommand::ToggleTabRailHidden,
                                            focus: TabFocusPolicy::PreserveRail,
                                            source: CommandSource::Direct,
                                        });
                                    })
                                    .keyed("popover-pin-rail");
                            }
                        }
                    }
                    Expanded::new() => {
                        popover_body;
                    }
                }
            }
        };
        let popover_panel = rail_overlay_surface(appearance, popover_column);
        harbor_widget::view! {
            SizedBox::new(Size::new(morphed_w, morphed_h))
                .expect("valid morphed popover size")
                .keyed("hidden-rail-popover") => {
                popover_panel;
            }
        }
    } else {
        let mut btn_style = popup_icon_button_style(cx, appearance);
        btn_style.min_height = HIDDEN_BUTTON_HEIGHT_DP;
        btn_style.icon_size = 16.0;
        btn_style.horizontal_padding = 0.0;
        btn_style.radius = 8.0;
        let btn_alpha_scale = 1.0 - ghost_progress.clamp(0.0, 1.0) * 0.35;
        btn_style.normal.foreground.a *= btn_alpha_scale;

        let restore_dispatcher = dispatcher;
        let hover_for_btn = controller.hover().clone();
        let fg_style = btn_style.clone();
        let accent = tokens.accent;
        let button_inner = harbor_widget::view! {
            Tooltip::new("Restore tab rail") => {
                InteractiveRegion::new()
                    .style(btn_style)
                    .expect("valid floating rail button style")
                    .on_activate(move |_| {
                        hover_for_btn.dismiss_immediately();
                        restore_dispatcher.dispatch(AppCommandRequest {
                            command: AppCommand::ToggleTabRailHidden,
                            focus: TabFocusPolicy::PreserveRail,
                            source: CommandSource::Direct,
                        });
                    })
                    .child_with(move |_cx, state| {
                        let fg = fg_style.resolve_state(&state).foreground;
                        harbor_widget::view! {
                            Align::new(Alignment2D::new(
                                PositionAlignment::Center,
                                PositionAlignment::Center,
                            ))
                            .loose() => {
                                Row::with_options(FlexOptions {
                                    gap: 5.0,
                                    cross_axis_alignment: CrossAxisAlignment::Center,
                                    ..Default::default()
                                }) => {
                                    Icon::new(LucideIcon::Layers)
                                        .size(16.0)
                                        .expect("valid floating rail icon size")
                                        .foreground(fg)
                                        .expect("valid floating rail icon color");
                                    if attention_count > 0 {
                                        DecoratedBox::new(
                                            BoxDecoration::new()
                                                .try_color(accent)
                                                .expect("valid attention badge fill")
                                                .border_radius(
                                                    harbor_widget::BorderRadius::all(999.0)
                                                        .expect("valid badge radius"),
                                                ),
                                        )
                                        .keyed("hidden-rail-attention-badge") => {
                                            Padding::new(Insets {
                                                top: 1.0,
                                                right: 5.0,
                                                bottom: 1.0,
                                                left: 5.0,
                                            })
                                            .expect("valid badge padding") => {
                                                TextLabel::new(if attention_count > 9 {
                                                    "9+".to_owned()
                                                } else {
                                                    attention_count.to_string()
                                                })
                                                .foreground(Color::WHITE)
                                                .expect("valid badge foreground");
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    })
                    .keyed("hidden-rail-button");
            }
        };
        let floating_button = hidden_button_surface(appearance, ghost_progress, button_inner);
        harbor_widget::view! {
            SizedBox::new(Size::new(collapsed_w, collapsed_h))
                .expect("valid collapsed floating button size") => {
                floating_button;
            }
        }
    };

    let ui_enter = ui.clone();
    let ui_exit = ui.clone();
    let viewport_obs = portal_viewport;
    // Zero-width docked slot keeps terminal at full window width; single morphing surface mounts via Portal.
    harbor_widget::view! {
        Stack::new() => {
            SizedBox::width(0.0).expect("valid zero rail width");
            Portal::new() => {
                LayoutObserver::new(move |rect| {
                    let size = rect.size();
                    let current = *viewport_obs.read();
                    if (current.width - size.width).abs() > 0.5
                        || (current.height - size.height).abs() > 0.5
                    {
                        viewport_obs.set(size);
                    }
                }) => {
                    Align::new(Alignment2D::new(
                        PositionAlignment::Start,
                        PositionAlignment::Start,
                    ))
                    .loose()
                    .insets(Insets {
                        top: 8.0,
                        right: 8.0,
                        bottom: 8.0,
                        left: 8.0,
                    })
                    .expect("valid hidden rail portal insets") => {
                        MouseRegion::new()
                            .on_enter(move |_| {
                                let hold = rail_hold_open(&ui_enter);
                                ui_enter
                                    .tabs()
                                    .hover()
                                    .set_trigger_hovered(true, Instant::now(), hold);
                            })
                            .on_exit(move |_| {
                                let hold = rail_hold_open(&ui_exit);
                                ui_exit
                                    .tabs()
                                    .hover()
                                    .set_trigger_hovered(false, Instant::now(), hold);
                                ui_exit
                                    .tabs()
                                    .hover()
                                    .set_overlay_hovered(false, Instant::now(), hold);
                            })
                            .keyed("hidden-rail-trigger") => {
                            surface_view;
                        }
                    }
                }
            }
        }
    }
}

fn rail_contents(
    cx: &mut BuildCx,
    state: &TabUiState,
    rail_ctx: RailCtx<'_>,
    scroll: ScrollController,
) -> View {
    let compact = rail_ctx.presentation == RailPresentation::Compact;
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
    ]
    .map(|(icon, label, request, key)| {
        rail_action(
            cx,
            icon,
            label,
            request,
            rail_ctx.dispatcher.clone(),
            rail_ctx.tokens,
        )
        .keyed(rail_ctx.key(key))
    });
    let action_options = FlexOptions {
        gap: 4.0,
        cross_axis_alignment: CrossAxisAlignment::Center,
        ..Default::default()
    };
    let drag_listener = rail_drag_listener(
        rail_ctx.controller.clone(),
        rail_ctx.dispatcher.clone(),
        rail_ctx.tokens.accent,
        rail_ctx.presentation,
    );
    harbor_widget::view! { SizedBox::width(rail_ctx.presentation.width()) => {
        Column::with_options(FlexOptions { cross_axis_alignment: CrossAxisAlignment::Stretch, ..Default::default() }) => {
            Expanded::new() => {
                drag_listener => {
                    ScrollView::new().controller(scroll) => {
                        Padding::new(Insets { top: if rail_ctx.surface == RailSurface::CompactFlyout { 6.0 } else { 0.0 }, right: 6.0, bottom: 4.0, left: 6.0 }) => {
                            Column::with_options(FlexOptions { gap: 4.0, cross_axis_alignment: CrossAxisAlignment::Stretch, ..Default::default() }) => {
                                for item in state.rail_order.iter() {
                                    match *item {
                                        RailItem::Tab(tab_id) => {
                                            if let Some(snapshot) = state.snapshots.iter().find(|s| s.id == tab_id) {
                                                tab_row(cx, snapshot, &rail_ctx);
                                            }
                                        }
                                        RailItem::Group(group_id) => {
                                            if let Some(group) = state.groups.iter().find(|g| g.id == group_id) {
                                                group_section(cx, group, &state.snapshots, &rail_ctx);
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
                Separator::horizontal().color(rail_ctx.tokens.divider).expect("valid separator color");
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

fn tab_row(cx: &mut BuildCx, snapshot: &TabSnapshot, rctx: &RailCtx<'_>) -> impl Component + use<> {
    let presentation = rctx.presentation;
    let drag_visual = rctx.drag_visual;
    let controller = rctx.controller;
    let dispatcher = rctx.dispatcher.clone();
    let tokens = rctx.tokens;
    let id = snapshot.id;
    let title = snapshot.title.clone();
    let compact = presentation == RailPresentation::Compact;
    let unread = snapshot.unread;
    let needs_attention = snapshot.needs_attention;
    let broadcast_input = snapshot.broadcast_input;
    let command_status = snapshot.command_status;
    let program_status = snapshot
        .program_status
        .filter(|k| *k != ProgramStatusKind::Idle);
    let progress = snapshot.progress;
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
    let write_drag_rects = rctx.write_drag_rects;
    let key_prefix = rctx.surface.key_prefix();
    let dismiss_on_activate = rctx.surface == RailSurface::HiddenPopover;
    let hover_for_activate = controller.hover().clone();
    let mut region = InteractiveRegion::new()
        .style(style.clone())
        .expect("valid control style")
        .selected(snapshot.active)
        .on_activate(move |_| {
            select_dispatcher.dispatch(AppCommandRequest::rail(TabCommand::Activate(id)));
            if dismiss_on_activate {
                hover_for_activate.dismiss_immediately();
            }
        });
    if rctx.surface == RailSurface::Docked {
        region = region.focus_handle(
            controller
                .tab_focus(id)
                .expect("live tab has a focus handle"),
        );
    }
    let region = region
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
                                        status_dot(12.0, color);
                                    }
                                }
                                if broadcast_input {
                                    Padding::new(Insets { top: 0.0, right: 12.0, bottom: 12.0, left: 0.0 }) => {
                                        status_dot(12.0, tokens_copy.warning).keyed(format!("{key_prefix}tab-broadcast-indicator-{id}"));
                                    }
                                }
                                if needs_attention {
                                    Padding::new(Insets { top: 0.0, right: 0.0, bottom: 12.0, left: 12.0 }) => {
                                        status_dot(12.0, tokens_copy.accent).keyed(format!("{key_prefix}tab-attention-{id}"));
                                    }
                                }
                                if let Some(kind) = program_status {
                                    Padding::new(Insets { top: 12.0, right: 0.0, bottom: 0.0, left: 12.0 }) => {
                                        status_dot(10.0, program_status_color(kind, &tokens_copy)).keyed(format!("{key_prefix}tab-program-status-{id}"));
                                    }
                                } else if let Some(status) = command_status {
                                    Padding::new(Insets { top: 12.0, right: 0.0, bottom: 0.0, left: 12.0 }) => {
                                        status_dot(10.0, command_status_color(status, color, &tokens_copy));
                                    }
                                }
                            }
                        }
                    }
                };
            }
            harbor_widget::view! {
                Stack::new() => {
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
                                if needs_attention {
                                    Icon::new(LucideIcon::Dot)
                                        .size(12.0)
                                        .expect("valid icon size")
                                        .foreground(tokens_copy.accent)
                                        .expect("valid color")
                                        .keyed(format!("{key_prefix}tab-attention-{id}"));
                                }
                                if broadcast_input {
                                    broadcast_tab_badge(&tokens_copy)
                                        .keyed(format!("{key_prefix}tab-broadcast-indicator-{id}"));
                                }
                                if let Some(kind) = program_status {
                                    program_status_badge(kind, &tokens_copy)
                                        .keyed(format!("{key_prefix}tab-program-status-{id}"));
                                } else if let Some(status) = command_status {
                                    command_status_badge(status, color, &tokens_copy);
                                }
                            }
                        }
                        close_tab_button(cx, id, state, dispatcher.clone(), &tokens_copy);
                    }
                    if progress != ProgressState::Hidden {
                        Align::new(Alignment2D::new(
                            harbor_widget::PositionAlignment::Start,
                            harbor_widget::PositionAlignment::End,
                        ))
                        .keyed(format!("{key_prefix}tab-progress-{id}")) => {
                            progress_bar(progress, &tokens_copy);
                        }
                    }
                }
            }
        });
    let tooltip = match (program_status, command_status) {
        (None, Some(CommandStatus::Finished(Some(code)))) if code != 0 => {
            format!("{} (exit {code})", snapshot.title)
        }
        _ => snapshot.title.clone(),
    };
    Tooltip::new(tooltip)
        .child(
            LayoutObserver::new(move |rect| {
                if write_drag_rects {
                    drag_for_obs.set_tab_rect(id, rect);
                }
            })
            .child(region),
        )
        .keyed(rctx.key(format!("terminal-tab-{id}")))
}

fn group_section(
    cx: &mut BuildCx,
    group: &TabGroupSnapshot,
    snapshots: &[TabSnapshot],
    rctx: &RailCtx<'_>,
) -> View {
    let members: Vec<&TabSnapshot> = snapshots
        .iter()
        .filter(|s| s.group_id == Some(group.id))
        .collect();
    let rollup = GroupRollup {
        any_unread: members.iter().any(|s| s.unread),
        any_attention: members.iter().any(|s| s.needs_attention),
        any_active: members.iter().any(|s| s.active),
        rolled_status: roll_up_command_status(&members),
        rolled_program_status: roll_up_program_status(&members),
    };
    let compact = rctx.presentation == RailPresentation::Compact;
    let indent = if compact { 4.0 } else { 10.0 };

    let header = group_header_row(cx, group, rollup, rctx);
    harbor_widget::view! {
        Disclosure::new("")
            .header(header)
            .open(!group.collapsed)
            .gap(2.0)
            .expect("valid group column gap")
            .keyed(rctx.key(format!("tab-group-section-{}", group.id))) => {
            if !members.is_empty() {
                Column::with_options(FlexOptions {
                    gap: 2.0,
                    cross_axis_alignment: CrossAxisAlignment::Stretch,
                    ..Default::default()
                })
                .expect("valid group members column") => {
                    for member in members {
                        Padding::new(Insets {
                            top: 0.0,
                            right: 0.0,
                            bottom: 0.0,
                            left: indent,
                        })
                        .expect("valid indent")
                        .keyed(rctx.key(format!("terminal-tab-group-indent-{}", member.id))) => {
                            tab_row(cx, member, rctx);
                        }
                    }
                }
            }
        }
    }
}

fn group_header_row(
    cx: &mut BuildCx,
    group: &TabGroupSnapshot,
    rollup: GroupRollup,
    rctx: &RailCtx<'_>,
) -> impl Component + use<> {
    let GroupRollup {
        any_unread,
        any_attention,
        any_active,
        rolled_status,
        rolled_program_status,
    } = rollup;
    let presentation = rctx.presentation;
    let drag_visual = rctx.drag_visual;
    let controller = rctx.controller;
    let dispatcher = rctx.dispatcher.clone();
    let tokens = rctx.tokens;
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
    let write_drag_rects = rctx.write_drag_rects;
    let key_prefix = rctx.surface.key_prefix();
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
    if rctx.surface == RailSurface::Docked
        && let Some(handle) = controller.group_focus(gid)
    {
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
                        if collapsed && (any_unread || any_attention || rolled_program_status.is_some() || rolled_status.is_some()) {
                            Icon::new(LucideIcon::Dot)
                                .size(10.0)
                                .expect("valid icon size")
                                .foreground(
                                    rolled_program_status
                                        .map(|k| program_status_color(k, &tokens_copy))
                                        .or_else(|| rolled_status.map(|s| command_status_color(s, fg, &tokens_copy)))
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
                        if collapsed && any_attention {
                            Icon::new(LucideIcon::Dot)
                                .size(12.0)
                                .expect("valid icon size")
                                .foreground(tokens_copy.accent)
                                .expect("valid color")
                                .keyed(format!("{key_prefix}tab-group-attention-{gid}"));
                        }
                        if collapsed && any_unread {
                            Icon::new(LucideIcon::Dot)
                                .size(12.0)
                                .expect("valid icon size")
                                .foreground(fg)
                                .expect("valid color");
                        }
                        if collapsed && let Some(kind) = rolled_program_status {
                            program_status_badge(kind, &tokens_copy)
                                .keyed(format!("{key_prefix}tab-group-program-status-{gid}"));
                        } else if collapsed && let Some(status) = rolled_status {
                            command_status_badge(status, fg, &tokens_copy);
                        }
                    }
                }
                group_add_button(cx, gid, add_dispatcher.clone(), &tokens_copy)
                    .keyed(format!("{key_prefix}tab-group-add-{gid}"));
            }
        }
    });

    Tooltip::new(tooltip)
        .child(
            LayoutObserver::new(move |rect| {
                if write_drag_rects {
                    drag_for_obs.set_group_header_rect(gid, rect);
                }
            })
            .child(region),
        )
        .keyed(rctx.key(format!("tab-group-header-{gid}")))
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

fn roll_up_program_status(members: &[&TabSnapshot]) -> Option<ProgramStatusKind> {
    let mut rolled = None;
    for member in members {
        rolled = ProgramStatusKind::merge_active(rolled, member.program_status);
    }
    rolled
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
    presentation: RailPresentation,
) -> DragRecognizer {
    let press_controller = controller.clone();
    let move_controller = controller.clone();
    let end_controller = controller.clone();
    let cancel_controller = controller.clone();
    let paint_controller = controller;
    DragRecognizer::new()
        .threshold(TAB_DRAG_THRESHOLD_DP)
        .expect("valid tab drag threshold")
        .on_press(move |origin| {
            let state = press_controller.state().read().clone();
            let drag = press_controller.drag();
            if let Some((tab_id, tab_rect, is_ungrouped)) = drag.tab_at_point(origin, &state) {
                let in_close_zone =
                    presentation == RailPresentation::Expanded && origin.x >= tab_rect.max.x - 28.0;
                if !in_close_zone {
                    drag.begin_press(0, tab_id, is_ungrouped, origin);
                    return true;
                }
            }
            false
        })
        .on_move(move |pos| {
            let state = move_controller.state().read().clone();
            let _ = move_controller
                .drag()
                .update_move(0, pos, &state, Instant::now());
        })
        .on_end(move |pos| {
            let state = end_controller.state().read().clone();
            if let Some(cmd) = end_controller
                .drag()
                .finish_release(0, pos, &state, Instant::now())
            {
                dispatcher.dispatch(AppCommandRequest {
                    command: AppCommand::Group(cmd),
                    focus: TabFocusPolicy::PreserveRail,
                    source: CommandSource::Direct,
                });
            }
        })
        .on_cancel(move || {
            cancel_controller.drag().cancel();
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
            vec![Primitive::quad(
                Rect {
                    min: Point::new(min_x, min_y),
                    max: Point::new(max_x, max_y),
                },
                accent_color,
                1.0,
            )]
        })
}

fn rail_style(cx: &BuildCx, compact: bool, tokens: &ProductTokens) -> ControlStyle {
    design::interactive_row_style(
        cx,
        tokens,
        InteractiveRowStyleSpec {
            foreground: tokens.foreground,
            min_height: 34.0,
            horizontal_padding: if compact { 3.0 } else { 6.0 },
            hc_border_width: 1.5,
            hc_selected_border: true,
        },
    )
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

// Square 20x20dp badge box around a 12dp icon.
const RAIL_ICON_BADGE_PADDING: Insets = Insets {
    top: 4.0,
    right: 4.0,
    bottom: 4.0,
    left: 4.0,
};

fn rail_icon_badge(icon: LucideIcon, fg: Color, tokens: &ProductTokens) -> Badge {
    let border = (tokens.appearance.preset == ResolvedAppearancePreset::HighContrast).then_some(fg);
    let decoration = Badge::tinted_decoration(fg, border, 4.0).expect("valid rail badge style");
    Badge::icon(icon)
        .icon_size(12.0)
        .expect("valid rail badge icon size")
        .padding(RAIL_ICON_BADGE_PADDING)
        .expect("valid rail badge padding")
        .decoration(decoration)
        .foreground(fg)
        .expect("valid rail badge color")
}

fn command_status_badge(
    status: CommandStatus,
    base_foreground: Color,
    tokens: &ProductTokens,
) -> Badge {
    let fg = command_status_color(status, base_foreground, tokens);
    let icon = match status {
        CommandStatus::Running => LucideIcon::Ellipsis,
        CommandStatus::Finished(Some(0)) => LucideIcon::Check,
        CommandStatus::Finished(Some(_)) => LucideIcon::X,
        CommandStatus::Finished(None) => LucideIcon::Dot,
    };
    rail_icon_badge(icon, fg, tokens)
}

fn broadcast_tab_badge(tokens: &ProductTokens) -> Badge {
    rail_icon_badge(LucideIcon::Radio, tokens.warning, tokens)
}

fn program_status_color(kind: ProgramStatusKind, tokens: &ProductTokens) -> Color {
    match kind {
        ProgramStatusKind::WaitingInput => tokens.warning,
        ProgramStatusKind::Error => tokens.status_error,
        ProgramStatusKind::Running => tokens.status_running,
        ProgramStatusKind::Idle => tokens.muted,
    }
}

fn program_status_badge(kind: ProgramStatusKind, tokens: &ProductTokens) -> Badge {
    let fg = program_status_color(kind, tokens);
    let icon = match kind {
        ProgramStatusKind::WaitingInput => LucideIcon::Bell,
        ProgramStatusKind::Error => LucideIcon::TriangleAlert,
        ProgramStatusKind::Running => LucideIcon::Ellipsis,
        ProgramStatusKind::Idle => LucideIcon::Dot,
    };
    rail_icon_badge(icon, fg, tokens)
}

fn progress_bar(progress: ProgressState, tokens: &ProductTokens) -> View {
    let (color, percent, indeterminate) = match progress {
        ProgressState::Hidden => (tokens.accent, 0u8, false),
        ProgressState::Normal(pct) => (tokens.status_running, pct.unwrap_or(100).min(100), false),
        ProgressState::Error(pct) => (tokens.status_error, pct.unwrap_or(100).min(100), false),
        ProgressState::Indeterminate => (tokens.accent, 45u8, true),
        ProgressState::Paused(pct) => (tokens.warning, pct.unwrap_or(100).min(100), false),
    };
    let track_color = Color {
        a: if tokens.appearance.preset == ResolvedAppearancePreset::HighContrast {
            0.35
        } else {
            0.18
        },
        ..color
    };
    let fill_units = std::num::NonZeroU32::new(u32::from(percent.max(2))).expect("non-zero");
    let rem_units = std::num::NonZeroU32::new(u32::from(100u8.saturating_sub(percent.max(2))));
    let track = BoxDecoration::new()
        .try_color(track_color)
        .expect("valid progress track color");
    let fill = BoxDecoration::new()
        .try_color(color)
        .expect("valid progress fill color");
    if indeterminate {
        return harbor_widget::view! {
            SizedBox::height(2.0).expect("valid progress height") => {
                DecoratedBox::new(track) => {
                    Row::new() => {
                        Expanded::new().factor(std::num::NonZeroU32::new(28).unwrap()) => {
                            DecoratedBox::new(BoxDecoration::new());
                        }
                        Expanded::new().factor(std::num::NonZeroU32::new(44).unwrap()) => {
                            DecoratedBox::new(fill);
                        }
                        Expanded::new().factor(std::num::NonZeroU32::new(28).unwrap()) => {
                            DecoratedBox::new(BoxDecoration::new());
                        }
                    }
                }
            }
        };
    }
    harbor_widget::view! {
        SizedBox::height(2.0).expect("valid progress height") => {
            DecoratedBox::new(track) => {
                Row::new() => {
                    Expanded::new().factor(fill_units) => {
                        DecoratedBox::new(fill);
                    }
                    if let Some(rem) = rem_units {
                        Expanded::new().factor(rem) => {
                            DecoratedBox::new(BoxDecoration::new());
                        }
                    }
                }
            }
        }
    }
}
