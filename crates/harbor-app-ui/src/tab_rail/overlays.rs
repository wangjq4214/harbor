//! Compact flyout and hidden-mode morphing portal overlays for the tab rail.

use super::{RailCtx, RailSelectionHighlight, RailSurface};
use crate::appearance::{GlassAppearance, design_system::ProductTokens, popup_icon_button_style};
use harbor_app::{
    command::{AppCommand, AppCommandRequest, CommandSource},
    tab_drag::TabDragVisual,
    tab_view::{RailPresentation, TabFocusPolicy, TabUiState},
    workspace::{ResolvedAppearance, WorkspaceUiController},
};
use harbor_widget::{
    Align, Alignment2D, BorderRadius, BoxDecoration, BuildCx, Color, Column, ComponentExt as _,
    CrossAxisAlignment, DecoratedBox, Dispatcher, Expanded, FlexOptions, Icon, IconButton, Insets,
    InteractiveRegion, IntoChildView, LucideIcon, MouseRegion, OverflowBox, Padding, Point, Portal,
    Rect, Row, ScrollController, Signal, Size, SizedBox, Stack, TextLabel, Tooltip, View,
    animation::{Morph, MorphConfig, MorphInput},
};

const HIDDEN_BUTTON_HEIGHT_DP: f32 = 28.0;
const HIDDEN_BUTTON_WIDTH_DP: f32 = 32.0;
const HIDDEN_BUTTON_BADGE_WIDTH_DP: f32 = 58.0;

fn hidden_button_glyphs(
    fg: Color,
    attention_count: usize,
    accent: Color,
    keyed_badge: bool,
) -> View {
    let badge = (attention_count > 0).then(|| {
        let mut badge_fg = Color::WHITE;
        badge_fg.a *= fg.a;
        let mut badge_bg = accent;
        badge_bg.a *= fg.a;
        let box_view = DecoratedBox::new(
            BoxDecoration::new()
                .try_color(badge_bg)
                .expect("valid attention badge fill")
                .border_radius(
                    harbor_widget::BorderRadius::all(999.0).expect("valid badge radius"),
                ),
        )
        .child(
            Padding::symmetric(5.0, 1.0)
                .expect("valid badge padding")
                .child(
                    TextLabel::new(if attention_count > 9 {
                        "9+".to_owned()
                    } else {
                        attention_count.to_string()
                    })
                    .foreground(badge_fg)
                    .expect("valid badge foreground"),
                ),
        );
        if keyed_badge {
            box_view
                .keyed("hidden-rail-attention-badge")
                .into_child_view()
        } else {
            box_view.into_child_view()
        }
    });
    harbor_widget::view! {
        Align::new(Alignment2D::CENTER).loose()
            => Row::with_options(FlexOptions {
                gap: 5.0,
                cross_axis_alignment: CrossAxisAlignment::Center,
                ..Default::default()
            }) => {
                Icon::new(LucideIcon::Layers)
                    .size(16.0)
                    .expect("valid floating rail icon size")
                    .foreground(fg)
                    .expect("valid floating rail icon color");
                if let Some(badge) = badge {
                    badge;
                }
            }
    }
}

