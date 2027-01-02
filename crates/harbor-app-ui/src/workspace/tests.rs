//! Integrated application workspace regressions.
mod input;
mod notifications;
mod scratchpad;
mod search;
mod tab_groups;
mod tabs;

#[cfg(test)]
pub(super) fn ctrl() -> Modifiers {
    Modifiers {
        ctrl: true,
        ..Modifiers::default()
    }
}
use super::*;
use crate::appearance::{GlassAppearance, popup_icon_button_style};
use crate::search_bar::search_bar;
use harbor_app::command::{AppCommand, AppCommandRequest};
use harbor_app::overlay::notifications::{ConfigurationNoticeSource, ConfigurationNotices};
use harbor_app::tab_model::{PaneBinding, PaneId, SessionId, TabId, TabIndex, TabSnapshot};
use harbor_app::tab_rail::view::{
    COMPACT_RAIL_WIDTH, RailPresentation, TabCommand, TabFocusPolicy,
};
use harbor_app::terminal_view::RemoteTerminalHandle;
use harbor_app::workspace::{SEARCH_PANEL_HEIGHT, SEARCH_PANEL_INSET, SearchUiState};
use harbor_terminal::Terminal;
use harbor_widget::ext::{
    ExternalDrawId, Key, KeyboardEvent, Modifiers, PointerButton, PointerEvent, PointerPhase,
    Primitive, UiEvent, Viewport,
};
use harbor_widget::fiber::FiberId;
use harbor_widget::runtime::Runtime;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};

mod palette {
    pub use harbor_app::workspace::PaletteState;
}
use std::{any::TypeId, sync::atomic::AtomicBool, time::Instant};

fn snapshot(id: u64, active: bool, unread: bool) -> TabSnapshot {
    TabSnapshot {
        id: TabId(id),
        group_id: None,
        binding: PaneBinding {
            workspace: TabId(id),
            pane: PaneId(id),
            session: SessionId(id),
        },
        title: format!("Terminal {id}"),
        custom_title: None,
        color_tag: None,
        pinned: false,
        unread,
        draw_id: ExternalDrawId::new(id),
        working_directory: None,
        shell_integration: None,
        command_status: None,
        command_duration_ms: None,
        progress: harbor_app::tab_model::ProgressState::Hidden,
        program_status: None,
        pending_command_status: None,
        pending_program_status: None,
        needs_attention: false,
        active,
        pane_count: 1,
        maximized: false,
        broadcast_input: false,
        focused_pane_exited: false,
    }
}

fn sync_remote_projection(
    terminal: &Arc<Mutex<Terminal>>,
    handle: &RemoteTerminalHandle,
    update_id: u64,
) {
    let update = terminal.lock().unwrap().read_update(Instant::now());
    handle.apply_projection(update_id, update.projection().clone(), true);
}

#[allow(clippy::arc_with_non_send_sync)]
fn remote_bridge_with_terminal_and_gate(
    draw_id: impl Into<ExternalDrawId>,
    terminal: Arc<Mutex<Terminal>>,
    gate: Arc<AtomicBool>,
) -> (TerminalWidgetBridge, RemoteTerminalHandle) {
    let (bridge, handle) =
        remote_bridge_with_terminal_renderer_and_gate(draw_id, terminal, None, gate);
    (bridge, handle)
}

#[allow(clippy::arc_with_non_send_sync)]
fn remote_bridge_with_terminal_renderer_and_gate(
    draw_id: impl Into<ExternalDrawId>,
    terminal: Arc<Mutex<Terminal>>,
    renderer: Option<harbor_terminal::render::TerminalRenderPipeline>,
    gate: Arc<AtomicBool>,
) -> (TerminalWidgetBridge, RemoteTerminalHandle) {
    let seq = Arc::new(AtomicU64::new(1));
    let event_term = Arc::clone(&terminal);
    let event_seq = Arc::clone(&seq);
    let event_handle_slot: Arc<Mutex<Option<RemoteTerminalHandle>>> = Arc::new(Mutex::new(None));
    let slot_for_cb = Arc::clone(&event_handle_slot);
    let (bridge, handle) = TerminalWidgetBridge::new_remote(
        draw_id,
        renderer,
        gate,
        Arc::new(move |ev| {
            let update = {
                let mut guard = event_term.lock().unwrap();
                let _ = guard.handle_event(ev);
                assert!(
                    guard.wait_for_pty_writer_idle(std::time::Duration::from_secs(2)),
                    "test PTY writer thread did not drain"
                );
                guard.read_update(Instant::now())
            };
            if let Some(h) = slot_for_cb.lock().unwrap().as_ref() {
                let id = event_seq.fetch_add(1, Ordering::Relaxed) + 1;
                h.apply_projection(id, update.projection().clone(), true);
            }
        }),
        Arc::new(|_| {}),
        Arc::new(|| {}),
    );
    *event_handle_slot.lock().unwrap() = Some(handle.clone());
    sync_remote_projection(&terminal, &handle, 1);
    (bridge, handle)
}

#[allow(clippy::arc_with_non_send_sync)]
fn remote_bridge_with_terminal(
    draw_id: impl Into<ExternalDrawId>,
    terminal: Arc<Mutex<Terminal>>,
) -> (TerminalWidgetBridge, RemoteTerminalHandle) {
    remote_bridge_with_terminal_and_gate(draw_id, terminal, Arc::new(AtomicBool::new(false)))
}

fn bridge(draw_id: u64) -> TerminalWidgetBridge {
    let (bridge, _handle) = TerminalWidgetBridge::new_remote(
        ExternalDrawId::new(draw_id),
        None,
        Arc::new(AtomicBool::new(false)),
        Arc::new(|_| {}),
        Arc::new(|_| {}),
        Arc::new(|| {}),
    );
    bridge
}

fn terminal_surface_rect(runtime: &Runtime) -> Option<Rect> {
    fiber_ids(runtime).into_iter().find_map(|id| {
        let fiber = runtime.arena().get(id)?;
        fiber
            .key()
            .is_some_and(|k| k.text() == "terminal-surface")
            .then(|| fiber.layout_rect())
            .flatten()
    })
}

fn controller(width: f64, snapshots: Vec<TabSnapshot>, active_draw: u64) -> WorkspaceUiController {
    WorkspaceUiController::new(snapshots, Some(bridge(active_draw)), width)
}

fn mount(controller: WorkspaceUiController, width: u32, height: u32) -> Runtime {
    let mut runtime = Runtime::new();
    runtime.set_viewport(Viewport::new(width, height, 1.0));
    runtime.set_root(tab_workspace(controller, false));
    runtime.update(Instant::now());
    runtime
}
#[derive(Clone)]
struct Writer(std::sync::Arc<std::sync::Mutex<Vec<u8>>>);
impl std::io::Write for Writer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn fiber_ids(runtime: &Runtime) -> Vec<FiberId> {
    let mut pending = vec![runtime.root_id().expect("workspace root")];
    let mut ids = Vec::new();
    while let Some(id) = pending.pop() {
        let fiber = runtime.arena().get(id).expect("live fiber");
        pending.extend_from_slice(fiber.children());
        ids.push(id);
    }
    ids
}

fn tab_rows(runtime: &Runtime) -> Vec<FiberId> {
    let mut rows: Vec<_> = fiber_ids(runtime)
        .into_iter()
        .filter(|id| {
            let fiber = runtime.arena().get(*id).expect("live fiber");
            let children = fiber.children();
            let slot_wrapped = fiber
                .key()
                .is_some_and(|key| key.text() == harbor_widget::widgets::CONTENT_SLOT_KEY);
            (fiber.widget_type() == TypeId::of::<Row>() || slot_wrapped)
                && children.last().is_some_and(|child| {
                    let child = runtime.arena().get(*child).unwrap();
                    (child.widget_type() == TypeId::of::<ConstrainedBox>() && children.len() == 3)
                        || (children.len() == 1
                            && child.widget_type() == TypeId::of::<SizedBox>()
                            && child.children().first().is_some_and(|stack| {
                                runtime.arena().get(*stack).unwrap().widget_type()
                                    == TypeId::of::<Stack>()
                            }))
                })
        })
        .collect();
    rows.sort_by(|left, right| {
        let left_y = runtime
            .arena()
            .get(*left)
            .unwrap()
            .layout_rect()
            .unwrap()
            .min
            .y;
        let right_y = runtime
            .arena()
            .get(*right)
            .unwrap()
            .layout_rect()
            .unwrap()
            .min
            .y;
        left_y.total_cmp(&right_y)
    });
    rows
}

fn move_pointer(runtime: &mut Runtime, position: Point) {
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        position,
        PointerPhase::Move,
        PointerButton::Left,
        7,
    )));
    runtime.update(Instant::now());
}

fn close_is_visible(runtime: &Runtime, row: FiberId) -> bool {
    let rect = runtime.arena().get(row).unwrap().layout_rect().unwrap();
    let delta = runtime.pending_delta().unwrap();
    delta.added.iter().chain(&delta.modified).any(|item| {
        matches!(&item.primitive, Primitive::Icon { icon: LucideIcon::X, rect: icon_rect, color }
                if rect.contains(icon_rect.min) && color.a > 0.0)
    })
}

fn search_panel_rect(runtime: &Runtime) -> Rect {
    fiber_ids(runtime)
        .into_iter()
        .find_map(|id| {
            let fiber = runtime.arena().get(id).unwrap();
            let rect = fiber.layout_rect()?;
            (fiber.widget_type() == TypeId::of::<DecoratedBox>()
                && rect.size().height == SEARCH_PANEL_HEIGHT)
                .then_some(rect)
        })
        .expect("floating search card")
}

fn search_button_surfaces(runtime: &Runtime) -> Vec<(Rect, f32)> {
    let delta = runtime.pending_delta().unwrap();
    let items: Vec<_> = delta.added.iter().chain(&delta.modified).collect();
    assert!(
        !items.iter().any(|item| matches!(
            item.primitive,
            Primitive::Glass { rect, .. }
                if rect.size() == Size::new(28.0, 28.0)
        )),
        "interior search buttons must not emit nested glass or backdrop primitives"
    );
    items
        .iter()
        .filter_map(|item| match item.primitive {
            Primitive::Quad {
                rect,
                paint: Paint::Solid(color),
                corner_radii,
            } if rect.size() == Size::new(28.0, 28.0)
                && corner_radii == [crate::appearance::design_system::INPUT_RADIUS; 4]
                && color.a > 0.0 =>
            {
                Some((rect, color.a))
            }
            _ => None,
        })
        .collect()
}

mod profile_chooser;
mod quick_save;

mod palette_support;

mod palette_commands;
mod palette_input;
mod palette_layout;
mod palette_render;
mod palette_scroll;
mod popups;
mod terminal_actions;
mod theme_surfaces;

#[test]
fn disconnect_overlay_mounts_with_restart_and_exit_buttons_and_blocks_shortcuts() {
    let ui = controller(1000.0, vec![snapshot(1, true, false)], 1);
    let mut rt = mount(ui.clone(), 1000, 700);
    assert!(!ui.is_disconnected());

    ui.set_disconnected(Some("server pipe broken".to_owned()));
    assert!(ui.is_disconnected());
    rt.update(Instant::now());

    // Shortcuts should be suppressed while disconnect modal is active.
    rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Character('t'),
        Modifiers {
            ctrl: true,
            shift: true,
            ..Modifiers::default()
        },
    )));
    assert!(ui.drain_actions().is_empty());

    // Verify disconnect panel fibers mounted with Restart Server and Exit Harbor buttons.
    let has_restart = fiber_ids(&rt).into_iter().any(|id| {
        rt.arena()
            .get(id)
            .and_then(|f| f.key())
            .is_some_and(|k| k.text() == "disconnect-restart-server")
    });
    let has_exit = fiber_ids(&rt).into_iter().any(|id| {
        rt.arena()
            .get(id)
            .and_then(|f| f.key())
            .is_some_and(|k| k.text() == "disconnect-exit-harbor")
    });
    assert!(has_restart, "expected disconnect-restart-server button");
    assert!(has_exit, "expected disconnect-exit-harbor button");

    ui.set_disconnected(None);
    assert!(!ui.is_disconnected());
}

