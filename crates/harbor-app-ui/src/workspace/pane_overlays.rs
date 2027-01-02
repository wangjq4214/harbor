//! Pane-level hover controls, file-drop highlight, drag-drop preview, and ghost overlay.

use harbor_app::{
    command::{AppCommand, AppCommandRequest, CommandSource, PaneCommand, PaneLayoutPreset},
    pane::drag::{PANE_DRAG_THRESHOLD_DP, PaneDockSide, PaneDropTarget},
    tab_model::{PaneBinding, PaneId},
    tab_rail::view::TabFocusPolicy,
    workspace::{ResolvedAppearance, ResolvedAppearancePreset, WorkspaceUiController},
};
use harbor_widget::prelude::*;

use super::{shortcut_tooltip, viewport_layout_observer};
use crate::appearance::{
    GlassAppearance, SurfaceTier,
    design_system::{self as design, ProductTokens},
    popup_icon_button_style, terminal_overlay_appearance,
};

fn pane_pill_transition() -> TransitionSpec {
    TransitionSpec::spring(SpringSpec::from_response_damping(0.28, 0.86))
}
const PANE_INDICATOR_REST_WIDTH: f32 = 44.0;
const PANE_INDICATOR_REST_HEIGHT: f32 = 7.0;
const PANE_INDICATOR_REST_RADIUS: f32 = design::full_pill_radius(PANE_INDICATOR_REST_HEIGHT);
const PANE_PILL_EXPANDED_WIDTH: f32 = 64.0;
const PANE_PILL_EXPANDED_HEIGHT: f32 = 28.0;
const PANE_PILL_EXPANDED_RADIUS: f32 = design::full_pill_radius(PANE_PILL_EXPANDED_HEIGHT);
const PANE_PILL_LAYOUT_BUTTON_STEP: f32 = 24.0;
const PANE_PILL_LAYOUT_DIVIDER_GAP: f32 = 7.0;
const PANE_PILL_HORIZONTAL_MARGIN: f32 = 32.0;

struct QuickLayoutButtonSpec {
    preset: PaneLayoutPreset,
    icon: LucideIcon,
    slug: &'static str,
    label: &'static str,
}

const ALL_LAYOUT_BUTTONS: &[QuickLayoutButtonSpec] = &[
    QuickLayoutButtonSpec {
        preset: PaneLayoutPreset::Equalize,
        icon: LucideIcon::Equal,
        slug: "equalize",
        label: "Equalize pane splits",
    },
    QuickLayoutButtonSpec {
        preset: PaneLayoutPreset::Columns,
        icon: LucideIcon::Columns2,
        slug: "columns",
        label: "Layout panes: Columns",
    },
    QuickLayoutButtonSpec {
        preset: PaneLayoutPreset::Rows,
        icon: LucideIcon::Rows2,
        slug: "rows",
        label: "Layout panes: Rows",
    },
    QuickLayoutButtonSpec {
        preset: PaneLayoutPreset::Grid,
        icon: LucideIcon::Grid2x2,
        slug: "grid",
        label: "Layout panes: Grid",
    },
    QuickLayoutButtonSpec {
        preset: PaneLayoutPreset::MainStack,
        icon: LucideIcon::LayoutPanelLeft,
        slug: "main-stack",
        label: "Layout panes: Main and stack",
    },
];

fn quick_layout_buttons(pane_count: usize) -> Vec<&'static QuickLayoutButtonSpec> {
    ALL_LAYOUT_BUTTONS
        .iter()
        .filter(|spec| {
            let (min, max) = spec.preset.pane_count_range();
            (min..=max).contains(&pane_count)
        })
        .collect()
}

pub(super) fn pane_pill_expanded_width(pane_count: usize, pane_width: Option<f32>) -> (f32, bool) {
    let presets = quick_layout_buttons(pane_count);
    if presets.is_empty() {
        return (PANE_PILL_EXPANDED_WIDTH, false);
    }
    let full_width = PANE_PILL_EXPANDED_WIDTH
        + presets.len() as f32 * PANE_PILL_LAYOUT_BUTTON_STEP
        + PANE_PILL_LAYOUT_DIVIDER_GAP;
    let show_layouts = pane_width.is_none_or(|w| w >= full_width + PANE_PILL_HORIZONTAL_MARGIN);
    if show_layouts {
        (full_width, true)
    } else {
        (PANE_PILL_EXPANDED_WIDTH, false)
    }
}
pub(super) const PANE_DRAG_GHOST_WIDTH: f32 = 236.0;
pub(super) const PANE_DRAG_GHOST_HEIGHT: f32 = 128.0;
pub(super) const PANE_DRAG_GHOST_OFFSET: f32 = 14.0;
pub(super) const PANE_DRAG_GHOST_MARGIN: f32 = design::SPACE_2;

