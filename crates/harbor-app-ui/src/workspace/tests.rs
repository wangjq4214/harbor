//! Integrated application workspace regressions.
mod input;
mod notifications;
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
use harbor_app::notifications::{ConfigurationNoticeSource, ConfigurationNotices};
use harbor_app::tab_manager::{PaneBinding, PaneId, SessionId, TabId, TabIndex, TabSnapshot};
use harbor_app::tab_view::{COMPACT_RAIL_WIDTH, RailPresentation, TabCommand, TabFocusPolicy};
use harbor_app::terminal_view::RemoteTerminalHandle;
use harbor_app::workspace::{SEARCH_PANEL_HEIGHT, SEARCH_PANEL_INSET, SearchUiState};
use harbor_terminal::Terminal;
use harbor_widget::{Align, FocusHandle, LucideIcon, Portal, TextField, layout::Rect};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};

mod palette {
    pub use harbor_app::workspace::PaletteState;
}
use harbor_widget::{
    ConstrainedBox, DecoratedBox, Row,
    fiber::FiberId,
    input::event::{
        Key, KeyboardEvent, Modifiers, PointerButton, PointerEvent, PointerPhase, UiEvent,
    },
    layout::Point,
    renderer::Viewport,
    runtime::Runtime,
    scene::primitive::{ExternalDrawId, Primitive},
};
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
        unread,
        draw_id: ExternalDrawId::new(id),
        working_directory: None,
        shell_integration: None,
        command_status: None,
        progress: harbor_app::tab_manager::ProgressState::Hidden,
        program_status: None,
        needs_attention: false,
        active,
        pane_count: 1,
        maximized: false,
        broadcast_input: false,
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
    renderer: Option<harbor_terminal::TerminalRenderPipeline>,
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
                .is_some_and(|key| key.text() == harbor_widget::CONTENT_SLOT_KEY);
            (fiber.widget_type() == TypeId::of::<Row>() || slot_wrapped)
                && children.last().is_some_and(|child| {
                    let child = runtime.arena().get(*child).unwrap();
                    (child.widget_type() == TypeId::of::<ConstrainedBox>() && children.len() == 3)
                        || (children.len() == 1
                            && child.widget_type() == TypeId::of::<harbor_widget::SizedBox>()
                            && child.children().first().is_some_and(|stack| {
                                runtime.arena().get(*stack).unwrap().widget_type()
                                    == TypeId::of::<harbor_widget::Stack>()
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
            matches!(&item.primitive, Primitive::Icon { icon: harbor_widget::LucideIcon::X, rect: icon_rect, color }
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
    items
        .iter()
        .filter_map(|item| match item.primitive {
            Primitive::Backdrop {
                rect,
                sigma: 2.0,
                refraction,
                corner_radii,
                material: Some(_),
            } if rect.size() == harbor_widget::layout::Size::new(28.0, 28.0) => {
                assert_eq!(refraction.width(), 6.0);
                assert_eq!(refraction.displacement(), 2.0);
                assert_eq!(corner_radii, [7.0; 4]);
                let alpha = items
                    .iter()
                    .find_map(|item| match item.primitive {
                        Primitive::Quad {
                            rect: surface,
                            paint: harbor_widget::Paint::Solid(color),
                            ..
                        } if surface == rect && color.a > 0.0 => Some(color.a),
                        _ => None,
                    })
                    .expect("glass has a translucent surface");
                Some((rect, alpha))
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
    use harbor_app::pane_layout::PaneLayout;
    use harbor_app::tab_view::TabFocusPolicy;
    use harbor_app::workspace::ResolvedAppearance;
    use harbor_widget::{SplitAxis, SplitController};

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
        }),
        second: Box::new(PaneLayout::Leaf {
            binding: PaneBinding {
                workspace: TabId(1),
                pane: PaneId(2),
                session: SessionId(2),
            },
            bridge: b2,
        }),
    };

    let ui = WorkspaceUiController::new(vec![snap], Some(b1.clone()), 1000.0);
    ui.sync_remote_panes(
        vec![{
            let mut s = snapshot(1, true, false);
            s.pane_count = 2;
            s.broadcast_input = true;
            s
        }],
        Vec::new(),
        vec![harbor_app::tab_manager::RailItem::Tab(TabId(1))],
        Some(b1),
        Some(layout),
        &[SessionId(1), SessionId(2)],
        1000.0,
    );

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

    let has_backdrop_material = delta.added.iter().chain(&delta.modified).any(|item| {
        matches!(
            item.primitive,
            Primitive::Backdrop {
                material: Some(_),
                ..
            }
        )
    });
    assert!(
        has_backdrop_material,
        "expected BackdropMaterial primitive for glass broadcast pill"
    );

    let has_icon =
        |target: harbor_widget::LucideIcon| {
            delta.added.iter().chain(&delta.modified).any(
                |item| matches!(item.primitive, Primitive::Icon { icon, .. } if icon == target),
            )
        };
    assert!(
        has_icon(harbor_widget::LucideIcon::Radio),
        "expected Radio icon primitive"
    );
    assert!(
        has_icon(harbor_widget::LucideIcon::X),
        "expected X close icon primitive"
    );

    let warning =
        crate::appearance::design_system::ProductTokens::resolve(ResolvedAppearance::default())
            .warning;
    let has_warning_border = delta.added.iter().chain(&delta.modified).any(|item| {
        matches!(
            item.primitive,
            Primitive::Border { paint: harbor_widget::Paint::Solid(color), width, .. }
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
    assert!(
        (banner_rect.min.y - (surface_rect.min.y + 10.0)).abs() <= 1.0,
        "expected top inset ~10dp, got {} vs surface top {}",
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

#[cfg(test)]
mod gpu {
    use super::*;
    use harbor_app::pane_layout::PaneLayout;
    use harbor_app::tab_manager::RailItem;
    use harbor_config::{AccessibilityOverride, AppearanceMode, AppearanceSettings};
    use harbor_widget::{
        SplitAxis, SplitController,
        renderer::{FrameTarget, Viewport},
        scene::primitive::ExternalDrawGpu,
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
                }),
                second: Box::new(PaneLayout::Leaf {
                    binding: PaneBinding {
                        workspace: TabId(1),
                        pane: PaneId(2),
                        session: SessionId(2),
                    },
                    bridge: b2,
                }),
            };

            let ui = WorkspaceUiController::new(vec![snap.clone()], Some(b1.clone()), 1000.0);
            ui.publish_appearance_config(AppearanceSettings {
                mode,
                reduced_transparency: AccessibilityOverride::Enabled,
                reduced_motion: AccessibilityOverride::Enabled,
            });
            ui.set_window_active(true);
            ui.sync_remote_panes(
                vec![snap],
                Vec::new(),
                vec![RailItem::Tab(TabId(1))],
                Some(b1),
                Some(layout),
                &[SessionId(1), SessionId(2)],
                1000.0,
            );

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
}
