//! Floating scratchpad portal overlay, drag/resize chrome, and bottom-right ghost corner pill.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Instant;

use crate::appearance::{
    GHOST_TRANSITION, GlassAppearance, SurfaceTier,
    design_system::{self as design, ProductTokens},
    ghost_pill_button_style, popup_icon_button_style, terminal_overlay_appearance,
};
use crate::search_bar::{SearchBarDispatch, SearchBarKeys, SearchBarPanelProps, search_bar_panel};
use harbor_app::{
    command::{AppCommand, AppCommandRequest, CommandSource, ResolvedKeybindings},
    scratchpad::{
        ScratchpadController, ScratchpadRect, ScratchpadResizeEdge, ScratchpadSearchState,
        ScratchpadVisibility,
    },
    tab_rail::view::TabFocusPolicy,
    terminal_view::terminal_widget,
    workspace::{ResolvedAppearance, ResolvedAppearancePreset, WorkspaceUiController},
};
use harbor_widget::ext::PointerPhase;
use harbor_widget::prelude::*;

const PILL_WIDTH_DP: f32 = 32.0;
const PILL_BADGE_WIDTH_DP: f32 = 44.0;
const PILL_HEIGHT_DP: f32 = 28.0;
const EDGE_HANDLE_THICKNESS_DP: f32 = 5.0;
const CORNER_HANDLE_SIZE_DP: f32 = 10.0;
const SCRATCHPAD_TERMINAL_INSET_DP: f32 = 6.0;
const SCRATCHPAD_SEARCH_TOP_INSET_DP: f32 = 43.0;
const SCRATCHPAD_SEARCH_SIDE_INSET_DP: f32 = 14.0;

type DragAnchor = Rc<Cell<Option<(Point, ScratchpadRect)>>>;
type ResizeAnchor = Rc<Cell<Option<(ScratchpadResizeEdge, Point, ScratchpadRect)>>>;

/// Dedicated `Component` fiber isolating scratchpad drag/resize, idle-ghost,
/// and animation ticks so they never rebuild the main workspace root or panes.
#[derive(Clone)]
pub(crate) struct ScratchpadPortalView {
    pub(crate) controller: WorkspaceUiController,
    pub(crate) bindings: ResolvedKeybindings,
    pub(crate) appearance: ResolvedAppearance,
}

impl Component for ScratchpadPortalView {
    fn build(&self, cx: &mut BuildCx) -> View {
        let sp = self.controller.scratchpad();
        cx.track(sp.state());
        cx.track(sp.idle_signal());
        let effective_appearance = terminal_overlay_appearance(
            self.appearance,
            self.controller.terminal_palette().background,
        );
        let portal = scratchpad_portal(cx, &self.controller, &self.bindings, effective_appearance);
        // Wrap in a zero-overhead Stack so the returned Portal keeps its own keyed
        // child Fiber (deferred Component fibers retain the Component's key, not
        // the returned root node's key).
        harbor_widget::view! {
            Stack::new() => portal;
        }
    }
}

fn consume_bubble_clicks(key: &'static str, child: impl IntoChildView) -> View {
    harbor_widget::view! {
        PointerListener::new()
            .on_pointer(|pointer, ctx, _| {
                if !ctx.is_capture_phase()
                    && matches!(pointer.phase, PointerPhase::Down | PointerPhase::Up)
                {
                    EventHandled::Handled
                } else {
                    EventHandled::Ignored
                }
            })
            .keyed(key)
            => child;
    }
}

