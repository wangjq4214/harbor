//! Shared palette fixtures for sibling workspace suites.
use super::*;
pub(super) use harbor_app::command::{command_availability, validate_keybindings};
pub(super) use harbor_widget::{
    TextEditingController,
    effects::ClipboardEffect,
    input::event::{FocusEvent, ImePreedit},
};

pub(super) type Capture = Arc<Mutex<Vec<u8>>>;

pub(super) struct TestTab {
    pub id: TabId,
    pub session: SessionId,
    pub draw_id: ExternalDrawId,
    pub terminal: Arc<Mutex<Terminal>>,
    pub bridge: TerminalWidgetBridge,
    pub handle: RemoteTerminalHandle,
    pub live: bool,
    seq: u64,
}

impl TestTab {
    fn new(id: u64, bytes: &Capture) -> Self {
        #[allow(clippy::arc_with_non_send_sync)]
        let terminal = Arc::new(Mutex::new(Terminal::new_headless_with_io(
            4,
            20,
            std::io::empty(),
            Writer(bytes.clone()),
            || true,
        )));
        let draw_id = ExternalDrawId::new(id);
        let (bridge, handle) = remote_bridge_with_terminal(draw_id, Arc::clone(&terminal));
        Self {
            id: TabId(id),
            session: SessionId(id),
            draw_id,
            terminal,
            bridge,
            handle,
            live: true,
            seq: 1,
        }
    }

