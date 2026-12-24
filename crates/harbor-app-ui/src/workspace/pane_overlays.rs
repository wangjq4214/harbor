//! Pane-level hover controls, file-drop highlight, drag-drop preview, and ghost overlay.

use std::time::Duration;

use harbor_app::{
    command::{AppCommand, AppCommandRequest, CommandSource, PaneCommand},
    pane_drag::{PANE_DRAG_THRESHOLD_DP, PaneDockSide, PaneDropTarget},
    tab_manager::{PaneBinding, PaneId},
    tab_view::TabFocusPolicy,
    workspace::{ResolvedAppearance, ResolvedAppearancePreset, WorkspaceUiController},
};
use harbor_widget::{
    Align, Alignment2D, Border, ClipBehavior, ComponentExt as _, CrossAxisAlignment, CursorShape,
    Curve, DecoratedBox, DragRecognizer, Expanded, FlexOptions, Icon, IconButton, Insets,
    LucideIcon, MouseRegion, Portal, PositionAlignment, Row, Separator, SizedBox, Tooltip,
    TransitionSpec,
    decoration::{BorderRadius, BoxDecoration},
    layout::Size,
    scene::primitive::Color,
    signal::Signal,
    view::{BuildCx, Component, View},
    widgets::{padding::Padding, text_label::TextLabel},
};

use super::{shortcut_tooltip, viewport_layout_observer};
use crate::appearance::{GlassAppearance, design_system::ProductTokens, popup_icon_button_style};

const PANE_PILL_TRANSITION: TransitionSpec =
    TransitionSpec::tween(Duration::from_millis(160), Curve::SNAPPY_EASE_OUT);
const PANE_INDICATOR_REST_WIDTH: f32 = 44.0;
const PANE_INDICATOR_REST_HEIGHT: f32 = 7.0;
const PANE_PILL_EXPANDED_WIDTH: f32 = 64.0;
const PANE_PILL_EXPANDED_HEIGHT: f32 = 28.0;
pub(super) const PANE_DRAG_GHOST_WIDTH: f32 = 236.0;
pub(super) const PANE_DRAG_GHOST_HEIGHT: f32 = 128.0;
pub(super) const PANE_DRAG_GHOST_OFFSET: f32 = 14.0;
pub(super) const PANE_DRAG_GHOST_MARGIN: f32 = 8.0;

fn empty_overlay() -> View {
    harbor_widget::view! {
        Align::new(Alignment2D::CENTER).loose() => {
            SizedBox::new(Size::ZERO).expect("valid zero size");
        }
    }
}

fn accent_drop_decoration(
    appearance: ResolvedAppearance,
    opaque_alpha: f32,
    glass_alpha: f32,
) -> BoxDecoration {
    let tokens = ProductTokens::resolve(appearance);
    let fill = Color {
        a: if appearance.opaque_surfaces() {
            opaque_alpha
        } else {
            glass_alpha
        },
        ..tokens.accent
    };
    let border_width = if appearance.preset == ResolvedAppearancePreset::HighContrast {
        2.5
    } else {
        1.5
    };
    let border = Border::all(tokens.accent, border_width).expect("valid drop overlay border");
    BoxDecoration::new()
        .try_color(fill)
        .expect("valid drop overlay fill")
        .border(border)
        .border_radius(BorderRadius::all(6.0).unwrap())
}

pub(super) struct PaneHoverPill {
    pub(super) binding: PaneBinding,
    pub(super) ui: WorkspaceUiController,
    pub(super) appearance: ResolvedAppearance,
    pub(super) maximize_shortcut: Option<String>,
}