fn scratchpad_portal(
    cx: &mut BuildCx,
    controller: &WorkspaceUiController,
    bindings: &ResolvedKeybindings,
    appearance: ResolvedAppearance,
) -> View {
    let sp = controller.scratchpad();
    let sp_state = sp.state().read().clone();
    let is_idle = *sp.idle_signal().read();

    let portal_viewport = cx
        .use_state(|| Signal::new(Size::new(1000.0, 640.0)))
        .read()
        .clone();
    cx.track(&portal_viewport);

    let last_visibility = cx
        .use_state(|| Rc::new(Cell::new(sp_state.visibility)))
        .read()
        .clone();
    let prev_visibility = last_visibility.replace(sp_state.visibility);
    let ghost_snap = prev_visibility != sp_state.visibility
        || sp_state.visibility != ScratchpadVisibility::Minimized;

    let has_activity = sp_state
        .session
        .as_ref()
        .is_some_and(|s| s.unread || s.needs_attention);
    let ghost_target = if sp_state.visibility == ScratchpadVisibility::Minimized
        && sp_state.session.is_some()
        && !has_activity
        && is_idle
    {
        1.0
    } else {
        0.0
    };
    let ghost_progress = cx
        .use_animated_f32_immediate(ghost_target, ghost_snap, GHOST_TRANSITION)
        .value()
        .clamp(0.0, 1.0);

    let is_dragging = cx.use_state(|| Signal::new(false)).read().clone();
    cx.track(&is_dragging);
    let drag_anchor: DragAnchor = cx
        .use_state(|| Rc::new(Cell::new(None::<(Point, ScratchpadRect)>)))
        .read()
        .clone();
    let resize_anchor: ResizeAnchor = cx
        .use_state(|| {
            Rc::new(Cell::new(
                None::<(ScratchpadResizeEdge, Point, ScratchpadRect)>,
            ))
        })
        .read()
        .clone();

    if sp_state.visibility != ScratchpadVisibility::Expanded || sp_state.session.is_none() {
        if *is_dragging.read() {
            is_dragging.set(false);
        }
        drag_anchor.set(None);
        resize_anchor.set(None);
    }

    let Some(session) = sp_state.session else {
        return harbor_widget::view! {
            SizedBox::new(Size::ZERO)
                .expect("valid zero sized box")
                .keyed("scratchpad-empty");
        };
    };

    match sp_state.visibility {
        ScratchpadVisibility::Closed => harbor_widget::view! {
            SizedBox::new(Size::ZERO)
                .expect("valid zero sized box")
                .keyed("scratchpad-closed");
        },
        ScratchpadVisibility::Minimized => minimized_corner_pill(
            cx,
            controller,
            appearance,
            ghost_progress,
            session.unread || session.needs_attention,
            bindings,
        ),
        ScratchpadVisibility::Expanded => expanded_floating_window(
            cx,
            controller,
            ExpandedScratchpadWindow {
                title: &session.title,
                bridge: sp_state.bridge,
                search: sp_state.search,
                portal_viewport,
                is_dragging,
                drag_anchor,
                resize_anchor,
                bindings,
                appearance,
            },
        ),
    }
}

