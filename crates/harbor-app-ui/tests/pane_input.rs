//! Mounted production workspace routing; not native desktop/IME acceptance.
use harbor_app::{
    command::{AppCommand, AppCommandRequest, PaneCommand},
    pane::layout::PaneLayout,
    tab_model::{PaneBinding, PaneId, ProgressState, RailItem, SessionId, TabId, TabSnapshot},
    terminal_view::{RemoteTerminalHandle, TerminalWidgetBridge},
    workspace::WorkspaceUiController,
};
use harbor_app_ui::workspace::tab_workspace;
use harbor_terminal::Terminal;
use harbor_terminal::render::TextMetrics;
use harbor_widget::{
    SplitAxis, SplitController,
    input::event::{
        ImePreedit, Key, KeyboardEvent, Modifiers, PointerButton, PointerEvent, PointerPhase,
        UiEvent,
    },
    layout::Point,
    renderer::Viewport,
    runtime::Runtime,
    scene::primitive::ExternalDrawId,
};
use std::{
    io::{Read, Write},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::Instant,
};

struct Reader(mpsc::Receiver<()>);
impl Read for Reader {
    fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
        let _ = self.0.recv();
        Ok(0)
    }
}
#[derive(Clone)]
struct Writer(Arc<Mutex<Vec<u8>>>);
impl Write for Writer {
    fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(b);
        Ok(b.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

struct PaneEntry {
    binding: PaneBinding,
    terminal: Arc<Mutex<Terminal>>,
    bridge: TerminalWidgetBridge,
    handle: RemoteTerminalHandle,
    seq: u64,
    closed: bool,
}

impl PaneEntry {
    fn push_projection(&mut self) {
        self.seq += 1;
        let update = self.terminal.lock().unwrap().read_update(Instant::now());
        self.handle
            .apply_projection(self.seq, update.projection().clone(), true);
    }
}

struct Fixture {
    entries: Vec<PaneEntry>,
    outer_ratio: SplitController,
    inner_ratio: SplitController,
    active_index: usize,
    maximized: bool,
    ui: WorkspaceUiController,
    rt: Runtime,
    panes: Vec<PaneBinding>,
    bytes: Vec<Arc<Mutex<Vec<u8>>>>,
    readers: Vec<mpsc::Sender<()>>,
    gate: Arc<AtomicBool>,
    scale: f32,
}

fn metrics() -> TextMetrics {
    TextMetrics {
        cell_width: 8.0,
        line_height: 16.0,
        ..harbor_widget::runtime::DEFAULT_TEXT_METRICS
    }
}

impl Fixture {
    #[allow(clippy::arc_with_non_send_sync)]
    fn new(scale: f32) -> Self {
        let gate = Arc::new(AtomicBool::new(false));
        let allocs_slot: Arc<Mutex<Option<harbor_app::pane::layout::PaneAllocations>>> =
            Arc::new(Mutex::new(None));
        let mut bytes = Vec::new();
        let mut readers = Vec::new();
        let mut entries = Vec::new();
        let mut panes = Vec::new();
        for id in 1u64..=3 {
            let binding = PaneBinding {
                workspace: TabId(1),
                pane: PaneId(id),
                session: SessionId(id),
            };
            let data = Arc::new(Mutex::new(Vec::new()));
            let (tx, rx) = mpsc::channel();
            readers.push(tx);
            bytes.push(data.clone());
            let terminal = Arc::new(Mutex::new(Terminal::new_headless_with_io(
                12,
                30,
                Reader(rx),
                Writer(data),
                || true,
            )));
            let seq = Arc::new(AtomicU64::new(1));
            let event_term = Arc::clone(&terminal);
            let event_seq = Arc::clone(&seq);
            let event_allocs = Arc::clone(&allocs_slot);
            let slot: Arc<Mutex<Option<RemoteTerminalHandle>>> = Arc::new(Mutex::new(None));
            let slot_cb = Arc::clone(&slot);
            let (bridge, handle) = TerminalWidgetBridge::new_remote(
                ExternalDrawId::new(id),
                None,
                gate.clone(),
                Arc::new(move |ev| {
                    let geometry = event_allocs
                        .lock()
                        .unwrap()
                        .as_ref()
                        .and_then(|allocs| allocs.input_geometry(binding));
                    let update = {
                        let mut guard = event_term.lock().unwrap();
                        if let Some((target, m)) = geometry {
                            guard.set_input_geometry(target, &m);
                        }
                        let _ = guard.handle_event(ev);
                        assert!(
                            guard.wait_for_pty_writer_idle(std::time::Duration::from_secs(2)),
                            "test PTY writer thread did not drain"
                        );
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
            panes.push(binding);
            entries.push(PaneEntry {
                binding,
                terminal,
                bridge,
                handle,
                seq: 1,
                closed: false,
            });
        }
        let ui = WorkspaceUiController::new(Vec::new(), Some(entries[0].bridge.clone()), 1200.0);
        *allocs_slot.lock().unwrap() = Some(ui.pane_allocations.clone());
        let mut fixture = Self {
            entries,
            outer_ratio: SplitController::new(0.5),
            inner_ratio: SplitController::new(0.5),
            active_index: 0,
            maximized: false,
            ui,
            rt: Runtime::new(),
            panes,
            bytes,
            readers,
            gate,
            scale,
        };
        fixture.sync_ui();
        fixture.rt.set_viewport(Viewport::new(
            (1200.0 * scale) as u32,
            (700.0 * scale) as u32,
            scale,
        ));
        fixture
            .rt
            .set_root(tab_workspace(fixture.ui.clone(), false));
        fixture.rt.update(Instant::now());
        fixture.rt.request_focus(&fixture.ui.terminal_focus());
        fixture.geometry();
        fixture
    }

    fn leaf(&self, idx: usize) -> PaneLayout {
        PaneLayout::Leaf {
            binding: self.entries[idx].binding,
            bridge: self.entries[idx].bridge.clone(),
            exit_state: None,
        }
    }

    fn live_indices(&self) -> Vec<usize> {
        self.entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| (!e.closed).then_some(i))
            .collect()
    }

    fn visible_bindings(&self) -> Vec<PaneBinding> {
        if self.maximized {
            vec![self.entries[self.active_index].binding]
        } else {
            self.live_indices()
                .into_iter()
                .map(|i| self.entries[i].binding)
                .collect()
        }
    }

    fn active_binding(&self) -> Option<PaneBinding> {
        self.entries
            .get(self.active_index)
            .filter(|e| !e.closed)
            .map(|e| e.binding)
    }

    fn build_layout(&self) -> Option<PaneLayout> {
        let live = self.live_indices();
        if live.is_empty() {
            return None;
        }
        if self.maximized {
            return Some(self.leaf(self.active_index));
        }
        match live.as_slice() {
            [a] => Some(self.leaf(*a)),
            [a, b] => Some(PaneLayout::Split {
                path: Vec::new(),
                axis: SplitAxis::Horizontal,
                ratio: self.outer_ratio.clone(),
                first: Box::new(self.leaf(*a)),
                second: Box::new(self.leaf(*b)),
            }),
            [a, b, c] => Some(PaneLayout::Split {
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
            }),
            _ => panic!("unexpected live count"),
        }
    }

    fn sync_ui(&self) {
        let live = self.live_indices();
        if live.is_empty() {
            self.ui
                .sync_remote_panes(harbor_app::workspace::RemotePanesSync {
                    snapshots: Vec::new(),
                    groups: Vec::new(),
                    rail_order: Vec::new(),
                    active_bridge: None,
                    layout: None,
                    live_sessions: &[],
                    logical_width: 1200.0,
                });
            return;
        }
        let active = &self.entries[self.active_index];
        let snap = TabSnapshot {
            id: TabId(1),
            group_id: None,
            binding: active.binding,
            title: "routing".into(),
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
            pane_count: live.len(),
            maximized: self.maximized,
            broadcast_input: false,
            focused_pane_exited: false,
        };
        let sessions: Vec<SessionId> = live
            .iter()
            .map(|&i| self.entries[i].binding.session)
            .collect();
        self.ui
            .sync_remote_panes(harbor_app::workspace::RemotePanesSync {
                snapshots: vec![snap],
                groups: Vec::new(),
                rail_order: vec![RailItem::Tab(TabId(1))],
                active_bridge: Some(active.bridge.clone()),
                layout: self.build_layout(),
                live_sessions: &sessions,
                logical_width: 1200.0,
            });
    }

    fn geometry(&mut self) {
        self.rt.update(Instant::now());
        self.ui.publish_pane_input_metrics(
            self.scale,
            ((1200.0 * self.scale) as u32, (700.0 * self.scale) as u32),
            metrics(),
        );
    }

    fn terminal(&self, index: usize) -> Arc<Mutex<Terminal>> {
        Arc::clone(&self.entries[index].terminal)
    }

    fn point(&self, index: usize, col: usize, row: usize) -> Point {
        let rect = self
            .ui
            .pane_allocations()
            .into_iter()
            .find(|a| a.binding == self.panes[index])
            .unwrap()
            .rect;
        Point::new(
            rect.min.x + harbor_config::TEXT_PADDING + (col as f32 * 8.0 + 1.0) / self.scale,
            rect.min.y + harbor_config::TEXT_PADDING + (row as f32 * 16.0 + 1.0) / self.scale,
        )
    }

    fn pointer(&mut self, point: Point, phase: PointerPhase) {
        self.rt.dispatch(UiEvent::Pointer(PointerEvent::new(
            point,
            phase,
            PointerButton::Left,
            71,
        )));
    }

    fn execute_pane_command(&mut self, command: PaneCommand) {
        let live = self.live_indices();
        match command {
            PaneCommand::Focus(target) => {
                if let Some(pos) = self
                    .entries
                    .iter()
                    .position(|e| !e.closed && e.binding == target)
                {
                    self.active_index = pos;
                }
            }
            PaneCommand::Next => {
                if let Some(cur) = live.iter().position(|&i| i == self.active_index) {
                    self.active_index = live[(cur + 1) % live.len()];
                }
            }
            PaneCommand::Previous => {
                if let Some(cur) = live.iter().position(|&i| i == self.active_index) {
                    self.active_index = live[(cur + live.len() - 1) % live.len()];
                }
            }
            PaneCommand::Maximize => {
                self.maximized = !self.maximized;
            }
            PaneCommand::Close => {
                self.entries[self.active_index].closed = true;
                self.maximized = false;
                if let Some(&first) = self.live_indices().first() {
                    self.active_index = first;
                }
            }
            _ => {}
        }
    }

    fn reduce(&mut self) -> Vec<AppCommand> {
        let actions = self.ui.drain_actions();
        let mut seen = Vec::new();
        for request in actions {
            seen.push(request.command);
            if let AppCommand::Pane(command) = request.command {
                if !matches!(command, PaneCommand::Focus(_)) {
                    self.rt.cancel_active_input_ownership(Point::ZERO);
                }
                self.execute_pane_command(command);
                self.sync_ui();
                if !matches!(command, PaneCommand::Focus(_)) {
                    self.rt.request_focus(&self.ui.terminal_focus());
                }
            }
        }
        self.geometry();
        seen
    }

    fn chord(&mut self, key: char, shift: bool) {
        let modifiers = Modifiers {
            ctrl: true,
            shift,
            ..Default::default()
        };
        self.rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
            Key::Character(key),
            modifiers,
        )));
        self.rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_up(
            Key::Character(key),
            modifiers,
        )));
    }

