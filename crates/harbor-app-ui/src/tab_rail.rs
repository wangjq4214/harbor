//! Tab rail presentation and tab-specific controls.

mod drag;
mod items;
mod overlays;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use crate::appearance::design_system::{self as design, InteractiveRowStyleSpec, ProductTokens};
use harbor_app::{
    command::{AppCommand, AppCommandRequest},
    pane::drag::PaneDragVisual,
    tab_model::{RailItem, TabGroupId, TabId},
    tab_rail::drag::TabDragVisual,
    tab_rail::view::{RailPresentation, TabCommand, TabUiController, TabUiState},
    workspace::{ResolvedAppearance, ResolvedAppearancePreset, WorkspaceUiController},
};
use harbor_widget::prelude::*;

pub(super) const EXPANDED_RAIL_SELECTION_RADIUS: f32 = design::PANEL_RADIUS;
pub(super) const RAIL_CONTENT_INSET: f32 = 6.0;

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

#[derive(Clone)]
pub(super) enum DragRectGate {
    Always,
    WhenFlyoutUnmounted(Rc<Cell<bool>>),
}

impl DragRectGate {
    pub(super) fn should_write(&self) -> bool {
        match self {
            Self::Always => true,
            Self::WhenFlyoutUnmounted(mounted) => !mounted.get(),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(super) enum HighlightTarget {
    Tab(TabId),
    Group(TabGroupId),
}

#[derive(Default)]
struct RailSelectionHighlightInner {
    container_origin: Option<Point>,
    active_target: Option<HighlightTarget>,
    row_rects: HashMap<HighlightTarget, Rect>,
}

#[derive(Clone)]
pub(super) struct RailSelectionHighlight {
    controller: GlassHighlightController,
    suppressed: Signal<bool>,
    inner: Rc<RefCell<RailSelectionHighlightInner>>,
}

impl RailSelectionHighlight {
    pub(super) fn new() -> Self {
        Self {
            controller: GlassHighlightController::new(),
            suppressed: Signal::new(false),
            inner: Rc::new(RefCell::new(RailSelectionHighlightInner::default())),
        }
    }

    pub(super) fn controller(&self) -> GlassHighlightController {
        self.controller.clone()
    }

    pub(super) fn suppressed_signal(&self) -> &Signal<bool> {
        &self.suppressed
    }

    pub(super) fn set_active(&self, target: Option<HighlightTarget>, state: &TabUiState) {
        let mut inner = self.inner.borrow_mut();
        inner.row_rects.retain(|key, _| match *key {
            HighlightTarget::Tab(id) => state.snapshots.iter().any(|s| s.id == id),
            HighlightTarget::Group(gid) => state.groups.iter().any(|g| g.id == gid),
        });
        inner.active_target = target;
        self.recompute(&inner);
    }

    pub(super) fn set_container_origin(&self, origin: Point) {
        let mut inner = self.inner.borrow_mut();
        if inner.container_origin != Some(origin) {
            inner.container_origin = Some(origin);
            self.recompute(&inner);
        }
    }

    pub(super) fn set_row_rect(&self, target: HighlightTarget, rect: Rect) {
        let mut inner = self.inner.borrow_mut();
        if inner.row_rects.get(&target) != Some(&rect) {
            inner.row_rects.insert(target, rect);
            if inner.active_target == Some(target) {
                self.recompute(&inner);
            }
        }
    }

    pub(super) fn set_suppressed(&self, suppressed: bool) {
        if *self.suppressed.read() != suppressed {
            self.suppressed.set(suppressed);
        }
    }

    pub(super) fn clear(&self) {
        let mut inner = self.inner.borrow_mut();
        inner.active_target = None;
        self.controller.clear();
    }

    fn recompute(&self, inner: &RailSelectionHighlightInner) {
        let Some(target) = inner.active_target else {
            self.controller.clear();
            return;
        };
        if let (Some(origin), Some(&row_rect)) =
            (inner.container_origin, inner.row_rects.get(&target))
        {
            let local = Rect::from_min_size(
                Point::new(row_rect.min.x - origin.x, row_rect.min.y - origin.y),
                row_rect.size(),
            );
            self.controller.set(Some(local));
        }
    }
}

pub(super) fn active_highlight_target(state: &TabUiState) -> Option<HighlightTarget> {
    let active = state.snapshots.iter().find(|s| s.active)?;
    if let Some(gid) = active.group_id
        && state.groups.iter().any(|g| g.id == gid && g.collapsed)
    {
        return Some(HighlightTarget::Group(gid));
    }
    Some(HighlightTarget::Tab(active.id))
}

pub(super) struct RailCtx<'a> {
    pub(super) surface: RailSurface,
    pub(super) presentation: RailPresentation,
    pub(super) drag_visual: Option<TabDragVisual>,
    pub(super) pane_drag_visual: Option<PaneDragVisual>,
    pub(super) write_drag_rects: DragRectGate,
    pub(super) controller: &'a TabUiController,
    pub(super) pane_drag: harbor_app::pane::drag::PaneDragController,
    pub(super) dispatcher: Dispatcher<AppCommandRequest>,
    pub(super) tokens: &'a ProductTokens,
    pub(super) tooltip_appearance: ResolvedAppearance,
    pub(super) highlight: RailSelectionHighlight,
}

impl<'a> RailCtx<'a> {
    pub(super) fn key(&self, base: impl std::fmt::Display) -> String {
        format!("{}{base}", self.surface.key_prefix())
    }
}

/// Dedicated `Component` fiber isolating Tab Rail hover, flyout/popover animations,
/// drag visuals, and ghost transitions so rail animations never rebuild the workspace root
/// or terminal panes.
#[derive(Clone)]
pub(crate) struct TabRailView {
    pub(crate) ui: WorkspaceUiController,
    pub(crate) dispatcher: Dispatcher<AppCommandRequest>,
    pub(crate) appearance: ResolvedAppearance,
}

impl Component for TabRailView {
    fn build(&self, cx: &mut BuildCx) -> View {
        let flyout_mounted = cx.use_state(|| Rc::new(Cell::new(false))).read().clone();
        let docked_highlight = cx.use_state(RailSelectionHighlight::new).read().clone();
        cx.track(self.ui.tabs().state());
        let presentation = self.ui.tabs().state().read().presentation;
        if presentation == RailPresentation::Hidden {
            flyout_mounted.set(false);
            docked_highlight.clear();
            docked_highlight.set_suppressed(false);
            return View::deferred(overlays::HiddenRailView {
                ui: self.ui.clone(),
                dispatcher: self.dispatcher.clone(),
                appearance: self.appearance,
            });
        }
        let ui_enter = self.ui.clone();
        let ui_exit = self.ui.clone();
        // Keep Stack -> MouseRegion -> DockedRailView topology stable across Expanded <-> Compact
        // so responsive breakpoint crossings never remount rail fibers or drop focus, while
        // isolating overlay hover/presence animation ticks inside sibling CompactFlyoutOverlayView.
        harbor_widget::view! {
            Stack::new() => {
                MouseRegion::new()
                    .on_enter(move |_| {
                        if ui_enter.tabs().state().read().presentation == RailPresentation::Compact {
                            ui_enter.set_rail_trigger_hovered(true);
                        }
                    })
                    .on_exit(move |_| {
                        if ui_exit.tabs().state().read().presentation == RailPresentation::Compact {
                            ui_exit.set_rail_trigger_hovered(false);
                        }
                    })
                    => SizedBox::width(presentation.width()).expect("valid docked rail width")
                    => DockedRailView {
                        ui: self.ui.clone(),
                        dispatcher: self.dispatcher.clone(),
                        appearance: self.appearance,
                        flyout_mounted: flyout_mounted.clone(),
                        highlight: docked_highlight.clone(),
                    };
                overlays::CompactFlyoutOverlayView {
                    ui: self.ui.clone(),
                    dispatcher: self.dispatcher.clone(),
                    appearance: self.appearance,
                    flyout_mounted,
                    docked_highlight,
                };
            }
        }
    }
}

#[cfg(test)]
thread_local! {
    static DOCKED_RAIL_BUILD_COUNT: Cell<u32> = const { Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn reset_docked_rail_build_count() {
    DOCKED_RAIL_BUILD_COUNT.with(|c| c.set(0));
}

#[cfg(test)]
pub(crate) fn docked_rail_build_count() -> u32 {
    DOCKED_RAIL_BUILD_COUNT.with(Cell::get)
}

#[derive(Clone)]
struct DockedRailView {
    ui: WorkspaceUiController,
    dispatcher: Dispatcher<AppCommandRequest>,
    appearance: ResolvedAppearance,
    flyout_mounted: Rc<Cell<bool>>,
    highlight: RailSelectionHighlight,
}

impl Component for DockedRailView {
    fn build(&self, cx: &mut BuildCx) -> View {
        #[cfg(test)]
        DOCKED_RAIL_BUILD_COUNT.with(|c| c.set(c.get() + 1));
        let controller = self.ui.tabs();
        cx.track(controller.state());
        cx.track(controller.drag().visual());
        cx.track(self.ui.pane_drag().visual());
        let state = controller.state().read().clone();
        self.highlight
            .set_active(active_highlight_target(&state), &state);
        let drag_visual = *controller.drag().visual().read();
        let pane_drag_visual = *self.ui.pane_drag().visual().read();
        let tokens = ProductTokens::resolve(self.appearance);
        let tooltip_appearance = crate::appearance::terminal_overlay_appearance(
            self.appearance,
            self.ui.terminal_palette().background,
        );
        rail_contents(
            cx,
            &state,
            RailCtx {
                surface: RailSurface::Docked,
                presentation: state.presentation,
                drag_visual,
                pane_drag_visual,
                write_drag_rects: DragRectGate::WhenFlyoutUnmounted(self.flyout_mounted.clone()),
                controller,
                pane_drag: self.ui.pane_drag().clone(),
                dispatcher: self.dispatcher.clone(),
                tokens: &tokens,
                tooltip_appearance,
                highlight: self.highlight.clone(),
            },
            controller.scroll().clone(),
        )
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
            rail_ctx.tooltip_appearance,
        )
        .keyed(rail_ctx.key(key))
    });
    let action_options = FlexOptions {
        gap: design::SPACE_1,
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
    let write_rail_rect = rail_ctx.write_drag_rects.clone();
    let rows_column = harbor_widget::view! {
        Column::with_options(FlexOptions {
            gap: design::SPACE_1,
            cross_axis_alignment: CrossAxisAlignment::Stretch,
            ..Default::default()
        }) => {
            for item in state.rail_order.iter() {
                match *item {
                    RailItem::Tab(tab_id) => {
                        if let Some(snapshot) = state.snapshots.iter().find(|s| s.id == tab_id) {
                            items::tab_row(cx, snapshot, None, &rail_ctx);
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
    };
    let hl = rail_ctx.highlight.clone();
    let appearance = rail_ctx.tokens.appearance;
    let use_native_glass = rail_ctx.surface == RailSurface::Docked && !appearance.opaque_surfaces();
    let highlight_view: View = if rail_ctx.surface == RailSurface::Docked {
        View::deferred(DockedRailHighlightView {
            hl: hl.clone(),
            appearance,
            use_native_glass,
            rail_selected_alpha: rail_ctx.tokens.rail_selected_alpha,
            foreground: rail_ctx.tokens.foreground,
            border_strong: rail_ctx.tokens.border_strong,
            child: rows_column,
        })
    } else {
        build_rail_glass_highlight(
            &hl,
            appearance,
            use_native_glass,
            false,
            rail_ctx.tokens.rail_selected_alpha,
            rail_ctx.tokens.foreground,
            rail_ctx.tokens.border_strong,
            rows_column,
        )
    };
    let rows_content: View = harbor_widget::view! {
        LayoutObserver::new(move |rect| hl.set_container_origin(rect.min))
            => highlight_view;
    };
    harbor_widget::view! {
        SizedBox::width(rail_ctx.presentation.width())
            => Column::with_options(FlexOptions {
                cross_axis_alignment: CrossAxisAlignment::Stretch,
                ..Default::default()
            }) => {
                Expanded::new()
                    => LayoutObserver::new(move |rect| {
                        if write_rail_rect.should_write() {
                            pane_drag_for_rail_rect.set_rail_rect(rect);
                        }
                    })
                    => drag_listener
                    => ScrollView::new().controller(scroll)
                    => Padding::trbl(
                        if rail_ctx.surface == RailSurface::CompactFlyout {
                            RAIL_CONTENT_INSET
                        } else {
                            0.0
                        },
                        RAIL_CONTENT_INSET,
                        design::SPACE_1,
                        RAIL_CONTENT_INSET,
                    )
                    => rows_content;
                Padding::symmetric(RAIL_CONTENT_INSET, 0.0)
                    => Separator::horizontal()
                        .color(rail_ctx.tokens.divider)
                        .expect("valid separator color");
                Padding::all(RAIL_CONTENT_INSET)
                    // Keep the same keyed controls mounted when only orientation changes.
                    => Flex::with_options(
                        if compact { Axis::Vertical } else { Axis::Horizontal },
                        action_options,
                    )
                    .expect("valid action layout") => {
                        for action in actions {
                            action;
                        }
                    }
            }
    }
}

pub(super) fn rail_style(cx: &BuildCx, compact: bool, tokens: &ProductTokens) -> ControlStyle {
    design::interactive_row_style(
        cx,
        tokens,
        InteractiveRowStyleSpec {
            foreground: tokens.foreground,
            min_height: 34.0,
            horizontal_padding: if compact { 3.0 } else { RAIL_CONTENT_INSET },
            hc_border_width: design::BORDER_EMPHASIS,
            hc_selected_border: true,
        },
    )
}

#[derive(Clone)]
struct DockedRailHighlightView {
    hl: RailSelectionHighlight,
    appearance: ResolvedAppearance,
    use_native_glass: bool,
    rail_selected_alpha: f32,
    foreground: Color,
    border_strong: Color,
    child: View,
}

impl Component for DockedRailHighlightView {
    fn build(&self, cx: &mut BuildCx) -> View {
        cx.track(self.hl.suppressed_signal());
        let suppressed = *self.hl.suppressed_signal().read();
        build_rail_glass_highlight(
            &self.hl,
            self.appearance,
            self.use_native_glass,
            suppressed,
            self.rail_selected_alpha,
            self.foreground,
            self.border_strong,
            self.child.clone(),
        )
    }
}

#[allow(clippy::too_many_arguments)]
fn build_rail_glass_highlight(
    hl: &RailSelectionHighlight,
    appearance: ResolvedAppearance,
    use_native_glass: bool,
    suppressed: bool,
    rail_selected_alpha: f32,
    foreground: Color,
    border_strong: Color,
    child: View,
) -> View {
    let is_dark = appearance.preset != ResolvedAppearancePreset::Light;
    let fill = if suppressed {
        Color::TRANSPARENT
    } else {
        design::with_alpha(foreground, rail_selected_alpha)
    };
    // Native Liquid Glass (`GlassStyle::clear()`) uses a Squircle (n = 4.4), so r = 12.0
    // matches the corner curvature/inset of a circular (n = 2.0) r = 6.0 hover quad.
    // Opaque fallbacks and floating overlays draw a circular DecoratedBox, so use the
    // concentric radius inside `PANEL_RADIUS` with `RAIL_CONTENT_INSET` (6.0 dp).
    let glass_enabled = use_native_glass && !suppressed;
    let capsule_radius = if glass_enabled {
        EXPANDED_RAIL_SELECTION_RADIUS
    } else {
        design::concentric_radius(design::PANEL_RADIUS, RAIL_CONTENT_INSET)
    };
    let mut glass_highlight = GlassHighlight::new()
        .controller(hl.controller())
        .border_radius(BorderRadius::all(capsule_radius).expect("valid highlight radius"))
        .glass_style(GlassStyle::clear().dark(is_dark))
        .glass_enabled(glass_enabled)
        .opaque_fill(fill)
        .expect("valid highlight fill");
    if !suppressed && appearance.preset == ResolvedAppearancePreset::HighContrast {
        glass_highlight = glass_highlight.opaque_border(
            Border::all(border_strong, design::BORDER_EMPHASIS).expect("valid hc border"),
        );
    }
    glass_highlight.child(child).into_child_view()
}