fn minimized_corner_pill(
    cx: &mut BuildCx,
    controller: &WorkspaceUiController,
    appearance: ResolvedAppearance,
    ghost_progress: f32,
    has_activity: bool,
    bindings: &ResolvedKeybindings,
) -> View {
    let tokens = ProductTokens::resolve(appearance);
    let btn_style = ghost_pill_button_style(cx, appearance, ghost_progress);

    let fg_style = btn_style.clone();
    let accent = tokens.accent;
    let dispatcher = controller.dispatcher();
    let toggle_shortcut = bindings.format_first_shortcut(AppCommand::ToggleScratchpad);
    let tooltip_text =
        crate::workspace::shortcut_tooltip("Restore scratchpad", toggle_shortcut.as_deref());

    let pill_w = if has_activity {
        PILL_BADGE_WIDTH_DP
    } else {
        PILL_WIDTH_DP
    };

    let button_inner = harbor_widget::view! {
        Tooltip::new(tooltip_text)
            .style(GlassAppearance::tooltip_for(appearance))
            => InteractiveRegion::new()
                .style(btn_style)
                .expect("valid scratchpad pill button style")
                .on_activate(move |_| {
                    dispatcher.dispatch(AppCommandRequest {
                        command: AppCommand::ToggleScratchpad,
                        focus: TabFocusPolicy::Terminal,
                        source: CommandSource::Direct,
                    });
                })
                .child_with(move |_cx, state| {
                    let fg = fg_style.resolve_state(&state).foreground;
                    harbor_widget::view! {
                        Align::new(Alignment2D::CENTER).loose()
                            => Row::with_options(FlexOptions {
                                gap: design::SPACE_1,
                                cross_axis_alignment: CrossAxisAlignment::Center,
                                ..Default::default()
                            }) => {
                                Icon::new(LucideIcon::Terminal)
                                    .size(design::ICON_MD)
                                    .expect("valid scratchpad pill icon size")
                                    .foreground(fg)
                                    .expect("valid scratchpad pill icon color");
                                if has_activity {
                                    DecoratedBox::new(
                                        BoxDecoration::new()
                                            .try_color(accent)
                                            .expect("valid scratchpad activity dot color")
                                            .border_radius(
                                                BorderRadius::all(design::RADIUS_PILL)
                                                    .expect("valid activity dot radius"),
                                            ),
                                    )
                                    .keyed("scratchpad-pill-activity-dot")
                                        => SizedBox::new(Size::new(6.0, 6.0))
                                            .expect("valid activity dot size");
                                }
                            }
                    }
                })
                .keyed("scratchpad-corner-pill-button");
    };

    let pill_surface = GlassAppearance::ghost_pill_for(appearance, ghost_progress);
    let sp_enter = controller.scratchpad().clone();
    let sp_exit = controller.scratchpad().clone();

    harbor_widget::view! {
        Portal::new().keyed("scratchpad-pill-portal")
            => Align::new(Alignment2D::BOTTOM_RIGHT)
                .loose()
                .insets(Insets::all(design::SPACE_2))
                .expect("valid scratchpad corner pill insets")
            => MouseRegion::new()
                .on_enter(move |_| {
                    sp_enter.set_pill_hovered(true, Instant::now());
                })
                .on_exit(move |_| {
                    sp_exit.set_pill_hovered(false, Instant::now());
                })
                .keyed("scratchpad-corner-pill-region")
            => SizedBox::new(Size::new(pill_w, PILL_HEIGHT_DP))
                .expect("valid scratchpad corner pill size")
            => pill_surface.glass_panel().keyed("scratchpad-corner-pill-glass")
            => button_inner;
    }
}

struct ExpandedScratchpadWindow<'a> {
    title: &'a str,
    bridge: Option<harbor_app::terminal_view::TerminalWidgetBridge>,
    search: Option<ScratchpadSearchState>,
    portal_viewport: Signal<Size>,
    is_dragging: Signal<bool>,
    drag_anchor: DragAnchor,
    resize_anchor: ResizeAnchor,
    bindings: &'a ResolvedKeybindings,
    appearance: ResolvedAppearance,
}

