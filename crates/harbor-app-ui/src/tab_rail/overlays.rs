//! Compact flyout and hidden-mode morphing portal overlays for the tab rail.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use super::{
    DragRectGate, RailCtx, RailSelectionHighlight, RailSurface, active_highlight_target,
    rail_contents,
};
use crate::appearance::{
    GHOST_TRANSITION, GlassAppearance,
    design_system::{self as app_design, ProductTokens},
    ghost_pill_button_style, popup_icon_button_style, terminal_overlay_appearance,
};
use harbor_app::{
    command::{AppCommand, AppCommandRequest, CommandSource},
    tab_rail::view::{RailPresentation, TabFocusPolicy},
    workspace::{ResolvedAppearance, WorkspaceUiController},
};
use harbor_widget::prelude::*;

/// Snappy non-linear transition for transient tab rail floating overlays.
const RAIL_OVERLAY_TRANSITION: TransitionSpec =
    TransitionSpec::tween(Duration::from_millis(200), Curve::SNAPPY_EASE_OUT);

fn hidden_popover_morph_config() -> MorphConfig {
    MorphConfig {
        open_spring: SpringSpec::from_response_damping(0.30, 0.84),
        close_spring: SpringSpec::from_response_damping(0.24, 0.92),
        peak_soft: 0.0,
        peak_melt: 0.0,
        trigger_radii: [app_design::PANEL_RADIUS; 4],
        menu_radii: [app_design::PANEL_RADIUS; 4],
    }
}

fn track_presentation_changed(cx: &mut BuildCx, current: RailPresentation) -> bool {
    let last_presentation = cx.use_state(|| Rc::new(Cell::new(current))).read().clone();
    last_presentation.replace(current) != current
}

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
                    BorderRadius::all(app_design::RADIUS_PILL).expect("valid badge radius"),
                ),
        )
        .child(
            Padding::symmetric(app_design::SPACE_1, 1.0)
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
                gap: app_design::ICON_LABEL_GAP_COMPACT,
                cross_axis_alignment: CrossAxisAlignment::Center,
                ..Default::default()
            }) => {
                Icon::new(LucideIcon::Layers)
                    .size(app_design::ICON_MD)
                    .expect("valid floating rail icon size")
                    .foreground(fg)
                    .expect("valid floating rail icon color");
                if let Some(badge) = badge {
                    badge;
                }
            }
    }
}

#[derive(Clone)]
pub(super) struct CompactFlyoutOverlayView {
    pub(super) ui: WorkspaceUiController,
    pub(super) dispatcher: Dispatcher<AppCommandRequest>,
    pub(super) appearance: ResolvedAppearance,
    pub(super) flyout_mounted: Rc<Cell<bool>>,
    pub(super) docked_highlight: RailSelectionHighlight,
}

impl Component for CompactFlyoutOverlayView {
    fn build(&self, cx: &mut BuildCx) -> View {
        let controller = self.ui.tabs();
        cx.track(controller.state());
        cx.track(controller.hover().visible_signal());
        cx.track(controller.drag().visual());
        cx.track(self.ui.pane_drag().visual());
        let state = controller.state().read().clone();
        let overlay_scroll = cx.use_state(ScrollController::new).read().clone();
        let highlight = cx.use_state(RailSelectionHighlight::new).read().clone();
        let presentation_changed = track_presentation_changed(cx, state.presentation);
        let overlay_open =
            state.presentation == RailPresentation::Compact && controller.hover().is_visible();
        let overlay_snap = presentation_changed
            || state.presentation != RailPresentation::Compact
            || (!overlay_open && controller.hover().last_close_immediate());
        let overlay_presence =
            cx.use_presence_immediate(overlay_open, overlay_snap, RAIL_OVERLAY_TRANSITION);

        let flyout_mounted =
            state.presentation == RailPresentation::Compact && overlay_presence.is_mounted();
        self.flyout_mounted.set(flyout_mounted);
        self.docked_highlight.set_suppressed(flyout_mounted);
        if !flyout_mounted {
            highlight.clear();
            return Stack::new().build(cx);
        }

        highlight.set_active(active_highlight_target(&state), &state);
        let compact_w = RailPresentation::Compact.width();
        let expanded_w = RailPresentation::Expanded.width();
        let animated_width = (compact_w + (expanded_w - compact_w) * overlay_presence.progress())
            .clamp(compact_w, expanded_w);
        let drag_visual = *controller.drag().visual().read();
        let pane_drag_visual = *self.ui.pane_drag().visual().read();
        let tokens = ProductTokens::resolve(self.appearance);
        let tooltip_appearance =
            terminal_overlay_appearance(self.appearance, self.ui.terminal_palette().background);
        let flyout_contents = rail_contents(
            cx,
            &state,
            RailCtx {
                surface: RailSurface::CompactFlyout,
                presentation: RailPresentation::Expanded,
                drag_visual,
                pane_drag_visual,
                write_drag_rects: DragRectGate::Always,
                controller,
                pane_drag: self.ui.pane_drag().clone(),
                dispatcher: self.dispatcher.clone(),
                tokens: &tokens,
                tooltip_appearance,
                highlight,
            },
            overlay_scroll,
        );
        let surface = GlassAppearance::compact_flyout_for(
            self.appearance,
            self.ui.terminal_palette().background,
        );
        let ui_ov_enter = self.ui.clone();
        let ui_ov_exit = self.ui.clone();
        harbor_widget::view! {
            Portal::new()
                => Align::new(Alignment2D::TOP_LEFT)
                    .loose()
                    .insets(Insets::all(app_design::SPACE_1))
                    .expect("valid compact flyout insets")
                => MouseRegion::new()
                    .on_enter(move |_| ui_ov_enter.set_rail_overlay_hovered(true))
                    .on_exit(move |_| ui_ov_exit.set_rail_overlay_hovered(false))
                    .keyed("compact-rail-flyout")
                => SizedBox::width(animated_width).expect("valid animated flyout width")
                => surface.glass_panel()
                => OverflowBox::width(expanded_w).expect("valid expanded flyout overflow width")
                => flyout_contents;
        }
    }
}