    fn clear_bytes(&self) {
        for bytes in &self.bytes {
            bytes.lock().unwrap().clear();
        }
    }
}

#[test]
fn mixed_panes_focus_markers_commands_overrides_and_consumption() {
    for scale in [1.0, 1.5] {
        let mut f = Fixture::new(scale);
        for (index, marker) in ["ALPHA", "BETA", "GAMMA"].iter().enumerate() {
            let p = f.point(index, 0, 0);
            f.pointer(p, PointerPhase::Down);
            f.reduce();
            f.pointer(p, PointerPhase::Up);
            f.reduce();
            assert_eq!(f.active_binding(), Some(f.panes[index]));
            f.rt.dispatch(UiEvent::Keyboard(KeyboardEvent::Ime((*marker).into())));
            assert_eq!(*f.bytes[index].lock().unwrap(), marker.as_bytes());
        }
        f.clear_bytes();
        f.chord('{', true);
        assert_eq!(f.reduce(), [AppCommand::Pane(PaneCommand::Previous)]);
        assert_eq!(f.active_binding(), Some(f.panes[1]));
        f.chord('m', true);
        f.reduce();
        assert_eq!(f.visible_bindings(), [f.panes[1]]);
        f.chord('m', true);
        f.reduce();
        assert_eq!(f.visible_bindings().len(), 3);
        for (key, command) in [
            ('d', PaneCommand::SplitHorizontal),
            ('e', PaneCommand::SplitVertical),
            ('}', PaneCommand::Next),
        ] {
            f.chord(key, true);
            assert_eq!(f.ui.drain_actions()[0].command, AppCommand::Pane(command));
        }
        assert!(f.bytes.iter().all(|bytes| bytes.lock().unwrap().is_empty()));
        // Explicit close-tab override keeps tab meaning; removing pane-close avoids conflict.
        let settings = harbor_config::Settings {
            keybindings: harbor_config::RawKeybindings {
                entries: [
                    ("app.close-pane".into(), vec![]),
                    (
                        "app.close-active-tab".into(),
                        vec![harbor_config::RawKeybinding {
                            modifiers: vec!["ctrl".into()],
                            key: "w".into(),
                        }],
                    ),
                ]
                .into_iter()
                .collect(),
                valid: true,
            },
            ..Default::default()
        };
        f.ui.publish_keybindings(
            harbor_app::command::validate_keybindings(&settings.keybindings).unwrap(),
        );
        f.rt.update(Instant::now());
        f.chord('w', false);
        assert_eq!(
            f.ui.drain_actions(),
            [AppCommandRequest::shortcut(AppCommand::Tab(
                harbor_app::tab_rail::view::TabCommand::CloseActive
            ))]
        );
        assert!(f.bytes.iter().all(|bytes| bytes.lock().unwrap().is_empty()));
    }
}