fn expanded_floating_window(
    cx: &mut BuildCx,
    controller: &WorkspaceUiController,
    window: ExpandedScratchpadWindow<'_>,
) -> View {
    let ExpandedScratchpadWindow {
        title,
        bridge,
        search,
        portal_viewport,
        is_dragging,
        drag_anchor,
        resize_anchor,
        bindings,
        appearance,
    } = window;
    let sp = controller.scratchpad();
    let viewport = *portal_viewport.read();
    let rect = sp.effective_rect(viewport.width, viewport.height);
    let tokens = ProductTokens::resolve(appearance);
    let glass = GlassAppearance::for_tier(SurfaceTier::FloatingPanel, appearance);
    let terminal_palette = controller.terminal_palette();
    let dispatcher = controller.dispatcher();

    let mut action_style = popup_icon_button_style(cx, appearance);
    action_style.min_height = 22.0;
    action_style.icon_size = design::ICON_SM;
    action_style.horizontal_padding = design::SPACE_1;
    action_style.radius = design::RAIL_ROW_RADIUS;

    let toggle_shortcut = bindings.format_first_shortcut(AppCommand::ToggleScratchpad);
    let minimize_tooltip =
        crate::workspace::shortcut_tooltip("Minimize scratchpad", toggle_shortcut.as_deref());

    let min_dispatcher = dispatcher.clone();
    let promote_dispatcher = dispatcher.clone();
    let close_dispatcher = dispatcher.clone();
    let dismiss_dispatcher = dispatcher;

    let drag_sp_start = sp.clone();
    let drag_sp_move = sp.clone();
    let drag_start_flag = is_dragging.clone();
    let drag_end_flag = is_dragging.clone();
    let drag_cancel_flag = is_dragging.clone();
    let drag_anchor_start = Rc::clone(&drag_anchor);
    let drag_anchor_move = Rc::clone(&drag_anchor);
    let drag_anchor_end = Rc::clone(&drag_anchor);
    let drag_anchor_cancel = Rc::clone(&drag_anchor);
    let drag_vp_start = portal_viewport.clone();
    let drag_vp_move = portal_viewport.clone();

    let header_cursor = if *is_dragging.read() {
        CursorShape::Grabbing
    } else {
        CursorShape::Grab
    };

    let title_owned = title.to_owned();
    let drag_bar = harbor_widget::view! {
        MouseRegion::new().cursor(header_cursor).keyed("scratchpad-drag-cursor")
            => DragRecognizer::new()
                .threshold(1.0)
                .expect("valid scratchpad drag threshold")
                .capture_on_unhandled_press(true)
                .on_start(move |origin, pos| {
                    drag_start_flag.set(true);
                    let vp = *drag_vp_start.read();
                    let base = drag_sp_start.effective_rect(vp.width, vp.height);
                    drag_anchor_start.set(Some((origin, base)));
                    drag_sp_start.set_rect(
                        base.translated(pos.x - origin.x, pos.y - origin.y, vp.width, vp.height),
                        vp.width,
                        vp.height,
                    );
                })
                .on_move(move |pos| {
                    if let Some((origin, base)) = drag_anchor_move.get() {
                        let vp = *drag_vp_move.read();
                        drag_sp_move.set_rect(
                            base.translated(
                                pos.x - origin.x,
                                pos.y - origin.y,
                                vp.width,
                                vp.height,
                            ),
                            vp.width,
                            vp.height,
                        );
                    }
                })
                .on_end(move |_| {
                    drag_end_flag.set(false);
                    drag_anchor_end.set(None);
                })
                .on_cancel(move || {
                    drag_cancel_flag.set(false);
                    drag_anchor_cancel.set(None);
                })
                .keyed("scratchpad-drag-bar")
            => Padding::trbl(6.0, 6.0, 4.0, 10.0).expect("valid scratchpad drag bar padding")
            => Row::with_options(FlexOptions {
                gap: design::ICON_LABEL_GAP,
                cross_axis_alignment: CrossAxisAlignment::Center,
                ..Default::default()
            }) => {
                Icon::new(LucideIcon::Terminal)
                    .size(design::ICON_SM)
                    .expect("valid scratchpad header icon size")
                    .foreground(tokens.accent)
                    .expect("valid scratchpad header icon color");
                Expanded::new()
                    => TextLabel::new(title_owned)
                        .ellipsis()
                        .scale(design::TextRole::Supporting.scale())
                        .expect("valid scratchpad title scale")
                        .foreground(tokens.foreground)
                        .expect("valid scratchpad title color")
                        .keyed("scratchpad-header-title");
            }
    };

    let tooltip_style = GlassAppearance::tooltip_for(appearance);
    let header = harbor_widget::view! {
        Row::with_options(FlexOptions {
            gap: 0.0,
            cross_axis_alignment: CrossAxisAlignment::Center,
            ..Default::default()
        }) => {
            Expanded::new() => drag_bar;
            Padding::trbl(6.0, 10.0, 4.0, 0.0).expect("valid scratchpad header actions padding")
                => Row::with_options(FlexOptions {
                    gap: 2.0,
                    cross_axis_alignment: CrossAxisAlignment::Center,
                    ..Default::default()
                }) => {
                    Tooltip::new(minimize_tooltip.clone())
                        .style(tooltip_style)
                        => IconButton::new(LucideIcon::ChevronDown, &minimize_tooltip)
                            .style(action_style.clone())
                            .expect("valid scratchpad minimize style")
                            .icon_size(design::ICON_SM)
                            .expect("valid scratchpad minimize icon size")
                            .focusable(false)
                            .on_click(move |_| {
                                min_dispatcher.dispatch(AppCommandRequest {
                                    command: AppCommand::MinimizeScratchpad,
                                    focus: TabFocusPolicy::Terminal,
                                    source: CommandSource::Direct,
                                });
                            })
                            .keyed("scratchpad-minimize-button");
                    Tooltip::new("Promote to tab")
                        .style(tooltip_style)
                        => IconButton::new(LucideIcon::Layers, "Promote to tab")
                            .style(action_style.clone())
                            .expect("valid scratchpad promote style")
                            .icon_size(design::ICON_SM)
                            .expect("valid scratchpad promote icon size")
                            .focusable(false)
                            .on_click(move |_| {
                                promote_dispatcher.dispatch(AppCommandRequest {
                                    command: AppCommand::PromoteScratchpadToTab,
                                    focus: TabFocusPolicy::Terminal,
                                    source: CommandSource::Direct,
                                });
                            })
                            .keyed("scratchpad-promote-button");
                    Tooltip::new("Close scratchpad")
                        .style(tooltip_style)
                        => IconButton::new(LucideIcon::X, "Close scratchpad")
                            .style(action_style)
                            .expect("valid scratchpad close style")
                            .icon_size(design::ICON_SM)
                            .expect("valid scratchpad close icon size")
                            .focusable(false)
                            .on_click(move |_| {
                                close_dispatcher.dispatch(AppCommandRequest {
                                    command: AppCommand::CloseScratchpad,
                                    focus: TabFocusPolicy::Terminal,
                                    source: CommandSource::Direct,
                                });
                            })
                            .keyed("scratchpad-close-button");
                }
        }
    };

    let terminal_focus = controller.scratchpad().focus_handle();
    let [bg_r, bg_g, bg_b, _] = terminal_palette.background.components();
    let terminal_bg = Color::from_srgb(bg_r, bg_g, bg_b, 1.0);
    let mut terminal_card_decoration = BoxDecoration::new()
        .try_color(terminal_bg)
        .expect("valid scratchpad terminal backing color")
        .border_radius(
            BorderRadius::all(design::concentric_radius(
                design::PANEL_RADIUS,
                SCRATCHPAD_TERMINAL_INSET_DP,
            ))
            .expect("valid scratchpad inner corner radius"),
        );
    if appearance.preset == ResolvedAppearancePreset::HighContrast {
        terminal_card_decoration = terminal_card_decoration.border(
            Border::all(tokens.border_subtle, design::BORDER_HAIRLINE)
                .expect("valid high-contrast scratchpad terminal border"),
        );
    }

    let terminal_body = match bridge {
        Some(bridge) => {
            let observer = sp.terminal_observer(bridge.draw_id()).keyed(format!(
                "scratchpad-terminal-observer-{}",
                bridge.draw_id().get()
            ));
            harbor_widget::view! {
                Padding::trbl(
                    2.0,
                    SCRATCHPAD_TERMINAL_INSET_DP,
                    SCRATCHPAD_TERMINAL_INSET_DP,
                    SCRATCHPAD_TERMINAL_INSET_DP,
                )
                .expect("valid scratchpad terminal padding")
                    => DecoratedBox::new(terminal_card_decoration)
                        .clip_behavior(ClipBehavior::AntiAlias)
                        .keyed("scratchpad-terminal-card")
                    => observer
                    => terminal_widget(bridge)
                        .focus_handle(terminal_focus)
                        .keyed("scratchpad-terminal-surface");
            }
        }
        None => harbor_widget::view! {
            SizedBox::new(Size::ZERO)
                .expect("valid zero sized box")
                .keyed("scratchpad-terminal-placeholder");
        },
    };

    let window_contents = consume_bubble_clicks(
        "scratchpad-window-click-guard",
        harbor_widget::view! {
            Column::with_options(FlexOptions {
                cross_axis_alignment: CrossAxisAlignment::Stretch,
                ..Default::default()
            }) => {
                header;
                Separator::horizontal()
                    .color(tokens.divider)
                    .expect("valid scratchpad divider color");
                Expanded::new() => terminal_body;
            }
        },
    );

    let handles = resize_handles(sp, portal_viewport.clone(), rect, resize_anchor);

    let floating_window = harbor_widget::view! {
        Align::new(Alignment2D::TOP_LEFT)
            .loose()
            .insets(Insets::trbl(rect.y, 0.0, 0.0, rect.x))
            .expect("valid scratchpad window position insets")
            => SizedBox::new(Size::new(rect.width, rect.height))
                .expect("valid scratchpad window size")
            => Stack::new().keyed("scratchpad-floating-window") => {
                glass.glass_panel().keyed("scratchpad-floating-glass") => window_contents;
                if let Some(search) = search.as_ref() {
                    scratchpad_search_overlay(cx, controller, search, rect.width, appearance);
                }
                for handle in handles {
                    handle;
                }
            }
    };

    harbor_widget::view! {
        Portal::new().keyed("scratchpad-expanded-portal")
            => crate::workspace::viewport_layout_observer(portal_viewport)
            => Stack::new() => {
                ModalBarrier::new()
                    .color(Color::TRANSPARENT)
                    .expect("valid scratchpad dismiss barrier color")
                    .block_scroll(false)
                    .on_dismiss(move || {
                        dismiss_dispatcher.dispatch(AppCommandRequest {
                            command: AppCommand::MinimizeScratchpad,
                            focus: TabFocusPolicy::Terminal,
                            source: CommandSource::Direct,
                        });
                    })
                    .keyed("scratchpad-outside-click-barrier");
                floating_window;
            }
    }
}