    fn snapshot(&self, active: bool) -> TabSnapshot {
        TabSnapshot {
            id: self.id,
            group_id: None,
            binding: PaneBinding {
                workspace: self.id,
                pane: PaneId(self.id.0),
                session: self.session,
            },
            title: "test".into(),
            unread: false,
            draw_id: self.draw_id,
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

    pub(super) fn sync_projection(&mut self) {
        self.seq += 1;
        sync_remote_projection(&self.terminal, &self.handle, self.seq);
    }
}

pub(super) struct TestTabs {
    tabs: Vec<TestTab>,
    active: Option<usize>,
    next_id: u64,
}

impl TestTabs {
    pub(super) fn new() -> Self {
        Self {
            tabs: Vec::new(),
            active: None,
            next_id: 1,
        }
    }

    pub(super) fn create_tab(&mut self, bytes: &Capture) -> TabId {
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.push(TestTab::new(id, bytes));
        self.active = Some(self.tabs.len() - 1);
        TabId(id)
    }

    pub(super) fn snapshots(&self) -> Vec<TabSnapshot> {
        self.tabs
            .iter()
            .enumerate()
            .map(|(idx, tab)| tab.snapshot(Some(idx) == self.active))
            .collect()
    }

    pub(super) fn active_bridge(&self) -> Option<TerminalWidgetBridge> {
        let idx = self.active?;
        self.tabs.get(idx).map(|tab| tab.bridge.clone())
    }

    pub(super) fn active_session_id(&self) -> Option<SessionId> {
        let idx = self.active?;
        self.tabs.get(idx).map(|tab| tab.session)
    }

    pub(super) fn active_id(&self) -> Option<TabId> {
        let idx = self.active?;
        self.tabs.get(idx).map(|tab| tab.id)
    }

    pub(super) fn active_terminal(&self) -> Option<Arc<Mutex<Terminal>>> {
        let idx = self.active?;
        self.tabs.get(idx).map(|tab| Arc::clone(&tab.terminal))
    }

    pub(super) fn sync_active_projection(&mut self) {
        if let Some(idx) = self.active
            && let Some(tab) = self.tabs.get_mut(idx)
        {
            tab.sync_projection();
        }
    }

    pub(super) fn set_active_live(&mut self, live: bool) {
        if let Some(idx) = self.active
            && let Some(tab) = self.tabs.get_mut(idx)
        {
            tab.live = live;
        }
    }

    pub(super) fn is_live(&self, session: SessionId) -> bool {
        self.tabs
            .iter()
            .any(|tab| tab.session == session && tab.live)
    }

    pub(super) fn close_active(&mut self) -> bool {
        let Some(idx) = self.active else {
            return true;
        };
        self.tabs.remove(idx);
        if self.tabs.is_empty() {
            self.active = None;
            return true;
        }
        self.active = Some(idx.min(self.tabs.len() - 1));
        false
    }

    pub(super) fn execute_tab_command(&mut self, command: TabCommand, bytes: &Capture) -> bool {
        match command {
            TabCommand::New => {
                self.create_tab(bytes);
                false
            }
            TabCommand::Next => {
                if let Some(idx) = self.active
                    && !self.tabs.is_empty()
                {
                    self.active = Some((idx + 1) % self.tabs.len());
                }
                false
            }
            TabCommand::Previous => {
                if let Some(idx) = self.active
                    && !self.tabs.is_empty()
                {
                    self.active = Some((idx + self.tabs.len() - 1) % self.tabs.len());
                }
                false
            }
            TabCommand::Numeric(index) => {
                let target = index.to_zero_based();
                if target < self.tabs.len() {
                    self.active = Some(target);
                }
                false
            }
            TabCommand::CloseActive => self.close_active(),
            _ => false,
        }
    }
}

pub(super) fn take_palette(
    controller: &WorkspaceUiController,
    request: AppCommandRequest,
    tabs: &TestTabs,
    input_blocked: bool,
) -> Result<(), &'static str> {
    controller.take_palette_request_with(
        request,
        &tabs.snapshots(),
        tabs.active_bridge().as_ref(),
        |id| tabs.is_live(id),
        input_blocked,
    )
}

pub(super) fn fixture() -> (TestTabs, WorkspaceUiController, Runtime, Capture) {
    let bytes = Arc::new(Mutex::new(Vec::new()));
    let mut tabs = TestTabs::new();
    tabs.create_tab(&bytes);
    let controller = WorkspaceUiController::new(tabs.snapshots(), tabs.active_bridge(), 1000.0);
    let mut runtime = mount(controller.clone(), 1000, 500);
    runtime.request_focus(&controller.terminal_focus());
    (tabs, controller, runtime, bytes)
}

pub(super) fn down(runtime: &mut Runtime, key: Key, modifiers: Modifiers) {
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_down(key, modifiers)));
}
pub(super) fn up(runtime: &mut Runtime, key: Key, modifiers: Modifiers) {
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::key_up(key, modifiers)));
}
pub(super) fn tap(runtime: &mut Runtime, key: Key) {
    down(runtime, key, Modifiers::default());
    up(runtime, key, Modifiers::default());
}
pub(super) fn open(controller: &WorkspaceUiController, runtime: &mut Runtime) {
    let mods = Modifiers {
        ctrl: true,
        shift: true,
        ..Modifiers::default()
    };
    down(runtime, Key::Character('P'), mods);
    let actions = controller.drain_actions();
    assert_eq!(
        actions,
        [AppCommandRequest::shortcut(AppCommand::OpenCommandPalette)]
    );
    let focus = controller.open_palette();
    runtime.request_focus(&focus);
    let effects = runtime.update(Instant::now());
    assert_eq!(
        effects.ime.expect("query IME destination").allowed,
        Some(true)
    );
    up(runtime, Key::Character('P'), mods);
    assert!(runtime.input().focused().is_some());
}
pub(super) fn input(controller: &WorkspaceUiController) -> TextEditingController {
    controller
        .store
        .state()
        .read()
        .popups
        .get::<palette::PaletteState>()
        .unwrap()
        .input
        .clone()
}
pub(super) fn replace(runtime: &mut Runtime, text: &str) {
    down(runtime, Key::Character('a'), ctrl());
    up(runtime, Key::Character('a'), ctrl());
    runtime.dispatch(UiEvent::Keyboard(KeyboardEvent::Ime(text.into())));
    runtime.update(Instant::now());
}
pub(super) fn painted(runtime: &Runtime) -> String {
    let delta = runtime.pending_delta().unwrap();
    // Added and modified items are separate lists, not a single paint-order stream.
    let mut items: Vec<_> = delta.added.iter().chain(&delta.modified).collect();
    items.sort_by_key(|item| item.paint_order);
    items
        .iter()
        .filter_map(|item| item.primitive.text_run().map(|(text, ..)| text))
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) fn take_one(controller: &WorkspaceUiController) -> AppCommandRequest {
    let actions = controller.drain_actions();
    assert_eq!(actions.len(), 1, "exactly one typed request");
    actions[0]
}

pub(super) fn palette_geometry(runtime: &Runtime) -> (Rect, Rect) {
    let delta = runtime.pending_delta().unwrap();
    let items: Vec<_> = delta.added.iter().chain(&delta.modified).collect();
    let panel = items
        .iter()
        .find_map(|item| match item.primitive {
            Primitive::Backdrop {
                rect,
                material: Some(_),
                ..
            } => Some(rect),
            _ => None,
        })
        .expect("palette panel");
    let selected_row = items
        .iter()
        .find_map(|item| match item.primitive {
            Primitive::Quad {
                rect,
                paint: harbor_widget::Paint::Solid(color),
                corner_radii,
            } if corner_radii == [12.0; 4] && color.a > 0.0 => Some(rect),
            _ => None,
        })
        .expect("selected command row");
    (panel, selected_row)
}