#[test]
fn disconnect_overlay_traps_tab_focus_and_blocks_background_clicks() {
    let ui = controller(1000.0, vec![snapshot(1, true, false)], 1);
    let mut rt = mount(ui.clone(), 1000, 700);
    rt.request_focus(&ui.terminal_focus());
    let terminal_fiber = rt.input().focused();

    ui.set_disconnected(Some("server pipe broken".to_owned()));
    rt.update(Instant::now());
    rt.request_focus(&ui.disconnect_focus());
    let modal_focus = rt.input().focused();
    assert!(modal_focus.is_some());

    // Clicking over the underlying tab rail / workspace must be absorbed by the modal barrier.
    for phase in [PointerPhase::Down, PointerPhase::Up] {
        rt.dispatch(UiEvent::Pointer(PointerEvent::new(
            Point::new(20.0, 20.0),
            phase,
            PointerButton::Left,
            1,
        )));
    }
    assert!(ui.drain_actions().is_empty());
    assert_eq!(rt.input().focused(), modal_focus);
    assert_ne!(modal_focus, terminal_fiber);

    // Tab traversal must stay trapped inside the modal FocusScope (only disconnect buttons).
    let mut emitted = Vec::new();
    for _ in 0..4 {
        rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
            Key::Tab,
            Modifiers::default(),
        )));
        rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_up(
            Key::Tab,
            Modifiers::default(),
        )));
        rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
            Key::Enter,
            Modifiers::default(),
        )));
        rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_up(
            Key::Enter,
            Modifiers::default(),
        )));
        rt.update(Instant::now());
        for req in ui.drain_actions() {
            emitted.push(req.command);
        }
    }
    assert_eq!(emitted.len(), 4);
    assert!(
        emitted
            .iter()
            .all(|cmd| matches!(cmd, AppCommand::ExitHarbor | AppCommand::RestartServer)),
        "Tab focus escaped disconnect modal: {emitted:?}"
    );
    assert!(emitted.contains(&AppCommand::ExitHarbor));
    assert!(emitted.contains(&AppCommand::RestartServer));
}