#[test]
fn pointer_reporting_capture_and_wheel_are_pane_local_not_focus_local() {
    for scale in [1.0, 1.5] {
        let mut f = Fixture::new(scale);
        for index in 0..3 {
            f.terminal(index)
                .lock()
                .unwrap()
                .process_output(b"\x1b[?1002h\x1b[?1006h");
            f.entries[index].push_projection();
        }
        for index in 0..3 {
            f.clear_bytes();
            let p = f.point(index, 2, 1);
            f.pointer(p, PointerPhase::Down);
            f.reduce();
            assert_eq!(*f.bytes[index].lock().unwrap(), b"\x1b[<0;3;2M");
            assert!(f.rt.input().captor(71).is_some());
            let other = f.point((index + 1) % 3, 0, 0);
            f.pointer(other, PointerPhase::Move);
            assert!(
                f.bytes[(index + 1) % 3].lock().unwrap().is_empty(),
                "capture must beat hit test"
            );
            f.pointer(other, PointerPhase::Up);
            assert!(f.rt.input().captor(71).is_none());
            f.reduce();
            let before = f.bytes[index].lock().unwrap().len();
            f.pointer(p, PointerPhase::WheelLine { dx: 0.0, dy: 1.0 });
            assert!(f.bytes[index].lock().unwrap().len() > before);
            assert!(
                f.bytes
                    .iter()
                    .enumerate()
                    .all(|(i, b)| i == index || b.lock().unwrap().is_empty())
            );
        }
        // A committed allocation can move before the next render/Host resize
        // submission. The first hit must still use the new local origin.
        f.outer_ratio.set_ratio(0.4);
        f.rt.update(Instant::now());
        f.clear_bytes();
        let p = f.point(1, 2, 1);
        f.pointer(p, PointerPhase::Down);
        assert_eq!(*f.bytes[1].lock().unwrap(), b"\x1b[<0;3;2M");
        f.pointer(p, PointerPhase::Up);
        f.reduce();
        // Divider capture may never report into either adjacent terminal.
        f.clear_bytes();
        let a =
            f.ui.pane_allocations()
                .into_iter()
                .find(|a| a.binding == f.panes[0])
                .unwrap()
                .rect;
        let p = Point::new(a.max.x + 3.0, a.min.y + 25.0);
        f.pointer(p, PointerPhase::Down);
        f.pointer(Point::new(p.x + 20.0, p.y), PointerPhase::Move);
        f.pointer(p, PointerPhase::Up);
        assert!(f.bytes.iter().all(|b| b.lock().unwrap().is_empty()));
    }
}