fn empty_overlay() -> View {
    harbor_widget::view! {
        Align::new(Alignment2D::CENTER).loose()
            => SizedBox::new(Size::ZERO).expect("valid zero size");
    }
}

fn accent_drop_decoration(
    appearance: ResolvedAppearance,
    opaque_alpha: f32,
    glass_alpha: f32,
) -> BoxDecoration {
    let tokens = ProductTokens::resolve(appearance);
    let fill = design::with_alpha(
        tokens.accent,
        if appearance.opaque_surfaces() {
            opaque_alpha
        } else {
            glass_alpha
        },
    );
    let border_width = if appearance.preset == ResolvedAppearancePreset::HighContrast {
        design::BORDER_HIGH_CONTRAST
    } else {
        design::BORDER_EMPHASIS
    };
    let border = Border::all(tokens.accent, border_width).expect("valid drop overlay border");
    BoxDecoration::new()
        .try_color(fill)
        .expect("valid drop overlay fill")
        .border(border)
        .border_radius(BorderRadius::all(design::RAIL_ROW_RADIUS).unwrap())
}

pub(super) struct PaneHoverPill {
    pub(super) binding: PaneBinding,
    pub(super) ui: WorkspaceUiController,
    pub(super) appearance: ResolvedAppearance,
    pub(super) pane_count: usize,
    pub(super) maximize_shortcut: Option<String>,
}