#[test]
#[allow(clippy::arc_with_non_send_sync)]
fn broadcast_active_tab_renders_warning_chrome_and_one_click_shutoff() {
    use harbor_app::command::{AppCommand, CommandSource, PaneCommand};
    use harbor_app::pane::layout::PaneLayout;
    use harbor_app::tab_rail::view::TabFocusPolicy;
    use harbor_app::workspace::ResolvedAppearance;
    use harbor_widget::prelude::{SplitAxis, SplitController};

    let mut snap = snapshot(1, true, false);
    snap.pane_count = 2;
    snap.broadcast_input = true;

    let b1 = bridge(1);
    let b2 = bridge(2);
    let layout = PaneLayout::Split {
        path: Vec::new(),
        axis: SplitAxis::Horizontal,
        ratio: SplitController::new(0.5),
        first: Box::new(PaneLayout::Leaf {
            binding: PaneBinding {
                workspace: TabId(1),
                pane: PaneId(1),
                session: SessionId(1),
            },
            bridge: b1.clone(),
            exit_state: None,
        }),
        second: Box::new(PaneLayout::Leaf {
            binding: PaneBinding {
                workspace: TabId(1),
                pane: PaneId(2),
                session: SessionId(2),
            },
            bridge: b2,
            exit_state: None,
        }),
    };

    let ui = WorkspaceUiController::new(vec![snap], Some(b1.clone()), 1000.0);
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![{
            let mut s = snapshot(1, true, false);
            s.pane_count = 2;
            s.broadcast_input = true;
            s
        }],
        groups: Vec::new(),
        rail_order: vec![harbor_app::tab_model::RailItem::Tab(TabId(1))],
        active_bridge: Some(b1),
        layout: Some(layout),
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 1000.0,
    });

    let mut rt = mount(ui.clone(), 1000, 700);

    let has_keyed = |rt: &Runtime, name: &str| {
        fiber_ids(rt).into_iter().any(|id| {
            rt.arena()
                .get(id)
                .and_then(|f| f.key())
                .is_some_and(|k| k.text() == name)
        })
    };
    assert!(has_keyed(&rt, "broadcast-warning-banner"));
    assert!(has_keyed(&rt, "broadcast-turn-off-button"));
    assert!(has_keyed(&rt, "tab-broadcast-indicator-1"));

    let delta = rt.pending_delta().unwrap();
    let texts: String = delta
        .added
        .iter()
        .chain(&delta.modified)
        .filter_map(|item| match &item.primitive {
            Primitive::Text { text, .. } => Some(text.as_ref()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ");
    assert!(texts.contains("Broadcast"));

    let has_backdrop_material = delta
        .added
        .iter()
        .chain(&delta.modified)
        .any(|item| matches!(item.primitive, Primitive::Glass { .. }));
    assert!(
        has_backdrop_material,
        "expected Glass primitive for glass broadcast pill"
    );

    let has_icon =
        |target: LucideIcon| {
            delta.added.iter().chain(&delta.modified).any(
                |item| matches!(item.primitive, Primitive::Icon { icon, .. } if icon == target),
            )
        };
    assert!(has_icon(LucideIcon::Radio), "expected Radio icon primitive");
    assert!(has_icon(LucideIcon::X), "expected X close icon primitive");

    let warning =
        crate::appearance::design_system::ProductTokens::resolve(ResolvedAppearance::default())
            .warning;
    let has_warning_border = delta.added.iter().chain(&delta.modified).any(|item| {
        matches!(
            item.primitive,
            Primitive::Border { paint: Paint::Solid(color), width, .. }
                if width >= 1.0
                    && (color.r - warning.r).abs() < 1e-4
                    && (color.g - warning.g).abs() < 1e-4
                    && (color.b - warning.b).abs() < 1e-4
        )
    });
    assert!(has_warning_border, "expected warning border primitives");

    let keyed_rect = |rt: &Runtime, name: &str| {
        fiber_ids(rt)
            .into_iter()
            .find_map(|id| {
                let fiber = rt.arena().get(id)?;
                if fiber.key().is_some_and(|k| k.text() == name) {
                    fiber.layout_rect()
                } else {
                    None
                }
            })
            .unwrap_or_else(|| panic!("{name} rect"))
    };
    let surface_rect = keyed_rect(&rt, "terminal-surface");
    let banner_rect = keyed_rect(&rt, "broadcast-warning-banner");
    assert!(
        banner_rect.size().height <= 40.0,
        "expected compact pill height, got {}",
        banner_rect.size().height
    );
    assert!(
        banner_rect.size().width < surface_rect.size().width * 0.5,
        "expected compact pill width, got {} vs surface {}",
        banner_rect.size().width,
        surface_rect.size().width
    );
    let expected_top_inset = crate::appearance::design_system::SPACE_3;
    assert!(
        (banner_rect.min.y - (surface_rect.min.y + expected_top_inset)).abs() <= 1.0,
        "expected top inset ~{expected_top_inset}dp, got {} vs surface top {}",
        banner_rect.min.y,
        surface_rect.min.y
    );
    let banner_center_x = (banner_rect.min.x + banner_rect.max.x) * 0.5;
    let surface_center_x = (surface_rect.min.x + surface_rect.max.x) * 0.5;
    assert!(
        (banner_center_x - surface_center_x).abs() <= 1.0,
        "expected horizontally centered pill, got {banner_center_x} vs {surface_center_x}"
    );

    let button_rect = keyed_rect(&rt, "broadcast-turn-off-button");
    let center = Point::new(
        (button_rect.min.x + button_rect.max.x) * 0.5,
        (button_rect.min.y + button_rect.max.y) * 0.5,
    );
    for phase in [PointerPhase::Down, PointerPhase::Up] {
        rt.dispatch(UiEvent::Pointer(PointerEvent::new(
            center,
            phase,
            PointerButton::Left,
            1,
        )));
    }
    rt.update(Instant::now());

    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Pane(PaneCommand::ToggleBroadcastInput)
    );
    assert_eq!(actions[0].focus, TabFocusPolicy::Terminal);
    assert_eq!(actions[0].source, CommandSource::Direct);
}

#[test]
fn pane_hover_pill_single_pane_invariant_expansion_targeted_actions_and_maximized_chrome() {
    use harbor_app::pane::layout::PaneLayout;
    use harbor_app::tab_model::RailItem;
    use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings};
    use harbor_widget::prelude::{SplitAxis, SplitController};

    let has_keyed = |rt: &Runtime, name: &str| {
        fiber_ids(rt).into_iter().any(|id| {
            rt.arena()
                .get(id)
                .and_then(|f| f.key())
                .is_some_and(|k| k.text() == name)
        })
    };
    let keyed_rect = |rt: &Runtime, name: &str| {
        fiber_ids(rt)
            .into_iter()
            .find_map(|id| {
                let fiber = rt.arena().get(id)?;
                if fiber.key().is_some_and(|k| k.text() == name) {
                    fiber.layout_rect()
                } else {
                    None
                }
            })
            .unwrap_or_else(|| panic!("{name} rect"))
    };

    // 1. Single-pane tab renders no indicator bar and no maximized status pill.
    let single_snap = snapshot(1, true, false);
    let b1 = bridge(1);
    let single_layout = PaneLayout::Leaf {
        binding: PaneBinding {
            workspace: TabId(1),
            pane: PaneId(1),
            session: SessionId(1),
        },
        bridge: b1.clone(),
        exit_state: None,
    };
    let ui = WorkspaceUiController::new(vec![single_snap.clone()], Some(b1.clone()), 1000.0);
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![single_snap],
        groups: Vec::new(),
        rail_order: vec![RailItem::Tab(TabId(1))],
        active_bridge: Some(b1.clone()),
        layout: Some(single_layout),
        live_sessions: &[SessionId(1)],
        logical_width: 1000.0,
    });
    let rt = mount(ui.clone(), 1000, 700);
    assert!(!has_keyed(&rt, "pane-indicator-bar-1"));
    assert!(!has_keyed(&rt, "pane-hover-pill-1"));
    assert!(!has_keyed(&rt, "maximized-status-pill"));
    assert!(!has_keyed(&rt, "tab-maximized-indicator-1"));

    // 2. Resolved shortcut formatting reflects default and overridden `app.maximize-pane`.
    let defaults =
        harbor_app::command::resolve_keybindings(&harbor_config::RawKeybindings::default())
            .keybindings;
    assert_eq!(
        defaults.format_first_shortcut(AppCommand::Pane(PaneCommand::Maximize)),
        Some("Ctrl+Shift+M".to_owned())
    );
    let mut raw_override = harbor_config::RawKeybindings::default();
    raw_override.entries.insert(
        "app.maximize-pane".to_owned(),
        vec![harbor_config::RawKeybinding {
            modifiers: vec!["alt".to_owned()],
            key: "z".to_owned(),
        }],
    );
    let overridden = harbor_app::command::validate_keybindings(&raw_override).unwrap();
    assert_eq!(
        overridden.format_first_shortcut(AppCommand::Pane(PaneCommand::Maximize)),
        Some("Alt+Z".to_owned())
    );

    // 3. Multi-pane unmaximized tab renders top-center indicator bars for each pane.
    let mut multi_snap = snapshot(1, true, false);
    multi_snap.pane_count = 2;
    let b2 = bridge(2);
    let binding_1 = PaneBinding {
        workspace: TabId(1),
        pane: PaneId(1),
        session: SessionId(1),
    };
    let binding_2 = PaneBinding {
        workspace: TabId(1),
        pane: PaneId(2),
        session: SessionId(2),
    };
    let multi_layout = PaneLayout::Split {
        path: Vec::new(),
        axis: SplitAxis::Horizontal,
        ratio: SplitController::new(0.5),
        first: Box::new(PaneLayout::Leaf {
            binding: binding_1,
            bridge: b1.clone(),
            exit_state: None,
        }),
        second: Box::new(PaneLayout::Leaf {
            binding: binding_2,
            bridge: b2,
            exit_state: None,
        }),
    };
    let ui = WorkspaceUiController::new(vec![multi_snap.clone()], Some(b1.clone()), 1000.0);
    ui.publish_keybindings(overridden);
    ui.publish_appearance_config(AppearanceSettings {
        mode: AppearanceMode::Dark,
        reduced_transparency: AccessibilityOverride::System,
        reduced_motion: AccessibilityOverride::Enabled,
    });
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![multi_snap.clone()],
        groups: Vec::new(),
        rail_order: vec![RailItem::Tab(TabId(1))],
        active_bridge: Some(b1.clone()),
        layout: Some(multi_layout.clone()),
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 1000.0,
    });
    let mut rt = mount(ui.clone(), 1000, 700);
    assert!(has_keyed(&rt, "pane-indicator-bar-1"));
    assert!(has_keyed(&rt, "pane-indicator-bar-2"));
    assert!(!has_keyed(&rt, "pane-maximize-button-2"));
    let rest_bar_2 = keyed_rect(&rt, "pane-indicator-bar-2");
    let rest_delta = rt.pending_delta().expect("initial delta with rest bars");
    assert!(
        rest_delta
            .added
            .iter()
            .chain(&rest_delta.modified)
            .any(|item| matches!(
                item.primitive,
                Primitive::Glass { rect, .. }
                    if rect.min.x >= rest_bar_2.min.x - 1.0
                        && rect.max.x <= rest_bar_2.max.x + 1.0
                        && rect.min.y >= rest_bar_2.min.y - 1.0
                        && rect.max.y <= rest_bar_2.max.y + 1.0
            )),
        "expected resting indicator bar to emit Primitive::Glass inside {rest_bar_2:?}"
    );

    // Hovering unfocused pane 2's region snaps immediately under reduced_motion and exposes targeted controls.
    let hover_rect = keyed_rect(&rt, "pane-hover-region-2");
    let hover_center = Point::new(
        (hover_rect.min.x + hover_rect.max.x) * 0.5,
        (hover_rect.min.y + hover_rect.max.y) * 0.5,
    );
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        hover_center,
        PointerPhase::Move,
        PointerButton::Left,
        0,
    )));
    rt.update(Instant::now());
    assert!(has_keyed(&rt, "pane-maximize-button-2"));
    assert!(has_keyed(&rt, "pane-close-button-2"));

    let pill_rect = keyed_rect(&rt, "pane-indicator-bar-2");
    let first_layout_rect = keyed_rect(&rt, "pane-layout-equalize-2");
    let max_rect = keyed_rect(&rt, "pane-maximize-button-2");
    let close_rect = keyed_rect(&rt, "pane-close-button-2");
    let pill_center_x = (pill_rect.min.x + pill_rect.max.x) * 0.5;
    let pill_center_y = (pill_rect.min.y + pill_rect.max.y) * 0.5;
    let buttons_center_x = (first_layout_rect.min.x.min(close_rect.min.x)
        + close_rect.max.x.max(max_rect.max.x))
        * 0.5;
    let max_center_y = (max_rect.min.y + max_rect.max.y) * 0.5;
    let close_center_y = (close_rect.min.y + close_rect.max.y) * 0.5;
    assert!(
        (buttons_center_x - pill_center_x).abs() <= 1.0,
        "expected expanded pill buttons horizontally centered: buttons={buttons_center_x}, pill={pill_center_x}, max={max_rect:?}, close={close_rect:?}, pill={pill_rect:?}"
    );
    assert!(
        (max_center_y - pill_center_y).abs() <= 1.0
            && (close_center_y - pill_center_y).abs() <= 1.0,
        "expected expanded pill buttons vertically centered: max_y={max_center_y}, close_y={close_center_y}, pill_y={pill_center_y}"
    );
    let max_center = Point::new(
        (max_rect.min.x + max_rect.max.x) * 0.5,
        (max_rect.min.y + max_rect.max.y) * 0.5,
    );
    for phase in [PointerPhase::Down, PointerPhase::Up] {
        rt.dispatch(UiEvent::Pointer(PointerEvent::new(
            max_center,
            phase,
            PointerButton::Left,
            1,
        )));
    }
    rt.update(Instant::now());
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Pane(PaneCommand::MaximizePane(binding_2))
    );

    let close_rect = keyed_rect(&rt, "pane-close-button-2");
    let close_center = Point::new(
        (close_rect.min.x + close_rect.max.x) * 0.5,
        (close_rect.min.y + close_rect.max.y) * 0.5,
    );
    for phase in [PointerPhase::Down, PointerPhase::Up] {
        rt.dispatch(UiEvent::Pointer(PointerEvent::new(
            close_center,
            phase,
            PointerButton::Left,
            1,
        )));
    }
    rt.update(Instant::now());
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Pane(PaneCommand::ClosePane(binding_2))
    );

    // 4. Maximized tab renders persistent status pill, tab-rail badge, and hides per-pane hover pills.
    multi_snap.maximized = true;
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![multi_snap.clone()],
        groups: Vec::new(),
        rail_order: vec![RailItem::Tab(TabId(1))],
        active_bridge: Some(b1.clone()),
        layout: Some(multi_layout.clone()),
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 1000.0,
    });
    rt.update(Instant::now());
    assert!(has_keyed(&rt, "maximized-status-pill"));
    assert!(has_keyed(&rt, "maximized-restore-button"));
    assert!(has_keyed(&rt, "tab-maximized-indicator-1"));
    assert!(!has_keyed(&rt, "pane-hover-pill-1"));
    assert!(!has_keyed(&rt, "pane-hover-pill-2"));

    let delta = rt.pending_delta().unwrap();
    let texts: String = delta
        .added
        .iter()
        .chain(&delta.modified)
        .filter_map(|item| match &item.primitive {
            Primitive::Text { text, .. } => Some(text.as_ref()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        texts.contains("Maximized (1/2)"),
        "expected Maximized (1/2) text, got {texts:?}"
    );
    assert!(
        !texts.contains("Restore"),
        "expected maximized status pill text not to contain 'Restore', got {texts:?}"
    );

    let restore_rect = keyed_rect(&rt, "maximized-restore-button");
    let restore_center = Point::new(
        (restore_rect.min.x + restore_rect.max.x) * 0.5,
        (restore_rect.min.y + restore_rect.max.y) * 0.5,
    );
    for phase in [PointerPhase::Down, PointerPhase::Up] {
        rt.dispatch(UiEvent::Pointer(PointerEvent::new(
            restore_center,
            phase,
            PointerButton::Left,
            1,
        )));
    }
    rt.update(Instant::now());
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(actions[0].command, AppCommand::Pane(PaneCommand::Maximize));

    // Compact rail also renders the maximized badge.
    assert!(ui.tabs().toggle_compact());
    rt.update(Instant::now());
    assert!(has_keyed(&rt, "tab-maximized-indicator-1"));
}

#[test]
fn pane_drag_gesture_shows_preview_cancels_on_escape_and_dispatches_swap_dock_and_merge() {
    use harbor_app::pane::drag::PaneDockSide;
    use harbor_app::pane::layout::PaneLayout;
    use harbor_app::tab_model::RailItem;
    use harbor_widget::prelude::{SplitAxis, SplitController};

    let has_keyed = |rt: &Runtime, name: &str| {
        fiber_ids(rt).into_iter().any(|id| {
            rt.arena()
                .get(id)
                .and_then(|f| f.key())
                .is_some_and(|k| k.text() == name)
        })
    };
    let keyed_rect = |rt: &Runtime, name: &str| {
        fiber_ids(rt)
            .into_iter()
            .find_map(|id| {
                let fiber = rt.arena().get(id)?;
                if fiber.key().is_some_and(|k| k.text() == name) {
                    fiber.layout_rect()
                } else {
                    None
                }
            })
            .unwrap_or_else(|| panic!("{name} rect"))
    };

    let mut tab1 = snapshot(1, true, false);
    tab1.pane_count = 2;
    let tab2 = snapshot(2, false, false);
    let b1 = bridge(1);
    let b2 = bridge(2);
    let layout = PaneLayout::Split {
        path: Vec::new(),
        axis: SplitAxis::Horizontal,
        ratio: SplitController::new(0.5),
        first: Box::new(PaneLayout::Leaf {
            binding: PaneBinding {
                workspace: TabId(1),
                pane: PaneId(1),
                session: SessionId(1),
            },
            bridge: b1.clone(),
            exit_state: None,
        }),
        second: Box::new(PaneLayout::Leaf {
            binding: PaneBinding {
                workspace: TabId(1),
                pane: PaneId(2),
                session: SessionId(2),
            },
            bridge: b2,
            exit_state: None,
        }),
    };
    let ui = WorkspaceUiController::new(vec![tab1.clone(), tab2.clone()], Some(b1.clone()), 1000.0);
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![tab1.clone(), tab2.clone()],
        groups: Vec::new(),
        rail_order: vec![RailItem::Tab(TabId(1)), RailItem::Tab(TabId(2))],
        active_bridge: Some(b1.clone()),
        layout: Some(layout.clone()),
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 1000.0,
    });
    let mut rt = mount(ui.clone(), 1000, 700);
    assert!(has_keyed(&rt, "pane-drag-handle-1"));
    assert!(has_keyed(&rt, "pane-drag-handle-2"));

    let handle_1 = keyed_rect(&rt, "pane-drag-handle-1");
    let start = Point::new(
        (handle_1.min.x + handle_1.max.x) * 0.5,
        (handle_1.min.y + handle_1.max.y) * 0.5,
    );
    let pane_2_key = format!("pane-2-{}", ui.pane_allocations.generation());
    let pane_2_rect = keyed_rect(&rt, &pane_2_key);
    let pane_2_center = Point::new(
        (pane_2_rect.min.x + pane_2_rect.max.x) * 0.5,
        (pane_2_rect.min.y + pane_2_rect.max.y) * 0.5,
    );
    let pane_2_left = Point::new(pane_2_rect.min.x + 12.0, pane_2_center.y);
    let tab_2_rect = keyed_rect(&rt, "terminal-tab-2");
    let tab_2_center = Point::new(
        (tab_2_rect.min.x + tab_2_rect.max.x) * 0.5,
        (tab_2_rect.min.y + tab_2_rect.max.y) * 0.5,
    );

    let drag_step = |rt: &mut Runtime, from: Point, to: Point| {
        rt.dispatch(UiEvent::Pointer(PointerEvent::new(
            from,
            PointerPhase::Move,
            PointerButton::Left,
            0,
        )));
        rt.update(Instant::now());
        let mid = Point::new(from.x + 8.0, from.y);
        rt.dispatch(UiEvent::Pointer(PointerEvent::new(
            from,
            PointerPhase::Down,
            PointerButton::Left,
            1,
        )));
        rt.dispatch(UiEvent::Pointer(PointerEvent::new(
            mid,
            PointerPhase::Move,
            PointerButton::Left,
            1,
        )));
        rt.dispatch(UiEvent::Pointer(PointerEvent::new(
            to,
            PointerPhase::Move,
            PointerButton::Left,
            1,
        )));
        rt.update(Instant::now());
    };

    // Drag over pane 2 center -> swap preview, then Esc cancels cleanly.
    drag_step(&mut rt, start, pane_2_center);
    assert!(ui.pane_drag().is_dragging());
    assert!(has_keyed(&rt, "pane-drop-swap-2"));

    rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Escape,
        Modifiers::default(),
    )));
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        pane_2_center,
        PointerPhase::Up,
        PointerButton::Left,
        1,
    )));
    rt.update(Instant::now());
    assert!(!ui.pane_drag().is_dragging());
    assert!(ui.drain_actions().is_empty());

    // Drag over pane 2 center and release -> SwapPanes.
    drag_step(&mut rt, start, pane_2_center);
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        pane_2_center,
        PointerPhase::Up,
        PointerButton::Left,
        1,
    )));
    rt.update(Instant::now());
    assert_eq!(
        ui.drain_actions()[0].command,
        AppCommand::Pane(PaneCommand::SwapPanes {
            source: PaneId(1),
            target: PaneId(2),
        })
    );

    // Drag over pane 2 left edge -> dock preview + DockPane.
    drag_step(&mut rt, start, pane_2_left);
    assert!(has_keyed(&rt, "pane-drop-dock-2"));
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        pane_2_left,
        PointerPhase::Up,
        PointerButton::Left,
        1,
    )));
    rt.update(Instant::now());
    assert_eq!(
        ui.drain_actions()[0].command,
        AppCommand::Pane(PaneCommand::DockPane {
            source: PaneId(1),
            target: PaneId(2),
            side: PaneDockSide::Left,
        })
    );

    // Drag onto tab 2 in tab_rail -> MergeIntoTab.
    drag_step(&mut rt, start, tab_2_center);
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        tab_2_center,
        PointerPhase::Up,
        PointerButton::Left,
        1,
    )));
    rt.update(Instant::now());
    assert_eq!(
        ui.drain_actions()[0].command,
        AppCommand::Pane(PaneCommand::MergeIntoTab {
            pane: PaneId(1),
            target_tab: TabId(2),
        })
    );

    // Maximized tab disables pane drag handles.
    tab1.maximized = true;
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![tab1, tab2],
        groups: Vec::new(),
        rail_order: vec![RailItem::Tab(TabId(1)), RailItem::Tab(TabId(2))],
        active_bridge: Some(b1),
        layout: Some(layout),
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 1000.0,
    });
    rt.update(Instant::now());
    assert!(!has_keyed(&rt, "pane-drag-handle-1"));
    assert!(!has_keyed(&rt, "pane-drag-handle-2"));
}

