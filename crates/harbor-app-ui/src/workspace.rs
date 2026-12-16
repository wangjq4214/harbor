//! Application workspace UI composition.

pub use crate::appearance::TerminalDecorationPreset;
use crate::{notifications::configuration_notification, tab_rail::tab_rail};
use harbor_app::{
    command::{AppCommand, AppCommandRequest, CommandSource, ResolvedKeybindings},
    pane_layout::PaneLayout,
    popups::{ActivePopupRef, PopupSlot},
    tab_view::TabFocusPolicy,
    terminal_view::{TerminalWidgetBridge, terminal_widget, terminal_widget_with_focus},
    workspace::{MainWindowRootInputs, WorkspaceUiController},
};
use harbor_widget::{
    ActionHandler, ActionOutcome, ComponentExt as _, Expanded, Focus, FocusScope, Row, ShortcutMap,
    SplitPane,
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
        .map(|reason| crate::disconnect::panel(cx, &props.controller, reason));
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

fn build_pane_layout(cx: &mut BuildCx, layout: &PaneLayout, ui: &WorkspaceUiController) -> View {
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
            harbor_widget::view! {
                observer => {
                    TerminalDecorationPreset::container() => {
                        focus => { leaf; }
                    }
                }
            }
        }
        PaneLayout::Split {
            axis,
            ratio,
            first,
            second,
        } => {
            let first = build_pane_layout(cx, first, ui);
            let second = build_pane_layout(cx, second, ui);
            SplitPane::new(*axis, ratio.clone(), first, second).build(cx)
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
                        build_pane_layout(cx, layout, controller);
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
        cmd if cmd.requires_primary_screen() && bridge.is_alt_screen() => {
            ActionOutcome::PassThrough
        }
        _ => ActionOutcome::Consumed,
    }
}