#[test]
fn ime_capture_gate_focus_and_unmount_cancel_without_retargeting_late_commit() {
    let mut f = Fixture::new(1.0);
    let p = f.point(0, 0, 0);
    f.pointer(p, PointerPhase::Down);
    f.reduce();
    assert!(f.rt.input().captor(71).is_some());
    f.rt.dispatch(UiEvent::ImePreedit(ImePreedit::new(
        "compose",
        Some((7, 7)),
    )));
    assert!(f.terminal(0).lock().unwrap().preedit().is_some());
    f.rt.request_focus(&f.ui.pane_focus(f.panes[1]));
    f.reduce();
    assert!(f.rt.input().captor(71).is_none());
    assert!(f.terminal(0).lock().unwrap().preedit().is_none());
    f.rt.dispatch(UiEvent::Keyboard(KeyboardEvent::Ime("late".into())));
    assert!(f.bytes.iter().all(|b| b.lock().unwrap().is_empty()));
    let p = f.point(1, 0, 0);
    f.pointer(p, PointerPhase::Down);
    f.reduce();
    f.rt.dispatch(UiEvent::ImePreedit(ImePreedit::new("pending", None)));
    f.gate.store(true, std::sync::atomic::Ordering::Release);
    f.rt.cancel_active_input_ownership(Point::ZERO);
    f.rt.dispatch(UiEvent::Focus(
        harbor_widget::input::event::FocusEvent::Lost,
    ));
    assert!(f.rt.input().captor(71).is_none());
    assert!(
        f.terminal(1).lock().unwrap().preedit().is_none(),
        "gate cannot suppress lifecycle cancellation"
    );
    f.rt.set_root(harbor_widget::SizedBox::width(1.0).unwrap());
    assert!(f.terminal(1).lock().unwrap().preedit().is_none());
    assert!(f.bytes.iter().all(|b| b.lock().unwrap().is_empty()));
}