#[test]
fn expanded_pane_pill_drags_from_button_and_padding_in_single_move() {
    use harbor_app::pane::layout::PaneLayout;
    use harbor_app::tab_model::RailItem;
    use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings};
    use harbor_widget::prelude::{SplitAxis, SplitController};

    let has_keyed = |rt: &Runtime, name: &str| {
        fiber_ids(rt).into_iter().any(|id| {
            rt.arena()
                .get(id)
                .and_then(|f| f.key())
                .is_some_and(|k| k.text() == name)
        })
    };
    let keyed_rect = |rt: &Runtime, name: &str| {
        fiber_ids(rt)
            .into_iter()
            .find_map(|id| {
                let fiber = rt.arena().get(id)?;
                if fiber.key().is_some_and(|k| k.text() == name) {
                    fiber.layout_rect()
                } else {
                    None
                }
            })
            .unwrap_or_else(|| panic!("{name} rect"))
    };

    let mut tab1 = snapshot(1, true, false);
    tab1.pane_count = 2;
    let b1 = bridge(1);
    let b2 = bridge(2);
    let layout = PaneLayout::Split {
        path: Vec::new(),
        axis: SplitAxis::Horizontal,
        ratio: SplitController::new(0.5),
        first: Box::new(PaneLayout::Leaf {
            binding: PaneBinding {
                workspace: TabId(1),
                pane: PaneId(1),
                session: SessionId(1),
            },
            bridge: b1.clone(),
            exit_state: None,
        }),
        second: Box::new(PaneLayout::Leaf {
            binding: PaneBinding {
                workspace: TabId(1),
                pane: PaneId(2),
                session: SessionId(2),
            },
            bridge: b2,
            exit_state: None,
        }),
    };
    let ui = WorkspaceUiController::new(vec![tab1.clone()], Some(b1.clone()), 1000.0);
    ui.publish_appearance_config(AppearanceSettings {
        mode: AppearanceMode::Dark,
        reduced_transparency: AccessibilityOverride::System,
        reduced_motion: AccessibilityOverride::Enabled,
    });
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![tab1],
        groups: Vec::new(),
        rail_order: vec![RailItem::Tab(TabId(1))],
        active_bridge: Some(b1),
        layout: Some(layout),
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 1000.0,
    });
    let mut rt = mount(ui.clone(), 1000, 700);
    let pane_2_key = format!("pane-2-{}", ui.pane_allocations.generation());
    let pane_2_rect = keyed_rect(&rt, &pane_2_key);
    let pane_2_center = Point::new(
        (pane_2_rect.min.x + pane_2_rect.max.x) * 0.5,
        (pane_2_rect.min.y + pane_2_rect.max.y) * 0.5,
    );

    // 1. Hover pill until expanded, press directly on Maximize button, and jump straight to pane 2 in one Move.
    let hover_rect = keyed_rect(&rt, "pane-hover-region-1");
    let hover_center = Point::new(
        (hover_rect.min.x + hover_rect.max.x) * 0.5,
        (hover_rect.min.y + hover_rect.max.y) * 0.5,
    );
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        hover_center,
        PointerPhase::Move,
        PointerButton::Left,
        0,
    )));
    rt.update(Instant::now());
    assert!(has_keyed(&rt, "pane-maximize-button-1"));

    let max_rect = keyed_rect(&rt, "pane-maximize-button-1");
    let max_center = Point::new(
        (max_rect.min.x + max_rect.max.x) * 0.5,
        (max_rect.min.y + max_rect.max.y) * 0.5,
    );
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        max_center,
        PointerPhase::Down,
        PointerButton::Left,
        1,
    )));
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        pane_2_center,
        PointerPhase::Move,
        PointerButton::Left,
        1,
    )));
    rt.update(Instant::now());
    assert!(ui.pane_drag().is_dragging());
    assert!(has_keyed(&rt, "pane-drop-swap-2"));

    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        pane_2_center,
        PointerPhase::Up,
        PointerButton::Left,
        1,
    )));
    rt.update(Instant::now());
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Pane(PaneCommand::SwapPanes {
            source: PaneId(1),
            target: PaneId(2),
        })
    );

    // 2. Hover pill again, press on outer padding (outside buttons), and jump straight to pane 2 in one Move.
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        hover_center,
        PointerPhase::Move,
        PointerButton::Left,
        0,
    )));
    rt.update(Instant::now());
    assert!(has_keyed(&rt, "pane-maximize-button-1"));

    let pill_rect = keyed_rect(&rt, "pane-indicator-bar-1");
    let drag_handle_rect = keyed_rect(&rt, "pane-drag-handle-1");
    let padding_pt = Point::new(
        drag_handle_rect.min.x + 2.0,
        (pill_rect.min.y + pill_rect.max.y) * 0.5,
    );
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        padding_pt,
        PointerPhase::Down,
        PointerButton::Left,
        2,
    )));
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        pane_2_center,
        PointerPhase::Move,
        PointerButton::Left,
        2,
    )));
    rt.update(Instant::now());
    assert!(ui.pane_drag().is_dragging());
    assert!(has_keyed(&rt, "pane-drop-swap-2"));

    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        pane_2_center,
        PointerPhase::Up,
        PointerButton::Left,
        2,
    )));
    rt.update(Instant::now());
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Pane(PaneCommand::SwapPanes {
            source: PaneId(1),
            target: PaneId(2),
        })
    );
}

#[test]
fn pane_drag_feedback_shows_ghost_card_source_dim_and_cursors() {
    use harbor_app::pane::layout::PaneLayout;
    use harbor_app::tab_model::RailItem;
    use harbor_widget::prelude::{CursorEffect, CursorShape, SplitAxis, SplitController};

    let has_keyed = |rt: &Runtime, name: &str| {
        fiber_ids(rt).into_iter().any(|id| {
            rt.arena()
                .get(id)
                .and_then(|f| f.key())
                .is_some_and(|k| k.text() == name)
        })
    };
    let keyed_rect = |rt: &Runtime, name: &str| {
        fiber_ids(rt)
            .into_iter()
            .find_map(|id| {
                let fiber = rt.arena().get(id)?;
                if fiber.key().is_some_and(|k| k.text() == name) {
                    fiber.layout_rect()
                } else {
                    None
                }
            })
            .unwrap_or_else(|| panic!("{name} rect"))
    };
    let collect_texts = |rt: &mut Runtime| {
        let Some(delta) = rt.pending_delta() else {
            return String::new();
        };
        delta
            .added
            .iter()
            .chain(&delta.modified)
            .filter_map(|item| match &item.primitive {
                Primitive::Text { text, .. } => Some(text.as_ref()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join(" | ")
    };

    let mut tab1 = snapshot(1, true, false);
    tab1.pane_count = 2;
    let tab2 = snapshot(2, false, false);
    let mut term1 = Terminal::new_headless(8, 40);
    term1.put_str("cargo test --workspace\r\nhello harbor");
    let term1 = Arc::new(Mutex::new(term1));
    let (b1, _h1) = remote_bridge_with_terminal(1, term1);
    let b2 = bridge(2);
    let layout = PaneLayout::Split {
        path: Vec::new(),
        axis: SplitAxis::Horizontal,
        ratio: SplitController::new(0.5),
        first: Box::new(PaneLayout::Leaf {
            binding: PaneBinding {
                workspace: TabId(1),
                pane: PaneId(1),
                session: SessionId(1),
            },
            bridge: b1.clone(),
            exit_state: None,
        }),
        second: Box::new(PaneLayout::Leaf {
            binding: PaneBinding {
                workspace: TabId(1),
                pane: PaneId(2),
                session: SessionId(2),
            },
            bridge: b2,
            exit_state: None,
        }),
    };
    let ui = WorkspaceUiController::new(vec![tab1.clone(), tab2.clone()], Some(b1.clone()), 1000.0);
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![tab1, tab2],
        groups: Vec::new(),
        rail_order: vec![RailItem::Tab(TabId(1)), RailItem::Tab(TabId(2))],
        active_bridge: Some(b1),
        layout: Some(layout),
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 1000.0,
    });
    let mut rt = mount(ui.clone(), 1000, 700);
    assert!(!has_keyed(&rt, "pane-drag-ghost-card"));
    assert!(!has_keyed(&rt, "pane-drag-source-dim-1"));

    // 1. Hovering pane 1's pill shows Grab cursor.
    let hover_rect = keyed_rect(&rt, "pane-hover-region-1");
    let hover_center = Point::new(
        (hover_rect.min.x + hover_rect.max.x) * 0.5,
        (hover_rect.min.y + hover_rect.max.y) * 0.5,
    );
    let effects = rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        hover_center,
        PointerPhase::Move,
        PointerButton::Left,
        0,
    )));
    assert_eq!(effects.cursor, Some(CursorEffect::Set(CursorShape::Grab)));
    rt.update(Instant::now());

    // 2. Dragging past threshold while STILL inside source pane 1 shows dim veil, ghost card, preview text, and Grabbing cursor.
    let pane_1_key = format!("pane-1-{}", ui.pane_allocations.generation());
    let pane_1_rect = keyed_rect(&rt, &pane_1_key);
    let inside_pane_1 = Point::new(
        (pane_1_rect.min.x + pane_1_rect.max.x) * 0.5,
        pane_1_rect.min.y + 120.0,
    );
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        hover_center,
        PointerPhase::Down,
        PointerButton::Left,
        1,
    )));
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        inside_pane_1,
        PointerPhase::Move,
        PointerButton::Left,
        1,
    )));
    rt.update(Instant::now());
    assert!(ui.pane_drag().is_dragging());
    assert!(has_keyed(&rt, "pane-drag-source-dim-1"));
    assert!(has_keyed(&rt, "pane-drag-ghost-card"));
    assert!(has_keyed(&rt, "pane-drag-grabbing-cursor"));
    let card_rect_1 = keyed_rect(&rt, "pane-drag-ghost-card");
    assert!(
        (card_rect_1.min.x - (inside_pane_1.x + PANE_DRAG_GHOST_OFFSET)).abs() <= 1.0
            && (card_rect_1.min.y - (inside_pane_1.y + PANE_DRAG_GHOST_OFFSET)).abs() <= 1.0,
        "expected ghost card anchored near pointer {inside_pane_1:?}, got {card_rect_1:?}"
    );
    let texts = collect_texts(&mut rt);
    assert!(
        texts.contains("Move pane"),
        "expected 'Move pane' intent, got {texts:?}"
    );
    assert!(
        texts.contains("cargo test --workspace") && texts.contains("hello harbor"),
        "expected miniature terminal preview text, got {texts:?}"
    );

    // Moving once while overlay is mounted switches cursor to Grabbing.
    let effects = rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        Point::new(inside_pane_1.x + 2.0, inside_pane_1.y + 2.0),
        PointerPhase::Move,
        PointerButton::Left,
        1,
    )));
    assert_eq!(
        effects.cursor,
        Some(CursorEffect::Set(CursorShape::Grabbing))
    );
    rt.update(Instant::now());

    // 3. Move over pane 2 center -> card follows pointer and intent becomes "Swap panes".
    let pane_2_key = format!("pane-2-{}", ui.pane_allocations.generation());
    let pane_2_rect = keyed_rect(&rt, &pane_2_key);
    let pane_2_center = Point::new(
        (pane_2_rect.min.x + pane_2_rect.max.x) * 0.5,
        (pane_2_rect.min.y + pane_2_rect.max.y) * 0.5,
    );
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        pane_2_center,
        PointerPhase::Move,
        PointerButton::Left,
        1,
    )));
    rt.update(Instant::now());
    let card_rect_2 = keyed_rect(&rt, "pane-drag-ghost-card");
    let expected_x = (pane_2_center.x + PANE_DRAG_GHOST_OFFSET).clamp(
        PANE_DRAG_GHOST_MARGIN,
        1000.0 - PANE_DRAG_GHOST_WIDTH - PANE_DRAG_GHOST_MARGIN,
    );
    let expected_y = (pane_2_center.y + PANE_DRAG_GHOST_OFFSET).clamp(
        PANE_DRAG_GHOST_MARGIN,
        700.0 - PANE_DRAG_GHOST_HEIGHT - PANE_DRAG_GHOST_MARGIN,
    );
    assert!(
        card_rect_2.min.x > card_rect_1.min.x + 100.0
            && (card_rect_2.min.x - expected_x).abs() <= 1.0
            && (card_rect_2.min.y - expected_y).abs() <= 1.0,
        "expected ghost card to follow pointer to pane 2 (expected ({expected_x}, {expected_y})): {card_rect_1:?} -> {card_rect_2:?}"
    );
    let texts = collect_texts(&mut rt);
    assert!(
        texts.contains("Swap panes"),
        "expected 'Swap panes' intent, got {texts:?}"
    );

    // 4. Move over pane 2 left edge -> "Dock left".
    let pane_2_left = Point::new(pane_2_rect.min.x + 12.0, pane_2_center.y);
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        pane_2_left,
        PointerPhase::Move,
        PointerButton::Left,
        1,
    )));
    rt.update(Instant::now());
    let texts = collect_texts(&mut rt);
    assert!(
        texts.contains("Dock left"),
        "expected 'Dock left' intent, got {texts:?}"
    );

    // 5. Move over tab 2 in tab rail -> "Merge into Terminal 2".
    let tab_2_rect = keyed_rect(&rt, "terminal-tab-2");
    let tab_2_center = Point::new(
        (tab_2_rect.min.x + tab_2_rect.max.x) * 0.5,
        (tab_2_rect.min.y + tab_2_rect.max.y) * 0.5,
    );
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        tab_2_center,
        PointerPhase::Move,
        PointerButton::Left,
        1,
    )));
    rt.update(Instant::now());
    let texts = collect_texts(&mut rt);
    assert!(
        texts.contains("Merge into Terminal 2"),
        "expected 'Merge into Terminal 2' intent, got {texts:?}"
    );

    // 6. Viewport clamping near bottom-right corner keeps card inside bounds.
    let corner = Point::new(995.0, 695.0);
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        corner,
        PointerPhase::Move,
        PointerButton::Left,
        1,
    )));
    rt.update(Instant::now());
    let clamped = keyed_rect(&rt, "pane-drag-ghost-card");
    assert!(
        clamped.max.x <= 1000.0 && clamped.max.y <= 700.0,
        "expected ghost card clamped within viewport, got {clamped:?}"
    );

    // 7. Escape cancels drag and unmounts ghost card and source dim veil.
    rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Escape,
        Modifiers::default(),
    )));
    rt.update(Instant::now());
    assert!(!ui.pane_drag().is_dragging());
    assert!(!has_keyed(&rt, "pane-drag-ghost-card"));
    assert!(!has_keyed(&rt, "pane-drag-source-dim-1"));
}