fn scratchpad_search_overlay(
    cx: &mut BuildCx,
    controller: &WorkspaceUiController,
    search: &ScratchpadSearchState,
    window_width: f32,
    appearance: ResolvedAppearance,
) -> View {
    let bar_width = (window_width - 28.0).clamp(200.0, 481.0);
    let status_width = if bar_width < 400.0 { 64.0 } else { 108.0 };
    let panel = search_bar_panel(
        cx,
        controller,
        SearchBarPanelProps {
            input: search.input.clone(),
            status: &search.status,
            case_sensitive: search.case_sensitive,
            regex: search.regex,
            scope: None,
            focus_handle: controller.scratchpad().search_focus(),
            panel_width: bar_width,
            status_width,
            keys: SearchBarKeys {
                panel: Some("scratchpad-search-bar"),
                input: Some("scratchpad-search-input"),
                case_button: Some("scratchpad-search-case-button"),
                regex_button: Some("scratchpad-search-regex-button"),
                prev_button: Some("scratchpad-search-prev-button"),
                next_button: Some("scratchpad-search-next-button"),
                close_button: Some("scratchpad-search-close-button"),
            },
            dispatch: SearchBarDispatch::Scratchpad {
                generation: search.generation,
            },
            resolved_appearance: appearance,
        },
    );
    harbor_widget::view! {
        Align::new(Alignment2D::TOP_RIGHT)
            .loose()
            .insets(Insets::trbl(
                SCRATCHPAD_SEARCH_TOP_INSET_DP,
                SCRATCHPAD_SEARCH_SIDE_INSET_DP,
                0.0,
                SCRATCHPAD_SEARCH_SIDE_INSET_DP,
            ))
            .expect("valid scratchpad search bar insets")
            => consume_bubble_clicks("scratchpad-search-click-guard", panel);
    }
}

