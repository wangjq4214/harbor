//! Application workspace UI composition.

pub use crate::appearance::TerminalDecorationPreset;
use crate::{
    appearance::{
        GlassAppearance,
        design_system::{self as design, ProductTokens},
        popup_icon_button_style,
    },
    notifications::configuration_notification_with_appearance,
    tab_rail::tab_rail,
};
use std::time::Duration;

use harbor_app::{
    command::{AppCommand, AppCommandRequest, CommandSource, PaneCommand, ResolvedKeybindings},
    pane_drag::{PANE_DRAG_THRESHOLD_DP, PaneDockSide, PaneDropTarget},
    pane_layout::PaneLayout,
    popups::{ActivePopupRef, PopupSlot},
    tab_manager::{PaneBinding, PaneId},
    tab_view::TabFocusPolicy,
    terminal_view::{TerminalWidgetBridge, terminal_widget, terminal_widget_with_focus},
    workspace::{MainWindowRootInputs, ResolvedAppearance, WorkspaceUiController},
};
use harbor_widget::{
    ActionHandler, ActionOutcome, Align, Alignment2D, Border, ClipBehavior, ComponentExt as _,
    CrossAxisAlignment, CursorShape, Curve, DecoratedBox, DragRecognizer, Expanded, FlexOptions,
    FocusScope, Icon, IconButton, Insets, KeyChord, LayoutObserver, LucideIcon, MouseRegion,
    Portal, PositionAlignment, Row, Separator, ShortcutMap, SizedBox, SplitPane, ThemeProvider,
    Tooltip, TransitionSpec,
    decoration::{BorderRadius, BoxDecoration},
    input::event::{Key, Modifiers},
    layout::Size,
    scene::primitive::Color,
    signal::Signal,
    view::{BuildCx, Component, View},
    widgets::{padding::Padding, stack::Stack, text_label::TextLabel},
};

const PANE_PILL_TRANSITION: TransitionSpec =
    TransitionSpec::tween(Duration::from_millis(160), Curve::SNAPPY_EASE_OUT);
const PANE_INDICATOR_REST_WIDTH: f32 = 44.0;
const PANE_INDICATOR_REST_HEIGHT: f32 = 7.0;
const PANE_PILL_EXPANDED_WIDTH: f32 = 64.0;
const PANE_PILL_EXPANDED_HEIGHT: f32 = 28.0;
const PANE_DRAG_GHOST_WIDTH: f32 = 236.0;
const PANE_DRAG_GHOST_HEIGHT: f32 = 128.0;
const PANE_DRAG_GHOST_OFFSET: f32 = 14.0;
const PANE_DRAG_GHOST_MARGIN: f32 = 8.0;

#[cfg(test)]
mod tests;

pub fn tab_workspace(
    controller: WorkspaceUiController,
    backdrop_available: bool,
) -> impl Component {
    tab_workspace_with_fallback(
        controller,
        backdrop_available,
        harbor_config::WindowBackdropStyle::default().fallback,
    )
}

pub fn tab_workspace_with_fallback(
    controller: WorkspaceUiController,
    backdrop_available: bool,
    backdrop_fallback: [f32; 3],
) -> impl Component {
    main_window_root(MainWindowRootInputs::new(
        controller,
        backdrop_available,
        backdrop_fallback,
        harbor_app::command::resolve_keybindings(&harbor_config::RawKeybindings::default())
            .keybindings,
    ))
}

/// Builds the static main-window root from the same stable inputs used by HMR.
pub fn main_window_root(inputs: MainWindowRootInputs) -> impl Component {
    move |cx: &mut BuildCx| render_tab_workspace(cx, &inputs)
}