#[test]
fn file_drop_highlight_overlay_mounts_on_single_pane_and_clears() {
    use harbor_app::pane::layout::PaneLayout;
    use harbor_app::tab_model::RailItem;

    let has_keyed = |rt: &Runtime, name: &str| {
        fiber_ids(rt).into_iter().any(|id| {
            rt.arena()
                .get(id)
                .and_then(|f| f.key())
                .is_some_and(|k| k.text() == name)
        })
    };
    let snap = snapshot(1, true, false);
    let b1 = bridge(1);
    let layout = PaneLayout::Leaf {
        binding: PaneBinding {
            workspace: TabId(1),
            pane: PaneId(1),
            session: SessionId(1),
        },
        bridge: b1.clone(),
        exit_state: None,
    };
    let ui = WorkspaceUiController::new(vec![snap.clone()], Some(b1.clone()), 1000.0);
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![snap],
        groups: Vec::new(),
        rail_order: vec![RailItem::Tab(TabId(1))],
        active_bridge: Some(b1),
        layout: Some(layout),
        live_sessions: &[SessionId(1)],
        logical_width: 1000.0,
    });
    let mut rt = mount(ui.clone(), 1000, 700);
    assert!(!has_keyed(&rt, "pane-file-drop-highlight-1"));

    assert!(ui.pane_drag().set_file_drop_pane(Some(PaneId(1))));
    rt.update(Instant::now());
    assert!(has_keyed(&rt, "pane-file-drop-highlight-1"));

    assert!(ui.pane_drag().set_file_drop_pane(None));
    rt.update(Instant::now());
    assert!(!has_keyed(&rt, "pane-file-drop-highlight-1"));
}

#[cfg(test)]
mod gpu {
    use super::*;
    use harbor_app::pane::layout::PaneLayout;
    use harbor_app::tab_model::RailItem;
    use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings};
    use harbor_widget::{
        ext::{ExternalDrawGpu, FrameTarget, Viewport},
        prelude::{SplitAxis, SplitController},
    };

    #[test]
    #[ignore = "GPU pixel acceptance; run explicitly with --ignored --nocapture"]
    #[allow(clippy::arc_with_non_send_sync)]
    fn broadcast_warning_chrome_renders_across_appearance_presets() {
        let (device, queue) = crate::test_gpu::device();
        let viewport = Viewport::new(1000, 700, 1.0);
        let format = wgpu::TextureFormat::Bgra8Unorm;

        for mode in [
            AppearanceMode::Dark,
            AppearanceMode::Light,
            AppearanceMode::HighContrast,
        ] {
            let mut snap = snapshot(1, true, false);
            snap.pane_count = 2;
            snap.broadcast_input = true;

            let b1 = bridge(1);
            let b2 = bridge(2);
            let layout = PaneLayout::Split {
                path: Vec::new(),
                axis: SplitAxis::Horizontal,
                ratio: SplitController::new(0.5),
                first: Box::new(PaneLayout::Leaf {
                    binding: PaneBinding {
                        workspace: TabId(1),
                        pane: PaneId(1),
                        session: SessionId(1),
                    },
                    bridge: b1.clone(),
                    exit_state: None,
                }),
                second: Box::new(PaneLayout::Leaf {
                    binding: PaneBinding {
                        workspace: TabId(1),
                        pane: PaneId(2),
                        session: SessionId(2),
                    },
                    bridge: b2,
                    exit_state: None,
                }),
            };

            let ui = WorkspaceUiController::new(vec![snap.clone()], Some(b1.clone()), 1000.0);
            ui.publish_appearance_config(AppearanceSettings {
                mode,
                reduced_transparency: AccessibilityOverride::Enabled,
                reduced_motion: AccessibilityOverride::Enabled,
            });
            ui.set_window_active(true);
            ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
                snapshots: vec![snap],
                groups: Vec::new(),
                rail_order: vec![RailItem::Tab(TabId(1))],
                active_bridge: Some(b1),
                layout: Some(layout),
                live_sessions: &[SessionId(1), SessionId(2)],
                logical_width: 1000.0,
            });

            let mut rt = Runtime::new();
            rt.set_viewport(viewport.clone());
            rt.init_renderer(&device, format);
            rt.set_root(tab_workspace(ui.clone(), false));
            rt.update(Instant::now());

            let banner_rect = fiber_ids(&rt)
                .into_iter()
                .find_map(|id| {
                    let f = rt.arena().get(id)?;
                    f.key()
                        .is_some_and(|k| k.text() == "broadcast-warning-banner")
                        .then(|| f.layout_rect())
                        .flatten()
                })
                .expect("broadcast-warning-banner rect");

            let target = crate::test_gpu::readback::target(
                &device,
                "broadcast warning chrome",
                1000,
                700,
                format,
            );
            let view = target.create_view(&Default::default());
            let mut encoder = device.create_command_encoder(&Default::default());
            rt.prepare_text(&queue);
            rt.encode_frame(
                ExternalDrawGpu::new(&device, &queue, format),
                &mut encoder,
                FrameTarget {
                    view: &view,
                    clear_color: wgpu::Color::BLACK,
                    copy_source: None,
                },
                viewport.clone(),
                false,
            );
            let pixels = crate::test_gpu::readback::read(
                &device,
                &queue,
                encoder,
                &target,
                crate::test_gpu::readback::Rows::Tight,
            );

            let min_x = (banner_rect.min.x.max(0.0) as u32) + 4;
            let max_x = (banner_rect.max.x as u32).min(996);
            let min_y = (banner_rect.min.y.max(0.0) as u32) + 4;
            let max_y = (banner_rect.max.y as u32).min(696);
            let pixel_at = |x: u32, y: u32| -> [u8; 4] {
                let idx = ((y * 1000 + x) * 4) as usize;
                [
                    pixels[idx],
                    pixels[idx + 1],
                    pixels[idx + 2],
                    pixels[idx + 3],
                ]
            };
            let first = pixel_at(min_x, min_y);
            let has_variance = (min_y..=max_y)
                .step_by(2)
                .any(|y| (min_x..=max_x).step_by(3).any(|x| pixel_at(x, y) != first));
            assert!(
                has_variance,
                "expected visible broadcast warning banner pixels in {mode:?}"
            );
        }
    }

    #[test]
    #[ignore = "GPU pixel acceptance; run explicitly with --ignored --nocapture"]
    #[allow(clippy::arc_with_non_send_sync)]
    fn pane_maximize_pills_and_badge_render_across_appearance_presets() {
        let (device, queue) = crate::test_gpu::device();
        let viewport = Viewport::new(1000, 700, 1.0);
        let format = wgpu::TextureFormat::Bgra8Unorm;

        for (mode, reduced_transparency) in [
            (AppearanceMode::Dark, AccessibilityOverride::Disabled),
            (AppearanceMode::Light, AccessibilityOverride::Disabled),
            (AppearanceMode::HighContrast, AccessibilityOverride::Enabled),
            (AppearanceMode::Dark, AccessibilityOverride::Enabled),
        ] {
            let mut snap = snapshot(1, true, false);
            snap.pane_count = 2;
            snap.maximized = true;
            let b1 = bridge(1);
            let b2 = bridge(2);
            let layout = PaneLayout::Split {
                path: Vec::new(),
                axis: SplitAxis::Horizontal,
                ratio: SplitController::new(0.5),
                first: Box::new(PaneLayout::Leaf {
                    binding: PaneBinding {
                        workspace: TabId(1),
                        pane: PaneId(1),
                        session: SessionId(1),
                    },
                    bridge: b1.clone(),
                    exit_state: None,
                }),
                second: Box::new(PaneLayout::Leaf {
                    binding: PaneBinding {
                        workspace: TabId(1),
                        pane: PaneId(2),
                        session: SessionId(2),
                    },
                    bridge: b2,
                    exit_state: None,
                }),
            };

            let ui = WorkspaceUiController::new(vec![snap.clone()], Some(b1.clone()), 1000.0);
            ui.publish_appearance_config(AppearanceSettings {
                mode,
                reduced_transparency,
                reduced_motion: AccessibilityOverride::Enabled,
            });
            ui.set_window_active(true);
            ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
                snapshots: vec![snap],
                groups: Vec::new(),
                rail_order: vec![RailItem::Tab(TabId(1))],
                active_bridge: Some(b1),
                layout: Some(layout),
                live_sessions: &[SessionId(1), SessionId(2)],
                logical_width: 1000.0,
            });

            let mut rt = Runtime::new();
            rt.set_viewport(viewport.clone());
            rt.init_renderer(&device, format);
            rt.set_root(tab_workspace(ui.clone(), false));
            rt.update(Instant::now());

            let pill_rect = fiber_ids(&rt)
                .into_iter()
                .find_map(|id| {
                    let f = rt.arena().get(id)?;
                    f.key()
                        .is_some_and(|k| k.text() == "maximized-status-pill")
                        .then(|| f.layout_rect())
                        .flatten()
                })
                .expect("maximized-status-pill rect");

            let target = crate::test_gpu::readback::target(
                &device,
                "maximized status pill",
                1000,
                700,
                format,
            );
            let view = target.create_view(&Default::default());
            let mut encoder = device.create_command_encoder(&Default::default());
            rt.prepare_text(&queue);
            rt.encode_frame(
                ExternalDrawGpu::new(&device, &queue, format),
                &mut encoder,
                FrameTarget {
                    view: &view,
                    clear_color: wgpu::Color::BLACK,
                    copy_source: None,
                },
                viewport.clone(),
                false,
            );
            let pixels = crate::test_gpu::readback::read(
                &device,
                &queue,
                encoder,
                &target,
                crate::test_gpu::readback::Rows::Tight,
            );

            let min_x = (pill_rect.min.x.max(0.0) as u32) + 4;
            let max_x = (pill_rect.max.x as u32).min(996);
            let min_y = (pill_rect.min.y.max(0.0) as u32) + 4;
            let max_y = (pill_rect.max.y as u32).min(696);
            let pixel_at = |x: u32, y: u32| -> [u8; 4] {
                let idx = ((y * 1000 + x) * 4) as usize;
                [
                    pixels[idx],
                    pixels[idx + 1],
                    pixels[idx + 2],
                    pixels[idx + 3],
                ]
            };
            let first = pixel_at(min_x, min_y);
            let has_variance = (min_y..=max_y)
                .step_by(2)
                .any(|y| (min_x..=max_x).step_by(3).any(|x| pixel_at(x, y) != first));
            assert!(
                has_variance,
                "expected visible maximized status pill pixels in {mode:?} / reduced_transparency={reduced_transparency:?}"
            );
        }
    }
}