pub(super) struct HiddenPortalProps<'a> {
    pub(super) state: &'a TabUiState,
    pub(super) ui: &'a WorkspaceUiController,
    pub(super) drag_visual: Option<TabDragVisual>,
    pub(super) pane_drag_visual: Option<harbor_app::pane_drag::PaneDragVisual>,
    pub(super) dispatcher: Dispatcher<AppCommandRequest>,
    pub(super) appearance: ResolvedAppearance,
    pub(super) tokens: &'a ProductTokens,
    pub(super) overlay_scroll: ScrollController,
    pub(super) morph_cfg: MorphConfig,
    pub(super) morph_open: bool,
    pub(super) morph_progress: f32,
    pub(super) morph_animating: bool,
    pub(super) ghost_progress: f32,
    pub(super) attention_count: usize,
    pub(super) portal_viewport: Signal<Size>,
    pub(super) highlight: RailSelectionHighlight,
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
        morph_cfg,
        morph_open,
        morph_progress,
        morph_animating,
        ghost_progress,
        attention_count,
        portal_viewport,
        highlight,
    } = props;
    let controller = ui.tabs();

    let collapsed_w = if attention_count > 0 {
        HIDDEN_BUTTON_BADGE_WIDTH_DP
    } else {
        HIDDEN_BUTTON_WIDTH_DP
    };
    let collapsed_h = HIDDEN_BUTTON_HEIGHT_DP;
    let expanded_w = RailPresentation::Expanded.width();
    let avail_h = (portal_viewport.read().height - 16.0).max(collapsed_h);

    let morph = Morph::evaluate_geometry(
        morph_cfg,
        MorphInput {
            open: morph_open,
            trigger_rect: Rect::from_min_size(Point::ZERO, Size::new(collapsed_w, collapsed_h)),
            menu_rect: Rect::from_min_size(Point::ZERO, Size::new(expanded_w, avail_h)),
        },
        morph_progress,
        morph_animating,
    );

    let surface_view = if morph.mounted {
        highlight.set_active(super::active_highlight_target(state), state);
        let morphed_size = morph.menu_shape.rect.size();
        let morphed_radius =
            BorderRadius::all(morph.menu_shape.corner_radii[0]).unwrap_or_default();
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
                write_drag_rects: super::DragRectGate::Always,
                controller,
                pane_drag: ui.pane_drag().clone(),
                dispatcher,
                tokens,
                highlight: Some(highlight),
            },
            overlay_scroll,
        );
        let popover_column = harbor_widget::view! {
            Column::with_options(FlexOptions {
                cross_axis_alignment: CrossAxisAlignment::Stretch,
                ..Default::default()
            }) => {
                Padding::trbl(6.0, 6.0, 4.0, 10.0).expect("valid popover header padding")
                    => Row::with_options(FlexOptions {
                        gap: 4.0,
                        cross_axis_alignment: CrossAxisAlignment::Center,
                        ..Default::default()
                    }) => {
                        Expanded::new()
                            => TextLabel::new("Tabs")
                                .foreground(tokens.secondary)
                                .expect("valid popover header color");
                        Tooltip::new("Pin tab rail")
                            .style(GlassAppearance::tooltip_for(appearance))
                            => IconButton::new(LucideIcon::Columns2, "Pin tab rail")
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
                Expanded::new() => popover_body;
            }
        };
        let mut surface = GlassAppearance::floating_rail_for(appearance);
        surface.radius = morphed_radius;
        let icon_alpha = (1.0 - morph.progress / 0.25).clamp(0.0, 1.0);
        let btn_colors = popup_icon_button_style(cx, appearance);
        let mut morph_fg = if morph_open {
            btn_colors.hovered.foreground
        } else {
            btn_colors.normal.foreground
        };
        morph_fg.a *= icon_alpha;
        let panel_content = harbor_widget::view! {
            Stack::new() => {
                if morph.content_opacity > 0.01 {
                    OverflowBox::new(Size::new(expanded_w, avail_h))
                        .expect("valid expanded popover size")
                        => popover_column;
                }
                if icon_alpha > 0.01 {
                    SizedBox::new(Size::new(collapsed_w, collapsed_h))
                        .expect("valid morph icon slot size")
                        => hidden_button_glyphs(morph_fg, attention_count, tokens.accent, false);
                }
            }
        };
        harbor_widget::view! {
            SizedBox::new(morphed_size)
                .expect("valid morphed popover size")
                .keyed("hidden-rail-popover")
                => surface.glass_panel()
                => panel_content;
        }
    } else {
        highlight.clear();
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
            Tooltip::new("Restore tab rail")
                .style(GlassAppearance::tooltip_for(appearance))
                => InteractiveRegion::new()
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
                        hidden_button_glyphs(fg, attention_count, accent, true)
                    })
                    .keyed("hidden-rail-button");
        };
        let surface = GlassAppearance::hidden_rail_button_for(appearance, ghost_progress);
        harbor_widget::view! {
            SizedBox::new(Size::new(collapsed_w, collapsed_h))
                .expect("valid collapsed floating button size")
                => surface.glass_panel()
                => button_inner;
        }
    };

    let ui_enter = ui.clone();
    let ui_exit = ui.clone();
    // Zero-width docked slot keeps terminal at full window width; single morphing surface mounts via Portal.
    harbor_widget::view! {
        Stack::new() => {
            SizedBox::width(0.0).expect("valid zero rail width");
            Portal::new()
                => crate::workspace::viewport_layout_observer(portal_viewport)
                => Align::new(Alignment2D::TOP_LEFT)
                    .loose()
                    .insets(Insets::all(8.0))
                    .expect("valid hidden rail portal insets")
                => MouseRegion::new()
                    .on_enter(move |_| ui_enter.set_rail_trigger_hovered(true))
                    .on_exit(move |_| {
                        ui_exit.set_rail_trigger_hovered(false);
                        ui_exit.set_rail_overlay_hovered(false);
                    })
                    .keyed("hidden-rail-trigger")
                => surface_view;
        }
    }
}
