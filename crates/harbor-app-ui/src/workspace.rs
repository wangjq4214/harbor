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
    CrossAxisAlignment, DecoratedBox, Expanded, FocusScope, Icon, IconButton, Insets, KeyChord,
    LayoutObserver, LucideIcon, PositionAlignment, Row, ShortcutMap, SplitPane, ThemeProvider,
    Tooltip,
    input::event::{Key, Modifiers},
    layout::Size,
    scene::primitive::Color,
    signal::Signal,
    view::{BuildCx, Component, View},
    widgets::{padding::Padding, stack::Stack, text_label::TextLabel},
};

mod pane_overlays;
#[cfg(test)]
use pane_overlays::{
    PANE_DRAG_GHOST_HEIGHT, PANE_DRAG_GHOST_MARGIN, PANE_DRAG_GHOST_OFFSET, PANE_DRAG_GHOST_WIDTH,
};
use pane_overlays::{
    PaneDragGhostOverlay, PaneDropPreviewOverlay, PaneFileDropOverlay, PaneHoverPill,
};
#[cfg(test)]
use std::time::Duration;

#[cfg(test)]
mod tests;

pub fn tab_workspace(
    controller: WorkspaceUiController,
    backdrop_available: bool,
) -> impl Component {
    main_window_root(MainWindowRootInputs::new(
        controller,
        backdrop_available,
        harbor_config::WindowBackdropStyle::default().fallback,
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
            let observer = ui
                .pane_layout_observer(*binding, bridge.draw_id())
                .keyed(format!(
                    "pane-{}-{}",
                    binding.pane.0,
                    ui.pane_allocations.generation()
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

pub(crate) fn shortcut_tooltip(base: &str, shortcut: Option<&str>) -> String {
    match shortcut {
        Some(chord) if !chord.is_empty() => format!("{base} ({chord})"),
        _ => base.to_owned(),
    }
}

pub(crate) fn viewport_layout_observer(viewport: Signal<Size>) -> LayoutObserver {
    LayoutObserver::new(move |rect| {
        let size = rect.size();
        let current = *viewport.read();
        if (current.width - size.width).abs() > 0.5 || (current.height - size.height).abs() > 0.5 {
            viewport.set(size);
        }
    })
}

struct StatusPillSpec<'a> {
    panel_key: &'static str,
    glass: GlassAppearance,
    icon: LucideIcon,
    icon_size: f32,
    icon_color: Color,
    label: String,
    action_icon: LucideIcon,
    action_icon_size: f32,
    action_label: String,
    action_key: &'static str,
    action_tooltip: Option<String>,
    action_focusable: bool,
    command: AppCommand,
    _marker: std::marker::PhantomData<&'a ()>,
}

fn workspace_status_pill(
    cx: &mut BuildCx,
    controller: &WorkspaceUiController,
    appearance: ResolvedAppearance,
    spec: StatusPillSpec<'_>,
) -> View {
    let tokens = ProductTokens::resolve(appearance);
    let dispatcher = controller.dispatcher();
    let mut button_style = popup_icon_button_style(cx, appearance);
    button_style.min_height = 24.0;
    button_style.icon_size = spec.action_icon_size;
    button_style.horizontal_padding = 5.0;
    button_style.radius = 12.0;
    let action_command = spec.command;
    let button = IconButton::new(spec.action_icon, &spec.action_label)
        .style(button_style)
        .expect("valid status pill button style")
        .icon_size(spec.action_icon_size)
        .expect("valid status pill icon size")
        .focusable(spec.action_focusable)
        .on_click(move |_| {
            dispatcher.dispatch(AppCommandRequest {
                command: action_command,
                focus: TabFocusPolicy::Terminal,
                source: CommandSource::Direct,
            });
        })
        .keyed(spec.action_key);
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
        .expect("valid status pill alignment insets") => {
            spec.glass.glass_panel().keyed(spec.panel_key) => {
                Padding::new(Insets {
                    top: 3.0,
                    right: 6.0,
                    bottom: 3.0,
                    left: 12.0,
                })
                .expect("valid status pill inner padding") => {
                    Row::with_options(harbor_widget::FlexOptions {
                        gap: 8.0,
                        cross_axis_alignment: CrossAxisAlignment::Center,
                        ..Default::default()
                    }) => {
                        Icon::new(spec.icon)
                            .size(spec.icon_size)
                            .expect("valid status pill icon size")
                            .foreground(spec.icon_color)
                            .expect("valid status pill icon color");
                        TextLabel::new(spec.label)
                            .foreground(tokens.foreground)
                            .expect("valid status pill text color");
                        if let Some(tip) = spec.action_tooltip {
                            Tooltip::new(tip) => { button; }
                        } else {
                            button;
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
    let restore_tooltip = shortcut_tooltip("Restore pane", maximize_shortcut);
    workspace_status_pill(
        cx,
        controller,
        appearance,
        StatusPillSpec {
            panel_key: "maximized-status-pill",
            glass: GlassAppearance::pane_pill_for(appearance),
            icon: LucideIcon::Square,
            icon_size: 13.0,
            icon_color: tokens.accent,
            label: format!("Maximized (1/{pane_count})"),
            action_icon: LucideIcon::Columns2,
            action_icon_size: 13.0,
            action_label: restore_tooltip.clone(),
            action_key: "maximized-restore-button",
            action_tooltip: Some(restore_tooltip),
            action_focusable: false,
            command: AppCommand::Pane(PaneCommand::Maximize),
            _marker: std::marker::PhantomData,
        },
    )
}

fn broadcast_warning_banner(
    cx: &mut BuildCx,
    controller: &WorkspaceUiController,
    appearance: ResolvedAppearance,
) -> View {
    let tokens = ProductTokens::resolve(appearance);
    workspace_status_pill(
        cx,
        controller,
        appearance,
        StatusPillSpec {
            panel_key: "broadcast-warning-banner",
            glass: GlassAppearance::broadcast_pill_for(appearance),
            icon: LucideIcon::Radio,
            icon_size: 15.0,
            icon_color: tokens.warning,
            label: "Broadcast".to_owned(),
            action_icon: LucideIcon::X,
            action_icon_size: 14.0,
            action_label: "Turn off broadcast input".to_owned(),
            action_key: "broadcast-turn-off-button",
            action_tooltip: None,
            action_focusable: true,
            command: AppCommand::Pane(PaneCommand::ToggleBroadcastInput),
            _marker: std::marker::PhantomData,
        },
    )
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
