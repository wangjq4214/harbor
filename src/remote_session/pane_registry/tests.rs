use super::topology_sync::{RESIZE_THROTTLE, collect_active_tab_session_ids, plan_pane_resize};
use super::*;
use crate::remote_session::font_state::next_zoom_font_size;
use harbor_app::terminal_view::terminal_target_and_size;
use harbor_terminal::render::TextMetrics;
use harbor_widget::prelude::{Point, Rect, Size};
use std::collections::HashSet;

fn sz(cols: usize) -> TerminalSize {
    TerminalSize { rows: 24, cols }
}

#[test]
fn plan_pane_resize_throttles_drag_flushes_on_release_and_dispatches_discrete_immediately() {
    let t0 = Instant::now();
    let mut last_sent = None;
    let mut last_sent_at = None;
    let mut pending = None;

    // Initial size dispatches immediately without waiting.
    assert_eq!(
        plan_pane_resize(
            &mut last_sent,
            &mut last_sent_at,
            &mut pending,
            sz(80),
            t0,
            false,
        ),
        (true, None)
    );
    assert_eq!(last_sent, Some(sz(80)));
    assert_eq!(last_sent_at, Some(t0));
    assert!(pending.is_none());

    // Continuous drag coalesces with latest-target-wins against a fixed throttle deadline.
    let (send, d1) = plan_pane_resize(
        &mut last_sent,
        &mut last_sent_at,
        &mut pending,
        sz(75),
        t0 + Duration::from_millis(10),
        false,
    );
    assert!(!send);
    let d1 = d1.expect("expected throttle deadline");
    assert_eq!(d1, t0 + RESIZE_THROTTLE);

    let (send, d2) = plan_pane_resize(
        &mut last_sent,
        &mut last_sent_at,
        &mut pending,
        sz(70),
        t0 + Duration::from_millis(30),
        false,
    );
    assert!(!send);
    assert_eq!(d2, Some(d1));

    let (send, d3) = plan_pane_resize(
        &mut last_sent,
        &mut last_sent_at,
        &mut pending,
        sz(60),
        t0 + Duration::from_millis(50),
        false,
    );
    assert!(!send);
    assert_eq!(d3, Some(d1));

    // Before deadline expires, still held at last sent size.
    assert_eq!(
        plan_pane_resize(
            &mut last_sent,
            &mut last_sent_at,
            &mut pending,
            sz(60),
            d1 - Duration::from_millis(1),
            false,
        ),
        (false, Some(d1))
    );
    assert_eq!(last_sent, Some(sz(80)));

    // Once throttle deadline elapses, emits only the latest target size.
    assert_eq!(
        plan_pane_resize(
            &mut last_sent,
            &mut last_sent_at,
            &mut pending,
            sz(60),
            d1,
            false,
        ),
        (true, None)
    );
    assert_eq!(last_sent, Some(sz(60)));
    assert_eq!(last_sent_at, Some(d1));
    assert!(pending.is_none());

    // Release flush emits immediately without waiting for the throttle window.
    let (send, deadline) = plan_pane_resize(
        &mut last_sent,
        &mut last_sent_at,
        &mut pending,
        sz(55),
        d1 + Duration::from_millis(10),
        false,
    );
    assert!(!send);
    assert_eq!(deadline, Some(d1 + RESIZE_THROTTLE));
    assert_eq!(
        plan_pane_resize(
            &mut last_sent,
            &mut last_sent_at,
            &mut pending,
            sz(52),
            d1 + Duration::from_millis(15),
            true,
        ),
        (true, None)
    );
    assert_eq!(last_sent, Some(sz(52)));
    assert!(pending.is_none());

    // Discrete non-drag resize after idle dispatches immediately with zero debounce.
    let t_idle = d1 + Duration::from_millis(200);
    assert_eq!(
        plan_pane_resize(
            &mut last_sent,
            &mut last_sent_at,
            &mut pending,
            sz(120),
            t_idle,
            false,
        ),
        (true, None)
    );
    assert_eq!(last_sent, Some(sz(120)));
    assert_eq!(last_sent_at, Some(t_idle));

    // Dragging away and returning to last_sent before deadline elapses cancels pending.
    let (send, d4) = plan_pane_resize(
        &mut last_sent,
        &mut last_sent_at,
        &mut pending,
        sz(100),
        t_idle + Duration::from_millis(10),
        false,
    );
    assert!(!send);
    assert!(d4.is_some());
    assert_eq!(
        plan_pane_resize(
            &mut last_sent,
            &mut last_sent_at,
            &mut pending,
            sz(120),
            t_idle + Duration::from_millis(20),
            false,
        ),
        (false, None)
    );
    assert!(pending.is_none());
}