impl Component for PaneHoverPill {
    fn build(&self, cx: &mut BuildCx) -> View {
        let hovered = cx.use_state(|| Signal::new(false)).read().clone();
        cx.track(&hovered);
        let is_hovered = *hovered.read();
        let progress = cx
            .use_animated_f32(if is_hovered { 1.0 } else { 0.0 }, PANE_PILL_TRANSITION)
            .value()
            .clamp(0.0, 1.0);
        let expanded = progress >= 0.15;
        let width = PANE_INDICATOR_REST_WIDTH
            + (PANE_PILL_EXPANDED_WIDTH - PANE_INDICATOR_REST_WIDTH) * progress;
        let height = PANE_INDICATOR_REST_HEIGHT
            + (PANE_PILL_EXPANDED_HEIGHT - PANE_INDICATOR_REST_HEIGHT) * progress;
        let enter_hovered = hovered.clone();
        let exit_hovered = hovered;
        let binding = self.binding;
        let appearance = self.appearance;
        let pane_id = binding.pane.0;
        let bar_glass = GlassAppearance::pane_indicator_bar_for(appearance);
        let glass = GlassAppearance::pane_pill_for(appearance);
        let dispatcher_max = self.ui.dispatcher();
        let dispatcher_close = self.ui.dispatcher();
        let maximize_label = shortcut_tooltip("Maximize pane", self.maximize_shortcut.as_deref());
        let mut button_style = popup_icon_button_style(cx, appearance);
        button_style.min_height = 22.0;
        button_style.icon_size = 12.0;
        button_style.horizontal_padding = 5.0;
        button_style.radius = 11.0;
        let close_style = button_style.clone();

        let content = if expanded {
            harbor_widget::view! {
                SizedBox::new(Size::new(width, height)) => {
                    glass.glass_panel().keyed(format!("pane-indicator-bar-{pane_id}")) => {
                        Align::new(Alignment2D::CENTER).loose() => {
                            Row::with_options(FlexOptions {
                                gap: 2.0,
                                cross_axis_alignment: CrossAxisAlignment::Center,
                                ..Default::default()
                            }) => {
                                Tooltip::new(maximize_label.clone()) => {
                                    IconButton::new(LucideIcon::Square, &maximize_label)
                                        .style(button_style)
                                        .expect("valid pane maximize button style")
                                        .icon_size(12.0)
                                        .expect("valid pane maximize icon size")
                                        .focusable(false)
                                        .on_click(move |_| {
                                            dispatcher_max.dispatch(AppCommandRequest {
                                                command: AppCommand::Pane(
                                                    PaneCommand::MaximizePane(binding),
                                                ),
                                                focus: TabFocusPolicy::Terminal,
                                                source: CommandSource::Direct,
                                            });
                                        })
                                        .keyed(format!("pane-maximize-button-{pane_id}"));
                                }
                                Tooltip::new("Close pane") => {
                                    IconButton::new(LucideIcon::X, "Close pane")
                                        .style(close_style)
                                        .expect("valid pane close button style")
                                        .icon_size(12.0)
                                        .expect("valid pane close icon size")
                                        .focusable(false)
                                        .on_click(move |_| {
                                            dispatcher_close.dispatch(AppCommandRequest {
                                                command: AppCommand::Pane(PaneCommand::ClosePane(
                                                    binding,
                                                )),
                                                focus: TabFocusPolicy::Terminal,
                                                source: CommandSource::Direct,
                                            });
                                        })
                                        .keyed(format!("pane-close-button-{pane_id}"));
                                }
                            }
                        }
                    }
                }
            }
        } else {
            harbor_widget::view! {
                SizedBox::new(Size::new(width, height)) => {
                    bar_glass
                        .glass_panel()
                        .keyed(format!("pane-indicator-bar-{pane_id}"));
                }
            }
        };

        let press_ui = self.ui.clone();
        let move_ui = self.ui.clone();
        let end_ui = self.ui.clone();
        let cancel_ui = self.ui.clone();
        let end_dispatcher = self.ui.dispatcher();
        let drag_wrapper = DragRecognizer::new()
            .threshold(PANE_DRAG_THRESHOLD_DP)
            .expect("valid pane drag threshold")
            .capture_on_unhandled_press(true)
            .on_press(move |origin| {
                press_ui
                    .pane_drag()
                    .begin_press(binding.pane, binding.workspace, origin);
                true
            })
            .on_move(move |pos| {
                let state = move_ui.tabs().state().read().clone();
                let (tab_rects, group_rects) = move_ui.tabs().drag().rect_snapshots();
                move_ui
                    .pane_drag()
                    .update_move(pos, &state, &tab_rects, &group_rects);
            })
            .on_end(move |pos| {
                let state = end_ui.tabs().state().read().clone();
                let (tab_rects, group_rects) = end_ui.tabs().drag().rect_snapshots();
                if let Some(cmd) =
                    end_ui
                        .pane_drag()
                        .finish_release(pos, &state, &tab_rects, &group_rects)
                {
                    end_dispatcher.dispatch(AppCommandRequest {
                        command: AppCommand::Pane(cmd),
                        focus: TabFocusPolicy::Terminal,
                        source: CommandSource::Direct,
                    });
                }
            })
            .on_cancel(move || {
                cancel_ui.pane_drag().cancel();
            });

        harbor_widget::view! {
            Align::new(Alignment2D::new(
                PositionAlignment::Center,
                PositionAlignment::Start,
            ))
            .loose()
            .insets(Insets {
                top: 4.0,
                right: 8.0,
                bottom: 0.0,
                left: 8.0,
            })
            .expect("valid pane pill alignment insets") => {
                MouseRegion::new()
                    .cursor(CursorShape::Grab)
                    .on_enter(move |_| enter_hovered.set(true))
                    .on_exit(move |_| exit_hovered.set(false))
                    .keyed(format!("pane-hover-region-{pane_id}")) => {
                    drag_wrapper.keyed(format!("pane-drag-handle-{pane_id}")) => {
                        Padding::new(Insets {
                            top: 2.0,
                            right: 8.0,
                            bottom: 6.0,
                            left: 8.0,
                        })
                        .expect("valid pane pill hit padding") => {
                            content;
                        }
                    }
                }
            }
        }
    }
}