fn resize_handles(
    sp: &ScratchpadController,
    portal_viewport: Signal<Size>,
    rect: ScratchpadRect,
    resize_anchor: ResizeAnchor,
) -> Vec<View> {
    let e = EDGE_HANDLE_THICKNESS_DP;
    let c = CORNER_HANDLE_SIZE_DP;
    let h_span = (rect.width - 2.0 * c).max(1.0);
    let v_span = (rect.height - 2.0 * c).max(1.0);

    let specs = [
        (
            "n",
            ScratchpadResizeEdge::North,
            CursorShape::ResizeVertical,
            c,
            0.0,
            h_span,
            e,
        ),
        (
            "s",
            ScratchpadResizeEdge::South,
            CursorShape::ResizeVertical,
            c,
            (rect.height - e).max(0.0),
            h_span,
            e,
        ),
        (
            "w",
            ScratchpadResizeEdge::West,
            CursorShape::ResizeHorizontal,
            0.0,
            c,
            e,
            v_span,
        ),
        (
            "e",
            ScratchpadResizeEdge::East,
            CursorShape::ResizeHorizontal,
            (rect.width - e).max(0.0),
            c,
            e,
            v_span,
        ),
        (
            "nw",
            ScratchpadResizeEdge::NorthWest,
            CursorShape::ResizeNwse,
            0.0,
            0.0,
            c,
            c,
        ),
        (
            "ne",
            ScratchpadResizeEdge::NorthEast,
            CursorShape::ResizeNesw,
            (rect.width - c).max(0.0),
            0.0,
            c,
            c,
        ),
        (
            "sw",
            ScratchpadResizeEdge::SouthWest,
            CursorShape::ResizeNesw,
            0.0,
            (rect.height - c).max(0.0),
            c,
            c,
        ),
        (
            "se",
            ScratchpadResizeEdge::SouthEast,
            CursorShape::ResizeNwse,
            (rect.width - c).max(0.0),
            (rect.height - c).max(0.0),
            c,
            c,
        ),
    ];

    specs
        .into_iter()
        .map(|(tag, edge, cursor, left, top, width, height)| {
            let sp_start = sp.clone();
            let sp_move = sp.clone();
            let vp_start = portal_viewport.clone();
            let vp_move = portal_viewport.clone();
            let anchor_start = Rc::clone(&resize_anchor);
            let anchor_move = Rc::clone(&resize_anchor);
            let anchor_end = Rc::clone(&resize_anchor);
            let anchor_cancel = Rc::clone(&resize_anchor);

            harbor_widget::view! {
                Align::new(Alignment2D::TOP_LEFT)
                    .loose()
                    .insets(Insets::trbl(top, 0.0, 0.0, left))
                    .expect("valid resize handle insets")
                    => SizedBox::new(Size::new(width, height))
                        .expect("valid resize handle size")
                    => MouseRegion::new()
                        .cursor(cursor)
                        .keyed(format!("scratchpad-resize-region-{tag}"))
                    => DragRecognizer::new()
                        .threshold(1.0)
                        .expect("valid resize drag threshold")
                        .capture_on_unhandled_press(true)
                        .on_start(move |origin, pos| {
                            let vp = *vp_start.read();
                            let base = sp_start.effective_rect(vp.width, vp.height);
                            anchor_start.set(Some((edge, origin, base)));
                            sp_start.set_rect(
                                base.resized(
                                    edge,
                                    pos.x - origin.x,
                                    pos.y - origin.y,
                                    vp.width,
                                    vp.height,
                                ),
                                vp.width,
                                vp.height,
                            );
                        })
                        .on_move(move |pos| {
                            if let Some((active_edge, origin, base)) = anchor_move.get()
                                && active_edge == edge
                            {
                                let vp = *vp_move.read();
                                sp_move.set_rect(
                                    base.resized(
                                        edge,
                                        pos.x - origin.x,
                                        pos.y - origin.y,
                                        vp.width,
                                        vp.height,
                                    ),
                                    vp.width,
                                    vp.height,
                                );
                            }
                        })
                        .on_end(move |_| {
                            anchor_end.set(None);
                        })
                        .on_cancel(move || {
                            anchor_cancel.set(None);
                        })
                        .keyed(format!("scratchpad-resize-drag-{tag}"))
                    => SizedBox::new(Size::new(width, height))
                        .expect("valid resize hit box size");
            }
        })
        .collect()
}
