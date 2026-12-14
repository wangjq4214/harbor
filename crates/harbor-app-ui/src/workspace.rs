//! Application workspace UI composition.

use crate::{notifications::configuration_notification, tab_rail::tab_rail};
use harbor_app::{
    command::{AppCommand, AppCommandRequest, CommandSource, ResolvedKeybindings},
    pane_layout::PaneLayout,
    popups::{ActivePopupRef, PopupSlot},
    tab_view::TabFocusPolicy,
    terminal_view::{TerminalDecorationPreset, TerminalWidgetBridge, terminal_widget},
    workspace::{MainWindowRootInputs, WorkspaceUiController},
};
use harbor_widget::{
    ActionHandler, ActionOutcome, ComponentExt as _, Expanded, Focus, FocusScope, Row, ShortcutMap,
    scene::primitive::Color,
    view::{BuildCx, Component, View},
    widgets::{padding::Padding, stack::Stack},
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
    let dispatcher = props.controller.dispatcher();
    let action_dispatcher = dispatcher.clone();
    let active_bridge = tab_state.active_bridge.clone();
    let root = root_padding(props.backdrop_available, props.backdrop_fallback);
    let bindings = state.keybindings.as_ref().unwrap_or(&props.keybindings);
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
    let command_bridge = active_bridge.clone();
    let actions = ActionHandler::new(move |command| {
        let outcome = command_bridge
            .as_ref()
            .map_or(ActionOutcome::Consumed, |bridge| {
                command_outcome(command, bridge)
            });
        if outcome == ActionOutcome::Consumed {
            action_dispatcher.dispatch(AppCommandRequest::shortcut(command));
        }
        outcome
    });

    let dismiss_dispatcher = dispatcher.clone();
    let notification = state.notices.message().map(|message| {
        let revision = state.notices.revision;
        let top_offset = state
            .popups
            .active()
            .map_or(0.0, |popup| popup.notification_inset());
        configuration_notification(state.notices.title(), message, top_offset, move || {
            dismiss_dispatcher.dispatch(AppCommandRequest {
                command: AppCommand::DismissNotification(revision),
                focus: TabFocusPolicy::PreserveRail,
                source: CommandSource::Direct,
            })
        })
    });
    let disconnect_overlay = state
        .disconnect_reason
        .as_ref()
        .map(|reason| disconnect_panel(cx, &props.controller, reason));
    harbor_widget::view! { Stack::new() => {
        root => {
            FocusScope::new() => {
                actions => {
                    shortcuts => {
                        Row::new() => {
                            tab_rail(cx, &tab_state, props.controller.tabs(), dispatcher);
                            terminal_panel(
                                cx,
                                &props.controller,
                                active_bridge,
                                tab_state.layout.as_ref(),
                                &state.popups,
                                bindings,
                            );
                        }
                    }
                }
            }
        }
        if let Some(notification) = notification {
            notification.keyed(format!("configuration-notification-{}", state.notices.revision));
        }
        if let Some(disconnect_overlay) = disconnect_overlay {
            disconnect_overlay;
        }
    } }
}

