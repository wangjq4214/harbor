#[path = "../../../tests/support/gpu.rs"]
mod test_gpu;

use harbor_app::pane::layout::*;
use harbor_app::{
    tab_model::{PaneBinding, PaneId, ProgressState, RailItem, SessionId, TabId, TabSnapshot},
    terminal_view::{RemoteTerminalHandle, TerminalWidgetBridge},
    workspace::WorkspaceUiController,
};
use harbor_app_ui::workspace::tab_workspace;
use harbor_terminal::Terminal;
use harbor_terminal::render::TextMetrics;
use harbor_widget::{
    SplitAxis, SplitController,
    input::event::{PointerButton, PointerEvent, PointerPhase, UiEvent},
    layout::{Point, Size},
    renderer::Viewport,
    runtime::Runtime,
    scene::primitive::ExternalDrawId,
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::Instant;

struct PaneItem {
    binding: PaneBinding,
    terminal: Arc<Mutex<Terminal>>,
    bridge: TerminalWidgetBridge,
    handle: RemoteTerminalHandle,
    seq: u64,
    closed: bool,
}

impl PaneItem {
    #[allow(clippy::arc_with_non_send_sync)]
    fn new(id: u64, renderer: Option<harbor_terminal::render::TerminalRenderPipeline>) -> Self {
        let binding = PaneBinding {
            workspace: TabId(1),
            pane: PaneId(id),
            session: SessionId(id),
        };
        let terminal = Arc::new(Mutex::new(Terminal::new_headless(4, 20)));
        let seq = Arc::new(AtomicU64::new(1));
        let event_term = Arc::clone(&terminal);
        let event_seq = Arc::clone(&seq);
        let slot: Arc<Mutex<Option<RemoteTerminalHandle>>> = Arc::new(Mutex::new(None));
        let slot_cb = Arc::clone(&slot);
        let (bridge, handle) = TerminalWidgetBridge::new_remote(
            ExternalDrawId::new(id),
            renderer,
            Arc::new(AtomicBool::new(false)),
            Arc::new(move |ev| {
                let update = {
                    let mut guard = event_term.lock().unwrap();
                    let _ = guard.handle_event(ev);
                    guard.read_update(Instant::now())
                };
                if let Some(h) = slot_cb.lock().unwrap().as_ref() {
                    let next = event_seq.fetch_add(1, Ordering::Relaxed) + 1;
                    h.apply_projection(next, update.projection().clone(), true);
                }
            }),
            Arc::new(|_| {}),
            Arc::new(|| {}),
        );
        *slot.lock().unwrap() = Some(handle.clone());
        let update = terminal.lock().unwrap().read_update(Instant::now());
        handle.apply_projection(1, update.projection().clone(), true);
        Self {
            binding,
            terminal,
            bridge,
            handle,
            seq: 1,
            closed: false,
        }
    }

    fn push_projection(&mut self) {
        self.seq += 1;
        let update = self.terminal.lock().unwrap().read_update(Instant::now());
        self.handle
            .apply_projection(self.seq, update.projection().clone(), true);
    }
}

struct RemoteLayoutFixture {
    panes: [PaneItem; 3],
    outer_ratio: SplitController,
    inner_ratio: SplitController,
    active_index: usize,
    maximized: bool,
    ui: WorkspaceUiController,
    rt: Runtime,
}

impl RemoteLayoutFixture {
    fn new(panes: [PaneItem; 3], width: f64, height: u32) -> Self {
        let outer_ratio = SplitController::new(0.6);
        let inner_ratio = SplitController::new(0.4);
        let ui = WorkspaceUiController::new(Vec::new(), Some(panes[0].bridge.clone()), width);
        let mut fixture = Self {
            panes,
            outer_ratio,
            inner_ratio,
            active_index: 0,
            maximized: false,
            ui,
            rt: Runtime::new(),
        };
        fixture.sync(width);
        fixture
            .rt
            .set_viewport(Viewport::new(width as u32, height, 1.0));
        fixture
            .rt
            .set_root(tab_workspace(fixture.ui.clone(), false));
        fixture.rt.update(Instant::now());
        fixture
    }

    fn leaf(&self, index: usize) -> PaneLayout {
        PaneLayout::Leaf {
            binding: self.panes[index].binding,
            bridge: self.panes[index].bridge.clone(),
            exit_state: None,
        }
    }

    fn build_layout(&self) -> PaneLayout {
        if self.maximized {
            return self.leaf(self.active_index);
        }
        let live: Vec<usize> = (0..3).filter(|&i| !self.panes[i].closed).collect();
        match live.as_slice() {
            [a] => self.leaf(*a),
            [a, b] => PaneLayout::Split {
                path: Vec::new(),
                axis: SplitAxis::Horizontal,
                ratio: self.outer_ratio.clone(),
                first: Box::new(self.leaf(*a)),
                second: Box::new(self.leaf(*b)),
            },
            [a, b, c] => PaneLayout::Split {
                path: Vec::new(),
                axis: SplitAxis::Horizontal,
                ratio: self.outer_ratio.clone(),
                first: Box::new(self.leaf(*a)),
                second: Box::new(PaneLayout::Split {
                    path: vec![true],
                    axis: SplitAxis::Vertical,
                    ratio: self.inner_ratio.clone(),
                    first: Box::new(self.leaf(*b)),
                    second: Box::new(self.leaf(*c)),
                }),
            },
            _ => panic!("unexpected live pane count"),
        }
    }

    fn sync(&self, width: f64) {
        let live_sessions: Vec<SessionId> = self
            .panes
            .iter()
            .filter(|p| !p.closed)
            .map(|p| p.binding.session)
            .collect();
        let active = &self.panes[self.active_index];
        let snap = TabSnapshot {
            id: TabId(1),
            group_id: None,
            binding: active.binding,
            title: "fixture".into(),
            custom_title: None,
            color_tag: None,
            pinned: false,
            unread: false,
            draw_id: active.bridge.draw_id(),
            working_directory: None,
            shell_integration: None,
            command_status: None,
            command_duration_ms: None,
            progress: ProgressState::Hidden,
            program_status: None,
            pending_command_status: None,
            pending_program_status: None,
            needs_attention: false,
            active: true,
            pane_count: live_sessions.len(),
            maximized: self.maximized,
            broadcast_input: false,
            focused_pane_exited: false,
        };
        let layout = self.build_layout();
        self.ui
            .sync_remote_panes(harbor_app::workspace::RemotePanesSync {
                snapshots: vec![snap],
                groups: Vec::new(),
                rail_order: vec![RailItem::Tab(TabId(1))],
                active_bridge: Some(active.bridge.clone()),
                layout: Some(layout),
                live_sessions: &live_sessions,
                logical_width: width,
            });
    }

    fn resize_from_allocations(&mut self, viewport: &Viewport, metrics: &TextMetrics) {
        let allocs = self.ui.pane_allocations();
        for alloc in allocs {
            if let Some(pane) = self.panes.iter_mut().find(|p| p.binding == alloc.binding)
                && let Some(size) = harbor_app::terminal_view::terminal_size_from_allocation(
                    alloc.rect,
                    viewport.scale_factor,
                    viewport.physical_size,
                    metrics,
                )
            {
                pane.terminal.lock().unwrap().resize(size.rows, size.cols);
                pane.push_projection();
            }
        }
    }
}

fn fixture() -> (RemoteLayoutFixture, [PaneBinding; 3]) {
    let panes = [
        PaneItem::new(1, None),
        PaneItem::new(2, None),
        PaneItem::new(3, None),
    ];
    let bindings = [panes[0].binding, panes[1].binding, panes[2].binding];
    (RemoteLayoutFixture::new(panes, 1000.0, 600), bindings)
}

fn allocation(ui: &WorkspaceUiController, binding: PaneBinding) -> PaneAllocation {
    ui.pane_allocations()
        .into_iter()
        .find(|allocation| allocation.binding == binding)
        .unwrap()
}

fn pointer(rt: &mut Runtime, position: Point, phase: PointerPhase) {
    rt.dispatch(UiEvent::Pointer(PointerEvent::new(
        position,
        phase,
        PointerButton::Left,
        71,
    )));
    rt.update(Instant::now());
}

#[test]
fn mounted_mixed_layout_has_independent_bindings_and_geometry_across_dpi() {
    let (mut f, [a, b, c]) = fixture();
    let left = allocation(&f.ui, a).rect;
    let top = allocation(&f.ui, b).rect;
    let bottom = allocation(&f.ui, c).rect;
    assert_eq!(left.min, Point::new(204.0, 4.0));
    assert!((left.size().width - 471.6).abs() < 0.01);
    assert!((top.min.x - left.max.x - 6.0).abs() < 0.01);
    assert_eq!(top.min.x, bottom.min.x);
    assert!((bottom.min.y - top.max.y - 6.0).abs() < 0.01);
    assert_eq!(left.max.y, 596.0);
    assert_eq!(bottom.max.y, 596.0);
    assert_eq!(f.ui.pane_allocations().len(), 3);

    f.rt.set_viewport(Viewport::new(1500, 900, 1.5));
    f.rt.update(Instant::now());
    assert_eq!(f.ui.pane_allocations().len(), 3);
    assert_eq!(allocation(&f.ui, a).rect, left);

    let metrics = TextMetrics {
        cell_width: 8.0,
        line_height: 16.0,
        ..harbor_widget::runtime::DEFAULT_TEXT_METRICS
    };
    f.resize_from_allocations(&Viewport::new(1500, 900, 1.5), &metrics);
    let rows_cols = |i: usize| {
        let g = f.panes[i].terminal.lock().unwrap();
        (g.screen().rows(), g.screen().cols())
    };
    assert_ne!(rows_cols(0).1, rows_cols(1).1);
    assert_ne!(rows_cols(1).0, rows_cols(2).0);
}

#[test]
fn mounted_drag_is_captured_without_terminal_input() {
    let (mut f, [a, _, _]) = fixture();
    let before = allocation(&f.ui, a).rect;
    let press = Point::new(before.max.x + 3.0, before.min.y + 20.0);
    pointer(&mut f.rt, press, PointerPhase::Down);
    for x in [800.0, 300.0, 950.0, 650.0] {
        pointer(&mut f.rt, Point::new(x, press.y), PointerPhase::Move);
    }
    pointer(&mut f.rt, Point::new(650.0, press.y), PointerPhase::Up);
    let after = allocation(&f.ui, a).rect;
    assert_ne!(after, before);
    assert!((after.max.x - 647.0).abs() < 0.01);
    assert!(f.rt.drain_external_input().is_empty());
    pointer(&mut f.rt, Point::new(400.0, press.y), PointerPhase::Move);
    assert_eq!(allocation(&f.ui, a).rect, after, "release ends drag");
}

#[test]
fn hidden_rail_allows_horizontal_and_vertical_split_divider_drag() {
    let (mut f, [a, b, _]) = fixture();
    assert!(f.ui.tabs().toggle_hidden());
    f.rt.update(Instant::now());
    assert_eq!(
        f.ui.tabs().state().read().presentation,
        harbor_app::tab_rail::view::RailPresentation::Hidden
    );

    // Drag the horizontal outer divider.
    let before_a = allocation(&f.ui, a).rect;
    let h_press = Point::new(before_a.max.x + 3.0, before_a.min.y + 80.0);
    pointer(&mut f.rt, h_press, PointerPhase::Down);
    pointer(&mut f.rt, Point::new(450.0, h_press.y), PointerPhase::Move);
    pointer(&mut f.rt, Point::new(450.0, h_press.y), PointerPhase::Up);
    let after_a = allocation(&f.ui, a).rect;
    assert_ne!(
        after_a, before_a,
        "horizontal divider drag should resize pane a"
    );
    assert!(
        (after_a.max.x - 447.0).abs() < 0.01,
        "expected pane a right edge near 447.0, got {}",
        after_a.max.x
    );
    assert!(f.rt.drain_external_input().is_empty());

    // Drag the vertical inner divider.
    let before_b = allocation(&f.ui, b).rect;
    let v_press = Point::new(before_b.min.x + 40.0, before_b.max.y + 3.0);
    pointer(&mut f.rt, v_press, PointerPhase::Down);
    pointer(&mut f.rt, Point::new(v_press.x, 360.0), PointerPhase::Move);
    pointer(&mut f.rt, Point::new(v_press.x, 360.0), PointerPhase::Up);
    let after_b = allocation(&f.ui, b).rect;
    assert_ne!(
        after_b, before_b,
        "vertical divider drag should resize pane b"
    );
    assert!(
        (after_b.max.y - 357.0).abs() < 0.01,
        "expected pane b bottom edge near 357.0, got {}",
        after_b.max.y
    );
    assert!(f.rt.drain_external_input().is_empty());
}

#[test]
fn maximize_restore_and_collapse_preserve_sessions_and_ratios() {
    let (mut f, [a, _, c]) = fixture();
    f.maximized = true;
    f.sync(1000.0);
    f.rt.update(Instant::now());
    assert_eq!(f.ui.pane_allocations().len(), 1);

    f.maximized = false;
    f.sync(800.0);
    f.rt.update(Instant::now());
    assert_eq!(f.ui.pane_allocations().len(), 3);
    assert_eq!(f.outer_ratio.ratio(), 0.6);

    f.panes[1].closed = true;
    f.sync(1200.0);
    f.rt.update(Instant::now());
    let leaves: Vec<PaneBinding> = f
        .build_layout()
        .leaves()
        .into_iter()
        .map(|(binding, _)| binding)
        .collect();
    assert_eq!(leaves, [a, c]);
    assert_eq!(
        f.outer_ratio.ratio(),
        0.6,
        "ancestor ratio survives collapse"
    );
}

#[test]
fn visible_unfocused_output_schedules_while_hidden_cursor_providers_are_unmounted() {
    let (mut f, _) = fixture();
    f.rt.request_focus(&f.ui.terminal_focus());
    f.rt.update(Instant::now());
    for pane in &mut f.panes {
        pane.terminal
            .lock()
            .unwrap()
            .put_bytes(b"simultaneous output");
        pane.push_projection();
    }
    let before: Vec<_> = f.panes.iter().map(|p| p.bridge.activity().1).collect();
    f.rt.update(Instant::now());
    for (index, pane) in f.panes.iter().enumerate() {
        assert!(pane.bridge.activity().1 > before[index]);
    }

    f.maximized = true;
    f.sync(1000.0);
    f.rt.update(Instant::now());
    let before: Vec<_> = f.panes.iter().map(|p| p.bridge.activity().1).collect();
    for _ in 0..3 {
        f.rt.update(Instant::now());
    }
    assert!(f.panes[0].bridge.activity().1 > before[0]);
    assert_eq!(f.panes[1].bridge.activity().1, before[1]);
    assert_eq!(f.panes[2].bridge.activity().1, before[2]);

    f.rt.set_root(harbor_widget::SizedBox::new(Size::ZERO).unwrap());
    f.rt.update(Instant::now());
    let before = f.panes[0].bridge.activity();
    let effects = f.rt.update(Instant::now());
    assert_eq!(f.panes[0].bridge.activity(), before);
    assert!(!effects.request_redraw);
}

#[test]
fn stale_observer_cannot_publish_after_visibility_or_registration_replacement() {
    let (f, [a, _, _]) = fixture();
    let layout = f.build_layout();
    let allocations = PaneAllocations::default();
    allocations.publish(Some(&layout));
    let draw = layout.leaves()[0].1;
    let old = allocations.observer(a, draw);
    allocations.publish(None);
    allocations.publish(Some(&layout));
    let mut rt = Runtime::new();
    rt.set_viewport(Viewport::new(100, 100, 1.0));
    rt.set_root(old.child(harbor_widget::ExternalSurface::new(draw)));
    rt.update(Instant::now());
    assert!(allocations.latest().is_empty());
    let wrong = allocations.observer(a, draw.checked_add(1).unwrap());
    rt.set_root(wrong.child(harbor_widget::ExternalSurface::new(draw)));
    rt.update(Instant::now());
    assert!(allocations.latest().is_empty());
    rt.set_root(
        allocations
            .observer(a, draw)
            .child(harbor_widget::ExternalSurface::new(draw)),
    );
    rt.update(Instant::now());
    assert_eq!(allocations.latest().len(), 1);
}

#[cfg(test)]
#[path = "pane_layout/gpu.rs"]
mod gpu;