pub(super) struct PaneFileDropOverlay {
    pub(super) pane_id: PaneId,
    pub(super) ui: WorkspaceUiController,
    pub(super) appearance: ResolvedAppearance,
}

impl Component for PaneFileDropOverlay {
    fn build(&self, cx: &mut BuildCx) -> View {
        cx.track(self.ui.pane_drag().file_drop_pane());
        if *self.ui.pane_drag().file_drop_pane().read() != Some(self.pane_id) {
            return empty_overlay();
        }
        let decoration = accent_drop_decoration(self.appearance, 0.24, 0.14);
        harbor_widget::view! {
            Padding::all(4.0).expect("valid file drop overlay padding") => {
                DecoratedBox::new(decoration)
                    .keyed(format!("pane-file-drop-highlight-{}", self.pane_id.0));
            }
        }
    }
}

pub(super) struct PaneDropPreviewOverlay {
    pub(super) pane_id: PaneId,
    pub(super) ui: WorkspaceUiController,
    pub(super) appearance: ResolvedAppearance,
}

impl Component for PaneDropPreviewOverlay {
    fn build(&self, cx: &mut BuildCx) -> View {
        cx.track(self.ui.pane_drag().visual());
        let Some(visual) = *self.ui.pane_drag().visual().read() else {
            return empty_overlay();
        };
        let tokens = ProductTokens::resolve(self.appearance);
        if visual.source_pane == self.pane_id {
            let dim_fill = if self.appearance.opaque_surfaces() {
                Color {
                    a: 0.20,
                    ..tokens.surface_elevated
                }
            } else if self.appearance.preset == ResolvedAppearancePreset::Light {
                Color {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.14,
                }
            } else {
                Color {
                    r: 0.0,
                    g: 0.0,
                    b: 0.0,
                    a: 0.28,
                }
            };
            let dim_border = Border::all(
                Color {
                    a: 0.55,
                    ..tokens.accent
                },
                if self.appearance.preset == ResolvedAppearancePreset::HighContrast {
                    2.0
                } else {
                    1.5
                },
            )
            .expect("valid source dim border");
            let dim_decoration = BoxDecoration::new()
                .try_color(dim_fill)
                .expect("valid source dim fill")
                .border(dim_border)
                .border_radius(BorderRadius::all(6.0).unwrap());
            return harbor_widget::view! {
                Padding::all(2.0).expect("valid source dim padding") => {
                    DecoratedBox::new(dim_decoration)
                        .keyed(format!("pane-drag-source-dim-{}", self.pane_id.0));
                }
            };
        }
        let Some(target) = visual.target else {
            return empty_overlay();
        };
        let decoration = accent_drop_decoration(self.appearance, 0.28, 0.18);

        match target {
            PaneDropTarget::SwapWithPane { target } if target == self.pane_id => {
                harbor_widget::view! {
                    Padding::all(8.0).expect("valid swap preview padding") => {
                        DecoratedBox::new(decoration)
                            .keyed(format!("pane-drop-swap-{}", self.pane_id.0));
                    }
                }
            }
            PaneDropTarget::DockOnPane { target, side } if target == self.pane_id => {
                let preview = DecoratedBox::new(decoration)
                    .keyed(format!("pane-drop-dock-{}", self.pane_id.0));
                let empty = SizedBox::new(Size::ZERO);
                match side {
                    PaneDockSide::Left => harbor_widget::view! {
                        Row::new() => {
                            Expanded::new() => { preview; }
                            Expanded::new() => { empty; }
                        }
                    },
                    PaneDockSide::Right => harbor_widget::view! {
                        Row::new() => {
                            Expanded::new() => { empty; }
                            Expanded::new() => { preview; }
                        }
                    },
                    PaneDockSide::Up => harbor_widget::view! {
                        harbor_widget::Column::new() => {
                            Expanded::new() => { preview; }
                            Expanded::new() => { empty; }
                        }
                    },
                    PaneDockSide::Down => harbor_widget::view! {
                        harbor_widget::Column::new() => {
                            Expanded::new() => { empty; }
                            Expanded::new() => { preview; }
                        }
                    },
                }
            }
            _ => empty_overlay(),
        }
    }
}