fn render_tab_workspace(cx: &mut BuildCx, props: &MainWindowRootInputs) -> View {
    let state = props.controller.watch_state(cx);
    cx.track(props.controller.tabs().state());
    cx.track(props.controller.scratchpad().state());
    cx.track(props.controller.scratchpad().idle_signal());
    let tab_state = props.controller.tabs().state().read().clone();
    let resolved_appearance = state.resolved_appearance();
    let tokens = ProductTokens::resolve(resolved_appearance);
    let root_theme = design::theme_for(cx.theme(), resolved_appearance);
    let dispatcher = props.controller.dispatcher();
    let action_dispatcher = dispatcher.clone();
    let active_bridge = tab_state.active_bridge.clone();
    let active_tab = tab_state.snapshots.iter().find(|tab| tab.active);
    let active_broadcast = active_tab.is_some_and(|tab| tab.broadcast_input);
    let active_maximized = active_tab.is_some_and(|tab| tab.maximized);
    let active_pane_count = active_tab.map_or(0, |tab| tab.pane_count);
    let effective_backdrop = props.backdrop_available && !resolved_appearance.opaque_surfaces();
    let effective_fallback = if resolved_appearance.preset
        == harbor_app::workspace::ResolvedAppearancePreset::Dark
        && !resolved_appearance.opaque_surfaces()
    {
        props.backdrop_fallback
    } else {
        tokens.window_backdrop_fallback
    };
    let root = root_padding(effective_backdrop, effective_fallback);
    let bindings = state.keybindings.as_deref().unwrap_or(&props.keybindings);
    let shortcuts = if state.disconnect_reason.is_some()
        || state
            .popups
            .active()
            .is_some_and(|popup| popup.blocks_shortcuts())
    {
        ShortcutMap::new()
    } else {
        shortcuts(bindings)
    };
    let search_open = matches!(state.popups.active_ref(), Some(ActivePopupRef::Search(_)));
    let command_bridge = if props.controller.scratchpad().is_expanded() {
        props
            .controller
            .scratchpad()
            .bridge()
            .or_else(|| active_bridge.clone())
    } else {
        active_bridge.clone()
    };
    let actions = ActionHandler::new(move |command| {
        let outcome = command_bridge
            .as_ref()
            .map_or(ActionOutcome::Consumed, |bridge| {
                command_outcome(command, bridge, search_open)
            });
        if outcome == ActionOutcome::Consumed {
            action_dispatcher.dispatch(AppCommandRequest::shortcut(command));
        }
        outcome
    });

    let controller = props.controller.clone();
    let disconnect_reason = state.disconnect_reason.clone();
    let popups = state.popups.clone();
    let notices = state.notices.clone();
    let bindings_owned = bindings.clone();
    let drag = controller.tabs().drag().clone();
    let pane_drag = controller.pane_drag().clone();
    let hover = controller.tabs().hover().clone();
    harbor_widget::view! {
        ThemeProvider::new(root_theme).expect("valid product root theme") => {
            move |cx: &mut BuildCx| {
                let dismiss_dispatcher = dispatcher.clone();
                let notification = notices.message().map(|message| {
                    let revision = notices.revision;
                    let top_offset = popups
                        .active()
                        .map_or(0.0, |popup| popup.notification_inset());
                    configuration_notification_with_appearance(
                        notices.title().to_owned(),
                        message,
                        top_offset,
                        resolved_appearance,
                        move || {
                            dismiss_dispatcher.dispatch(AppCommandRequest {
                                command: AppCommand::DismissNotification(revision),
                                focus: TabFocusPolicy::PreserveRail,
                                source: CommandSource::Direct,
                            })
                        },
                    )
                });
                let disconnect_overlay = disconnect_reason.as_ref().map(|reason| {
                    crate::disconnect::panel(cx, &controller, reason, resolved_appearance)
                });
                let drag_for_cancel = drag.clone();
                let pane_drag_for_cancel = pane_drag.clone();
                let hover_for_cancel = hover.clone();
                harbor_widget::view! { Stack::new() => {
                    root.clone() => {
                        ActionHandler::new(move |_: CancelTabDragAction| {
                            if drag_for_cancel.cancel()
                                || pane_drag_for_cancel.cancel()
                                || hover_for_cancel.dismiss_immediately()
                            {
                                ActionOutcome::Consumed
                            } else {
                                ActionOutcome::PassThrough
                            }
                        }) => {
                            ShortcutMap::new().bind(
                                KeyChord::new(Key::Escape, Modifiers::default()),
                                CancelTabDragAction,
                            ) => {
                                FocusScope::new() => {
                                    actions.clone() => {
                                        shortcuts.clone() => {
                                            Row::new() => {
                                                tab_rail(
                                                    cx,
                                                    &tab_state,
                                                    &controller,
                                                    dispatcher.clone(),
                                                    resolved_appearance,
                                                );
                                                terminal_panel(
                                                    cx,
                                                    &controller,
                                                    TerminalPanelProps {
                                                        active_bridge: active_bridge.clone(),
                                                        layout: tab_state.layout.as_ref(),
                                                        active_broadcast,
                                                        active_maximized,
                                                        active_pane_count,
                                                        popups: &popups,
                                                        bindings: &bindings_owned,
                                                        appearance: resolved_appearance,
                                                    },
                                                );
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if let Some(notification) = notification {
                        notification.keyed(format!("configuration-notification-{}", notices.revision));
                    }
                    if let Some(disconnect_overlay) = disconnect_overlay {
                        disconnect_overlay;
                    }
                } }
            };
        }
    }
}

fn build_pane_layout(
    cx: &mut BuildCx,
    layout: &PaneLayout,
    ui: &WorkspaceUiController,
    appearance: ResolvedAppearance,
    broadcast_active: bool,
    show_pane_pill: bool,
    maximize_shortcut: Option<&str>,
) -> View {
    match layout {
        PaneLayout::Leaf { binding, bridge } => {
            let allocations = &ui.pane_allocations;
            let observer = allocations
                .observer(*binding, bridge.draw_id())
                .keyed(format!(
                    "pane-{}-{}",
                    binding.pane.0,
                    allocations.generation()
                ));
            let focus_ui = ui.clone();
            let target = *binding;
            let leaf =
                terminal_widget_with_focus(bridge.clone(), move || focus_ui.pane_focused(target))
                    .focus_handle(ui.pane_focus(*binding));
            let container = if broadcast_active {
                let tokens = ProductTokens::resolve(appearance);
                let border = if appearance.opaque_surfaces() {
                    Border::all(tokens.warning, 2.0)
                } else {
                    Border::all(
                        Color {
                            a: 0.60,
                            ..tokens.warning
                        },
                        1.25,
                    )
                }
                .expect("valid broadcast border");
                let decoration =
                    TerminalDecorationPreset::decoration_for(appearance).border(border);
                DecoratedBox::new(decoration).clip_behavior(ClipBehavior::AntiAlias)
            } else {
                TerminalDecorationPreset::container_for(appearance)
            };
            let pill = show_pane_pill.then(|| PaneHoverPill {
                binding: *binding,
                ui: ui.clone(),
                appearance,
                maximize_shortcut: maximize_shortcut.map(str::to_owned),
            });
            let pane_drag_for_rect = ui.pane_drag().clone();
            let pane_id_for_rect = binding.pane;
            let drop_preview = show_pane_pill.then(|| PaneDropPreviewOverlay {
                pane_id: binding.pane,
                ui: ui.clone(),
                appearance,
            });
            let file_drop_overlay = PaneFileDropOverlay {
                pane_id: binding.pane,
                ui: ui.clone(),
                appearance,
            };
            harbor_widget::view! {
                observer => {
                    LayoutObserver::new(move |rect| {
                        pane_drag_for_rect.set_pane_rect(pane_id_for_rect, rect);
                    }) => {
                        Stack::new() => {
                            container => {
                                leaf;
                            }
                            file_drop_overlay.keyed(format!("pane-file-drop-{}", binding.pane.0));
                            if let Some(drop_preview) = drop_preview {
                                drop_preview.keyed(format!("pane-drop-preview-{}", binding.pane.0));
                            }
                            if let Some(pill) = pill {
                                pill.keyed(format!("pane-hover-pill-{}", binding.pane.0));
                            }
                        }
                    }
                }
            }
        }
        PaneLayout::Split {
            path,
            axis,
            ratio,
            first,
            second,
        } => {
            let first = build_pane_layout(
                cx,
                first,
                ui,
                appearance,
                broadcast_active,
                show_pane_pill,
                maximize_shortcut,
            );
            let second = build_pane_layout(
                cx,
                second,
                ui,
                appearance,
                broadcast_active,
                show_pane_pill,
                maximize_shortcut,
            );
            let ui_for_commit = ui.clone();
            let path_for_commit = path.clone();
            SplitPane::new(*axis, ratio.clone(), first, second)
                .on_ratio_commit(move |committed| {
                    ui_for_commit.record_split_ratio(path_for_commit.clone(), committed);
                })
                .build(cx)
        }
    }
}

fn shortcut_tooltip(base: &str, shortcut: Option<&str>) -> String {
    match shortcut {
        Some(chord) if !chord.is_empty() => format!("{base} ({chord})"),
        _ => base.to_owned(),
    }
}

struct PaneHoverPill {
    binding: PaneBinding,
    ui: WorkspaceUiController,
    appearance: ResolvedAppearance,
    maximize_shortcut: Option<String>,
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

struct PaneFileDropOverlay {
    pane_id: PaneId,
    ui: WorkspaceUiController,
    appearance: ResolvedAppearance,
}

impl Component for PaneFileDropOverlay {
    fn build(&self, cx: &mut BuildCx) -> View {
        cx.track(self.ui.pane_drag().file_drop_pane());
        if *self.ui.pane_drag().file_drop_pane().read() != Some(self.pane_id) {
            return Align::new(Alignment2D::CENTER)
                .loose()
                .child(SizedBox::new(Size::ZERO).expect("valid zero size"))
                .build(cx);
        }
        let tokens = ProductTokens::resolve(self.appearance);
        let fill = Color {
            a: if self.appearance.opaque_surfaces() {
                0.24
            } else {
                0.14
            },
            ..tokens.accent
        };
        let border_width = if self.appearance.preset
            == harbor_app::workspace::ResolvedAppearancePreset::HighContrast
        {
            2.5
        } else {
            1.5
        };
        let border =
            Border::all(tokens.accent, border_width).expect("valid file drop overlay border");
        let decoration = BoxDecoration::new()
            .try_color(fill)
            .expect("valid file drop overlay fill")
            .border(border)
            .border_radius(BorderRadius::all(6.0).unwrap());
        harbor_widget::view! {
            Padding::all(4.0).expect("valid file drop overlay padding") => {
                DecoratedBox::new(decoration)
                    .keyed(format!("pane-file-drop-highlight-{}", self.pane_id.0));
            }
        }
    }
}

struct PaneDropPreviewOverlay {
    pane_id: PaneId,
    ui: WorkspaceUiController,
    appearance: ResolvedAppearance,
}

impl Component for PaneDropPreviewOverlay {
    fn build(&self, cx: &mut BuildCx) -> View {
        cx.track(self.ui.pane_drag().visual());
        let mut empty = || {
            Align::new(Alignment2D::CENTER)
                .loose()
                .child(SizedBox::new(Size::ZERO).expect("valid zero size"))
                .build(cx)
        };
        let Some(visual) = *self.ui.pane_drag().visual().read() else {
            return empty();
        };
        let tokens = ProductTokens::resolve(self.appearance);
        if visual.source_pane == self.pane_id {
            let dim_fill = if self.appearance.opaque_surfaces() {
                Color {
                    a: 0.20,
                    ..tokens.surface_elevated
                }
            } else if self.appearance.preset
                == harbor_app::workspace::ResolvedAppearancePreset::Light
            {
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
                if self.appearance.preset
                    == harbor_app::workspace::ResolvedAppearancePreset::HighContrast
                {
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
            return empty();
        };
        let fill = Color {
            a: if self.appearance.opaque_surfaces() {
                0.28
            } else {
                0.18
            },
            ..tokens.accent
        };
        let border = Border::all(
            tokens.accent,
            if self.appearance.preset
                == harbor_app::workspace::ResolvedAppearancePreset::HighContrast
            {
                2.5
            } else {
                1.5
            },
        )
        .expect("valid drop preview border");
        let decoration = BoxDecoration::new()
            .try_color(fill)
            .expect("valid drop preview fill")
            .border(border)
            .border_radius(BorderRadius::all(6.0).unwrap());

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
            _ => empty(),
        }
    }
}

struct PaneDragGhostOverlay {
    ui: WorkspaceUiController,
    appearance: ResolvedAppearance,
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
        let viewport_obs = viewport;

        harbor_widget::view! {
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

fn maximized_status_pill(
    cx: &mut BuildCx,
    controller: &WorkspaceUiController,
    appearance: ResolvedAppearance,
    pane_count: usize,
    maximize_shortcut: Option<&str>,
) -> View {
    let tokens = ProductTokens::resolve(appearance);
    let dispatcher = controller.dispatcher();
    let mut restore_style = popup_icon_button_style(cx, appearance);
    restore_style.min_height = 24.0;
    restore_style.icon_size = 13.0;
    restore_style.horizontal_padding = 5.0;
    restore_style.radius = 12.0;
    let glass = GlassAppearance::pane_pill_for(appearance);
    let restore_tooltip = shortcut_tooltip("Restore pane", maximize_shortcut);
    let label = format!("Maximized (1/{pane_count})");
    harbor_widget::view! {
        Align::new(Alignment2D::new(
            PositionAlignment::Center,
            PositionAlignment::Start,
        ))
        .loose()
        .insets(Insets {
            top: 10.0,
            right: 12.0,
            bottom: 0.0,
            left: 12.0,
        })
        .expect("valid maximized pill alignment insets") => {
            glass.glass_panel().keyed("maximized-status-pill") => {
                Padding::new(Insets {
                    top: 3.0,
                    right: 6.0,
                    bottom: 3.0,
                    left: 12.0,
                })
                .expect("valid maximized pill inner padding") => {
                    Row::with_options(FlexOptions {
                        gap: 8.0,
                        cross_axis_alignment: CrossAxisAlignment::Center,
                        ..Default::default()
                    }) => {
                        Icon::new(LucideIcon::Square)
                            .size(13.0)
                            .expect("valid maximized pill icon size")
                            .foreground(tokens.accent)
                            .expect("valid maximized pill icon color");
                        TextLabel::new(label)
                            .foreground(tokens.foreground)
                            .expect("valid maximized pill text color");
                        Tooltip::new(restore_tooltip.clone()) => {
                            IconButton::new(LucideIcon::Columns2, &restore_tooltip)
                                .style(restore_style)
                                .expect("valid maximized restore button style")
                                .icon_size(13.0)
                                .expect("valid maximized restore icon size")
                                .focusable(false)
                                .on_click(move |_| {
                                    dispatcher.dispatch(AppCommandRequest {
                                        command: AppCommand::Pane(PaneCommand::Maximize),
                                        focus: TabFocusPolicy::Terminal,
                                        source: CommandSource::Direct,
                                    });
                                })
                                .keyed("maximized-restore-button");
                        }
                    }
                }
            }
        }
    }
}

fn broadcast_warning_banner(
    cx: &mut BuildCx,
    controller: &WorkspaceUiController,
    appearance: ResolvedAppearance,
) -> View {
    let tokens = ProductTokens::resolve(appearance);
    let dispatcher = controller.dispatcher();
    let mut close_style = popup_icon_button_style(cx, appearance);
    close_style.min_height = 24.0;
    close_style.icon_size = 14.0;
    close_style.horizontal_padding = 5.0;
    close_style.radius = 12.0;
    let glass = GlassAppearance::broadcast_pill_for(appearance);
    harbor_widget::view! {
        Align::new(Alignment2D::new(
            PositionAlignment::Center,
            PositionAlignment::Start,
        ))
            .loose()
            .insets(Insets {
                top: 10.0,
                right: 12.0,
                bottom: 0.0,
                left: 12.0,
            })
            .expect("valid broadcast pill alignment insets") => {
            glass.glass_panel().keyed("broadcast-warning-banner") => {
                Padding::new(Insets {
                    top: 3.0,
                    right: 6.0,
                    bottom: 3.0,
                    left: 12.0,
                })
                .expect("valid broadcast inner padding") => {
                    Row::with_options(FlexOptions {
                        gap: 8.0,
                        cross_axis_alignment: CrossAxisAlignment::Center,
                        ..Default::default()
                    }) => {
                        Icon::new(LucideIcon::Radio)
                            .size(15.0)
                            .expect("valid broadcast icon size")
                            .foreground(tokens.warning)
                            .expect("valid broadcast icon color");
                        TextLabel::new("Broadcast")
                            .foreground(tokens.foreground)
                            .expect("valid broadcast pill text color");
                        IconButton::new(LucideIcon::X, "Turn off broadcast input")
                            .style(close_style)
                            .expect("valid broadcast close button style")
                            .icon_size(14.0)
                            .expect("valid broadcast close icon size")
                            .on_click(move |_| {
                                dispatcher.dispatch(AppCommandRequest {
                                    command: AppCommand::Pane(PaneCommand::ToggleBroadcastInput),
                                    focus: TabFocusPolicy::Terminal,
                                    source: CommandSource::Direct,
                                });
                            })
                            .keyed("broadcast-turn-off-button");
                    }
                }
            }
        }
    }
}

struct TerminalPanelProps<'a> {
    active_bridge: Option<TerminalWidgetBridge>,
    layout: Option<&'a PaneLayout>,
    active_broadcast: bool,
    active_maximized: bool,
    active_pane_count: usize,
    popups: &'a PopupSlot,
    bindings: &'a ResolvedKeybindings,
    appearance: ResolvedAppearance,
}

fn terminal_panel(
    cx: &mut BuildCx,
    controller: &WorkspaceUiController,
    props: TerminalPanelProps<'_>,
) -> View {
    let TerminalPanelProps {
        active_bridge,
        layout,
        active_broadcast,
        active_maximized,
        active_pane_count,
        popups,
        bindings,
        appearance,
    } = props;
    let maximize_shortcut = bindings.format_first_shortcut(AppCommand::Pane(PaneCommand::Maximize));
    let show_pane_pill = active_pane_count > 1 && !active_maximized;
    harbor_widget::view! { Expanded::new() => {
        harbor_widget::Column::new() => {
            Expanded::new().keyed("terminal-surface") => {
                Stack::new() => {
                    if let Some(layout) = layout {
                        build_pane_layout(
                            cx,
                            layout,
                            controller,
                            appearance,
                            active_broadcast,
                            show_pane_pill,
                            maximize_shortcut.as_deref(),
                        );
                    } else if let Some(active_bridge) = active_bridge {
                        TerminalDecorationPreset::container_for(appearance) => {
                            terminal_widget(active_bridge)
                                .focus_handle(controller.workspace_terminal_focus());
                        }
                    } else {
                        harbor_widget::SizedBox::new(harbor_widget::layout::Size::ZERO);
                    }
                    if active_maximized {
                        maximized_status_pill(
                            cx,
                            controller,
                            appearance,
                            active_pane_count.max(2),
                            maximize_shortcut.as_deref(),
                        );
                    } else if active_broadcast {
                        broadcast_warning_banner(cx, controller, appearance);
                    }
                    PaneDragGhostOverlay {
                        ui: controller.clone(),
                        appearance,
                    }
                    .keyed("pane-drag-ghost-overlay");
                }
            }
            crate::scratchpad::scratchpad_portal(cx, controller, bindings, appearance);
            if let Some(popup) = popups.active_ref() {
                render_popup_with_appearance(
                    cx,
                    controller,
                    popup,
                    bindings,
                    popups.generation().unwrap(),
                    appearance,
                );
            }
        }
    } }
}

fn render_popup_with_appearance(
    cx: &mut BuildCx,
    controller: &WorkspaceUiController,
    popup: ActivePopupRef<'_>,
    bindings: &ResolvedKeybindings,
    generation: u64,
    appearance: ResolvedAppearance,
) -> View {
    match popup {
        ActivePopupRef::Search(search) => crate::search_bar::search_bar_with_appearance(
            cx, controller, search, generation, appearance,
        ),
        ActivePopupRef::Confirmation(overlay) => crate::confirmation::render_with_appearance(
            cx, controller, overlay, generation, appearance,
        ),
        ActivePopupRef::Palette(palette) => {
            crate::palette::render_with_appearance(cx, controller, bindings, palette, appearance)
        }
        ActivePopupRef::QuickSave(save) => {
            crate::quick_save::render_with_appearance(cx, controller, save, generation, appearance)
        }
        ActivePopupRef::GroupContextMenu(menu) => {
            crate::group_popup::render_context_menu(cx, controller, menu, generation, appearance)
        }
        ActivePopupRef::GroupEditor(editor) => {
            crate::group_popup::render_group_editor(cx, controller, editor, generation, appearance)
        }
        ActivePopupRef::Resume(overlay) => crate::resume_overlay::render_with_appearance(
            cx, controller, overlay, generation, appearance,
        ),
        ActivePopupRef::Custom(custom) => custom.build(cx, controller, bindings, generation),
    }
}

/// Main-window root styling without attaching widget children by hand.
pub fn root_padding(backdrop_available: bool, fallback_rgb: [f32; 3]) -> Padding {
    if backdrop_available {
        Padding::all(4.0).unwrap()
    } else {
        Padding::all(4.0)
            .unwrap()
            .background(Color::from_srgb(
                fallback_rgb[0],
                fallback_rgb[1],
                fallback_rgb[2],
                1.0,
            ))
            .expect("finite background")
    }
}

fn shortcuts(keybindings: &ResolvedKeybindings) -> ShortcutMap<AppCommand> {
    keybindings
        .bindings()
        .fold(ShortcutMap::new(), |shortcuts, (chord, command)| {
            shortcuts.bind(chord, command)
        })
}

fn command_outcome(
    command: AppCommand,
    bridge: &TerminalWidgetBridge,
    search_open: bool,
) -> ActionOutcome {
    match command {
        AppCommand::CopyOrInterrupt if !bridge.has_non_empty_selection() => {
            ActionOutcome::PassThrough
        }
        cmd if cmd.requires_search_open() && !search_open => ActionOutcome::PassThrough,
        cmd if cmd.requires_primary_screen() && bridge.is_alt_screen() => {
            ActionOutcome::PassThrough
        }
        _ => ActionOutcome::Consumed,
    }
}

#[derive(Clone, Copy)]
struct CancelTabDragAction;