#[test]
fn pane_close_survivor_and_whole_tab_final_window_semantics() {
    let mut f = Fixture::new(1.0);
    let survivor = f.terminal(0);
    let identity = survivor.lock().unwrap().content_version().session;
    f.active_index = 1;
    f.sync_ui();
    f.rt.request_focus(&f.ui.terminal_focus());
    f.geometry();
    f.chord('w', false);
    assert_eq!(f.reduce(), [AppCommand::Pane(PaneCommand::Close)]);
    assert_eq!(f.active_binding(), Some(f.panes[0]));
    assert_eq!(survivor.lock().unwrap().content_version().session, identity);
    assert!(!survivor.lock().unwrap().is_session_closed());
    f.chord('w', true);
    let requests = f.ui.drain_actions();
    assert_eq!(
        requests[0].command,
        AppCommand::Tab(harbor_app::tab_rail::view::TabCommand::CloseActive)
    );
    assert!(f.bytes.iter().all(|b| b.lock().unwrap().is_empty()));
    assert_eq!(f.readers.len(), 3);
}

#[test]
fn selection_copy_scroll_and_scrollbar_stay_with_hit_pane() {
    let mut f = Fixture::new(1.5);
    for index in 0..3 {
        f.terminal(index)
            .lock()
            .unwrap()
            .process_output(b"\x1b[HABCDEFGHIJ");
        f.entries[index].push_projection();
    }
    let start = f.point(2, 0, 0);
    let end = f.point(2, 3, 0);
    f.pointer(start, PointerPhase::Down);
    f.reduce();
    f.pointer(end, PointerPhase::Move);
    f.pointer(end, PointerPhase::Up);
    f.reduce();
    assert_eq!(f.terminal(2).lock().unwrap().selection_text(), "ABCD");
    assert!(!f.terminal(0).lock().unwrap().has_non_empty_selection());
    assert!(!f.terminal(1).lock().unwrap().has_non_empty_selection());
    for index in 0..3 {
        for _ in 0..90 {
            f.terminal(index)
                .lock()
                .unwrap()
                .process_output(b"line\r\n");
        }
        f.entries[index].push_projection();
    }
    let p = f.point(1, 1, 1);
    f.pointer(p, PointerPhase::WheelLine { dx: 0.0, dy: 2.0 });
    assert!(f.terminal(1).lock().unwrap().screen().view_offset() > 0);
    assert_eq!(f.terminal(0).lock().unwrap().screen().view_offset(), 0);
    assert_eq!(f.terminal(2).lock().unwrap().screen().view_offset(), 0);
    let rect =
        f.ui.pane_allocations()
            .into_iter()
            .find(|a| a.binding == f.panes[0])
            .unwrap()
            .rect;
    let track = Point::new(rect.max.x - 3.0 / f.scale, rect.min.y + 40.0 / f.scale);
    f.pointer(track, PointerPhase::Down);
    f.pointer(track, PointerPhase::Up);
    f.reduce();
    assert!(f.terminal(0).lock().unwrap().screen().view_offset() > 0);
    assert_eq!(f.terminal(2).lock().unwrap().screen().view_offset(), 0);
    assert!(f.bytes.iter().all(|bytes| bytes.lock().unwrap().is_empty()));
}

