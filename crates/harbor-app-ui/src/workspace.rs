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
use harbor_app::{
    command::{AppCommand, AppCommandRequest, CommandSource, PaneCommand, ResolvedKeybindings},
    pane_layout::PaneLayout,
    popups::{ActivePopupRef, PopupSlot},
    tab_view::TabFocusPolicy,
    terminal_view::{TerminalWidgetBridge, terminal_widget, terminal_widget_with_focus},
    workspace::{MainWindowRootInputs, ResolvedAppearance, WorkspaceUiController},
};
use harbor_widget::{
    ActionHandler, ActionOutcome, Align, Alignment2D, Border, ClipBehavior, ComponentExt as _,
    CrossAxisAlignment, DecoratedBox, Expanded, FlexOptions, Focus, FocusScope, Icon, IconButton,
    Insets, KeyChord, LucideIcon, PositionAlignment, Row, ShortcutMap, SplitPane, ThemeProvider,
    input::event::{Key, Modifiers},
    scene::primitive::Color,
    view::{BuildCx, Component, View},
    widgets::{padding::Padding, stack::Stack, text_label::TextLabel},
};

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
    let tab_state = props.controller.tabs().state().read().clone();
    let resolved_appearance = state.resolved_appearance();
    let tokens = ProductTokens::resolve(resolved_appearance);
    let root_theme = design::theme_for(cx.theme(), resolved_appearance);
    let dispatcher = props.controller.dispatcher();
    let action_dispatcher = dispatcher.clone();
    let active_bridge = tab_state.active_bridge.clone();
    let active_broadcast = tab_state
        .snapshots
        .iter()
        .any(|tab| tab.active && tab.broadcast_input);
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
    let command_bridge = active_bridge.clone();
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
                        notices.title(),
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
                harbor_widget::view! { Stack::new() => {
                    root.clone() => {
                        ActionHandler::new(move |_: CancelTabDragAction| {
                            if drag_for_cancel.cancel() {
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
                                                    controller.tabs(),
                                                    dispatcher.clone(),
                                                    resolved_appearance,
                                                );
                                                terminal_panel(
                                                    cx,
                                                    &controller,
                                                    active_bridge.clone(),
                                                    tab_state.layout.as_ref(),
                                                    active_broadcast,
                                                    &popups,
                                                    &bindings_owned,
                                                    resolved_appearance,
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
            let geometry = allocations.clone();
            let leaf = terminal_widget_with_focus(
                bridge.clone(),
                move || focus_ui.pane_focused(target),
                move || geometry.input_geometry(target),
            );
            let focus = Focus::new().focus_handle(ui.pane_focus(*binding));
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
            harbor_widget::view! {
                observer => {
                    container => {
                        focus => { leaf; }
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
            let first = build_pane_layout(cx, first, ui, appearance, broadcast_active);
            let second = build_pane_layout(cx, second, ui, appearance, broadcast_active);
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

#[allow(clippy::too_many_arguments)]
fn terminal_panel(
    cx: &mut BuildCx,
    controller: &WorkspaceUiController,
    active_bridge: Option<TerminalWidgetBridge>,
    layout: Option<&PaneLayout>,
    active_broadcast: bool,
    popups: &PopupSlot,
    bindings: &ResolvedKeybindings,
    appearance: ResolvedAppearance,
) -> View {
    harbor_widget::view! { Expanded::new() => {
        harbor_widget::Column::new() => {
            Expanded::new().keyed("terminal-surface") => {
                Stack::new() => {
                    controller.allocation_observer() => {
                        if let Some(layout) = layout {
                            build_pane_layout(cx, layout, controller, appearance, active_broadcast);
                        } else if let Some(active_bridge) = active_bridge {
                            TerminalDecorationPreset::container_for(appearance) => {
                                Focus::new().focus_handle(controller.terminal_focus()) => { terminal_widget(active_bridge); }
                            }
                        } else {
                            harbor_widget::SizedBox::new(harbor_widget::layout::Size::ZERO);
                        }
                    }
                    if active_broadcast {
                        broadcast_warning_banner(cx, controller, appearance);
                    }
                }
            }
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

#[cfg_attr(not(test), allow(dead_code))]
fn render_popup(
    cx: &mut BuildCx,
    controller: &WorkspaceUiController,
    popup: ActivePopupRef<'_>,
    bindings: &ResolvedKeybindings,
    generation: u64,
) -> View {
    render_popup_with_appearance(
        cx,
        controller,
        popup,
        bindings,
        generation,
        controller.resolved_appearance(),
    )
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
        ActivePopupRef::SplitAuthentication(auth) => {
            crate::split_authentication::render(cx, controller, auth, generation)
        }
        ActivePopupRef::GroupContextMenu(menu) => {
            crate::group_popup::render_context_menu(cx, controller, menu, generation, appearance)
        }
        ActivePopupRef::GroupEditor(editor) => {
            crate::group_popup::render_group_editor(cx, controller, editor, generation, appearance)
        }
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
        AppCommand::SearchNext | AppCommand::SearchPrevious if !search_open => {
            ActionOutcome::PassThrough
        }
        cmd if cmd.requires_primary_screen() && bridge.is_alt_screen() => {
            ActionOutcome::PassThrough
        }
        _ => ActionOutcome::Consumed,
    }
}

#[derive(Clone, Copy)]
struct CancelTabDragAction;