pub(super) struct PaneDragGhostOverlay {
    pub(super) ui: WorkspaceUiController,
    pub(super) appearance: ResolvedAppearance,
}

impl Component for PaneDragGhostOverlay {
    fn build(&self, cx: &mut BuildCx) -> View {
        let viewport = cx
            .use_state(|| Signal::new(Size::new(1000.0, 700.0)))
            .read()
            .clone();
        cx.track(self.ui.pane_drag().visual());
        cx.track(&viewport);
        let Some(visual) = *self.ui.pane_drag().visual().read() else {
            return Align::new(Alignment2D::new(
                PositionAlignment::Start,
                PositionAlignment::Start,
            ))
            .loose()
            .build(cx);
        };

        let tab_state = self.ui.tabs().state().read().clone();
        let preview_lines = tab_state
            .layout
            .as_ref()
            .and_then(|layout| layout.bridge_for_pane(visual.source_pane))
            .map(|bridge| bridge.preview_lines(4, 28))
            .unwrap_or_default();
        let intent_label = match visual.target {
            None => "Move pane".to_owned(),
            Some(PaneDropTarget::SwapWithPane { .. }) => "Swap panes".to_owned(),
            Some(PaneDropTarget::DockOnPane { side, .. }) => match side {
                PaneDockSide::Left => "Dock left",
                PaneDockSide::Right => "Dock right",
                PaneDockSide::Up => "Dock top",
                PaneDockSide::Down => "Dock bottom",
            }
            .to_owned(),
            Some(PaneDropTarget::DetachToNewTab { .. }) => "Detach to new tab".to_owned(),
            Some(PaneDropTarget::MergeIntoTab { target_tab }) => tab_state
                .snapshots
                .iter()
                .find(|snap| snap.id == target_tab)
                .map_or_else(
                    || "Merge into tab".to_owned(),
                    |snap| format!("Merge into {}", snap.title),
                ),
        };

        let vp = *viewport.read();
        let max_x =
            (vp.width - PANE_DRAG_GHOST_WIDTH - PANE_DRAG_GHOST_MARGIN).max(PANE_DRAG_GHOST_MARGIN);
        let max_y = (vp.height - PANE_DRAG_GHOST_HEIGHT - PANE_DRAG_GHOST_MARGIN)
            .max(PANE_DRAG_GHOST_MARGIN);
        let card_x =
            (visual.pointer_pos.x + PANE_DRAG_GHOST_OFFSET).clamp(PANE_DRAG_GHOST_MARGIN, max_x);
        let card_y =
            (visual.pointer_pos.y + PANE_DRAG_GHOST_OFFSET).clamp(PANE_DRAG_GHOST_MARGIN, max_y);

        let tokens = ProductTokens::resolve(self.appearance);
        let glass = GlassAppearance::for_appearance(self.appearance, false);
        let preview_bg = BoxDecoration::new()
            .try_color(glass.input_fill)
            .expect("valid drag preview inset fill")
            .border_radius(BorderRadius::all(6.0).unwrap());

        harbor_widget::view! {
            Portal::new() => {
                viewport_layout_observer(viewport) => {
                    MouseRegion::new()
                        .cursor(CursorShape::Grabbing)
                        .keyed("pane-drag-grabbing-cursor") => {
                        Align::new(Alignment2D::new(
                            PositionAlignment::Start,
                            PositionAlignment::Start,
                        ))
                        .loose()
                        .insets(Insets {
                            top: card_y,
                            left: card_x,
                            right: 0.0,
                            bottom: 0.0,
                        })
                        .expect("valid drag ghost insets") => {
                            SizedBox::new(Size::new(PANE_DRAG_GHOST_WIDTH, PANE_DRAG_GHOST_HEIGHT))
                                .expect("valid drag ghost size") => {
                                glass.glass_panel().keyed("pane-drag-ghost-card") => {
                                    Padding::all(8.0).expect("valid drag ghost padding") => {
                                        harbor_widget::Column::with_options(FlexOptions {
                                            gap: 6.0,
                                            cross_axis_alignment: CrossAxisAlignment::Stretch,
                                            ..Default::default()
                                        }) => {
                                            Row::with_options(FlexOptions {
                                                gap: 6.0,
                                                cross_axis_alignment: CrossAxisAlignment::Center,
                                                ..Default::default()
                                            }) => {
                                                Icon::new(LucideIcon::Terminal)
                                                    .size(13.0)
                                                    .expect("valid drag ghost icon size")
                                                    .foreground(tokens.accent)
                                                    .expect("valid drag ghost icon color");
                                                Expanded::new() => {
                                                    TextLabel::new(intent_label)
                                                        .ellipsis()
                                                        .scale(0.85)
                                                        .expect("valid drag ghost intent scale")
                                                        .foreground(tokens.foreground)
                                                        .expect("valid drag ghost intent color")
                                                        .keyed("pane-drag-ghost-intent");
                                                }
                                            }
                                            Separator::horizontal()
                                                .color(tokens.divider)
                                                .expect("valid drag ghost separator color");
                                            Expanded::new() => {
                                                DecoratedBox::new(preview_bg)
                                                    .clip_behavior(ClipBehavior::AntiAlias) => {
                                                    Padding::all(6.0)
                                                        .expect("valid drag ghost preview padding") => {
                                                        harbor_widget::Column::with_options(FlexOptions {
                                                            gap: 2.0,
                                                            cross_axis_alignment: CrossAxisAlignment::Start,
                                                            ..Default::default()
                                                        }) => {
                                                            if preview_lines.is_empty() {
                                                                TextLabel::new("Terminal")
                                                                    .scale(0.75)
                                                                    .expect("valid drag ghost placeholder scale")
                                                                    .foreground(tokens.secondary)
                                                                    .expect("valid drag ghost placeholder color");
                                                            } else {
                                                                for line in preview_lines {
                                                                    TextLabel::new(line)
                                                                        .ellipsis()
                                                                        .scale(0.75)
                                                                        .expect("valid drag ghost line scale")
                                                                        .foreground(tokens.secondary)
                                                                        .expect("valid drag ghost line color");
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
                        }
                    }
                }
            }
        }
    }
}