#[test]
fn native_shifted_pane_cycle_is_consumed_once() {
    use harbor_widget::winit::WinitAdapter;
    use winit::{
        event::{ElementState, WindowEvent},
        keyboard::{Key as NativeKey, KeyLocation, ModifiersState},
    };
    let mut f = Fixture::new(1.0);
    let mut adapter = WinitAdapter::new();
    adapter.handle_event(
        &mut f.rt,
        &WindowEvent::ModifiersChanged((ModifiersState::CONTROL | ModifiersState::SHIFT).into()),
    );
    for (logical, command, index) in [("{", PaneCommand::Previous, 2), ("}", PaneCommand::Next, 0)]
    {
        for state in [ElementState::Pressed, ElementState::Released] {
            adapter.handle_keyboard_input(
                &mut f.rt,
                &NativeKey::Character(logical.into()),
                state,
                KeyLocation::Standard,
            );
        }
        assert_eq!(f.reduce(), [AppCommand::Pane(command)]);
        assert_eq!(f.active_binding(), Some(f.panes[index]));
        assert!(f.ui.drain_actions().is_empty());
        assert!(f.bytes.iter().all(|bytes| bytes.lock().unwrap().is_empty()));
    }
    // Defaults use shifted logical symbols, without changing explicit key semantics.
    let settings = harbor_config::RawKeybindings {
        entries: [(
            "app.next-pane".into(),
            vec![harbor_config::RawKeybinding {
                modifiers: vec!["ctrl".into(), "shift".into()],
                key: "]".into(),
            }],
        )]
        .into(),
        valid: true,
    };
    f.ui.publish_keybindings(harbor_app::command::validate_keybindings(&settings).unwrap());
    f.rt.update(Instant::now());
    for logical in ["}", "]"] {
        for state in [ElementState::Pressed, ElementState::Released] {
            adapter.handle_keyboard_input(
                &mut f.rt,
                &NativeKey::Character(logical.into()),
                state,
                KeyLocation::Standard,
            );
        }
        let actions = f.ui.drain_actions();
        if logical == "}" {
            assert!(actions.is_empty());
        } else {
            assert_eq!(
                actions,
                [AppCommandRequest::shortcut(AppCommand::Pane(
                    PaneCommand::Next
                ))]
            );
        }
    }
    f.clear_bytes();
    adapter.handle_event(
        &mut f.rt,
        &WindowEvent::ModifiersChanged(ModifiersState::SHIFT.into()),
    );
    for state in [ElementState::Pressed, ElementState::Released] {
        adapter.handle_keyboard_input(
            &mut f.rt,
            &NativeKey::Character("{".into()),
            state,
            KeyLocation::Standard,
        );
    }
    assert_eq!(*f.bytes[0].lock().unwrap(), b"{");
    assert!(f.ui.drain_actions().is_empty());
}

