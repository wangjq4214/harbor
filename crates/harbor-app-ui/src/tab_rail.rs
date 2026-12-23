//! Tab rail presentation and tab-specific controls.

mod drag;
mod items;
mod overlays;

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::appearance::{
    GlassAppearance,
    design_system::{self as design, InteractiveRowStyleSpec, ProductTokens},
};
use harbor_app::{
    command::{AppCommand, AppCommandRequest},
    pane_drag::PaneDragVisual,
    tab_drag::TabDragVisual,
    tab_manager::RailItem,
    tab_view::{RailPresentation, TabCommand, TabUiController, TabUiState},
    workspace::{ResolvedAppearance, WorkspaceUiController},
};
use harbor_widget::{
    Align, Alignment2D, Axis, Column, ComponentExt as _, ControlStyle, CrossAxisAlignment, Curve,
    Dispatcher, Expanded, Flex, FlexOptions, Insets, LayoutObserver, LucideIcon, MouseRegion,
    Portal, PositionAlignment, ScrollController, ScrollView, Separator, SizedBox, Stack,
    TransitionSpec,
    layout::Size,
    signal::Signal,
    view::{BuildCx, View},
    widgets::padding::Padding,
};

/// Snappy non-linear transition for transient tab rail floating overlays.
const RAIL_OVERLAY_TRANSITION: TransitionSpec =
    TransitionSpec::tween(Duration::from_millis(200), Curve::SNAPPY_EASE_OUT);

/// Smooth fade transition for the `Hidden` floating button idle ghost state.
const RAIL_GHOST_TRANSITION: TransitionSpec =
    TransitionSpec::tween(Duration::from_millis(220), Curve::EaseInOut);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum RailSurface {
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

pub(super) struct RailCtx<'a> {
    pub(super) surface: RailSurface,
    pub(super) presentation: RailPresentation,
    pub(super) drag_visual: Option<TabDragVisual>,
    pub(super) pane_drag_visual: Option<PaneDragVisual>,
    pub(super) write_drag_rects: bool,
    pub(super) controller: &'a TabUiController,
    pub(super) pane_drag: harbor_app::pane_drag::PaneDragController,
    pub(super) dispatcher: Dispatcher<AppCommandRequest>,
    pub(super) tokens: &'a ProductTokens,
}

impl<'a> RailCtx<'a> {
    pub(super) fn key(&self, base: impl std::fmt::Display) -> String {
        format!("{}{base}", self.surface.key_prefix())
    }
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
    cx.track(ui.pane_drag().visual());
    let drag_visual = *controller.drag().visual().read();
    let pane_drag_visual = *ui.pane_drag().visual().read();
    let pane_drag = ui.pane_drag().clone();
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
        return overlays::hidden_rail_portal(
            cx,
            overlays::HiddenPortalProps {
                state,
                ui,
                drag_visual,
                pane_drag_visual,
                dispatcher,
                appearance,
                tokens: &tokens,
                overlay_scroll,
                popover_presence: overlay_presence,
                ghost_progress,
                attention_count,
                portal_viewport,
            },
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
            pane_drag_visual,
            write_drag_rects: !flyout_mounted,
            controller,
            pane_drag: pane_drag.clone(),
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
                pane_drag_visual,
                write_drag_rects: true,
                controller,
                pane_drag,
                dispatcher,
                tokens: &tokens,
            },
            overlay_scroll,
        );
        let flyout_panel = {
            let surface = GlassAppearance::for_appearance(appearance, false);
            harbor_widget::view! {
                surface.glass_panel() => {
                    flyout_contents;
                }
            }
        };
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
                            let hold = ui_ov_enter.should_hold_rail_overlay_open();
                            ui_ov_enter
                                .tabs()
                                .hover()
                                .set_overlay_hovered(true, Instant::now(), hold);
                        })
                        .on_exit(move |_| {
                            let hold = ui_ov_exit.should_hold_rail_overlay_open();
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
                        let hold = ui_enter.should_hold_rail_overlay_open();
                        ui_enter
                            .tabs()
                            .hover()
                            .set_trigger_hovered(true, Instant::now(), hold);
                    }
                })
                .on_exit(move |_| {
                    if ui_exit.tabs().state().read().presentation == RailPresentation::Compact {
                        let hold = ui_exit.should_hold_rail_overlay_open();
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

pub(super) fn rail_contents(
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
        items::rail_action(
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
    let drag_listener = drag::rail_drag_listener(
        rail_ctx.controller.clone(),
        rail_ctx.pane_drag.clone(),
        rail_ctx.dispatcher.clone(),
        rail_ctx.tokens.accent,
        rail_ctx.presentation,
    );
    let pane_drag_for_rail_rect = rail_ctx.pane_drag.clone();
    let write_rail_rect = rail_ctx.write_drag_rects;
    harbor_widget::view! { SizedBox::width(rail_ctx.presentation.width()) => {
        Column::with_options(FlexOptions { cross_axis_alignment: CrossAxisAlignment::Stretch, ..Default::default() }) => {
            Expanded::new() => {
                LayoutObserver::new(move |rect| {
                    if write_rail_rect {
                        pane_drag_for_rail_rect.set_rail_rect(rect);
                    }
                }) => {
                    drag_listener => {
                    ScrollView::new().controller(scroll) => {
                        Padding::new(Insets { top: if rail_ctx.surface == RailSurface::CompactFlyout { 6.0 } else { 0.0 }, right: 6.0, bottom: 4.0, left: 6.0 }) => {
                            Column::with_options(FlexOptions { gap: 4.0, cross_axis_alignment: CrossAxisAlignment::Stretch, ..Default::default() }) => {
                                for item in state.rail_order.iter() {
                                    match *item {
                                        RailItem::Tab(tab_id) => {
                                            if let Some(snapshot) = state.snapshots.iter().find(|s| s.id == tab_id) {
                                                items::tab_row(cx, snapshot, &rail_ctx);
                                            }
                                        }
                                        RailItem::Group(group_id) => {
                                            if let Some(group) = state.groups.iter().find(|g| g.id == group_id) {
                                                items::group_section(cx, group, &state.snapshots, &rail_ctx);
                                            }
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

pub(super) fn rail_style(cx: &BuildCx, compact: bool, tokens: &ProductTokens) -> ControlStyle {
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