#[derive(Clone)]
pub(super) struct HiddenRailView {
    pub(super) ui: WorkspaceUiController,
    pub(super) dispatcher: Dispatcher<AppCommandRequest>,
    pub(super) appearance: ResolvedAppearance,
}

impl Component for HiddenRailView {
    fn build(&self, cx: &mut BuildCx) -> View {
        let ui = &self.ui;
        let controller = ui.tabs();
        cx.track(controller.state());
        cx.track(controller.hover().visible_signal());
        cx.track(controller.hover().idle_signal());
        cx.track(controller.drag().visual());
        cx.track(ui.pane_drag().visual());
        let state = controller.state().read().clone();
        let drag_visual = *controller.drag().visual().read();
        let pane_drag_visual = *ui.pane_drag().visual().read();
        let appearance =
            terminal_overlay_appearance(self.appearance, ui.terminal_palette().background);
        let tokens = ProductTokens::resolve(appearance);
        let overlay_scroll = cx.use_state(ScrollController::new).read().clone();
        let highlight = cx.use_state(RailSelectionHighlight::new).read().clone();
        let presentation_changed = track_presentation_changed(cx, state.presentation);
        let morph_open =
            state.presentation == RailPresentation::Hidden && controller.hover().is_visible();
        let overlay_snap =
            presentation_changed || (!morph_open && controller.hover().last_close_immediate());
        let morph_cfg = hidden_popover_morph_config();
        let morph_spring = TransitionSpec::spring(if morph_open {
            morph_cfg.open_spring
        } else {
            morph_cfg.close_spring
        });
        let morph_anim = cx.use_animated_f32_immediate(
            if morph_open { 1.0 } else { 0.0 },
            overlay_snap,
            morph_spring,
        );
        let morph_progress = morph_anim.value();
        let morph_animating = morph_anim.is_animating();
        let morph_mounted = morph_open || morph_animating || morph_progress > 1e-3;
        let attention_count = state.snapshots.iter().filter(|s| s.needs_attention).count();
        let portal_viewport = cx
            .use_state(|| Signal::new(Size::new(1000.0, 480.0)))
            .read()
            .clone();
        cx.track(&portal_viewport);
        let ghost_target = if state.presentation == RailPresentation::Hidden
            && !morph_mounted
            && controller.hover().is_idle()
            && attention_count == 0
        {
            1.0
        } else {
            0.0
        };
        let ghost_snap = presentation_changed || state.presentation != RailPresentation::Hidden;
        let ghost_progress = cx
            .use_animated_f32_immediate(ghost_target, ghost_snap, GHOST_TRANSITION)
            .value()
            .clamp(0.0, 1.0);
        let dispatcher = self.dispatcher.clone();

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
            highlight.set_active(active_highlight_target(&state), &state);
            let morphed_size = morph.menu_shape.rect.size();
            let morphed_radius =
                BorderRadius::all(morph.menu_shape.corner_radii[0]).unwrap_or_default();
            let pin_dispatcher = dispatcher.clone();
            let hover_for_pin = controller.hover().clone();
            let mut pin_style = super::rail_style(cx, true, &tokens);
            pin_style.min_height = 24.0;
            pin_style.horizontal_padding = app_design::SPACE_1;
            pin_style.radius = app_design::RAIL_ROW_RADIUS;
            let popover_body = rail_contents(
                cx,
                &state,
                RailCtx {
                    surface: RailSurface::HiddenPopover,
                    presentation: RailPresentation::Expanded,
                    drag_visual,
                    pane_drag_visual,
                    write_drag_rects: DragRectGate::Always,
                    controller,
                    pane_drag: ui.pane_drag().clone(),
                    dispatcher,
                    tokens: &tokens,
                    tooltip_appearance: appearance,
                    highlight,
                },
                overlay_scroll,
            );
            let popover_column = harbor_widget::view! {
                Column::with_options(FlexOptions {
                    cross_axis_alignment: CrossAxisAlignment::Stretch,
                    ..Default::default()
                }) => {
                    Padding::trbl(
                        super::RAIL_CONTENT_INSET,
                        super::RAIL_CONTENT_INSET,
                        app_design::SPACE_1,
                        app_design::SPACE_3,
                    )
                    .expect("valid popover header padding")
                        => Row::with_options(FlexOptions {
                            gap: app_design::SPACE_1,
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
                                    .icon_size(app_design::ICON_SM)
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
            let btn_style = ghost_pill_button_style(cx, appearance, ghost_progress);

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
            let surface = GlassAppearance::ghost_pill_for(appearance, ghost_progress);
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
                        .insets(Insets::all(app_design::SPACE_2))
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
}
