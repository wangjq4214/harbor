//! Floating scratchpad portal overlay, drag/resize chrome, and bottom-right ghost corner pill.

use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use crate::appearance::{GlassAppearance, design_system::ProductTokens, popup_icon_button_style};
use harbor_app::{
    command::{AppCommand, AppCommandRequest, CommandSource, ResolvedKeybindings},
    scratchpad::{
        ScratchpadController, ScratchpadRect, ScratchpadResizeEdge, ScratchpadVisibility,
    },
    tab_view::TabFocusPolicy,
    terminal_view::terminal_widget,
    workspace::{ResolvedAppearance, ResolvedAppearancePreset, WorkspaceUiController},
};
use harbor_widget::{
    Align, Alignment2D, Border, BoxDecoration, ClipBehavior, Column, ComponentExt as _,
    CrossAxisAlignment, CursorShape, Curve, DecoratedBox, DragRecognizer, Expanded, FlexOptions,
    Icon, IconButton, Insets, InteractiveRegion, LayoutObserver, LucideIcon, ModalBarrier,
    MouseRegion, PointerListener, Portal, PositionAlignment, Row, Separator, SizedBox, Stack,
    Tooltip, TransitionSpec,
    decoration::BorderRadius,
    input::event::PointerPhase,
    input::event_ctx::EventHandled,
    layout::{Point, Size},
    scene::primitive::Color,
    signal::Signal,
    view::{BuildCx, View},
    widgets::{padding::Padding, text_label::TextLabel},
};

const SCRATCHPAD_GHOST_TRANSITION: TransitionSpec =
    TransitionSpec::tween(Duration::from_millis(220), Curve::EaseInOut);

const PILL_WIDTH_DP: f32 = 32.0;
const PILL_BADGE_WIDTH_DP: f32 = 44.0;
const PILL_HEIGHT_DP: f32 = 28.0;
const PILL_MARGIN_DP: f32 = 8.0;
const EDGE_HANDLE_THICKNESS_DP: f32 = 5.0;
const CORNER_HANDLE_SIZE_DP: f32 = 10.0;
const SCRATCHPAD_INNER_RADIUS_DP: f32 = 6.0;

type DragAnchor = Rc<Cell<Option<(Point, ScratchpadRect)>>>;
type ResizeAnchor = Rc<Cell<Option<(ScratchpadResizeEdge, Point, ScratchpadRect)>>>;