#[test]
fn unfocused_pane_exit_preserves_actual_runtime_focus_without_request() {
    for focus in ["terminal-handle", "terminal-click", "rail", "editor"] {
        let mut f = Fixture::new(1.0);
        match focus {
            "terminal-click" => {
                let p = f.point(0, 0, 0);
                f.pointer(p, PointerPhase::Down);
                f.reduce();
                f.pointer(p, PointerPhase::Up);
                f.reduce();
            }
            "rail" => {
                f.rt.request_focus(&f.ui.tabs().tab_focus(f.panes[2].workspace).unwrap());
            }
            "editor" => {
                f.ui.open_search(f.panes[2].session);
                f.rt.request_focus(&f.ui.search_focus());
            }
            _ => {}
        }
        f.geometry();
        f.ui.drain_actions();
        let before = f.rt.input().focused();
        f.entries[1].closed = true;
        // Production PreserveRail path: publish the new projection, reconcile, no focus request.
        f.sync_ui();
        f.geometry();
        if focus.starts_with("terminal") {
            for ch in "SURVIVOR".chars() {
                f.rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
                    Key::Character(ch),
                    Modifiers::default(),
                )));
                f.rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_up(
                    Key::Character(ch),
                    Modifiers::default(),
                )));
            }
        } else {
            f.rt.dispatch(UiEvent::Keyboard(KeyboardEvent::Ime("SURVIVOR".into())));
        }
        if focus.starts_with("terminal") {
            assert_eq!(*f.bytes[0].lock().unwrap(), b"SURVIVOR");
        } else {
            assert_eq!(f.rt.input().focused(), before, "{focus} focus moved");
            assert!(
                f.bytes.iter().all(|bytes| bytes.lock().unwrap().is_empty()),
                "{focus} focus stolen"
            );
            if focus == "editor" {
                assert_eq!(f.ui.search_query().unwrap().1, "SURVIVOR");
            }
        }
    }
}

#[test]
fn programmatic_pane_focus_forwards_tab_and_shift_tab_to_focused_pane_pty() {
    let mut f = Fixture::new(1.0);
    f.active_index = 1;
    f.sync_ui();
    f.rt.request_focus(&f.ui.pane_focus(f.panes[1]));
    f.geometry();
    let focused =
        f.rt.input()
            .focused()
            .expect("pane_focus focuses the pane terminal surface");

    f.rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Tab,
        Modifiers::default(),
    )));
    assert_eq!(f.rt.input().focused(), Some(focused));
    f.rt.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(
        Key::Tab,
        Modifiers {
            shift: true,
            ..Modifiers::default()
        },
    )));
    assert_eq!(f.rt.input().focused(), Some(focused));
    assert_eq!(f.bytes[1].lock().unwrap().as_slice(), b"\t\x1b[Z");
    assert!(f.bytes[0].lock().unwrap().is_empty());
    assert!(f.bytes[2].lock().unwrap().is_empty());
}