#[test]
fn next_zoom_font_size_steps_clamps_and_resets() {
    assert_eq!(
        next_zoom_font_size(16.0, 16.0, FontZoomAction::In),
        Some(17.0)
    );
    assert_eq!(
        next_zoom_font_size(16.0, 16.0, FontZoomAction::Out),
        Some(15.0)
    );
    assert_eq!(
        next_zoom_font_size(143.5, 16.0, FontZoomAction::In),
        Some(144.0)
    );
    assert_eq!(next_zoom_font_size(144.0, 16.0, FontZoomAction::In), None);
    assert_eq!(
        next_zoom_font_size(6.5, 16.0, FontZoomAction::Out),
        Some(6.0)
    );
    assert_eq!(next_zoom_font_size(6.0, 16.0, FontZoomAction::Out), None);
    assert_eq!(
        next_zoom_font_size(20.0, 16.0, FontZoomAction::Reset),
        Some(16.0)
    );
    assert_eq!(next_zoom_font_size(16.0, 16.0, FontZoomAction::Reset), None);
}

#[test]
fn pane_target_and_size_stay_consistent_across_dpi_scales() {
    let logical_rect = Rect::from_min_size(Point::new(0.0, 0.0), Size::new(800.0, 600.0));
    let base_metrics = TextMetrics {
        cell_width: 10.0,
        line_height: 20.0,
        ascent: 16.0,
        underline_position: 17.0,
        underline_thickness: 1.5,
        strikethrough_position: 9.0,
        strikethrough_thickness: 1.5,
    };

    let (_, size_1x) =
        terminal_target_and_size(logical_rect, 1.0, (800, 600), &base_metrics).unwrap();
    let metrics_1_5x = TextMetrics {
        cell_width: base_metrics.cell_width * 1.5,
        line_height: base_metrics.line_height * 1.5,
        ..base_metrics
    };
    let (target_1_5x, size_1_5x) =
        terminal_target_and_size(logical_rect, 1.5, (1200, 900), &metrics_1_5x).unwrap();
    let metrics_2x = TextMetrics {
        cell_width: base_metrics.cell_width * 2.0,
        line_height: base_metrics.line_height * 2.0,
        ..base_metrics
    };
    let (target_2x, size_2x) =
        terminal_target_and_size(logical_rect, 2.0, (1600, 1200), &metrics_2x).unwrap();

    assert_eq!(size_1_5x, size_1x);
    assert_eq!(size_2x, size_1x);
    assert_eq!(target_1_5x.scale_factor, 1.5);
    assert_eq!(target_2x.scale_factor, 2.0);
    assert_eq!(target_2x.allocation_size, (1600, 1200));
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn gpu_remote_pane_registry_apply_config_reloads_metrics_on_font_change() {
    let (device, queue) = crate::test_gpu::device();
    let mut registry = RemotePaneRegistry::from_device_queue(
        device,
        queue,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        FontSettings {
            family: None,
            size: 14.0,
            ..FontSettings::default()
        },
        1.0,
        false,
        Default::default(),
        Default::default(),
    )
    .expect("init remote pane registry");

    let before = registry.fonts.metrics();
    registry.apply_config(FontSettings {
        family: None,
        size: 24.0,
        ..FontSettings::default()
    });
    let after = registry.fonts.metrics();
    assert!(
        after.line_height > before.line_height,
        "font reload must update text metrics: before={}, after={}",
        before.line_height,
        after.line_height
    );
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn gpu_remote_pane_registry_runtime_zoom_updates_metrics_and_clears_on_config_reload() {
    let (device, queue) = crate::test_gpu::device();
    let baseline = FontSettings {
        family: None,
        size: 16.0,
        ..FontSettings::default()
    };
    let mut registry = RemotePaneRegistry::from_device_queue(
        device,
        queue,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        baseline.clone(),
        1.0,
        false,
        Default::default(),
        Default::default(),
    )
    .expect("init remote pane registry");

    let base_metrics = registry.fonts.metrics();
    assert!(registry.apply_font_zoom(FontZoomAction::In));
    assert_eq!(registry.fonts.effective.size, 17.0);
    assert_eq!(registry.fonts.runtime_size, Some(17.0));
    assert!(registry.fonts.metrics().line_height > base_metrics.line_height);

    // Reloading config (even with identical baseline font.size) clears runtime zoom override.
    registry.apply_config(baseline.clone());
    assert_eq!(registry.fonts.effective.size, 16.0);
    assert_eq!(registry.fonts.runtime_size, None);
    assert_eq!(
        registry.fonts.metrics().line_height,
        base_metrics.line_height
    );

    // Zoom out and explicit reset also restore baseline.
    assert!(registry.apply_font_zoom(FontZoomAction::Out));
    assert_eq!(registry.fonts.effective.size, 15.0);
    assert!(registry.apply_font_zoom(FontZoomAction::Reset));
    assert_eq!(registry.fonts.effective.size, 16.0);
    assert_eq!(registry.fonts.runtime_size, None);
    assert!(!registry.apply_font_zoom(FontZoomAction::Reset));
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn gpu_remote_pane_registry_dpi_transitions_and_zoom_interaction() {
    let (device, queue) = crate::test_gpu::device();
    let baseline = FontSettings {
        family: None,
        size: 16.0,
        ..FontSettings::default()
    };
    // Startup on a 1.5x monitor immediately loads 1.5x physical size.
    let mut registry = RemotePaneRegistry::from_device_queue(
        device,
        queue,
        wgpu::TextureFormat::Bgra8UnormSrgb,
        baseline.clone(),
        1.5,
        false,
        Default::default(),
        Default::default(),
    )
    .expect("init remote pane registry at 1.5x");
    assert_eq!(registry.fonts.scale_factor, 1.5);
    assert_eq!(registry.fonts.effective.size, 16.0);
    assert_eq!(registry.fonts.effective_physical_size, 24.0);
    let metrics_1_5x = registry.fonts.metrics();

    // Transition 1.5 -> 2.0 -> 1.0 -> 1.5.
    assert!(registry.sync_scale_factor(2.0));
    assert_eq!(registry.fonts.scale_factor, 2.0);
    assert_eq!(registry.fonts.effective_physical_size, 32.0);
    let metrics_2x = registry.fonts.metrics();
    assert!(metrics_2x.line_height > metrics_1_5x.line_height);

    assert!(registry.sync_scale_factor(1.0));
    assert_eq!(registry.fonts.scale_factor, 1.0);
    assert_eq!(registry.fonts.effective_physical_size, 16.0);
    let metrics_1x = registry.fonts.metrics();
    assert!(metrics_1x.line_height < metrics_1_5x.line_height);

    assert!(registry.sync_scale_factor(1.5));
    assert_eq!(
        registry.fonts.metrics().line_height,
        metrics_1_5x.line_height
    );

    // No-op and invalid scale factors must not mutate state or bump revision.
    let rev_before = registry.fonts.shared_resources.font_revision();
    assert!(!registry.sync_scale_factor(1.5));
    for invalid in [0.0, -1.5, f32::NAN, f32::INFINITY] {
        assert!(!registry.sync_scale_factor(invalid));
    }
    assert_eq!(registry.fonts.scale_factor, 1.5);
    assert_eq!(registry.fonts.shared_resources.font_revision(), rev_before);

    // Zoom at 1.0x, then transition to 2.0x: logical zoom persists, physical size doubles.
    assert!(registry.sync_scale_factor(1.0));
    assert!(registry.apply_font_zoom(FontZoomAction::In));
    assert_eq!(registry.fonts.effective.size, 17.0);
    assert_eq!(registry.fonts.runtime_size, Some(17.0));
    assert_eq!(registry.fonts.effective_physical_size, 17.0);

    assert!(registry.sync_scale_factor(2.0));
    assert_eq!(registry.fonts.effective.size, 17.0);
    assert_eq!(registry.fonts.runtime_size, Some(17.0));
    assert_eq!(registry.fonts.effective_physical_size, 34.0);
    assert!(registry.fonts.metrics().line_height > metrics_2x.line_height);

    // Reset at 2.0x restores configured logical baseline at 2.0x physical size.
    assert!(registry.apply_font_zoom(FontZoomAction::Reset));
    assert_eq!(registry.fonts.effective.size, 16.0);
    assert_eq!(registry.fonts.runtime_size, None);
    assert_eq!(registry.fonts.effective_physical_size, 32.0);
    assert_eq!(registry.fonts.metrics().line_height, metrics_2x.line_height);

    // Live config reload at 2.0x applies new configured size at 2.0x scale and clears zoom.
    assert!(registry.apply_font_zoom(FontZoomAction::Out));
    assert_eq!(registry.fonts.effective.size, 15.0);
    registry.apply_config(FontSettings {
        family: None,
        size: 18.0,
        ..FontSettings::default()
    });
    assert_eq!(registry.fonts.effective.size, 18.0);
    assert_eq!(registry.fonts.runtime_size, None);
    assert_eq!(registry.fonts.scale_factor, 2.0);
    assert_eq!(registry.fonts.effective_physical_size, 36.0);
}

mod gpu {
    use super::*;
    use harbor_ipc::protocol::{
        PaneIdDto, PaneNodeDto, ScratchpadSummaryDto, SessionSnapshotDto, SplitAxisDto, TabIdDto,
        TabSummaryDto, TerminalProjectionDto, WorkspaceTopologyDto,
    };
    use harbor_terminal::Terminal;

    fn attached_renderer_count(registry: &RemotePaneRegistry) -> usize {
        registry
            .panes
            .values()
            .filter(|entry| entry.bridge.has_renderer())
            .count()
    }

    fn has_renderer(registry: &RemotePaneRegistry, session_id: SessionIdDto) -> bool {
        registry
            .panes
            .get(&session_id)
            .is_some_and(|entry| entry.bridge.has_renderer())
    }

    fn leaf(pane: u64, session: u64) -> PaneNodeDto {
        PaneNodeDto::Leaf {
            pane_id: PaneIdDto(pane),
            session_id: SessionIdDto(session),
            is_remote_ssh: false,
            exit_state: None,
        }
    }

    fn split(first: PaneNodeDto, second: PaneNodeDto) -> PaneNodeDto {
        PaneNodeDto::Split {
            axis: SplitAxisDto::Vertical,
            ratio: 0.5,
            first: Box::new(first),
            second: Box::new(second),
        }
    }

    fn tab(id: u64, focused: u64, tree: PaneNodeDto) -> TabSummaryDto {
        TabSummaryDto {
            id: TabIdDto(id),
            group_id: None,
            title: format!("Tab {id}"),
            custom_title: None,
            color_tag: None,
            pinned: false,
            focused_pane: PaneIdDto(focused),
            maximized_pane: None,
            unread: false,
            command_status: None,
            command_duration_ms: None,
            progress: harbor_terminal::events::ProgressState::Hidden,
            program_status: None,
            pending_command_status: None,
            pending_program_status: None,
            needs_attention: false,
            broadcast_input: false,
            tree,
        }
    }

    fn session_snapshot(id: u64, text: &str) -> SessionSnapshotDto {
        let mut term = Terminal::new_headless(8, 24);
        term.put_str(text);
        let now = Instant::now();
        let update = term.read_update(now);
        SessionSnapshotDto {
            session_id: SessionIdDto(id),
            update_id: 1,
            projection: TerminalProjectionDto::from_projection(update.projection(), true, now),
        }
    }

    #[test]
    #[ignore = "gpu: run the matching explicit test recipe"]
    fn remote_pane_registry_lazy_attaches_only_active_tab_and_detaches_on_switch() {
        let (device, queue) = crate::test_gpu::device();
        let topology = WorkspaceTopologyDto {
            groups: Vec::new(),
            rail_order: Vec::new(),
            tabs: vec![
                tab(1, 1, split(leaf(1, 1), leaf(2, 2))),
                tab(2, 3, split(leaf(3, 3), split(leaf(4, 4), leaf(5, 5)))),
                tab(3, 6, split(leaf(6, 6), split(leaf(7, 7), leaf(8, 8)))),
            ],
            active_tab: Some(TabIdDto(1)),
            scratchpad: None,
        };
        let mut registry = RemotePaneRegistry::from_device_queue(
            device,
            queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            FontSettings {
                family: None,
                size: 14.0,
                ..FontSettings::default()
            },
            1.0,
            false,
            Default::default(),
            Default::default(),
        )
        .expect("init remote pane registry");

        let sessions = (1..=8)
            .map(|id| session_snapshot(id, &format!("pane-{id}")))
            .collect();
        let ui = WorkspaceUiController::new(Vec::new(), None, 800.0);
        registry.apply_workspace_snapshot(topology.clone(), sessions, (800, 600), 800.0, &ui);

        // Only active tab (Tab 1: sessions 1, 2) gets GPU render pipelines.
        assert_eq!(attached_renderer_count(&registry), 2);
        for sid in [1, 2] {
            assert!(has_renderer(&registry, SessionIdDto(sid)));
        }
        for sid in 3..=8 {
            assert!(!has_renderer(&registry, SessionIdDto(sid)));
        }

        // Adding a pane to an inactive tab must not instantiate a GPU pipeline.
        let mut with_extra_inactive = topology.clone();
        with_extra_inactive.tabs[2].tree =
            split(split(leaf(6, 6), leaf(7, 7)), split(leaf(8, 8), leaf(9, 9)));
        registry.apply_topology_changed(with_extra_inactive.clone(), (800, 600), 800.0, &ui);
        assert_eq!(attached_renderer_count(&registry), 2);
        assert!(!has_renderer(&registry, SessionIdDto(9)));

        // Switching to Tab 2 detaches Tab 1 pipelines and lazily attaches Tab 2's 3 panes.
        let mut tab2_active = with_extra_inactive;
        tab2_active.active_tab = Some(TabIdDto(2));
        registry.apply_topology_changed(tab2_active.clone(), (800, 600), 800.0, &ui);
        assert_eq!(attached_renderer_count(&registry), 3);
        for sid in [1, 2, 6, 7, 8, 9] {
            assert!(!has_renderer(&registry, SessionIdDto(sid)));
        }
        for sid in [3, 4, 5] {
            assert!(has_renderer(&registry, SessionIdDto(sid)));
        }

        // Switching back to Tab 1 re-attaches cleanly while preserving cached projections.
        let mut tab1_active = tab2_active;
        tab1_active.active_tab = Some(TabIdDto(1));
        registry.apply_topology_changed(tab1_active, (800, 600), 800.0, &ui);
        assert_eq!(attached_renderer_count(&registry), 2);
        for sid in [1, 2] {
            assert!(has_renderer(&registry, SessionIdDto(sid)));
            let entry = registry.panes.get(&SessionIdDto(sid)).expect("pane exists");
            assert!(entry.remote.latest_projection().is_some());
        }
        for sid in 3..=9 {
            assert!(!has_renderer(&registry, SessionIdDto(sid)));
        }
    }

    #[test]
    #[ignore = "gpu: run the matching explicit test recipe"]
    fn remote_pane_registry_single_swap_font_zoom_and_reload_updates_active_panes() {
        let (device, queue) = crate::test_gpu::device();
        let topology = WorkspaceTopologyDto {
            groups: Vec::new(),
            rail_order: Vec::new(),
            tabs: vec![
                tab(1, 1, split(leaf(1, 1), leaf(2, 2))),
                tab(2, 3, leaf(3, 3)),
            ],
            active_tab: Some(TabIdDto(1)),
            scratchpad: None,
        };
        let mut registry = RemotePaneRegistry::from_device_queue(
            device,
            queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            FontSettings {
                family: None,
                size: 14.0,
                ..FontSettings::default()
            },
            1.0,
            false,
            Default::default(),
            Default::default(),
        )
        .expect("init remote pane registry");

        let sessions = vec![
            session_snapshot(1, "active-1"),
            session_snapshot(2, "active-2"),
            session_snapshot(3, "inactive-3"),
        ];
        let ui = WorkspaceUiController::new(Vec::new(), None, 800.0);
        registry.apply_workspace_snapshot(topology, sessions, (800, 600), 800.0, &ui);

        let rev0 = registry.fonts.shared_resources.font_revision();
        let m0 = registry.fonts.metrics();

        // Font zoom performs a single atomic swap on shared resources.
        assert!(registry.apply_font_zoom(FontZoomAction::In));
        assert_eq!(registry.fonts.shared_resources.font_revision(), rev0 + 1);
        assert!(registry.fonts.metrics().line_height > m0.line_height);
        assert_eq!(attached_renderer_count(&registry), 2);
        assert!(!has_renderer(&registry, SessionIdDto(3)));

        // Config reload also performs a single atomic swap and clears zoom override.
        registry.apply_config(FontSettings {
            family: None,
            size: 20.0,
            ..FontSettings::default()
        });
        assert_eq!(registry.fonts.shared_resources.font_revision(), rev0 + 2);
        assert_eq!(registry.fonts.effective.size, 20.0);
        assert_eq!(registry.fonts.runtime_size, None);
        assert_eq!(attached_renderer_count(&registry), 2);
        assert!(!has_renderer(&registry, SessionIdDto(3)));

        // Invalid font reload preserves prior shared resources, metrics, and active font size.
        let metrics_20 = registry.fonts.metrics();
        registry.apply_config(FontSettings {
            family: None,
            size: 0.0,
            ..FontSettings::default()
        });
        assert_eq!(registry.fonts.shared_resources.font_revision(), rev0 + 2);
        assert_eq!(registry.fonts.effective.size, 20.0);
        assert_eq!(registry.fonts.metrics().line_height, metrics_20.line_height);

        // UI-only font changes do not rebuild terminal FontBook or bump font_revision.
        registry.apply_config(FontSettings {
            family: None,
            size: 20.0,
            fallback: Vec::new(),
            ui: harbor_config::UiFontSettings {
                family: Some("Segoe UI".to_owned()),
                size: 18.0,
                fallback: vec!["Microsoft YaHei".to_owned()],
            },
        });
        assert_eq!(registry.fonts.shared_resources.font_revision(), rev0 + 2);
        assert_eq!(registry.fonts.effective.ui.size, 18.0);

        // Terminal fallback and UI font settings survive font zoom.
        registry.apply_config(FontSettings {
            family: None,
            size: 20.0,
            fallback: vec!["Microsoft YaHei".to_owned()],
            ui: harbor_config::UiFontSettings {
                family: None,
                size: 16.0,
                fallback: vec!["Microsoft YaHei".to_owned()],
            },
        });
        assert_eq!(registry.fonts.shared_resources.font_revision(), rev0 + 3);
        assert!(registry.apply_font_zoom(FontZoomAction::In));
        assert_eq!(registry.fonts.effective.fallback, vec!["Microsoft YaHei"]);
        assert_eq!(registry.fonts.effective.ui.size, 16.0);
    }

    #[test]
    #[ignore = "gpu: run the matching explicit test recipe"]
    fn remote_pane_registry_retains_scratchpad_bridge_across_tab_switch_and_promote() {
        let (device, queue) = crate::test_gpu::device();
        let base_topology = WorkspaceTopologyDto {
            groups: Vec::new(),
            rail_order: Vec::new(),
            tabs: vec![tab(1, 1, leaf(1, 1)), tab(2, 2, leaf(2, 2))],
            active_tab: Some(TabIdDto(1)),
            scratchpad: Some(ScratchpadSummaryDto {
                session_id: SessionIdDto(90),
                title: "scratch".to_owned(),
                unread: false,
                command_status: None,
                command_duration_ms: None,
                progress: harbor_terminal::events::ProgressState::Hidden,
                program_status: None,
                needs_attention: false,
            }),
        };
        let mut registry = RemotePaneRegistry::from_device_queue(
            device,
            queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            FontSettings {
                family: None,
                size: 14.0,
                ..FontSettings::default()
            },
            1.0,
            false,
            Default::default(),
            Default::default(),
        )
        .expect("init remote pane registry");

        let sessions = vec![
            session_snapshot(1, "tab-1"),
            session_snapshot(2, "tab-2"),
            session_snapshot(90, "scratchpad"),
        ];
        let ui = WorkspaceUiController::new(Vec::new(), None, 800.0);
        // Hot reattach with existing server scratchpad starts minimized with live bridge,
        // but no GPU render pipeline until expanded.
        let sync = registry.apply_workspace_snapshot(
            base_topology.clone(),
            sessions,
            (800, 600),
            800.0,
            &ui,
        );
        assert!(!sync.became_expanded);
        assert!(ui.scratchpad().is_minimized());
        assert!(!has_renderer(&registry, SessionIdDto(90)));
        let original_draw_id = registry.panes.get(&SessionIdDto(90)).unwrap().draw_id;

        // Expand scratchpad, sync visibility, switch tabs, and verify draw_id and bridge survive.
        assert!(ui.scratchpad().expand());
        registry.sync_renderer_visibility((800, 600), &ui);
        assert!(has_renderer(&registry, SessionIdDto(90)));
        let mut tab2_active = base_topology.clone();
        tab2_active.active_tab = Some(TabIdDto(2));
        registry.apply_topology_changed(tab2_active.clone(), (800, 600), 800.0, &ui);
        assert!(ui.scratchpad().is_expanded());
        assert_eq!(
            registry.panes.get(&SessionIdDto(90)).unwrap().draw_id,
            original_draw_id
        );
        assert!(has_renderer(&registry, SessionIdDto(90)));

        // Minimizing the scratchpad releases its GPU pipeline while keeping its bridge.
        assert!(ui.scratchpad().minimize(Instant::now()));
        registry.sync_renderer_visibility((800, 600), &ui);
        assert!(!has_renderer(&registry, SessionIdDto(90)));

        // Re-expand before promoting to tab 3.
        assert!(ui.scratchpad().expand());
        registry.sync_renderer_visibility((800, 600), &ui);
        assert!(has_renderer(&registry, SessionIdDto(90)));

        // Promote to tab 3: exact draw_id & renderer stay attached without recreating bridge,
        // and controller transitions to Closed.
        let mut promoted = tab2_active;
        promoted.scratchpad = None;
        promoted.tabs.push(tab(3, 3, leaf(3, 90)));
        promoted.active_tab = Some(TabIdDto(3));
        let promo_sync = registry.apply_topology_changed(promoted, (800, 600), 800.0, &ui);
        assert!(promo_sync.closed_or_lost);
        assert!(!ui.scratchpad().has_live_session());
        assert_eq!(
            registry.panes.get(&SessionIdDto(90)).unwrap().draw_id,
            original_draw_id
        );
        assert!(has_renderer(&registry, SessionIdDto(90)));
    }

    #[test]
    fn active_session_ids_exclude_minimized_window_occluded_splits_and_hidden_scratchpad() {
        let mut split_tab = tab(1, 1, split(leaf(1, 1), leaf(2, 2)));
        split_tab.maximized_pane = Some(PaneIdDto(1));
        let mut topology = WorkspaceTopologyDto {
            active_tab: Some(TabIdDto(1)),
            groups: Vec::new(),
            tabs: vec![split_tab],
            rail_order: Vec::new(),
            scratchpad: Some(ScratchpadSummaryDto {
                session_id: SessionIdDto(90),
                title: "scratch".to_owned(),
                unread: false,
                command_status: None,
                command_duration_ms: None,
                progress: harbor_terminal::events::ProgressState::Hidden,
                program_status: None,
                needs_attention: false,
            }),
        };

        // Minimized 0x0 window detaches everything.
        assert!(collect_active_tab_session_ids(&topology, true, false).is_empty());
        assert!(collect_active_tab_session_ids(&topology, false, false).is_empty());

        // Maximized pane excludes occluded split sibling (2) and hidden scratchpad (90).
        assert_eq!(
            collect_active_tab_session_ids(&topology, false, true),
            HashSet::from([SessionIdDto(1)])
        );
        // Expanding scratchpad includes only maximized pane (1) + scratchpad (90).
        assert_eq!(
            collect_active_tab_session_ids(&topology, true, true),
            HashSet::from([SessionIdDto(1), SessionIdDto(90)])
        );
        // Unmaximizing attaches sibling pane (2) again.
        topology.tabs[0].maximized_pane = None;
        assert_eq!(
            collect_active_tab_session_ids(&topology, false, true),
            HashSet::from([SessionIdDto(1), SessionIdDto(2)])
        );
    }
}
