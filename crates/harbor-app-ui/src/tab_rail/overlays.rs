//! Compact flyout and hidden-mode morphing portal overlays for the tab rail.

use std::time::Instant;

use super::{RailCtx, RailSurface};
use crate::appearance::{GlassAppearance, design_system::ProductTokens, popup_icon_button_style};
use harbor_app::{
    command::{AppCommand, AppCommandRequest, CommandSource},
    tab_drag::TabDragVisual,
    tab_view::{RailPresentation, TabFocusPolicy, TabUiState},
    workspace::{ResolvedAppearance, WorkspaceUiController},
};
use harbor_widget::{
    Align, Alignment2D, BoxDecoration, Column, ComponentExt as _, CrossAxisAlignment, DecoratedBox,
    Dispatcher, Expanded, FlexOptions, Icon, IconButton, Insets, InteractiveRegion, LayoutObserver,
    LucideIcon, MouseRegion, Portal, PositionAlignment, Presence, Row, ScrollController, SizedBox,
    Stack,
    layout::Size,
    scene::primitive::Color,
    signal::Signal,
    view::{BuildCx, View},
    widgets::{Tooltip, padding::Padding, text_label::TextLabel},
};

const HIDDEN_BUTTON_HEIGHT_DP: f32 = 28.0;
const HIDDEN_BUTTON_WIDTH_DP: f32 = 32.0;
const HIDDEN_BUTTON_BADGE_WIDTH_DP: f32 = 58.0;

pub(super) struct HiddenPortalProps<'a> {
    pub(super) state: &'a TabUiState,
    pub(super) ui: &'a WorkspaceUiController,
    pub(super) drag_visual: Option<TabDragVisual>,
    pub(super) pane_drag_visual: Option<harbor_app::pane_drag::PaneDragVisual>,
    pub(super) dispatcher: Dispatcher<AppCommandRequest>,
    pub(super) appearance: ResolvedAppearance,
    pub(super) tokens: &'a ProductTokens,
    pub(super) overlay_scroll: ScrollController,
    pub(super) popover_presence: Presence,
    pub(super) ghost_progress: f32,
    pub(super) attention_count: usize,
    pub(super) portal_viewport: Signal<Size>,
}

pub(super) fn hidden_rail_portal(cx: &mut BuildCx, props: HiddenPortalProps<'_>) -> View {
    let HiddenPortalProps {
        state,
        ui,
        drag_visual,
        pane_drag_visual,
        dispatcher,
        appearance,
        tokens,
        overlay_scroll,
        popover_presence,
        ghost_progress,
        attention_count,
        portal_viewport,
    } = props;
    let controller = ui.tabs();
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
        let mut pin_style = super::rail_style(cx, true, tokens);
        pin_style.min_height = 24.0;
        pin_style.horizontal_padding = 4.0;
        pin_style.radius = 6.0;
        let popover_body = super::rail_contents(
            cx,
            state,
            RailCtx {
                surface: RailSurface::HiddenPopover,
                presentation: RailPresentation::Expanded,
                drag_visual,
                pane_drag_visual,
                write_drag_rects: true,
                controller,
                pane_drag: ui.pane_drag().clone(),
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
        let popover_panel = {
            let surface = GlassAppearance::for_appearance(appearance, false);
            harbor_widget::view! {
                surface.glass_panel() => {
                    popover_column;
                }
            }
        };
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
        let floating_button = {
            let surface = GlassAppearance::hidden_rail_button_for(appearance, ghost_progress);
            harbor_widget::view! {
                surface.glass_panel() => {
                    button_inner;
                }
            }
        };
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
                                let hold = ui_enter.should_hold_rail_overlay_open();
                                ui_enter
                                    .tabs()
                                    .hover()
                                    .set_trigger_hovered(true, Instant::now(), hold);
                            })
                            .on_exit(move |_| {
                                let hold = ui_exit.should_hold_rail_overlay_open();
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