#[test]
fn expanded_pane_pill_quick_layout_buttons_adapt_to_pane_count_width_and_accessibility() {
    use harbor_app::command::PaneLayoutPreset;
    use harbor_app::pane::layout::PaneLayout;
    use harbor_app::tab_model::RailItem;
    use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings};
    use harbor_widget::prelude::{SplitAxis, SplitController};

    let has_keyed = |rt: &Runtime, name: &str| {
        fiber_ids(rt).into_iter().any(|id| {
            rt.arena()
                .get(id)
                .and_then(|f| f.key())
                .is_some_and(|k| k.text() == name)
        })
    };
    let keyed_rect = |rt: &Runtime, name: &str| {
        fiber_ids(rt)
            .into_iter()
            .find_map(|id| {
                let fiber = rt.arena().get(id)?;
                if fiber.key().is_some_and(|k| k.text() == name) {
                    fiber.layout_rect()
                } else {
                    None
                }
            })
            .unwrap_or_else(|| panic!("{name} rect"))
    };
    let build_tree = |count: usize| -> (PaneLayout, Vec<SessionId>, TerminalWidgetBridge) {
        let mut sessions = Vec::new();
        let mut first_bridge = None;
        let mut make_leaf = |idx: usize| {
            let b = bridge(idx as u64);
            if first_bridge.is_none() {
                first_bridge = Some(b.clone());
            }
            sessions.push(SessionId(idx as u64));
            PaneLayout::Leaf {
                binding: PaneBinding {
                    workspace: TabId(1),
                    pane: PaneId(idx as u64),
                    session: SessionId(idx as u64),
                },
                bridge: b,
                exit_state: None,
            }
        };
        let mut node = make_leaf(count);
        for idx in (1..count).rev() {
            node = PaneLayout::Split {
                path: Vec::new(),
                axis: SplitAxis::Horizontal,
                ratio: SplitController::new(1.0 / (count - idx + 1) as f32),
                first: Box::new(make_leaf(idx)),
                second: Box::new(node),
            };
        }
        (node, sessions, first_bridge.unwrap())
    };
    let hover_pane_1 = |rt: &mut Runtime| {
        let hover_rect = keyed_rect(rt, "pane-hover-region-1");
        let center = Point::new(
            (hover_rect.min.x + hover_rect.max.x) * 0.5,
            (hover_rect.min.y + hover_rect.max.y) * 0.5,
        );
        rt.dispatch(UiEvent::Pointer(PointerEvent::new(
            center,
            PointerPhase::Move,
            PointerButton::Left,
            0,
        )));
        rt.update(Instant::now());
    };

    for (count, expected, omitted) in [
        (
            2,
            &["equalize", "columns", "rows"][..],
            &["grid", "main-stack"][..],
        ),
        (
            3,
            &["equalize", "columns", "rows", "main-stack"][..],
            &["grid"][..],
        ),
        (
            4,
            &["equalize", "columns", "rows", "grid", "main-stack"][..],
            &[][..],
        ),
        (
            7,
            &[][..],
            &["equalize", "columns", "rows", "grid", "main-stack"][..],
        ),
    ] {
        let (layout, sessions, b1) = build_tree(count);
        let mut tab1 = snapshot(1, true, false);
        tab1.pane_count = count;
        let ui = WorkspaceUiController::new(vec![tab1.clone()], Some(b1.clone()), 1800.0);
        ui.publish_appearance_config(AppearanceSettings {
            mode: AppearanceMode::HighContrast,
            reduced_transparency: AccessibilityOverride::Enabled,
            reduced_motion: AccessibilityOverride::Enabled,
        });
        ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
            snapshots: vec![tab1],
            groups: Vec::new(),
            rail_order: vec![RailItem::Tab(TabId(1))],
            active_bridge: Some(b1),
            layout: Some(layout),
            live_sessions: &sessions,
            logical_width: 1800.0,
        });
        let mut rt = mount(ui.clone(), 1800, 700);
        hover_pane_1(&mut rt);
        assert!(has_keyed(&rt, "pane-maximize-button-1"));
        assert!(has_keyed(&rt, "pane-close-button-1"));
        for slug in expected {
            assert!(
                has_keyed(&rt, &format!("pane-layout-{slug}-1")),
                "count={count} expected pane-layout-{slug}-1"
            );
        }
        for slug in omitted {
            assert!(
                !has_keyed(&rt, &format!("pane-layout-{slug}-1")),
                "count={count} did not expect pane-layout-{slug}-1"
            );
        }
        assert_eq!(
            has_keyed(&rt, "pane-pill-divider-1"),
            !expected.is_empty(),
            "count={count} divider presence"
        );
    }

    // Clicking Main + Stack inside pane 2's pill dispatches anchor: Some(PaneId(2)).
    let (layout4, sessions4, b1) = build_tree(4);
    let mut tab4 = snapshot(1, true, false);
    tab4.pane_count = 4;
    let ui = WorkspaceUiController::new(vec![tab4.clone()], Some(b1.clone()), 1600.0);
    ui.publish_appearance_config(AppearanceSettings {
        mode: AppearanceMode::Dark,
        reduced_transparency: AccessibilityOverride::System,
        reduced_motion: AccessibilityOverride::Enabled,
    });
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![tab4],
        groups: Vec::new(),
        rail_order: vec![RailItem::Tab(TabId(1))],
        active_bridge: Some(b1),
        layout: Some(layout4),
        live_sessions: &sessions4,
        logical_width: 1600.0,
    });
    let mut rt = mount(ui.clone(), 1600, 700);
    let hover2 = keyed_rect(&rt, "pane-hover-region-2");
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        Point::new(
            (hover2.min.x + hover2.max.x) * 0.5,
            (hover2.min.y + hover2.max.y) * 0.5,
        ),
        PointerPhase::Move,
        PointerButton::Left,
        0,
    )));
    rt.update(Instant::now());
    let ms_rect = keyed_rect(&rt, "pane-layout-main-stack-2");
    let ms_center = Point::new(
        (ms_rect.min.x + ms_rect.max.x) * 0.5,
        (ms_rect.min.y + ms_rect.max.y) * 0.5,
    );
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        ms_center,
        PointerPhase::Down,
        PointerButton::Left,
        1,
    )));
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        ms_center,
        PointerPhase::Up,
        PointerButton::Left,
        1,
    )));
    rt.update(Instant::now());
    let actions = ui.drain_actions();
    assert_eq!(actions.len(), 1);
    assert_eq!(
        actions[0].command,
        AppCommand::Pane(PaneCommand::ApplyLayoutPreset {
            preset: PaneLayoutPreset::MainStack,
            anchor: Some(PaneId(2)),
        })
    );

    // Narrow pane hides layout buttons and divider while keeping Maximize & Close clickable.
    let (layout_narrow, sessions_narrow, b1_narrow) = build_tree(4);
    let mut tab_narrow = snapshot(1, true, false);
    tab_narrow.pane_count = 4;
    let ui_narrow =
        WorkspaceUiController::new(vec![tab_narrow.clone()], Some(b1_narrow.clone()), 500.0);
    ui_narrow.publish_appearance_config(AppearanceSettings {
        mode: AppearanceMode::HighContrast,
        reduced_transparency: AccessibilityOverride::Enabled,
        reduced_motion: AccessibilityOverride::Enabled,
    });
    ui_narrow.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![tab_narrow],
        groups: Vec::new(),
        rail_order: vec![RailItem::Tab(TabId(1))],
        active_bridge: Some(b1_narrow),
        layout: Some(layout_narrow),
        live_sessions: &sessions_narrow,
        logical_width: 500.0,
    });
    let mut rt_narrow = mount(ui_narrow.clone(), 500, 700);
    rt_narrow.update(Instant::now());
    hover_pane_1(&mut rt_narrow);
    assert!(has_keyed(&rt_narrow, "pane-maximize-button-1"));
    assert!(has_keyed(&rt_narrow, "pane-close-button-1"));
    assert!(!has_keyed(&rt_narrow, "pane-pill-divider-1"));
    assert!(!has_keyed(&rt_narrow, "pane-layout-equalize-1"));
}

#[test]
fn pane_hover_pill_emits_single_outer_glass_and_snaps_with_zero_polls_under_reduced_motion() {
    use harbor_app::pane::layout::PaneLayout;
    use harbor_app::tab_model::RailItem;
    use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings};
    use harbor_widget::prelude::{SplitAxis, SplitController};

    let b1 = bridge(1);
    let b2 = bridge(2);
    let layout = PaneLayout::Split {
        path: Vec::new(),
        axis: SplitAxis::Horizontal,
        ratio: SplitController::new(0.5),
        first: Box::new(PaneLayout::Leaf {
            binding: PaneBinding {
                workspace: TabId(1),
                pane: PaneId(1),
                session: SessionId(1),
            },
            bridge: b1.clone(),
            exit_state: None,
        }),
        second: Box::new(PaneLayout::Leaf {
            binding: PaneBinding {
                workspace: TabId(1),
                pane: PaneId(2),
                session: SessionId(2),
            },
            bridge: b2,
            exit_state: None,
        }),
    };
    let mut tab1 = snapshot(1, true, false);
    tab1.pane_count = 2;
    let ui = WorkspaceUiController::new(vec![tab1.clone()], Some(b1.clone()), 1200.0);
    ui.publish_appearance_config(AppearanceSettings {
        mode: AppearanceMode::Dark,
        reduced_transparency: AccessibilityOverride::Disabled,
        reduced_motion: AccessibilityOverride::Enabled,
    });
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![tab1],
        groups: Vec::new(),
        rail_order: vec![RailItem::Tab(TabId(1))],
        active_bridge: Some(b1),
        layout: Some(layout),
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 1200.0,
    });

    let mut rt = mount(ui, 1200, 700);
    let hover_rect = fiber_ids(&rt)
        .into_iter()
        .find_map(|id| {
            let fiber = rt.arena().get(id)?;
            fiber
                .key()
                .is_some_and(|k| k.text() == "pane-hover-region-1")
                .then(|| fiber.layout_rect())
                .flatten()
        })
        .expect("pane hover region 1");
    let center = Point::new(
        (hover_rect.min.x + hover_rect.max.x) * 0.5,
        (hover_rect.min.y + hover_rect.max.y) * 0.5,
    );
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        center,
        PointerPhase::Move,
        PointerButton::Left,
        0,
    )));
    let effect = rt.update(Instant::now());
    assert_ne!(
        effect.control_flow,
        Some(harbor_widget::effects::ControlFlowEffect::Poll),
        "reduced_motion must snap PaneHoverPill expansion immediately with 0 Poll frames"
    );

    let pill_rect = fiber_ids(&rt)
        .into_iter()
        .find_map(|id| {
            let fiber = rt.arena().get(id)?;
            fiber
                .key()
                .is_some_and(|k| k.text() == "pane-indicator-bar-1")
                .then(|| fiber.layout_rect())
                .flatten()
        })
        .expect("expanded pane-indicator-bar-1");
    let delta = rt.pending_delta().expect("expanded pane pill delta");
    let items: Vec<_> = delta.added.iter().chain(&delta.modified).collect();
    let glass_items: Vec<_> = items
        .iter()
        .filter(|item| {
            matches!(
                item.primitive,
                Primitive::Glass { rect, corner_radii, .. }
                    if rect == pill_rect && corner_radii == [14.0; 4]
            )
        })
        .collect();
    assert_eq!(
        glass_items.len(),
        1,
        "expanded PaneHoverPill must emit exactly 1 outer 14dp Liquid Glass surface"
    );
    assert!(
        !items.iter().any(|item| matches!(
            item.primitive,
            Primitive::Glass { rect, .. } if pill_rect.contains(rect.min) && rect != pill_rect
        )),
        "expanded PaneHoverPill buttons must not emit nested backdrop glass"
    );

    let follow_up = rt.update(Instant::now());
    assert!(
        !follow_up.request_redraw
            && follow_up.control_flow != Some(harbor_widget::effects::ControlFlowEffect::Poll),
        "snapped PaneHoverPill must require zero follow-up animation frames"
    );
}