pub(crate) fn scratchpad_portal(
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
        .use_animated_f32_immediate(ghost_target, ghost_snap, SCRATCHPAD_GHOST_TRANSITION)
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
            &session.title,
            sp_state.bridge,
            portal_viewport,
            is_dragging,
            drag_anchor,
            resize_anchor,
            bindings,
            appearance,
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
    let mut btn_style = popup_icon_button_style(cx, appearance);
    btn_style.min_height = PILL_HEIGHT_DP;
    btn_style.icon_size = 16.0;
    btn_style.horizontal_padding = 0.0;
    btn_style.radius = 8.0;
    let btn_alpha_scale = 1.0 - ghost_progress.clamp(0.0, 1.0) * 0.35;
    btn_style.normal.foreground.a *= btn_alpha_scale;

    let fg_style = btn_style.clone();
    let accent = tokens.accent;
    let dispatcher = controller.dispatcher();
    let toggle_shortcut = bindings.format_first_shortcut(AppCommand::ToggleScratchpad);
    let tooltip_text = match toggle_shortcut {
        Some(shortcut) => format!("Restore scratchpad ({shortcut})"),
        None => "Restore scratchpad".to_owned(),
    };

    let pill_w = if has_activity {
        PILL_BADGE_WIDTH_DP
    } else {
        PILL_WIDTH_DP
    };

    let button_inner = harbor_widget::view! {
        Tooltip::new(tooltip_text) => {
            InteractiveRegion::new()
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
                        Align::new(Alignment2D::new(
                            PositionAlignment::Center,
                            PositionAlignment::Center,
                        ))
                        .loose() => {
                            Row::with_options(FlexOptions {
                                gap: 4.0,
                                cross_axis_alignment: CrossAxisAlignment::Center,
                                ..Default::default()
                            }) => {
                                Icon::new(LucideIcon::Terminal)
                                    .size(16.0)
                                    .expect("valid scratchpad pill icon size")
                                    .foreground(fg)
                                    .expect("valid scratchpad pill icon color");
                                if has_activity {
                                    DecoratedBox::new(
                                        BoxDecoration::new()
                                            .try_color(accent)
                                            .expect("valid scratchpad activity dot color")
                                            .border_radius(
                                                BorderRadius::all(999.0)
                                                    .expect("valid activity dot radius"),
                                            ),
                                    )
                                    .keyed("scratchpad-pill-activity-dot") => {
                                        SizedBox::new(Size::new(6.0, 6.0))
                                            .expect("valid activity dot size");
                                    }
                                }
                            }
                        }
                    }
                })
                .keyed("scratchpad-corner-pill-button");
        }
    };

    let pill_surface = GlassAppearance::hidden_rail_button_for(appearance, ghost_progress);
    let sp_enter = controller.scratchpad().clone();
    let sp_exit = controller.scratchpad().clone();

    harbor_widget::view! {
        Portal::new().keyed("scratchpad-pill-portal") => {
            Align::new(Alignment2D::new(
                PositionAlignment::End,
                PositionAlignment::End,
            ))
            .loose()
            .insets(Insets::all(PILL_MARGIN_DP))
            .expect("valid scratchpad corner pill insets") => {
                MouseRegion::new()
                    .on_enter(move |_| {
                        sp_enter.set_pill_hovered(true, Instant::now());
                    })
                    .on_exit(move |_| {
                        sp_exit.set_pill_hovered(false, Instant::now());
                    })
                    .keyed("scratchpad-corner-pill-region") => {
                    SizedBox::new(Size::new(pill_w, PILL_HEIGHT_DP))
                        .expect("valid scratchpad corner pill size") => {
                        pill_surface.glass_panel().keyed("scratchpad-corner-pill-glass") => {
                            button_inner;
                        }
                    }
                }
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn expanded_floating_window(
    cx: &mut BuildCx,
    controller: &WorkspaceUiController,
    title: &str,
    bridge: Option<harbor_app::terminal_view::TerminalWidgetBridge>,
    portal_viewport: Signal<Size>,
    is_dragging: Signal<bool>,
    drag_anchor: DragAnchor,
    resize_anchor: ResizeAnchor,
    bindings: &ResolvedKeybindings,
    appearance: ResolvedAppearance,
) -> View {
    let sp = controller.scratchpad();
    let viewport = *portal_viewport.read();
    let rect = sp.effective_rect(viewport.width, viewport.height);
    let tokens = ProductTokens::resolve(appearance);
    let glass = GlassAppearance::for_appearance(appearance, false);
    let terminal_palette = controller.terminal_palette();
    let dispatcher = controller.dispatcher();

    let mut action_style = popup_icon_button_style(cx, appearance);
    action_style.min_height = 22.0;
    action_style.icon_size = 14.0;
    action_style.horizontal_padding = 4.0;
    action_style.radius = 6.0;

    let toggle_shortcut = bindings.format_first_shortcut(AppCommand::ToggleScratchpad);
    let minimize_tooltip = match toggle_shortcut {
        Some(shortcut) => format!("Minimize scratchpad ({shortcut})"),
        None => "Minimize scratchpad".to_owned(),
    };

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
        MouseRegion::new()
            .cursor(header_cursor)
            .keyed("scratchpad-drag-cursor") => {
            DragRecognizer::new()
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
                .keyed("scratchpad-drag-bar") => {
                Padding::new(Insets {
                    top: 6.0,
                    right: 6.0,
                    bottom: 4.0,
                    left: 10.0,
                })
                .expect("valid scratchpad drag bar padding") => {
                    Row::with_options(FlexOptions {
                        gap: 6.0,
                        cross_axis_alignment: CrossAxisAlignment::Center,
                        ..Default::default()
                    }) => {
                        Icon::new(LucideIcon::Terminal)
                            .size(14.0)
                            .expect("valid scratchpad header icon size")
                            .foreground(tokens.accent)
                            .expect("valid scratchpad header icon color");
                        Expanded::new() => {
                            TextLabel::new(title_owned)
                                .ellipsis()
                                .scale(0.9)
                                .expect("valid scratchpad title scale")
                                .foreground(tokens.foreground)
                                .expect("valid scratchpad title color")
                                .keyed("scratchpad-header-title");
                        }
                    }
                }
            }
        }
    };

    let header = harbor_widget::view! {
        Row::with_options(FlexOptions {
            gap: 0.0,
            cross_axis_alignment: CrossAxisAlignment::Center,
            ..Default::default()
        }) => {
            Expanded::new() => {
                drag_bar;
            }
            Padding::new(Insets {
                top: 6.0,
                right: 10.0,
                bottom: 4.0,
                left: 0.0,
            })
            .expect("valid scratchpad header actions padding") => {
                Row::with_options(FlexOptions {
                    gap: 2.0,
                    cross_axis_alignment: CrossAxisAlignment::Center,
                    ..Default::default()
                }) => {
                    Tooltip::new(minimize_tooltip.clone()) => {
                        IconButton::new(LucideIcon::ChevronDown, &minimize_tooltip)
                            .style(action_style.clone())
                            .expect("valid scratchpad minimize style")
                            .icon_size(14.0)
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
                    }
                    Tooltip::new("Promote to tab") => {
                        IconButton::new(LucideIcon::Layers, "Promote to tab")
                            .style(action_style.clone())
                            .expect("valid scratchpad promote style")
                            .icon_size(14.0)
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
                    }
                    Tooltip::new("Close scratchpad") => {
                        IconButton::new(LucideIcon::X, "Close scratchpad")
                            .style(action_style)
                            .expect("valid scratchpad close style")
                            .icon_size(14.0)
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
            BorderRadius::all(SCRATCHPAD_INNER_RADIUS_DP)
                .expect("valid scratchpad inner corner radius"),
        );
    if appearance.preset == ResolvedAppearancePreset::HighContrast {
        terminal_card_decoration = terminal_card_decoration.border(
            Border::all(tokens.border_subtle, 1.0)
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
                Padding::new(Insets {
                    top: 2.0,
                    right: 6.0,
                    bottom: 6.0,
                    left: 6.0,
                })
                .expect("valid scratchpad terminal padding") => {
                    DecoratedBox::new(terminal_card_decoration)
                        .clip_behavior(ClipBehavior::AntiAlias)
                        .keyed("scratchpad-terminal-card") => {
                        observer => {
                            terminal_widget(bridge)
                                .focus_handle(terminal_focus)
                                .keyed("scratchpad-terminal-surface");
                        }
                    }
                }
            }
        }
        None => harbor_widget::view! {
            SizedBox::new(Size::ZERO)
                .expect("valid zero sized box")
                .keyed("scratchpad-terminal-placeholder");
        },
    };

    let window_contents = harbor_widget::view! {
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
            .keyed("scratchpad-window-click-guard") => {
            Column::with_options(FlexOptions {
                cross_axis_alignment: CrossAxisAlignment::Stretch,
                ..Default::default()
            }) => {
                header;
                Separator::horizontal()
                    .color(tokens.divider)
                    .expect("valid scratchpad divider color");
                Expanded::new() => {
                    terminal_body;
                }
            }
        }
    };

    let handles = resize_handles(sp, portal_viewport.clone(), rect, resize_anchor);

    let floating_window = harbor_widget::view! {
        Align::new(Alignment2D::new(
            PositionAlignment::Start,
            PositionAlignment::Start,
        ))
        .loose()
        .insets(Insets {
            top: rect.y,
            left: rect.x,
            right: 0.0,
            bottom: 0.0,
        })
        .expect("valid scratchpad window position insets") => {
            SizedBox::new(Size::new(rect.width, rect.height))
                .expect("valid scratchpad window size") => {
                Stack::new().keyed("scratchpad-floating-window") => {
                    glass.glass_panel().keyed("scratchpad-floating-glass") => {
                        window_contents;
                    }
                    for handle in handles {
                        handle;
                    }
                }
            }
        }
    };

    let viewport_obs = portal_viewport;
    harbor_widget::view! {
        Portal::new().keyed("scratchpad-expanded-portal") => {
            LayoutObserver::new(move |observed| {
                let size = observed.size();
                let current = *viewport_obs.read();
                if (current.width - size.width).abs() > 0.5
                    || (current.height - size.height).abs() > 0.5
                {
                    viewport_obs.set(size);
                }
            }) => {
                Stack::new() => {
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
                Align::new(Alignment2D::new(
                    PositionAlignment::Start,
                    PositionAlignment::Start,
                ))
                .loose()
                .insets(Insets {
                    top,
                    left,
                    right: 0.0,
                    bottom: 0.0,
                })
                .expect("valid resize handle insets") => {
                    SizedBox::new(Size::new(width, height))
                        .expect("valid resize handle size") => {
                        MouseRegion::new()
                            .cursor(cursor)
                            .keyed(format!("scratchpad-resize-region-{tag}")) => {
                            DragRecognizer::new()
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
                                .keyed(format!("scratchpad-resize-drag-{tag}")) => {
                                SizedBox::new(Size::new(width, height))
                                    .expect("valid resize hit box size");
                            }
                        }
                    }
                }
            }
        })
        .collect()
}