pub(super) fn assert_palette_title_centered(
    runtime: &Runtime,
    row: Rect,
    title: &str,
    lines: usize,
) {
    let delta = runtime.pending_delta().unwrap();
    let origin = delta
        .added
        .iter()
        .chain(&delta.modified)
        .find_map(|item| match &item.primitive {
            Primitive::Text { text, origin, .. }
                if text.as_ref() == title
                    || text
                        .strip_suffix('…')
                        .is_some_and(|prefix| !prefix.is_empty() && title.starts_with(prefix)) =>
            {
                Some(*origin)
            }
            _ => None,
        })
        .expect("command title is painted");
    let text_height = runtime.text_metrics().line_height * lines as f32;
    assert_eq!(
        origin.y,
        row.min.y + (row.size().height - text_height) / 2.0,
        "center the title without reserving a reason line: {title}",
    );
}

pub(super) fn row_surface(runtime: &Runtime, alpha: f32) -> Option<Rect> {
    let delta = runtime.pending_delta().unwrap();
    delta
        .added
        .iter()
        .chain(&delta.modified)
        .find_map(|item| match item.primitive {
            Primitive::Quad {
                rect,
                paint: harbor_widget::Paint::Solid(color),
                corner_radii,
            } if corner_radii == [12.0; 4] && color.a == alpha => Some(rect),
            _ => None,
        })
}

pub(super) fn row_pointer(runtime: &mut Runtime, position: Point, phase: PointerPhase) {
    runtime.dispatch(UiEvent::Pointer(PointerEvent::new(
        position,
        phase,
        PointerButton::Left,
        42,
    )));
    runtime.update(Instant::now());
}

pub(super) fn row_text_runs(runtime: &Runtime, row: Rect) -> Vec<(String, Point, Color)> {
    let (panel, _) = palette_geometry(runtime);
    let delta = runtime.pending_delta().unwrap();
    let mut runs: Vec<(String, Point, Color)> = delta
        .added
        .iter()
        .chain(&delta.modified)
        .filter(|item| item.clips.iter().any(|clip| clip.rect() == panel))
        .filter_map(|item| match &item.primitive {
            Primitive::Text {
                text,
                origin,
                color,
                ..
            } if origin.y >= row.min.y && origin.y < row.max.y => {
                Some((text.to_string(), *origin, *color))
            }
            _ => None,
        })
        .collect();
    runs.sort_by(|a, b| {
        a.1.y
            .total_cmp(&b.1.y)
            .then_with(|| a.1.x.total_cmp(&b.1.x))
    });
    assert!(!runs.is_empty(), "palette row text runs are painted");
    runs
}

pub(super) fn row_text(runtime: &Runtime, row: Rect, expected_color: Color) -> Vec<String> {
    let (panel, _) = palette_geometry(runtime);
    let delta = runtime.pending_delta().unwrap();
    let text: Vec<_> = delta
        .added
        .iter()
        .chain(&delta.modified)
        // Notifications can overlap the row; only inspect the palette's clipped content.
        .filter(|item| item.clips.iter().any(|clip| clip.rect() == panel))
        .filter_map(|item| match &item.primitive {
            Primitive::Text {
                text,
                origin,
                color,
                ..
            } if origin.y >= row.min.y && origin.y < row.max.y => {
                assert_eq!(*color, expected_color, "row text: {text}");
                Some(text.to_string())
            }
            _ => None,
        })
        .collect();
    assert!(!text.is_empty(), "palette row text is painted");
    text
}

pub(super) fn selected_result_viewport(runtime: &Runtime) -> (Rect, Rect) {
    let delta = runtime.pending_delta().unwrap();
    delta
        .added
        .iter()
        .chain(&delta.modified)
        .find_map(|item| match item.primitive {
            Primitive::Quad {
                rect,
                corner_radii: [12.0, 12.0, 12.0, 12.0],
                paint: harbor_widget::Paint::Solid(color),
            } if color.a > 0.0 => Some((
                rect,
                item.clips.last().expect("result viewport clip").rect(),
            )),
            _ => None,
        })
        .expect("selected result")
}

pub(super) fn palette_thumb(runtime: &Runtime) -> Option<Rect> {
    let delta = runtime.pending_delta().unwrap();
    delta
        .added
        .iter()
        .chain(&delta.modified)
        .find_map(|item| match item.primitive {
            Primitive::Quad {
                rect,
                paint: harbor_widget::Paint::Solid(color),
                corner_radii: [r, ..],
            } if r == 3.0 && (color.a == 0.35 || color.a == 0.6) => Some(rect),
            _ => None,
        })
}