impl Component for PaneHoverPill {
    fn build(&self, cx: &mut BuildCx) -> View {
        let hovered = cx.use_state(|| Signal::new(false)).read().clone();
        cx.track(&hovered);
        let is_hovered = *hovered.read();
        let binding = self.binding;
        let presets = quick_layout_buttons(self.pane_count);
        let pane_width = self.ui.pane_drag().pane_width(binding.pane);
        let (target_expanded_width, show_layout_buttons) =
            pane_pill_expanded_width(self.pane_count, pane_width);
        let progress = cx
            .use_animated_f32(if is_hovered { 1.0 } else { 0.0 }, pane_pill_transition())
            .value()
            .clamp(0.0, 1.0);
        let expanded = progress >= 0.15;
        let width = PANE_INDICATOR_REST_WIDTH
            + (target_expanded_width - PANE_INDICATOR_REST_WIDTH) * progress;
        let height = PANE_INDICATOR_REST_HEIGHT
            + (PANE_PILL_EXPANDED_HEIGHT - PANE_INDICATOR_REST_HEIGHT) * progress;
        let enter_hovered = hovered.clone();
        let exit_hovered = hovered;
        let appearance =
            terminal_overlay_appearance(self.appearance, self.ui.terminal_palette().background);
        let tokens = ProductTokens::resolve(appearance);
        let tooltip_style = GlassAppearance::tooltip_for(appearance);
        let pane_id = binding.pane.0;
        let mut bar_glass = GlassAppearance::pane_indicator_bar_for(appearance);
        let mut glass = GlassAppearance::pane_pill_for(appearance);
        let morphed_radius = PANE_INDICATOR_REST_RADIUS
            + (PANE_PILL_EXPANDED_RADIUS - PANE_INDICATOR_REST_RADIUS) * progress;
        if let Ok(radius) = BorderRadius::all(morphed_radius) {
            bar_glass.radius = radius;
            glass.radius = radius;
        }
        let dispatcher_max = self.ui.dispatcher();
        let dispatcher_close = self.ui.dispatcher();
        let maximize_label = shortcut_tooltip("Maximize pane", self.maximize_shortcut.as_deref());
        let mut button_style = popup_icon_button_style(cx, appearance);
        button_style.min_height = 22.0;
        button_style.icon_size = design::ICON_XS;
        button_style.horizontal_padding = design::SPACE_1;
        button_style.radius = design::full_pill_radius(22.0);
        let close_style = button_style.clone();

        let divider_decoration = BoxDecoration::new()
            .try_color(tokens.divider)
            .expect("valid pane pill divider color");
        let content = if expanded {
            let layout_buttons: Vec<View> = if show_layout_buttons {
                presets
                    .iter()
                    .map(|spec| {
                        let dispatcher = self.ui.dispatcher();
                        let style = button_style.clone();
                        let preset = spec.preset;
                        let icon = spec.icon;
                        let label = spec.label;
                        let key = format!("pane-layout-{}-{pane_id}", spec.slug);
                        harbor_widget::view! {
                            Tooltip::new(label)
                                .style(tooltip_style)
                                => IconButton::new(icon, label)
                                    .style(style)
                                    .expect("valid pane layout button style")
                                    .icon_size(design::ICON_XS)
                                    .expect("valid pane layout icon size")
                                    .focusable(false)
                                    .on_click(move |_| {
                                        dispatcher.dispatch(AppCommandRequest {
                                            command: AppCommand::Pane(
                                                PaneCommand::ApplyLayoutPreset {
                                                    preset,
                                                    anchor: Some(binding.pane),
                                                },
                                            ),
                                            focus: TabFocusPolicy::Terminal,
                                            source: CommandSource::Direct,
                                        });
                                    })
                                    .keyed(key);
                        }
                    })
                    .collect()
            } else {
                Vec::new()
            };
            harbor_widget::view! {
                SizedBox::new(Size::new(width, height))
                    => glass.glass_panel().keyed(format!("pane-indicator-bar-{pane_id}"))
                    => Align::new(Alignment2D::CENTER).loose()
                    => Row::with_options(FlexOptions {
                        gap: 2.0,
                        cross_axis_alignment: CrossAxisAlignment::Center,
                        ..Default::default()
                    }) => {
                        for button in layout_buttons {
                            button;
                        }
                        if show_layout_buttons {
                            Padding::trbl(0.0, 2.0, 0.0, 2.0)
                                .expect("valid pane pill divider padding")
                                => SizedBox::new(Size::new(design::BORDER_HAIRLINE, design::ICON_SM))
                                    .expect("valid pane pill divider size")
                                => DecoratedBox::new(divider_decoration)
                                    .keyed(format!("pane-pill-divider-{pane_id}"));
                        }
                        Tooltip::new(maximize_label.clone())
                            .style(tooltip_style)
                            => IconButton::new(LucideIcon::Square, &maximize_label)
                                .style(button_style)
                                .expect("valid pane maximize button style")
                                .icon_size(design::ICON_XS)
                                .expect("valid pane maximize icon size")
                                .focusable(false)
                                .on_click(move |_| {
                                    dispatcher_max.dispatch(AppCommandRequest {
                                        command: AppCommand::Pane(PaneCommand::MaximizePane(
                                            binding,
                                        )),
                                        focus: TabFocusPolicy::Terminal,
                                        source: CommandSource::Direct,
                                    });
                                })
                                .keyed(format!("pane-maximize-button-{pane_id}"));
                        Tooltip::new("Close pane")
                            .style(tooltip_style)
                            => IconButton::new(LucideIcon::X, "Close pane")
                                .style(close_style)
                                .expect("valid pane close button style")
                                .icon_size(design::ICON_XS)
                                .expect("valid pane close icon size")
                                .focusable(false)
                                .on_click(move |_| {
                                    dispatcher_close.dispatch(AppCommandRequest {
                                        command: AppCommand::Pane(PaneCommand::ClosePane(binding)),
                                        focus: TabFocusPolicy::Terminal,
                                        source: CommandSource::Direct,
                                    });
                                })
                                .keyed(format!("pane-close-button-{pane_id}"));
                    }
            }
        } else {
            harbor_widget::view! {
                SizedBox::new(Size::new(width, height))
                    => bar_glass
                        .glass_panel()
                        .keyed(format!("pane-indicator-bar-{pane_id}"));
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
            Align::new(Alignment2D::TOP_CENTER)
                .loose()
                .insets(Insets::trbl(design::SPACE_1, design::SPACE_2, 0.0, design::SPACE_2))
                .expect("valid pane pill alignment insets")
                => MouseRegion::new()
                    .cursor(CursorShape::Grab)
                    .on_enter(move |_| enter_hovered.set(true))
                    .on_exit(move |_| exit_hovered.set(false))
                    .keyed(format!("pane-hover-region-{pane_id}"))
                => drag_wrapper.keyed(format!("pane-drag-handle-{pane_id}"))
                => Padding::trbl(2.0, 8.0, 6.0, 8.0).expect("valid pane pill hit padding")
                => content;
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
            IgnorePointer::new()
                => Padding::all(design::SPACE_1).expect("valid file drop overlay padding")
                => DecoratedBox::new(decoration)
                    .keyed(format!("pane-file-drop-highlight-{}", self.pane_id.0));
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
                design::with_alpha(tokens.surface_elevated, 0.20)
            } else if self.appearance.preset == ResolvedAppearancePreset::Light {
                design::with_alpha(Color::BLACK, 0.14)
            } else {
                design::with_alpha(Color::BLACK, 0.28)
            };
            let dim_border = Border::all(
                design::with_alpha(tokens.accent, 0.55),
                if self.appearance.preset == ResolvedAppearancePreset::HighContrast {
                    design::BORDER_HIGH_CONTRAST
                } else {
                    design::BORDER_EMPHASIS
                },
            )
            .expect("valid source dim border");
            let dim_decoration = BoxDecoration::new()
                .try_color(dim_fill)
                .expect("valid source dim fill")
                .border(dim_border)
                .border_radius(BorderRadius::all(design::RAIL_ROW_RADIUS).unwrap());
            return harbor_widget::view! {
                IgnorePointer::new()
                    => Padding::all(2.0).expect("valid source dim padding")
                    => DecoratedBox::new(dim_decoration)
                        .keyed(format!("pane-drag-source-dim-{}", self.pane_id.0));
            };
        }
        let Some(target) = visual.target else {
            return empty_overlay();
        };
        let decoration = accent_drop_decoration(self.appearance, 0.28, 0.18);

        match target {
            PaneDropTarget::SwapWithPane { target } if target == self.pane_id => {
                harbor_widget::view! {
                    IgnorePointer::new()
                        => Padding::all(design::SPACE_2).expect("valid swap preview padding")
                        => DecoratedBox::new(decoration)
                            .keyed(format!("pane-drop-swap-{}", self.pane_id.0));
                }
            }
            PaneDropTarget::DockOnPane { target, side } if target == self.pane_id => {
                let preview = DecoratedBox::new(decoration)
                    .keyed(format!("pane-drop-dock-{}", self.pane_id.0));
                let empty = SizedBox::new(Size::ZERO);
                match side {
                    PaneDockSide::Left => harbor_widget::view! {
                        IgnorePointer::new() => Row::new() => {
                            Expanded::new() => preview;
                            Expanded::new() => empty;
                        }
                    },
                    PaneDockSide::Right => harbor_widget::view! {
                        IgnorePointer::new() => Row::new() => {
                            Expanded::new() => empty;
                            Expanded::new() => preview;
                        }
                    },
                    PaneDockSide::Up => harbor_widget::view! {
                        IgnorePointer::new() => harbor_widget::Column::new() => {
                            Expanded::new() => preview;
                            Expanded::new() => empty;
                        }
                    },
                    PaneDockSide::Down => harbor_widget::view! {
                        IgnorePointer::new() => harbor_widget::Column::new() => {
                            Expanded::new() => empty;
                            Expanded::new() => preview;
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
            return Align::new(Alignment2D::TOP_LEFT).loose().build(cx);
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

        let appearance =
            terminal_overlay_appearance(self.appearance, self.ui.terminal_palette().background);
        let tokens = ProductTokens::resolve(appearance);
        let glass = GlassAppearance::for_tier(SurfaceTier::FloatingPanel, appearance);
        let preview_bg = BoxDecoration::new()
            .try_color(glass.input_fill)
            .expect("valid drag preview inset fill")
            .border_radius(
                BorderRadius::all(design::concentric_radius(
                    design::PANEL_RADIUS,
                    design::SPACE_2,
                ))
                .unwrap(),
            );

        harbor_widget::view! {
            Portal::new()
                => viewport_layout_observer(viewport)
                => MouseRegion::new()
                    .cursor(CursorShape::Grabbing)
                    .keyed("pane-drag-grabbing-cursor")
                => Align::new(Alignment2D::TOP_LEFT)
                    .loose()
                    .insets(Insets::trbl(card_y, 0.0, 0.0, card_x))
                    .expect("valid drag ghost insets")
                => SizedBox::new(Size::new(PANE_DRAG_GHOST_WIDTH, PANE_DRAG_GHOST_HEIGHT))
                    .expect("valid drag ghost size")
                => IgnorePointer::new()
                => glass.glass_panel().padding_all(design::SPACE_2).keyed("pane-drag-ghost-card")
                => harbor_widget::Column::with_options(FlexOptions {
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
                            .size(design::ICON_SM)
                            .expect("valid drag ghost icon size")
                            .foreground(tokens.accent)
                            .expect("valid drag ghost icon color");
                        Expanded::new()
                            => TextLabel::new(intent_label)
                                .ellipsis()
                                .scale(design::TextRole::Caption.scale())
                                .expect("valid drag ghost intent scale")
                                .foreground(tokens.foreground)
                                .expect("valid drag ghost intent color")
                                .keyed("pane-drag-ghost-intent");
                    }
                    Separator::horizontal()
                        .color(tokens.divider)
                        .expect("valid drag ghost separator color");
                    Expanded::new()
                        => DecoratedBox::new(preview_bg).clip_behavior(ClipBehavior::AntiAlias)
                        => Padding::all(6.0).expect("valid drag ghost preview padding")
                        => harbor_widget::Column::with_options(FlexOptions {
                            gap: 2.0,
                            cross_axis_alignment: CrossAxisAlignment::Stretch,
                            ..Default::default()
                        }) => {
                            if preview_lines.is_empty() {
                                TextLabel::new("Terminal")
                                    .scale(design::TextRole::Micro.scale())
                                    .expect("valid drag ghost placeholder scale")
                                    .foreground(tokens.secondary)
                                    .expect("valid drag ghost placeholder color");
                            } else {
                                for line in preview_lines {
                                    TextLabel::new(line)
                                        .ellipsis()
                                        .scale(design::TextRole::Micro.scale())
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

pub(super) fn exit_status_label(exit_code: Option<u32>) -> String {
    match exit_code {
        Some(0) => "Exited · 0".to_owned(),
        Some(code) => format!("Exited · {code}"),
        None => "Exited".to_owned(),
    }
}

pub(super) struct PaneExitPill {
    pub(super) binding: PaneBinding,
    pub(super) exit_code: Option<u32>,
    pub(super) ui: WorkspaceUiController,
    pub(super) appearance: ResolvedAppearance,
}

impl Component for PaneExitPill {
    fn build(&self, cx: &mut BuildCx) -> View {
        let appearance =
            terminal_overlay_appearance(self.appearance, self.ui.terminal_palette().background);
        let tokens = ProductTokens::resolve(appearance);
        let glass = GlassAppearance::pane_pill_for(appearance);
        let tooltip_style = GlassAppearance::tooltip_for(appearance);
        let is_high_contrast = appearance.preset == ResolvedAppearancePreset::HighContrast;

        let (icon, icon_color) = match self.exit_code {
            Some(0) => (LucideIcon::Check, tokens.status_success),
            Some(_) => (LucideIcon::TriangleAlert, tokens.status_error),
            None => (LucideIcon::TriangleAlert, tokens.warning),
        };
        let label = exit_status_label(self.exit_code);

        let mut base_style = cx.theme().icon_button.clone();
        base_style.min_height = 24.0;
        base_style.icon_size = design::ICON_SM;
        base_style.horizontal_padding = design::SPACE_1;
        base_style.radius = design::full_pill_radius(24.0);
        base_style.border_width = design::BORDER_NONE;
        base_style.normal.background = Color::TRANSPARENT;
        base_style.selected.background = Color::TRANSPARENT;
        base_style.disabled.background = Color::TRANSPARENT;
        base_style.normal.foreground =
            design::with_alpha(tokens.foreground, tokens.foreground.a * 0.85);
        base_style.disabled.foreground = tokens.muted;
        base_style.focus_ring = tokens.focus_ring;
        base_style.normal_backdrop = None;
        base_style.hovered_backdrop = None;
        base_style.pressed_backdrop = None;
        base_style.selected_backdrop = None;
        if is_high_contrast {
            base_style.hovered.background = tokens.surface_elevated;
            base_style.pressed.background = tokens.accent;
        } else {
            base_style.hovered.background = design::with_alpha(tokens.foreground, 0.10);
            base_style.pressed.background = design::with_alpha(tokens.foreground, 0.16);
        }

        let mut restart_style = base_style.clone();
        if is_high_contrast {
            restart_style.hovered.foreground = tokens.foreground;
            restart_style.pressed.foreground = tokens.foreground;
        } else {
            restart_style.hovered.foreground = tokens.accent;
            restart_style.pressed.foreground = tokens.accent;
        }

        let mut close_style = base_style;
        close_style.hovered.foreground = tokens.status_error;
        close_style.pressed.foreground = tokens.status_error;
        if !is_high_contrast {
            close_style.hovered.background = design::with_alpha(tokens.status_error, 0.12);
            close_style.pressed.background = design::with_alpha(tokens.status_error, 0.20);
        }

        let divider_deco = BoxDecoration::new()
            .try_color(tokens.divider)
            .expect("valid exit pill divider fill");

        let pane_id = self.binding.pane.0;
        let binding = self.binding;
        let restart_dispatch = self.ui.dispatcher();
        let close_dispatch = self.ui.dispatcher();

        harbor_widget::view! {
            Align::new(Alignment2D::new(
                PositionAlignment::Center,
                PositionAlignment::End,
            ))
                .loose()
                .insets(Insets {
                    top: 0.0,
                    right: design::SPACE_3,
                    bottom: design::SPACE_3,
                    left: design::SPACE_3,
                })
                .expect("valid exit pill alignment insets")
                => glass
                    .glass_panel()
                    .padding(Insets::trbl(
                        design::SPACE_1,
                        design::SPACE_2,
                        design::SPACE_1,
                        design::SPACE_3,
                    ))
                    .keyed(format!("pane-exit-pill-{pane_id}"))
                    => Row::with_options(FlexOptions {
                        gap: design::ICON_LABEL_GAP,
                        cross_axis_alignment: CrossAxisAlignment::Center,
                        ..Default::default()
                    }) => {
                        Icon::new(icon)
                            .size(design::ICON_SM)
                            .expect("valid exit pill icon size")
                            .foreground(icon_color)
                            .expect("valid exit pill icon color");
                        TextLabel::new(label)
                            .scale(design::TextRole::Caption.scale())
                            .expect("valid exit pill label scale")
                            .foreground(tokens.foreground)
                            .expect("valid exit pill label color")
                            .keyed(format!("pane-exit-label-{pane_id}"));
                        SizedBox::new(Size::new(design::BORDER_HAIRLINE, design::ICON_SM))
                            .expect("valid exit pill divider size")
                            => DecoratedBox::new(divider_deco);
                        Tooltip::new("Restart pane (Enter)")
                            .style(tooltip_style)
                            => IconButton::new(LucideIcon::RotateCw, "Restart pane")
                                .style(restart_style)
                                .expect("valid exit pill restart style")
                                .icon_size(design::ICON_SM)
                                .expect("valid exit pill restart icon size")
                                .focusable(false)
                                .on_click(move |_| {
                                    restart_dispatch.dispatch(AppCommandRequest {
                                        command: AppCommand::Pane(PaneCommand::RestartPane(
                                            binding,
                                        )),
                                        focus: TabFocusPolicy::Terminal,
                                        source: CommandSource::Direct,
                                    });
                                })
                                .keyed(format!("pane-exit-restart-{pane_id}"));
                        Tooltip::new("Close pane")
                            .style(tooltip_style)
                            => IconButton::new(LucideIcon::X, "Close pane")
                                .style(close_style)
                                .expect("valid exit pill close style")
                                .icon_size(design::ICON_SM)
                                .expect("valid exit pill close icon size")
                                .focusable(false)
                                .on_click(move |_| {
                                    close_dispatch.dispatch(AppCommandRequest {
                                        command: AppCommand::Pane(PaneCommand::ClosePane(binding)),
                                        focus: TabFocusPolicy::Terminal,
                                        source: CommandSource::Direct,
                                    });
                                })
                                .keyed(format!("pane-exit-close-{pane_id}"));
                    }
        }
    }
}