#[test]
fn pane_pills_adapt_translucent_contrast_to_terminal_background_luminance() {
    use harbor_app::pane::layout::PaneLayout;
    use harbor_app::tab_model::RailItem;
    use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings, Palette, Rgba};
    use harbor_widget::prelude::{GlassVariant, SplitAxis, SplitController};

    let keyed_rect = |rt: &Runtime, name: &str| {
        fiber_ids(rt)
            .into_iter()
            .find_map(|id| {
                let fiber = rt.arena().get(id)?;
                if fiber.key().is_some_and(|k| k.text() == name) {
                    fiber.layout_rect()
                } else {
                    None
                }
            })
            .unwrap_or_else(|| panic!("expected keyed fiber {name}"))
    };
    let glass_in_rect = |rt: &Runtime, rect: Rect| -> Vec<(GlassVariant, bool, Rect)> {
        let delta = rt.pending_delta().expect("pending delta");
        delta
            .added
            .iter()
            .chain(&delta.modified)
            .filter_map(|item| match item.primitive {
                Primitive::Glass {
                    spec,
                    rect: glass_rect,
                    ..
                } if glass_rect.min.x >= rect.min.x - 1.0
                    && glass_rect.max.x <= rect.max.x + 1.0
                    && glass_rect.min.y >= rect.min.y - 1.0
                    && glass_rect.max.y <= rect.max.y + 1.0 =>
                {
                    Some((spec.variant(), spec.is_dark(), glass_rect))
                }
                _ => None,
            })
            .collect()
    };
    let icon_color_in_rect = |rt: &Runtime, rect: Rect, target: LucideIcon| -> Color {
        let delta = rt.pending_delta().expect("pending delta");
        delta
            .added
            .iter()
            .chain(&delta.modified)
            .find_map(|item| match item.primitive {
                Primitive::Icon {
                    icon,
                    rect: icon_rect,
                    color,
                } if icon == target && rect.contains(icon_rect.min) => Some(color),
                _ => None,
            })
            .unwrap_or_else(|| panic!("expected icon {target:?} inside {rect:?}"))
    };
    let text_color_in_rect = |rt: &Runtime, rect: Rect, target: &str| -> Color {
        let delta = rt.pending_delta().expect("pending delta");
        delta
            .added
            .iter()
            .chain(&delta.modified)
            .find_map(|item| match &item.primitive {
                Primitive::Text {
                    text,
                    origin,
                    color,
                    ..
                } if text.as_ref() == target && rect.contains(*origin) => Some(*color),
                _ => None,
            })
            .unwrap_or_else(|| panic!("expected text {target:?} inside {rect:?}"))
    };

    let dark_terminal = Palette {
        background: Rgba::from_rgb8(0x1e, 0x1e, 0x2e),
        ..Palette::default()
    };
    let light_terminal = Palette {
        background: Rgba::from_rgb8(0xef, 0xf1, 0xf5),
        ..Palette::default()
    };

    let make_split_ui = |mode: AppearanceMode, terminal_bg: Palette| {
        let b1 = bridge(1);
        let b2 = bridge(2);
        let layout = PaneLayout::Split {
            path: Vec::new(),
            axis: SplitAxis::Horizontal,
            ratio: SplitController::new(0.5),
            first: Box::new(PaneLayout::Leaf {
                binding: PaneBinding {
                    workspace: TabId(1),
                    pane: PaneId(1),
                    session: SessionId(1),
                },
                bridge: b1.clone(),
                exit_state: None,
            }),
            second: Box::new(PaneLayout::Leaf {
                binding: PaneBinding {
                    workspace: TabId(1),
                    pane: PaneId(2),
                    session: SessionId(2),
                },
                bridge: b2,
                exit_state: None,
            }),
        };
        let mut tab1 = snapshot(1, true, false);
        tab1.pane_count = 2;
        let ui = WorkspaceUiController::new(vec![tab1.clone()], Some(b1.clone()), 1200.0);
        ui.publish_appearance_config(AppearanceSettings {
            mode,
            reduced_transparency: AccessibilityOverride::Disabled,
            reduced_motion: AccessibilityOverride::Enabled,
        });
        ui.publish_terminal_palette(terminal_bg);
        ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
            snapshots: vec![tab1],
            groups: Vec::new(),
            rail_order: vec![RailItem::Tab(TabId(1))],
            active_bridge: Some(b1),
            layout: Some(layout.clone()),
            live_sessions: &[SessionId(1), SessionId(2)],
            logical_width: 1200.0,
        });
        (ui, layout)
    };

    // 1. Light app + dark terminal:
    //    PaneHoverPill (resting & expanded), maximized_status_pill, and broadcast_warning_banner
    //    invert to Dark glass with light ink, and flip live when terminal palette turns light.
    let (ui, layout) = make_split_ui(AppearanceMode::Light, dark_terminal);
    let mut rt = mount(ui.clone(), 1200, 700);
    let rest_rect = keyed_rect(&rt, "pane-indicator-bar-1");
    let rest_glass = glass_in_rect(&rt, rest_rect);
    assert_eq!(
        rest_glass
            .iter()
            .map(|(v, d, _)| (*v, *d))
            .collect::<Vec<_>>(),
        vec![(GlassVariant::Clear, true)],
        "resting PaneHoverPill over dark terminal in Light app must invert to Dark Clear glass"
    );

    let hover_rect = keyed_rect(&rt, "pane-hover-region-1");
    let hover_center = Point::new(
        (hover_rect.min.x + hover_rect.max.x) * 0.5,
        (hover_rect.min.y + hover_rect.max.y) * 0.5,
    );
    move_pointer(&mut rt, hover_center);

    let pill_rect = keyed_rect(&rt, "pane-indicator-bar-1");
    let expanded_glass = glass_in_rect(&rt, pill_rect);
    assert_eq!(
        expanded_glass
            .iter()
            .map(|(v, d, _)| (*v, *d))
            .collect::<Vec<_>>(),
        vec![(GlassVariant::Regular, true)],
        "expanded PaneHoverPill over dark terminal must invert to Dark Regular glass with 0 nested glass"
    );
    let close_icon_dark = icon_color_in_rect(&rt, pill_rect, LucideIcon::X);
    assert!(
        close_icon_dark.r > 0.85,
        "adapted Dark PaneHoverPill icon must use light ink, got {close_icon_dark:?}"
    );

    ui.publish_terminal_palette(light_terminal);
    rt.update(Instant::now());
    let pill_rect_light = keyed_rect(&rt, "pane-indicator-bar-1");
    assert_eq!(
        glass_in_rect(&rt, pill_rect_light)
            .iter()
            .map(|(v, d, _)| (*v, *d))
            .collect::<Vec<_>>(),
        vec![(GlassVariant::Regular, false)],
        "live palette change to light terminal must flip expanded PaneHoverPill to Light Regular glass"
    );
    let close_icon_light = icon_color_in_rect(&rt, pill_rect_light, LucideIcon::X);
    assert!(
        close_icon_light.r < 0.2,
        "flipped Light PaneHoverPill icon must use dark ink, got {close_icon_light:?}"
    );

    // Maximized status pill
    let mut max_snap = snapshot(1, true, false);
    max_snap.pane_count = 2;
    max_snap.maximized = true;
    ui.publish_terminal_palette(dark_terminal);
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![max_snap],
        groups: Vec::new(),
        rail_order: vec![RailItem::Tab(TabId(1))],
        active_bridge: Some(bridge(1)),
        layout: Some(layout.clone()),
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 1200.0,
    });
    rt.update(Instant::now());

    let max_pill_rect = keyed_rect(&rt, "maximized-status-pill");
    assert_eq!(
        glass_in_rect(&rt, max_pill_rect)
            .iter()
            .map(|(v, d, _)| (*v, *d))
            .collect::<Vec<_>>(),
        vec![(GlassVariant::Regular, true)],
        "maximized-status-pill over dark terminal in Light app must invert to Dark Regular glass"
    );
    let max_text_dark = text_color_in_rect(&rt, max_pill_rect, "Maximized (1/2)");
    assert!(
        max_text_dark.r > 0.9,
        "adapted Dark maximized-status-pill label must use light ink, got {max_text_dark:?}"
    );

    ui.publish_terminal_palette(light_terminal);
    rt.update(Instant::now());
    let max_pill_rect_light = keyed_rect(&rt, "maximized-status-pill");
    assert_eq!(
        glass_in_rect(&rt, max_pill_rect_light)
            .iter()
            .map(|(v, d, _)| (*v, *d))
            .collect::<Vec<_>>(),
        vec![(GlassVariant::Regular, false)],
        "live palette change to light terminal must flip maximized-status-pill to Light Regular glass"
    );
    let max_text_light = text_color_in_rect(&rt, max_pill_rect_light, "Maximized (1/2)");
    assert!(
        max_text_light.r < 0.2,
        "flipped Light maximized-status-pill label must use dark ink, got {max_text_light:?}"
    );

    // Broadcast warning banner
    let mut bc_snap = snapshot(1, true, false);
    bc_snap.pane_count = 2;
    bc_snap.broadcast_input = true;
    ui.publish_terminal_palette(dark_terminal);
    ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![bc_snap],
        groups: Vec::new(),
        rail_order: vec![RailItem::Tab(TabId(1))],
        active_bridge: Some(bridge(1)),
        layout: Some(layout),
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 1200.0,
    });
    rt.update(Instant::now());

    let bc_rect = keyed_rect(&rt, "broadcast-warning-banner");
    assert_eq!(
        glass_in_rect(&rt, bc_rect)
            .iter()
            .map(|(v, d, _)| (*v, *d))
            .collect::<Vec<_>>(),
        vec![(GlassVariant::Regular, true)],
        "broadcast-warning-banner over dark terminal in Light app must invert to Dark Regular glass"
    );
    let bc_text_dark = text_color_in_rect(&rt, bc_rect, "Broadcast");
    assert!(
        bc_text_dark.r > 0.9,
        "adapted Dark broadcast-warning-banner label must use light ink, got {bc_text_dark:?}"
    );

    ui.publish_terminal_palette(light_terminal);
    rt.update(Instant::now());
    let bc_rect_light = keyed_rect(&rt, "broadcast-warning-banner");
    assert_eq!(
        glass_in_rect(&rt, bc_rect_light)
            .iter()
            .map(|(v, d, _)| (*v, *d))
            .collect::<Vec<_>>(),
        vec![(GlassVariant::Regular, false)],
        "live palette change to light terminal must flip broadcast-warning-banner to Light Regular glass"
    );
    let bc_text_light = text_color_in_rect(&rt, bc_rect_light, "Broadcast");
    assert!(
        bc_text_light.r < 0.2,
        "flipped Light broadcast-warning-banner label must use dark ink, got {bc_text_light:?}"
    );

    // 2. Dark app + light terminal:
    //    PaneHoverPill (resting & expanded), maximized_status_pill, and broadcast_warning_banner
    //    invert to Light glass with dark ink.
    let (ui_dark, layout_dark) = make_split_ui(AppearanceMode::Dark, light_terminal);
    let mut rt_dark = mount(ui_dark.clone(), 1200, 700);
    let rest_rect_dark = keyed_rect(&rt_dark, "pane-indicator-bar-1");
    assert_eq!(
        glass_in_rect(&rt_dark, rest_rect_dark)
            .iter()
            .map(|(v, d, _)| (*v, *d))
            .collect::<Vec<_>>(),
        vec![(GlassVariant::Clear, false)],
        "resting PaneHoverPill over light terminal in Dark app must invert to Light Clear glass"
    );

    let hover_rect_dark = keyed_rect(&rt_dark, "pane-hover-region-1");
    move_pointer(
        &mut rt_dark,
        Point::new(
            (hover_rect_dark.min.x + hover_rect_dark.max.x) * 0.5,
            (hover_rect_dark.min.y + hover_rect_dark.max.y) * 0.5,
        ),
    );
    let pill_rect_dark = keyed_rect(&rt_dark, "pane-indicator-bar-1");
    assert_eq!(
        glass_in_rect(&rt_dark, pill_rect_dark)
            .iter()
            .map(|(v, d, _)| (*v, *d))
            .collect::<Vec<_>>(),
        vec![(GlassVariant::Regular, false)],
        "expanded PaneHoverPill over light terminal in Dark app must invert to Light Regular glass"
    );
    let close_icon_over_light = icon_color_in_rect(&rt_dark, pill_rect_dark, LucideIcon::X);
    assert!(
        close_icon_over_light.r < 0.2,
        "adapted Light PaneHoverPill icon must use dark ink, got {close_icon_over_light:?}"
    );

    let mut max_snap_dark = snapshot(1, true, false);
    max_snap_dark.pane_count = 2;
    max_snap_dark.maximized = true;
    ui_dark.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![max_snap_dark],
        groups: Vec::new(),
        rail_order: vec![RailItem::Tab(TabId(1))],
        active_bridge: Some(bridge(1)),
        layout: Some(layout_dark.clone()),
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 1200.0,
    });
    rt_dark.update(Instant::now());
    let max_rect_over_light = keyed_rect(&rt_dark, "maximized-status-pill");
    assert_eq!(
        glass_in_rect(&rt_dark, max_rect_over_light)
            .iter()
            .map(|(v, d, _)| (*v, *d))
            .collect::<Vec<_>>(),
        vec![(GlassVariant::Regular, false)]
    );
    assert!(text_color_in_rect(&rt_dark, max_rect_over_light, "Maximized (1/2)").r < 0.2);

    let mut bc_snap_dark = snapshot(1, true, false);
    bc_snap_dark.pane_count = 2;
    bc_snap_dark.broadcast_input = true;
    ui_dark.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
        snapshots: vec![bc_snap_dark],
        groups: Vec::new(),
        rail_order: vec![RailItem::Tab(TabId(1))],
        active_bridge: Some(bridge(1)),
        layout: Some(layout_dark),
        live_sessions: &[SessionId(1), SessionId(2)],
        logical_width: 1200.0,
    });
    rt_dark.update(Instant::now());
    let bc_rect_over_light = keyed_rect(&rt_dark, "broadcast-warning-banner");
    assert_eq!(
        glass_in_rect(&rt_dark, bc_rect_over_light)
            .iter()
            .map(|(v, d, _)| (*v, *d))
            .collect::<Vec<_>>(),
        vec![(GlassVariant::Regular, false)]
    );
    assert!(text_color_in_rect(&rt_dark, bc_rect_over_light, "Broadcast").r < 0.2);
}