fn disconnect_panel(cx: &mut BuildCx, controller: &WorkspaceUiController, reason: &str) -> View {
    use crate::appearance::{
        GlassAppearance,
        design_system::{self as design, ControlRole, TextRole},
    };
    use harbor_widget::{
        Align, Alignment2D, Button, Column, ConstrainedBox, CrossAxisAlignment, Icon, Insets,
        LucideIcon, MainAxisAlignment, Padding, Portal, Row, Separator, ThemeProvider,
    };

    let restart_dispatch = controller.dispatcher();
    let exit_dispatch = controller.dispatcher();
    let theme = design::theme(cx.theme());
    let secondary = design::control(cx, ControlRole::Secondary);
    let primary = design::control(cx, ControlRole::Primary);
    harbor_widget::view! {
        Portal::new() => {
            ThemeProvider::new(theme).expect("valid application theme") => {
                Align::new(Alignment2D::CENTER) => {
                    ConstrainedBox::new().max_width(480.0) => {
                        GlassAppearance::command_palette().glass_panel() => {
                            Padding::new(Insets {
                                left: design::PANEL_PADDING,
                                right: design::PANEL_PADDING,
                                top: 16.0,
                                bottom: 16.0,
                            }) => {
                                Column::new()
                                    .shrink_wrap(true)
                                    .cross_axis_alignment(CrossAxisAlignment::Stretch)
                                    .gap(12.0) => {
                                    Row::new()
                                        .cross_axis_alignment(CrossAxisAlignment::Center)
                                        .gap(10.0) => {
                                        Icon::new(LucideIcon::TriangleAlert)
                                            .size(20.0)
                                            .expect("valid icon size")
                                            .foreground(design::WARNING)
                                            .expect("valid warning color");
                                        design::text("Disconnected from Harbor Server", TextRole::Title);
                                    }
                                    design::text(
                                        format!(
                                            "The background Harbor server connection was lost ({reason}). You can restart the server or exit."
                                        ),
                                        TextRole::Supporting,
                                    );
                                    Separator::horizontal().color(design::DIVIDER);
                                    Row::new()
                                        .main_axis_alignment(MainAxisAlignment::End)
                                        .gap(10.0) => {
                                        Button::text("Exit Harbor")
                                            .style(secondary)
                                            .unwrap()
                                            .on_click(move |_| {
                                                exit_dispatch.dispatch(AppCommandRequest::shortcut(
                                                    AppCommand::ExitHarbor,
                                                ));
                                            })
                                            .keyed("disconnect-exit-harbor");
                                        Button::text("Restart Server")
                                            .style(primary)
                                            .unwrap()
                                            .on_click(move |_| {
                                                restart_dispatch.dispatch(AppCommandRequest::shortcut(
                                                    AppCommand::RestartServer,
                                                ));
                                            })
                                            .keyed("disconnect-restart-server");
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

fn terminal_panel(
    cx: &mut BuildCx,
    controller: &WorkspaceUiController,
    active_bridge: Option<TerminalWidgetBridge>,
    layout: Option<&PaneLayout>,
    popups: &PopupSlot,
    bindings: &ResolvedKeybindings,
) -> View {
    harbor_widget::view! { Expanded::new() => {
        harbor_widget::Column::new() => {
            Expanded::new().keyed("terminal-surface") => {
                controller.allocation_observer() => {
                    if let Some(layout) = layout {
                        layout.build(cx, controller);
                    } else if let Some(active_bridge) = active_bridge {
                        TerminalDecorationPreset::container() => {
                            Focus::new().focus_handle(controller.terminal_focus()) => { terminal_widget(active_bridge); }
                        }
                    } else {
                        harbor_widget::SizedBox::new(harbor_widget::layout::Size::ZERO);
                    }
                }
            }
            if let Some(popup) = popups.active_ref() {
                render_popup(cx, controller, popup, bindings, popups.generation().unwrap());
            }
        }
    } }
}

fn render_popup(
    cx: &mut BuildCx,
    controller: &WorkspaceUiController,
    popup: ActivePopupRef<'_>,
    bindings: &ResolvedKeybindings,
    generation: u64,
) -> View {
    match popup {
        ActivePopupRef::Search(search) => {
            crate::search_bar::search_bar(cx, controller, search, generation)
        }
        ActivePopupRef::Confirmation(overlay) => {
            crate::confirmation::render(cx, controller, overlay, generation)
        }
        ActivePopupRef::Palette(palette) => {
            crate::palette::render(cx, controller, bindings, palette)
        }
        ActivePopupRef::QuickSave(save) => {
            crate::quick_save::render(cx, controller, save, generation)
        }
        ActivePopupRef::SplitAuthentication(auth) => {
            crate::split_authentication::render(cx, controller, auth, generation)
        }
        ActivePopupRef::Custom(custom) => custom.build(cx, controller, bindings, generation),
    }
}

/// Main-window root styling without attaching widget children by hand.
pub fn root_padding(backdrop_available: bool, fallback_rgb: [f32; 3]) -> Padding {
    // Product/native colors are sRGB; widget colors feed a linear-light shader.
    let fallback = fallback_rgb.map(|channel| {
        if channel <= 0.04045 {
            channel / 12.92
        } else {
            ((channel + 0.055) / 1.055).powf(2.4)
        }
    });
    if backdrop_available {
        Padding::all(4.0).unwrap()
    } else {
        Padding::all(4.0)
            .unwrap()
            .background(Color {
                r: fallback[0],
                g: fallback[1],
                b: fallback[2],
                a: 1.0,
            })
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

fn command_outcome(command: AppCommand, bridge: &TerminalWidgetBridge) -> ActionOutcome {
    match command {
        AppCommand::CopyOrInterrupt if !bridge.has_non_empty_selection() => {
            ActionOutcome::PassThrough
        }
        AppCommand::PageUp
        | AppCommand::PageDown
        | AppCommand::ScrollToTop
        | AppCommand::ScrollToBottom
            if bridge.is_alt_screen() =>
        {
            ActionOutcome::PassThrough
        }
        _ => ActionOutcome::Consumed,
    }
}