#[test]
fn split_pane_transfers_keyboard_focus_without_bouncing_to_previous_pane() {
    use harbor_widget::input::event::FocusEvent;

    // Counterexample: reproducing the buggy order (rebuild before request_focus)
    // restores focus onto the unmounted previous pane and emits a bounce-back
    // `PaneCommand::Focus(pane_0)` action.
    {
        let mut buggy = Fixture::new(1.0);
        buggy.entries[1].closed = true;
        buggy.entries[2].closed = true;
        buggy.sync_ui();
        buggy.rt.request_focus(&buggy.ui.terminal_focus());
        buggy.geometry();
        buggy.rt.dispatch(UiEvent::Focus(FocusEvent::Gained));
        buggy.ui.drain_actions();

        buggy.entries[1].closed = false;
        buggy.active_index = 1;
        buggy.sync_ui();
        // Buggy order: rebuild tree before arming pending_focus_handle.
        buggy.rt.update(Instant::now());
        assert_eq!(
            buggy.ui.drain_actions(),
            [AppCommandRequest::shortcut(AppCommand::Pane(
                PaneCommand::Focus(buggy.panes[0])
            ))]
        );
    }

    // Fixed order: request_focus before rebuild (`invalidate_external`).
    let mut f = Fixture::new(1.0);
    f.entries[1].closed = true;
    f.entries[2].closed = true;
    f.sync_ui();
    f.rt.request_focus(&f.ui.terminal_focus());
    f.geometry();
    f.rt.dispatch(UiEvent::Focus(FocusEvent::Gained));
    f.ui.drain_actions();
    f.clear_bytes();

    // Split 1 -> 2 panes (Pane 1 becomes active).
    f.entries[1].closed = false;
    f.active_index = 1;
    f.sync_ui();
    f.rt.request_focus(&f.ui.terminal_focus());
    f.geometry();
    assert!(
        f.ui.drain_actions().is_empty(),
        "focusing newly split pane 2 must not bounce focus back to pane 1"
    );
    f.rt.dispatch(UiEvent::Keyboard(KeyboardEvent::Ime("NEW2".into())));
    assert_eq!(*f.bytes[1].lock().unwrap(), b"NEW2");
    assert!(f.bytes[0].lock().unwrap().is_empty());

    // Split 2 -> 3 panes (Pane 2 becomes active).
    f.clear_bytes();
    f.entries[2].closed = false;
    f.active_index = 2;
    f.sync_ui();
    f.rt.request_focus(&f.ui.terminal_focus());
    f.geometry();
    assert!(
        f.ui.drain_actions().is_empty(),
        "focusing newly split pane 3 must not bounce focus back to pane 2"
    );
    f.rt.dispatch(UiEvent::Keyboard(KeyboardEvent::Ime("NEW3".into())));
    assert_eq!(*f.bytes[2].lock().unwrap(), b"NEW3");
    assert!(f.bytes[0].lock().unwrap().is_empty());
    assert!(f.bytes[1].lock().unwrap().is_empty());
}

#[test]
fn command_palette_split_transfers_keyboard_focus_to_new_pane() {
    use harbor_widget::input::event::FocusEvent;

    let mut f = Fixture::new(1.0);
    f.entries[1].closed = true;
    f.entries[2].closed = true;
    f.sync_ui();
    f.rt.request_focus(&f.ui.terminal_focus());
    f.geometry();
    f.rt.dispatch(UiEvent::Focus(FocusEvent::Gained));
    f.ui.drain_actions();
    f.clear_bytes();

    // Open Command Palette and move focus into it.
    let palette_focus = f.ui.open_palette();
    f.rt.request_focus(&palette_focus);
    f.geometry();

    // Simulate palette command admission closing palette and clearing palette focus
    // before `WorkspaceTopologyChanged` arrives with the newly split pane.
    let palette_gen = f.ui.store.state().read().popups.generation().unwrap();
    assert!(f.ui.close_palette(palette_gen));
    f.rt.clear_focus();

    f.entries[1].closed = false;
    f.active_index = 1;
    f.sync_ui();
    f.rt.request_focus(&f.ui.terminal_focus());
    f.geometry();

    assert!(
        f.ui.drain_actions().is_empty(),
        "palette-driven split must not emit a bounce-back focus command"
    );
    f.rt.dispatch(UiEvent::Keyboard(KeyboardEvent::Ime("PALETTE".into())));
    assert_eq!(*f.bytes[1].lock().unwrap(), b"PALETTE");
    assert!(f.bytes[0].lock().unwrap().is_empty());
}