#[test]
fn pane_pills_keep_preset_unchanged_in_opaque_and_high_contrast_modes() {
    use harbor_app::pane::layout::PaneLayout;
    use harbor_app::tab_model::RailItem;
    use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings, Palette, Rgba};
    use harbor_widget::prelude::{SplitAxis, SplitController};

    let keyed_rect = |rt: &Runtime, name: &str| {
        fiber_ids(rt)
            .into_iter()
            .find_map(|id| {
                let fiber = rt.arena().get(id)?;
                if fiber.key().is_some_and(|k| k.text() == name) {
                    fiber.layout_rect()
                } else {
                    None
                }
            })
            .unwrap_or_else(|| panic!("expected keyed fiber {name}"))
    };
    let assert_no_glass_in_rect = |rt: &Runtime, rect: Rect, label: &str| {
        let delta = rt.pending_delta().expect("pending delta");
        assert!(
            !delta
                .added
                .iter()
                .chain(&delta.modified)
                .any(|item| matches!(
                    item.primitive,
                    Primitive::Glass { rect: g, .. }
                        if g.min.x >= rect.min.x - 1.0
                            && g.max.x <= rect.max.x + 1.0
                            && g.min.y >= rect.min.y - 1.0
                            && g.max.y <= rect.max.y + 1.0
                )),
            "{label} must emit 0 Glass primitives in opaque/high-contrast mode"
        );
    };

    let dark_terminal = Palette {
        background: Rgba::from_rgb8(0x1e, 0x1e, 0x2e),
        ..Palette::default()
    };

    for (mode, reduced_transparency, software_renderer, expect_light_ink) in [
        (
            AppearanceMode::Light,
            AccessibilityOverride::Enabled,
            false,
            false,
        ),
        (
            AppearanceMode::Light,
            AccessibilityOverride::Disabled,
            true,
            false,
        ),
        (
            AppearanceMode::HighContrast,
            AccessibilityOverride::System,
            false,
            true,
        ),
    ] {
        let settings = AppearanceSettings {
            mode,
            reduced_transparency,
            reduced_motion: AccessibilityOverride::Enabled,
        };
        let b1 = bridge(1);
        let b2 = bridge(2);
        let layout = PaneLayout::Split {
            path: Vec::new(),
            axis: SplitAxis::Horizontal,
            ratio: SplitController::new(0.5),
            first: Box::new(PaneLayout::Leaf {
                binding: PaneBinding {
                    workspace: TabId(1),
                    pane: PaneId(1),
                    session: SessionId(1),
                },
                bridge: b1.clone(),
                exit_state: None,
            }),
            second: Box::new(PaneLayout::Leaf {
                binding: PaneBinding {
                    workspace: TabId(1),
                    pane: PaneId(2),
                    session: SessionId(2),
                },
                bridge: b2,
                exit_state: None,
            }),
        };

        let mut tab1 = snapshot(1, true, false);
        tab1.pane_count = 2;
        let ui = WorkspaceUiController::new(vec![tab1.clone()], Some(b1.clone()), 1200.0);
        ui.publish_appearance_config(settings);
        ui.set_software_renderer(software_renderer);
        ui.publish_terminal_palette(dark_terminal);
        ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
            snapshots: vec![tab1],
            groups: Vec::new(),
            rail_order: vec![RailItem::Tab(TabId(1))],
            active_bridge: Some(b1.clone()),
            layout: Some(layout.clone()),
            live_sessions: &[SessionId(1), SessionId(2)],
            logical_width: 1200.0,
        });
        let mut rt = mount(ui.clone(), 1200, 700);
        let hover_rect = keyed_rect(&rt, "pane-hover-region-1");
        move_pointer(
            &mut rt,
            Point::new(
                (hover_rect.min.x + hover_rect.max.x) * 0.5,
                (hover_rect.min.y + hover_rect.max.y) * 0.5,
            ),
        );
        let pill_rect = keyed_rect(&rt, "pane-indicator-bar-1");
        assert_no_glass_in_rect(&rt, pill_rect, "PaneHoverPill");
        let delta_pill = rt.pending_delta().unwrap();
        let pill_icon_color = delta_pill
            .added
            .iter()
            .chain(&delta_pill.modified)
            .find_map(|item| match item.primitive {
                Primitive::Icon {
                    icon: LucideIcon::X,
                    rect,
                    color,
                } if pill_rect.contains(rect.min) => Some(color),
                _ => None,
            })
            .expect("opaque PaneHoverPill close icon");
        if expect_light_ink {
            assert!(pill_icon_color.r > 0.9);
        } else {
            assert!(pill_icon_color.r < 0.2);
        }

        // Maximized status pill
        let mut max_snap = snapshot(1, true, false);
        max_snap.pane_count = 2;
        max_snap.maximized = true;
        ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
            snapshots: vec![max_snap],
            groups: Vec::new(),
            rail_order: vec![RailItem::Tab(TabId(1))],
            active_bridge: Some(b1.clone()),
            layout: Some(layout.clone()),
            live_sessions: &[SessionId(1), SessionId(2)],
            logical_width: 1200.0,
        });
        rt.update(Instant::now());
        let max_rect = keyed_rect(&rt, "maximized-status-pill");
        assert_no_glass_in_rect(&rt, max_rect, "maximized-status-pill");
        let delta_max = rt.pending_delta().unwrap();
        let max_text_color = delta_max
            .added
            .iter()
            .chain(&delta_max.modified)
            .find_map(|item| match &item.primitive {
                Primitive::Text {
                    text,
                    origin,
                    color,
                    ..
                } if text.as_ref() == "Maximized (1/2)" && max_rect.contains(*origin) => {
                    Some(*color)
                }
                _ => None,
            })
            .expect("opaque maximized-status-pill text");
        if expect_light_ink {
            assert!(max_text_color.r > 0.9);
        } else {
            assert!(max_text_color.r < 0.2);
        }

        // Broadcast warning banner
        let mut bc_snap = snapshot(1, true, false);
        bc_snap.pane_count = 2;
        bc_snap.broadcast_input = true;
        ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
            snapshots: vec![bc_snap],
            groups: Vec::new(),
            rail_order: vec![RailItem::Tab(TabId(1))],
            active_bridge: Some(b1),
            layout: Some(layout),
            live_sessions: &[SessionId(1), SessionId(2)],
            logical_width: 1200.0,
        });
        rt.update(Instant::now());
        let bc_rect = keyed_rect(&rt, "broadcast-warning-banner");
        assert_no_glass_in_rect(&rt, bc_rect, "broadcast-warning-banner");
        let delta_bc = rt.pending_delta().unwrap();
        let bc_text_color = delta_bc
            .added
            .iter()
            .chain(&delta_bc.modified)
            .find_map(|item| match &item.primitive {
                Primitive::Text {
                    text,
                    origin,
                    color,
                    ..
                } if text.as_ref() == "Broadcast" && bc_rect.contains(*origin) => Some(*color),
                _ => None,
            })
            .expect("opaque broadcast-warning-banner text");
        if expect_light_ink {
            assert!(bc_text_color.r > 0.9);
        } else {
            assert!(bc_text_color.r < 0.2);
        }
    }
}

#[test]
fn main_window_root_reacts_when_backdrop_availability_changes_after_mount() {
    let ui = controller(1200.0, vec![snapshot(1, true, false)], 1);
    ui.set_backdrop(false, [0.25, 0.5, 0.75]);
    let keybindings =
        harbor_app::command::resolve_keybindings(&harbor_config::RawKeybindings::default())
            .keybindings;

    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(1200, 700, 1.0));
    rt.set_root(main_window_root(MainWindowRootInputs::new(
        ui.clone(),
        keybindings,
    )));
    rt.update(Instant::now());

    let full_window = Rect::from_min_size(Point::new(0.0, 0.0), Size::new(1200.0, 700.0));
    let has_opaque_root_quad = |runtime: &Runtime| {
        let delta = runtime.pending_delta().expect("scene delta");
        delta.added.iter().chain(&delta.modified).any(
            |item| matches!(item.primitive, Primitive::Quad { rect, .. } if rect == full_window),
        )
    };
    assert!(
        has_opaque_root_quad(&rt),
        "initial opaque fallback should emit full-window root quad"
    );

    ui.set_backdrop(true, [0.25, 0.5, 0.75]);
    rt.update(Instant::now());
    assert!(
        !has_opaque_root_quad(&rt),
        "enabling backdrop after mount must clear opaque root fallback quad"
    );

    ui.set_backdrop(false, [0.25, 0.5, 0.75]);
    rt.update(Instant::now());
    assert!(
        has_opaque_root_quad(&rt),
        "disabling backdrop after mount must restore opaque root fallback quad"
    );
}

#[test]
fn exited_pane_floating_pill_renders_glass_fallbacks_and_actions() {
    use harbor_app::tab_model::RailItem;

    fn local_keyed_rect(runtime: &Runtime, key: &str) -> Rect {
        fiber_ids(runtime)
            .into_iter()
            .find_map(|id| {
                let fiber = runtime.arena().get(id)?;
                fiber
                    .key()
                    .is_some_and(|k| k.text() == key)
                    .then_some(fiber.layout_rect())
                    .flatten()
            })
            .unwrap_or_else(|| panic!("expected mounted keyed widget '{key}'"))
    }

    fn count_glass_in_rect(runtime: &Runtime, bounds: Rect) -> usize {
        let delta = runtime.pending_delta().expect("scene delta");
        delta
            .added
            .iter()
            .chain(&delta.modified)
            .filter(|item| match item.primitive {
                Primitive::Glass { rect, .. } => {
                    rect.min.x >= bounds.min.x - 0.5
                        && rect.min.y >= bounds.min.y - 0.5
                        && rect.max.x <= bounds.max.x + 0.5
                        && rect.max.y <= bounds.max.y + 0.5
                }
                _ => false,
            })
            .count()
    }

    assert_eq!(pane_overlays::exit_status_label(Some(0)), "Exited · 0");
    assert_eq!(pane_overlays::exit_status_label(Some(42)), "Exited · 42");
    assert_eq!(pane_overlays::exit_status_label(None), "Exited");

    for (mode, software_renderer, expected_glass) in [
        (harbor_config::AppearanceMode::Dark, false, 1usize),
        (harbor_config::AppearanceMode::Light, false, 1usize),
        (harbor_config::AppearanceMode::HighContrast, false, 0usize),
        (harbor_config::AppearanceMode::Dark, true, 0usize),
    ] {
        let b1 = bridge(1);
        let binding = PaneBinding {
            workspace: TabId(1),
            pane: PaneId(7),
            session: SessionId(7),
        };
        let layout = PaneLayout::Leaf {
            binding,
            bridge: b1.clone(),
            exit_state: Some(harbor_app::tab_model::PaneExitState { exit_code: Some(1) }),
        };
        let mut tab1 = snapshot(1, true, false);
        tab1.binding = binding;
        tab1.focused_pane_exited = true;
        let ui = WorkspaceUiController::new(vec![tab1.clone()], Some(b1.clone()), 1000.0);
        ui.publish_appearance_config(harbor_config::AppearanceSettings {
            mode,
            ..Default::default()
        });
        ui.set_software_renderer(software_renderer);
        ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
            snapshots: vec![tab1],
            groups: Vec::new(),
            rail_order: vec![RailItem::Tab(TabId(1))],
            active_bridge: Some(b1),
            layout: Some(layout),
            live_sessions: &[SessionId(7)],
            logical_width: 1000.0,
        });
        let mut rt = mount(ui.clone(), 1000, 600);
        let pill_rect = local_keyed_rect(&rt, "pane-exit-pill-7");
        let restart_rect = local_keyed_rect(&rt, "pane-exit-restart-7");
        let close_rect = local_keyed_rect(&rt, "pane-exit-close-7");
        assert!(pill_rect.max.y - pill_rect.min.y >= 24.0);
        assert!(restart_rect.max.x - restart_rect.min.x >= 20.0);
        assert!(close_rect.max.x - close_rect.min.x >= 20.0);
        // Floating pill must not span the full terminal width.
        assert!(pill_rect.max.x - pill_rect.min.x < 400.0);
        assert_eq!(
            count_glass_in_rect(&rt, pill_rect),
            expected_glass,
            "mode={mode:?} software={software_renderer}"
        );

        if mode == harbor_config::AppearanceMode::Dark && !software_renderer {
            let restart_pt = Point::new(
                (restart_rect.min.x + restart_rect.max.x) * 0.5,
                (restart_rect.min.y + restart_rect.max.y) * 0.5,
            );
            rt.dispatch(UiEvent::Pointer(PointerEvent::new(
                restart_pt,
                PointerPhase::Down,
                PointerButton::Left,
                1,
            )));
            rt.dispatch(UiEvent::Pointer(PointerEvent::new(
                restart_pt,
                PointerPhase::Up,
                PointerButton::Left,
                1,
            )));
            rt.update(Instant::now());
            let actions = ui.drain_actions();
            assert!(
                actions
                    .iter()
                    .any(|r| r.command == AppCommand::Pane(PaneCommand::RestartPane(binding))),
                "expected RestartPane dispatched, got {actions:?}"
            );

            let close_pt = Point::new(
                (close_rect.min.x + close_rect.max.x) * 0.5,
                (close_rect.min.y + close_rect.max.y) * 0.5,
            );
            rt.dispatch(UiEvent::Pointer(PointerEvent::new(
                close_pt,
                PointerPhase::Down,
                PointerButton::Left,
                1,
            )));
            rt.dispatch(UiEvent::Pointer(PointerEvent::new(
                close_pt,
                PointerPhase::Up,
                PointerButton::Left,
                1,
            )));
            rt.update(Instant::now());
            let actions = ui.drain_actions();
            assert!(
                actions
                    .iter()
                    .any(|r| r.command == AppCommand::Pane(PaneCommand::ClosePane(binding))),
                "expected ClosePane dispatched, got {actions:?}"
            );
        }
    }
}
