//! Thin frontend session proxy synchronizing workspace/terminal state over `harbor-ipc`.

mod commands;
mod ipc_slot;
mod pane_registry;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use anyhow::Result;
use harbor_app::command::resolve_keybindings;
use harbor_app::tab_manager::{PaneId, SessionId};
use harbor_app::workspace::{SearchScope, WorkspaceUiController};
use harbor_config::FontSettings;
use harbor_ipc::endpoint::PipeEndpoint;
use harbor_ipc::protocol::{
    ClientMessage, ConfigUpdateDto, HostEffectDto, PaneIdDto, PaneNodeDto, SearchOptionsDto,
    SearchScopeDto, SearchStatusDto, ServerMessage, SessionIdDto, SessionSearchSpansDto,
    TerminalProjectionDto, WorkspaceTopologyDto,
};

const SEARCH_BUSY_DELAY: Duration = Duration::from_millis(200);
use harbor_widget::effects::ControlFlowEffect;
use harbor_widget::layout::Point;
use harbor_widget::winit::{SharedGpu, WinitWindowHost};
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};

use crate::effects::merge_wait;
use crate::event::AppEvent;
use crate::ipc_client::PendingIpcConnection;
use crate::window_helpers::logical_window_width;
use ipc_slot::IpcSessionSlot;
use pane_registry::RemotePaneRegistry;

/// Coalesced same-pump external file drop batch waiting to be flushed over IPC.
#[derive(Clone, Debug, Eq, PartialEq)]
struct PendingFileDrop {
    pane_id: PaneIdDto,
    paths: Vec<String>,
}

/// Pure, unit-testable state machine for external file drag-and-drop coalescing and gating.
#[derive(Default)]
struct FileDropState {
    pending: Option<PendingFileDrop>,
}

impl FileDropState {
    fn hover(
        &self,
        blocked: bool,
        target: Option<PaneId>,
        pane_drag: &harbor_app::pane_drag::PaneDragController,
    ) -> bool {
        let next = if blocked { None } else { target };
        pane_drag.set_file_drop_pane(next)
    }

    fn cancel(&mut self, pane_drag: &harbor_app::pane_drag::PaneDragController) -> bool {
        self.pending = None;
        pane_drag.set_file_drop_pane(None)
    }

    fn drop_file(
        &mut self,
        blocked: bool,
        target: Option<PaneId>,
        path: PathBuf,
        pane_drag: &harbor_app::pane_drag::PaneDragController,
    ) -> bool {
        let highlight_changed = pane_drag.set_file_drop_pane(None);
        if blocked {
            self.pending = None;
            return highlight_changed;
        }
        let path_str = path.to_string_lossy().into_owned();
        if let Some(pending) = &mut self.pending {
            pending.paths.push(path_str);
            return highlight_changed;
        }
        let Some(PaneId(pane_raw)) = target else {
            return highlight_changed;
        };
        self.pending = Some(PendingFileDrop {
            pane_id: PaneIdDto(pane_raw),
            paths: vec![path_str],
        });
        highlight_changed
    }

    fn take_batch(&mut self) -> Option<PendingFileDrop> {
        let batch = self.pending.take()?;
        (!batch.paths.is_empty()).then_some(batch)
    }
}

/// Frontend proxy owning `TerminalRenderPipeline`s and IPC transport without local PTYs.
pub(crate) struct RemoteSessionCoordinator {
    ipc: IpcSessionSlot,
    panes: RemotePaneRegistry,
    pub(crate) workspace_ui: WorkspaceUiController,
    paste_confirmation: PasteConfirmationState,
    config_diagnostics: Vec<crate::diagnostics::DiagnosticConfigNotice>,
    search: RemoteSearchState,
    paste_image_path: bool,
    remote_ssh_sessions: HashSet<SessionIdDto>,
    clipboard_images_dir: PathBuf,
    file_drop: FileDropState,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum SearchBusyState {
    #[default]
    Idle,
    Pending(Instant),
    Published,
}

#[derive(Default)]
struct RemoteSearchState {
    highlighted_sessions: HashSet<SessionIdDto>,
    busy: SearchBusyState,
    last_total: usize,
    last_active_index: Option<usize>,
    pending_navigation: bool,
}

impl RemoteSearchState {
    fn format_position(active_index: Option<usize>, total: usize) -> String {
        if total == 0 {
            "No Result".to_owned()
        } else {
            let idx = active_index.map_or_else(|| "—".to_owned(), |i| (i + 1).to_string());
            format!("{idx} / {total}")
        }
    }

    fn format_searching_label(active_index: Option<usize>, total: usize) -> String {
        if total > 0 {
            format!(
                "Searching… · {}",
                Self::format_position(active_index, total)
            )
        } else {
            "Searching…".to_owned()
        }
    }

    fn clear(&mut self) -> Vec<SessionIdDto> {
        let stale = self.highlighted_sessions.drain().collect();
        self.busy = SearchBusyState::Idle;
        self.last_total = 0;
        self.last_active_index = None;
        stale
    }

    /// Returns `(published_label, next_deadline)`. Transitions `Pending -> Published`
    /// once the delay elapses so repeated timer ticks do not re-publish `"Searching…"`.
    fn advance_busy_timer(&mut self, now: Instant) -> (Option<String>, Option<Instant>) {
        let SearchBusyState::Pending(since) = self.busy else {
            return (None, None);
        };
        let deadline = since + SEARCH_BUSY_DELAY;
        if now >= deadline {
            self.busy = SearchBusyState::Published;
            let label = Self::format_searching_label(self.last_active_index, self.last_total);
            (Some(label), None)
        } else {
            (None, Some(deadline))
        }
    }

    fn apply_matches(
        &mut self,
        status: SearchStatusDto,
        active_index: Option<usize>,
        total: usize,
        next_sessions: HashSet<SessionIdDto>,
        now: Instant,
    ) -> (Vec<SessionIdDto>, String) {
        let stale = self
            .highlighted_sessions
            .difference(&next_sessions)
            .copied()
            .collect();
        self.highlighted_sessions = next_sessions;
        self.last_total = total;
        self.last_active_index = active_index;

        let label = match status {
            SearchStatusDto::InvalidRegex => {
                self.busy = SearchBusyState::Idle;
                "Invalid regex".to_owned()
            }
            SearchStatusDto::RegexTooLarge => {
                self.busy = SearchBusyState::Idle;
                "Regex too large".to_owned()
            }
            SearchStatusDto::TooLong => {
                self.busy = SearchBusyState::Idle;
                "Query exceeds 128 UTF-8 bytes".to_owned()
            }
            SearchStatusDto::Searching => match self.busy {
                SearchBusyState::Published => Self::format_searching_label(active_index, total),
                SearchBusyState::Pending(since)
                    if now.saturating_duration_since(since) >= SEARCH_BUSY_DELAY =>
                {
                    self.busy = SearchBusyState::Published;
                    Self::format_searching_label(active_index, total)
                }
                SearchBusyState::Pending(_) => Self::format_position(active_index, total),
                SearchBusyState::Idle => {
                    self.busy = SearchBusyState::Pending(now);
                    Self::format_position(active_index, total)
                }
            },
            SearchStatusDto::Partial => {
                self.busy = SearchBusyState::Idle;
                if total == 0 {
                    "partial/limited · 0".to_owned()
                } else {
                    format!(
                        "partial/limited · {}",
                        Self::format_position(active_index, total)
                    )
                }
            }
            SearchStatusDto::Idle | SearchStatusDto::Complete => {
                self.busy = SearchBusyState::Idle;
                Self::format_position(active_index, total)
            }
        };
        (stale, label)
    }
}

/// Declarative host side effects returned by IPC message and command handlers.
#[derive(Default)]
pub(super) struct HostEffects {
    focus: Option<harbor_widget::FocusHandle>,
    invalidate_external: bool,
    request_frame: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HostEffectStep {
    RequestFocus(harbor_widget::FocusHandle),
    InvalidateExternal,
    RequestFrame,
}

impl HostEffects {
    fn frame() -> Self {
        Self {
            request_frame: true,
            ..Self::default()
        }
    }

    fn invalidate() -> Self {
        Self {
            invalidate_external: true,
            ..Self::default()
        }
    }

    fn invalidate_and_frame() -> Self {
        Self {
            invalidate_external: true,
            request_frame: true,
            ..Self::default()
        }
    }

    fn focus_and_frame(focus: harbor_widget::FocusHandle) -> Self {
        Self {
            focus: Some(focus),
            request_frame: true,
            ..Self::default()
        }
    }

    fn apply(self, host: &mut WinitWindowHost, wait: &mut Option<ControlFlowEffect>) {
        // Request focus before `invalidate_external` so `EventRouter::pending_focus_handle`
        // is armed prior to the synchronous `runtime.update` / `clear_dead_targets` rebuild;
        // otherwise rebuilding a split unmounts the old pane and restores focus onto it,
        // firing `pane_focused` and bouncing focus back to the previous pane.
        self.apply_in_order(|step| match step {
            HostEffectStep::RequestFocus(focus) => {
                merge_wait(wait, host.request_focus(&focus).wait);
            }
            HostEffectStep::InvalidateExternal => {
                merge_wait(
                    wait,
                    host.invalidate_external(harbor_widget::effects::ExternalInvalidation::new())
                        .wait,
                );
            }
            HostEffectStep::RequestFrame => {
                merge_wait(wait, host.request_frame().wait);
            }
        });
    }

    fn apply_in_order(self, mut on_step: impl FnMut(HostEffectStep)) {
        if let Some(focus) = self.focus {
            on_step(HostEffectStep::RequestFocus(focus));
        }
        if self.invalidate_external {
            on_step(HostEffectStep::InvalidateExternal);
        }
        if self.request_frame {
            on_step(HostEffectStep::RequestFrame);
        }
    }
}

struct PasteConfirmationState {
    input_gate: Arc<AtomicBool>,
    pending: Option<(u64, SessionIdDto, String, bool)>,
}

impl PasteConfirmationState {
    fn new() -> Self {
        Self {
            input_gate: Arc::new(AtomicBool::new(false)),
            pending: None,
        }
    }

    fn input_gate(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.input_gate)
    }

    fn is_blocked(&self) -> bool {
        self.input_gate.load(Ordering::Acquire)
    }

    fn open(
        &mut self,
        generation: u64,
        session_id: SessionIdDto,
        raw_text: String,
        from_palette: bool,
    ) {
        self.input_gate.store(true, Ordering::Release);
        self.pending = Some((generation, session_id, raw_text, from_palette));
    }

    fn take_if_matching(&mut self, generation: u64) -> Option<(SessionIdDto, String, bool)> {
        let (pending_gen, sid, raw_text, from_palette) = self.pending.take()?;
        if pending_gen == generation {
            self.input_gate.store(false, Ordering::Release);
            Some((sid, raw_text, from_palette))
        } else {
            self.pending = Some((pending_gen, sid, raw_text, from_palette));
            None
        }
    }

    fn clear(&mut self, workspace_ui: &WorkspaceUiController) {
        self.pending = None;
        self.input_gate.store(false, Ordering::Release);
        workspace_ui.close_active_confirmation();
    }
}

impl RemoteSessionCoordinator {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_initial_connection(
        pending: PendingIpcConnection,
        endpoint: PipeEndpoint,
        gpu: Arc<SharedGpu>,
        format: wgpu::TextureFormat,
        surface_size: (u32, u32),
        backdrop_available: bool,
        logical_width: f64,
        event_proxy: EventLoopProxy<AppEvent>,
    ) -> Result<(Self, harbor_app::command::ResolvedKeybindings)> {
        let (ipc, initial) =
            IpcSessionSlot::from_initial_connection(pending, endpoint, event_proxy)?;
        let clipboard_images_dir =
            harbor_config::default_clipboard_images_dir(ipc.endpoint().instance_key.as_deref());
        let cleanup_dir = clipboard_images_dir.clone();
        let _ = std::thread::Builder::new()
            .name("harbor-clipboard-cleanup".into())
            .spawn(move || {
                crate::clipboard_image::cleanup_expired_images(&cleanup_dir, SystemTime::now());
            });
        let font_settings = FontSettings {
            family: initial.config.font_family.clone(),
            size: initial.config.font_size,
        };
        let resolved_keys = resolve_keybindings(&initial.config.raw_keybindings);
        let paste_confirmation = PasteConfirmationState::new();
        let panes = RemotePaneRegistry::new(
            &gpu,
            format,
            font_settings,
            backdrop_available,
            initial.topology.clone(),
            ipc.writer_handle(),
            paste_confirmation.input_gate(),
        )?;

        let mut coordinator = Self {
            ipc,
            panes,
            workspace_ui: WorkspaceUiController::new(Vec::new(), None, logical_width),
            paste_confirmation,
            config_diagnostics: Vec::new(),
            search: RemoteSearchState::default(),
            paste_image_path: initial.config.paste_image_path,
            remote_ssh_sessions: collect_remote_ssh_sessions(&initial.topology),
            clipboard_images_dir,
            file_drop: FileDropState::default(),
        };

        coordinator
            .ipc
            .send(&ClientMessage::SetBackdropAvailable(backdrop_available));
        coordinator.apply_workspace_snapshot(
            initial.topology,
            initial.sessions,
            initial.config,
            surface_size,
            logical_width,
        )?;

        Ok((coordinator, resolved_keys.keybindings))
    }

    pub(crate) fn config_diagnostics_snapshot(
        &self,
    ) -> Vec<crate::diagnostics::DiagnosticConfigNotice> {
        self.config_diagnostics.clone()
    }

    pub(crate) fn detach_and_close(&mut self) {
        self.paste_confirmation.clear(&self.workspace_ui);
        self.panes.clear_all_images();
        self.ipc.detach_and_close();
    }

    fn apply_workspace_snapshot(
        &mut self,
        topology: WorkspaceTopologyDto,
        sessions: Vec<harbor_ipc::protocol::SessionSnapshotDto>,
        config: ConfigUpdateDto,
        surface_size: (u32, u32),
        logical_width: f64,
    ) -> Result<harbor_app::scratchpad::ScratchpadSyncOutcome> {
        self.paste_confirmation.clear(&self.workspace_ui);
        self.clear_file_drop_highlight();
        self.remote_ssh_sessions = collect_remote_ssh_sessions(&topology);
        self.apply_config_dto(&config, false);
        let sync_outcome = self.panes.apply_workspace_snapshot(
            topology,
            sessions,
            surface_size,
            logical_width,
            &self.workspace_ui,
        )?;
        for (session_id, image_id, image_revision) in self.panes.collect_missing_image_requests() {
            self.ipc.send(&ClientMessage::RequestImageData {
                session_id,
                image_id,
                image_revision,
            });
        }
        Ok(sync_outcome)
    }

    fn apply_config_dto(&mut self, config: &ConfigUpdateDto, notify: bool) {
        self.paste_image_path = config.paste_image_path;
        let next_fonts = FontSettings {
            family: config.font_family.clone(),
            size: config.font_size,
        };
        self.panes.apply_config(next_fonts);
        let resolved = resolve_keybindings(&config.raw_keybindings);
        self.workspace_ui.publish_keybindings(resolved.keybindings);
        self.workspace_ui.publish_profiles(config.profiles.clone());
        self.workspace_ui
            .publish_appearance_config(config.appearance);
        self.workspace_ui.publish_terminal_palette(config.palette);
        self.config_diagnostics = map_config_diagnostics(&config.diagnostics);
        if notify && !config.diagnostics.is_empty() {
            let text = config
                .diagnostics
                .iter()
                .map(|(_, m)| m.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            self.workspace_ui.publish_configuration_notice(
                harbor_app::notifications::ConfigurationNoticeSource::Reload,
                Some(text),
            );
        }
    }

    pub(crate) fn active_window_title(&self) -> String {
        self.panes.active_window_title()
    }

    pub(crate) fn active_progress_state(&self) -> harbor_terminal::ProgressState {
        self.panes.active_progress_state()
    }

    fn is_file_drop_blocked(&self) -> bool {
        self.paste_confirmation.is_blocked() || self.workspace_ui.popup_is_open()
    }

    pub(crate) fn clear_file_drop_highlight(&mut self) -> bool {
        self.file_drop.cancel(self.workspace_ui.pane_drag())
    }

    pub(crate) fn handle_hovered_file(&mut self, pos: Option<Point>) -> bool {
        let target = pos.and_then(|p| self.workspace_ui.pane_drag().pane_at_point(p));
        self.file_drop.hover(
            self.is_file_drop_blocked(),
            target,
            self.workspace_ui.pane_drag(),
        )
    }

    pub(crate) fn handle_hovered_file_cancelled(&mut self) -> bool {
        self.clear_file_drop_highlight()
    }

    pub(crate) fn handle_dropped_file(&mut self, pos: Option<Point>, path: PathBuf) -> bool {
        let target = pos.and_then(|p| self.workspace_ui.pane_drag().pane_at_point(p));
        self.file_drop.drop_file(
            self.is_file_drop_blocked(),
            target,
            path,
            self.workspace_ui.pane_drag(),
        )
    }

    pub(crate) fn flush_pending_file_drop(&mut self) -> bool {
        let Some(batch) = self.file_drop.take_batch() else {
            return false;
        };
        self.ipc.send(&ClientMessage::DropPaths {
            pane_id: batch.pane_id,
            paths: batch.paths,
        });
        true
    }

    pub(crate) fn set_window_focused(&self, focused: bool) {
        self.ipc.send(&ClientMessage::SetWindowFocused(focused));
    }

    pub(crate) fn update_presentation(&self, host: &WinitWindowHost) -> bool {
        self.workspace_ui
            .tabs()
            .update_presentation(logical_window_width(host.window()))
    }

    pub(crate) fn set_backdrop_available(&mut self, available: bool) {
        if self.panes.set_backdrop_available(available) {
            self.ipc
                .send(&ClientMessage::SetBackdropAvailable(available));
        }
    }

    pub(crate) fn sync_pane_allocations(&mut self, host: &WinitWindowHost) -> Option<Instant> {
        self.panes
            .sync_pane_allocations(&self.workspace_ui, host, &self.ipc)
    }

    pub(crate) fn advance_timers(&mut self, now: Instant) -> (bool, Option<Instant>) {
        let (label, deadline) = self.search.advance_busy_timer(now);
        if let Some(label) = label {
            self.workspace_ui.publish_search_status(&label);
            (true, deadline)
        } else {
            (false, deadline)
        }
    }

    pub(crate) fn clear_all_search_highlights(&mut self) {
        for sid in self.search.clear() {
            self.panes.clear_highlight_spans(&sid);
        }
    }

    fn apply_search_matches(
        &mut self,
        status: SearchStatusDto,
        _active_session_id: Option<SessionIdDto>,
        active_index: Option<usize>,
        total: usize,
        session_spans: Vec<SessionSearchSpansDto>,
        now: Instant,
    ) {
        let mut next_sessions = HashSet::with_capacity(session_spans.len());
        for entry in session_spans {
            next_sessions.insert(entry.session_id);
            self.panes
                .set_highlight_spans(&entry.session_id, entry.spans);
        }
        let (stale_sessions, label) =
            self.search
                .apply_matches(status, active_index, total, next_sessions, now);
        for stale in stale_sessions {
            self.panes.clear_highlight_spans(&stale);
        }
        self.workspace_ui.publish_search_status(&label);
    }

    pub(crate) fn send_current_search_query(
        &mut self,
        step: Option<harbor_ipc::protocol::SearchStepDto>,
    ) {
        let Some((source, query)) = self.workspace_ui.search_query() else {
            return;
        };
        let Some((options, scope)) = self.workspace_ui.search_options() else {
            return;
        };
        if query.is_empty() {
            self.clear_all_search_highlights();
            self.workspace_ui.publish_search_status("No Result");
        }
        let target_session = self
            .panes
            .active_session_id()
            .unwrap_or(SessionIdDto(source.0));
        let ipc_scope = match scope {
            SearchScope::CurrentPane => SearchScopeDto::CurrentPane,
            SearchScope::CurrentTab => SearchScopeDto::CurrentTab,
            SearchScope::AllTabs => SearchScopeDto::AllTabs,
        };
        self.ipc.send(&ClientMessage::SearchQuery {
            session_id: target_session,
            query: (!query.is_empty()).then_some(query),
            options: SearchOptionsDto {
                case_sensitive: options.case_sensitive,
                regex: options.regex,
            },
            scope: ipc_scope,
            step,
        });
    }

    pub(crate) fn apply_server_message(
        &mut self,
        msg: ServerMessage,
        host: &mut WinitWindowHost,
        event_loop: &ActiveEventLoop,
    ) -> Option<ControlFlowEffect> {
        let mut wait = None;
        let now = Instant::now();
        let surface = host.viewport().physical_size;
        let logical_w = logical_window_width(host.window());
        let mut effects = HostEffects::default();

        match msg {
            ServerMessage::WorkspaceSnapshot {
                topology,
                sessions,
                config,
            } => {
                self.workspace_ui.set_disconnected(None);
                if let Err(err) =
                    self.apply_workspace_snapshot(topology, sessions, config, surface, logical_w)
                {
                    tracing::warn!(%err, "failed to apply workspace snapshot");
                }
                host.window().set_title(&self.active_window_title());
                effects = HostEffects {
                    focus: (!self.workspace_ui.popup_is_open())
                        .then(|| self.workspace_ui.terminal_focus()),
                    invalidate_external: true,
                    request_frame: true,
                };
            }
            ServerMessage::WorkspaceTopologyChanged(topology) => {
                let preserve_search =
                    self.search.pending_navigation && self.workspace_ui.search_query().is_some();
                self.search.pending_navigation = false;
                self.clear_file_drop_highlight();
                self.remote_ssh_sessions = collect_remote_ssh_sessions(&topology);
                let sp_sync = self.panes.apply_topology_changed(
                    topology,
                    surface,
                    logical_w,
                    &self.workspace_ui,
                );
                if preserve_search && let Some(active) = self.panes.active_session_id() {
                    self.workspace_ui
                        .retarget_search_source(SessionId(active.0));
                }
                host.window().set_title(&self.active_window_title());
                let focus = if sp_sync.became_expanded {
                    Some(self.workspace_ui.scratchpad_focus())
                } else if sp_sync.closed_or_lost {
                    Some(self.workspace_ui.terminal_focus())
                } else if self.workspace_ui.scratchpad().is_expanded() || preserve_search {
                    None
                } else {
                    Some(self.workspace_ui.terminal_focus())
                };
                effects = HostEffects {
                    focus,
                    invalidate_external: true,
                    request_frame: true,
                };
            }
            ServerMessage::TerminalUpdate {
                session_id,
                update_id,
                projection,
            } => {
                if let Some(entry) = self.panes.get(&session_id) {
                    let prev = entry.remote.latest_snapshot();
                    match TerminalProjectionDto::into_projection(projection, prev.as_deref(), now) {
                        Ok((proj, blink)) => {
                            let missing = entry
                                .remote
                                .take_missing_image_requests(&proj.image_placements);
                            entry.remote.apply_projection(update_id, proj, blink);
                            for (image_id, image_revision) in missing {
                                self.ipc.send(&ClientMessage::RequestImageData {
                                    session_id,
                                    image_id,
                                    image_revision,
                                });
                            }
                            effects = HostEffects::invalidate();
                        }
                        Err(err) => {
                            tracing::debug!(%err, "delta apply failed; requesting full sync");
                            self.ipc
                                .send(&ClientMessage::RequestFullSync { session_id });
                        }
                    }
                }
            }
            ServerMessage::HostEffect(effect) => match effect {
                HostEffectDto::SetClipboard(text) => {
                    if let Ok(eff) = host.write_clipboard_checked(text) {
                        merge_wait(&mut wait, eff.wait);
                    }
                }
                HostEffectDto::OpenHyperlink(uri) => {
                    if let Err(err) = crate::hyperlink::open(&uri) {
                        tracing::warn!(%err, uri, "failed to open hyperlink");
                    }
                }
                HostEffectDto::SetWindowTitle(title) => {
                    host.window().set_title(&title);
                }
                HostEffectDto::Notice {
                    is_error: _,
                    message,
                } => {
                    self.workspace_ui.publish_configuration_notice(
                        harbor_app::notifications::ConfigurationNoticeSource::Operation,
                        Some(message),
                    );
                    effects = HostEffects::frame();
                }
                HostEffectDto::TerminalNotification { title, body } => {
                    self.workspace_ui.publish_terminal_notification(title, body);
                    effects = HostEffects::frame();
                }
            },
            ServerMessage::FocusWindow => {
                let window = host.window();
                window.set_minimized(false);
                window.set_visible(true);
                window.focus_window();
                #[cfg(windows)]
                if let Some(hwnd) = crate::chrome::win32_hwnd(window) {
                    unsafe {
                        let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(
                            windows::Win32::Foundation::HWND(hwnd as *mut std::ffi::c_void),
                        );
                    }
                }
                effects = HostEffects::frame();
            }
            ServerMessage::LastTabClosed | ServerMessage::ServerQuitting => {
                self.ipc.close_from_server();
                event_loop.exit();
            }
            ServerMessage::ConfigReloaded(config) => {
                self.apply_config_dto(&config, true);
                effects = HostEffects::invalidate_and_frame();
            }
            ServerMessage::SearchMatches {
                session_id: _,
                status,
                active_session_id,
                active_index,
                total,
                session_spans,
            } => {
                self.apply_search_matches(
                    status,
                    active_session_id,
                    active_index,
                    total,
                    session_spans,
                    now,
                );
                effects = HostEffects::frame();
            }
            ServerMessage::Pong { .. } => {}
            ServerMessage::TerminalImageData {
                session_id,
                image_id,
                image_revision,
                image,
            } => {
                if self.panes.apply_image_data(
                    session_id,
                    image_id,
                    image_revision,
                    image.width,
                    image.height,
                    image.rgba,
                ) {
                    effects = HostEffects::invalidate_and_frame();
                }
            }
            ServerMessage::TerminalImageEvict {
                session_id,
                image_ids,
            } => {
                if self.panes.evict_images(session_id, &image_ids) {
                    effects = HostEffects::invalidate_and_frame();
                }
            }
            ServerMessage::QuickSaveCaptured { result } => match result {
                Ok(draft) => {
                    if self.paste_confirmation.is_blocked()
                        || self.workspace_ui.confirmation_is_open()
                    {
                        self.ipc.send(&ClientMessage::CancelQuickSave);
                    } else {
                        let focus = self
                            .workspace_ui
                            .open_quick_save(harbor_app::QuickSaveDraft {
                                source: harbor_app::tab_manager::SessionId(draft.session_id.0),
                                launch: draft.launch,
                                project: draft.project,
                            });
                        effects = HostEffects::focus_and_frame(focus);
                    }
                }
                Err(err) => {
                    self.workspace_ui.publish_configuration_notice(
                        harbor_app::notifications::ConfigurationNoticeSource::QuickSave,
                        Some(err),
                    );
                    effects = HostEffects::frame();
                }
            },
            ServerMessage::QuickSaveFinished { generation, result } => {
                if let Some(focus) = self.workspace_ui.finish_quick_save(generation, result) {
                    effects = HostEffects::focus_and_frame(focus);
                }
            }
            ServerMessage::PendingResumes {
                records,
                open_overlay,
            } => {
                if self.paste_confirmation.is_blocked() || self.workspace_ui.confirmation_is_open()
                {
                    // Never stomp an active paste/OSC 52 confirmation overlay.
                } else {
                    let was_open = self.workspace_ui.resume_overlay_is_open();
                    let views = records
                        .into_iter()
                        .map(|r| harbor_app::resume_overlay::ResumeRecordView {
                            id: r.id,
                            escaped_command: r.escaped_command,
                            program: r.program,
                            arg_count: r.arg_count,
                            cwd: r.cwd,
                            report_time: r.report_time,
                            suspected_credentials: r.suspected_credentials,
                            warning: r.warning,
                        })
                        .collect();
                    if let Some((_gen, focus)) = self
                        .workspace_ui
                        .open_or_update_resume_overlay(views, open_overlay)
                    {
                        effects = HostEffects::focus_and_frame(focus);
                    } else if was_open && !self.workspace_ui.resume_overlay_is_open() {
                        effects = HostEffects::focus_and_frame(self.workspace_ui.terminal_focus());
                    }
                }
            }
        }
        effects.apply(host, &mut wait);
        wait
    }

    pub(crate) fn cancel_quick_save_on_focus_loss(&mut self) -> bool {
        if self.workspace_ui.cancel_quick_save_on_focus_loss() {
            self.ipc.send(&ClientMessage::CancelQuickSave);
            true
        } else {
            false
        }
    }

    pub(crate) fn handle_disconnect(
        &mut self,
        reason: String,
        host: &mut WinitWindowHost,
    ) -> Option<ControlFlowEffect> {
        if !self.ipc.handle_disconnect() {
            return None;
        }
        self.paste_confirmation.clear(&self.workspace_ui);
        self.workspace_ui.set_disconnected(Some(reason));
        let mut wait = host
            .request_focus(&self.workspace_ui.disconnect_focus())
            .wait;
        merge_wait(&mut wait, host.request_frame().wait);
        wait
    }

    pub(crate) fn restart_server_and_reattach(&mut self, host: &mut WinitWindowHost) -> Result<()> {
        let initial = self.ipc.restart_and_reattach()?;
        self.workspace_ui.set_disconnected(None);
        self.ipc.send(&ClientMessage::SetBackdropAvailable(
            self.panes.backdrop_available(),
        ));
        self.apply_workspace_snapshot(
            initial.topology,
            initial.sessions,
            initial.config,
            host.viewport().physical_size,
            logical_window_width(host.window()),
        )?;
        host.window().set_title(&self.active_window_title());
        Ok(())
    }
}

fn collect_remote_ssh_sessions(topology: &WorkspaceTopologyDto) -> HashSet<SessionIdDto> {
    fn walk(node: &PaneNodeDto, out: &mut HashSet<SessionIdDto>) {
        match node {
            PaneNodeDto::Leaf {
                session_id,
                is_remote_ssh,
                ..
            } => {
                if *is_remote_ssh {
                    out.insert(*session_id);
                }
            }
            PaneNodeDto::Split { first, second, .. } => {
                walk(first, out);
                walk(second, out);
            }
        }
    }
    let mut out = HashSet::new();
    for tab in &topology.tabs {
        walk(&tab.tree, &mut out);
    }
    out
}

fn map_config_diagnostics(
    diagnostics: &[(bool, String)],
) -> Vec<crate::diagnostics::DiagnosticConfigNotice> {
    diagnostics
        .iter()
        .map(|(is_err, msg)| crate::diagnostics::DiagnosticConfigNotice {
            level: if *is_err { "error" } else { "warning" },
            message: msg.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_config_diagnostics_preserves_error_and_warning_levels() {
        let mapped = map_config_diagnostics(&[
            (true, "bad font".to_owned()),
            (false, "fallback applied".to_owned()),
        ]);
        assert_eq!(mapped.len(), 2);
        assert_eq!(mapped[0].level, "error");
        assert_eq!(mapped[0].message, "bad font");
        assert_eq!(mapped[1].level, "warning");
        assert_eq!(mapped[1].message, "fallback applied");
    }

    #[test]
    fn file_drop_state_coalesces_batches_gates_modals_and_clears_highlights() {
        let drag = harbor_app::pane_drag::PaneDragController::new();
        let mut state = FileDropState::default();

        // 1. Hover sets highlight when unblocked, clears when blocked or outside panes.
        assert!(state.hover(false, Some(PaneId(2)), &drag));
        assert_eq!(*drag.file_drop_pane().read(), Some(PaneId(2)));
        assert!(state.hover(true, Some(PaneId(2)), &drag));
        assert_eq!(*drag.file_drop_pane().read(), None);
        assert!(state.hover(false, Some(PaneId(1)), &drag));
        assert!(state.hover(false, None, &drag));
        assert_eq!(*drag.file_drop_pane().read(), None);

        // 2. Modal-blocked and outside-pane drops produce no batch.
        assert!(!state.drop_file(true, Some(PaneId(2)), PathBuf::from(r"C:\a.txt"), &drag));
        assert_eq!(state.take_batch(), None);
        assert!(!state.drop_file(false, None, PathBuf::from(r"C:\a.txt"), &drag));
        assert_eq!(state.take_batch(), None);

        // 3. Same-pump multi-file drops coalesce onto the initial target pane and clear highlight.
        assert!(state.hover(false, Some(PaneId(2)), &drag));
        assert!(state.drop_file(false, Some(PaneId(2)), PathBuf::from(r"C:\a b.txt"), &drag));
        assert_eq!(*drag.file_drop_pane().read(), None);
        assert!(!state.drop_file(false, Some(PaneId(1)), PathBuf::from(r"C:\c.txt"), &drag));
        assert_eq!(
            state.take_batch(),
            Some(PendingFileDrop {
                pane_id: PaneIdDto(2),
                paths: vec![r"C:\a b.txt".to_owned(), r"C:\c.txt".to_owned()],
            })
        );
        assert_eq!(state.take_batch(), None);

        // 4. Cancel clears highlight and drops any pending batch.
        state.hover(false, Some(PaneId(3)), &drag);
        state.drop_file(false, Some(PaneId(3)), PathBuf::from(r"C:\d.txt"), &drag);
        state.hover(false, Some(PaneId(3)), &drag);
        assert!(state.cancel(&drag));
        assert_eq!(*drag.file_drop_pane().read(), None);
        assert_eq!(state.take_batch(), None);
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
            },
            false,
            harbor_ipc::protocol::WorkspaceTopologyDto {
                groups: Vec::new(),
                rail_order: Vec::new(),
                tabs: Vec::new(),
                active_tab: None,
                scratchpad: None,
            },
            Default::default(),
            Default::default(),
        )
        .expect("init remote pane registry");

        let before = registry.metrics();
        registry.apply_config(FontSettings {
            family: None,
            size: 24.0,
        });
        let after = registry.metrics();
        assert!(
            after.line_height > before.line_height,
            "font reload must update text metrics: before={}, after={}",
            before.line_height,
            after.line_height
        );
    }

    #[test]
    fn system_font_reload_updates_text_metrics_without_gpu() {
        let small = harbor_terminal::load_system_fonts(&FontSettings {
            family: None,
            size: 12.0,
        })
        .expect("load 12pt fonts");
        let large = harbor_terminal::load_system_fonts(&FontSettings {
            family: None,
            size: 24.0,
        })
        .expect("load 24pt fonts");
        let m1 = harbor_terminal::TextMetrics::from_font_metrics(small.font_metrics());
        let m2 = harbor_terminal::TextMetrics::from_font_metrics(large.font_metrics());
        assert!(m2.line_height > m1.line_height);
    }

    #[test]
    fn next_zoom_font_size_steps_clamps_and_resets() {
        use pane_registry::{FontZoomAction, next_zoom_font_size};

        assert_eq!(
            next_zoom_font_size(24.0, 24.0, FontZoomAction::In),
            Some(26.0)
        );
        assert_eq!(
            next_zoom_font_size(24.0, 24.0, FontZoomAction::Out),
            Some(22.0)
        );
        assert_eq!(
            next_zoom_font_size(143.0, 24.0, FontZoomAction::In),
            Some(144.0)
        );
        assert_eq!(next_zoom_font_size(144.0, 24.0, FontZoomAction::In), None);
        assert_eq!(
            next_zoom_font_size(7.0, 24.0, FontZoomAction::Out),
            Some(6.0)
        );
        assert_eq!(next_zoom_font_size(6.0, 24.0, FontZoomAction::Out), None);
        assert_eq!(
            next_zoom_font_size(30.0, 24.0, FontZoomAction::Reset),
            Some(24.0)
        );
        assert_eq!(next_zoom_font_size(24.0, 24.0, FontZoomAction::Reset), None);
    }

    #[test]
    #[ignore = "gpu: run the matching explicit test recipe"]
    fn gpu_remote_pane_registry_runtime_zoom_updates_metrics_and_clears_on_config_reload() {
        use pane_registry::FontZoomAction;

        let (device, queue) = crate::test_gpu::device();
        let baseline = FontSettings {
            family: None,
            size: 24.0,
        };
        let mut registry = RemotePaneRegistry::from_device_queue(
            device,
            queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            baseline.clone(),
            false,
            harbor_ipc::protocol::WorkspaceTopologyDto {
                groups: Vec::new(),
                rail_order: Vec::new(),
                tabs: Vec::new(),
                active_tab: None,
                scratchpad: None,
            },
            Default::default(),
            Default::default(),
        )
        .expect("init remote pane registry");

        let base_metrics = registry.metrics();
        assert!(registry.apply_font_zoom(FontZoomAction::In));
        assert_eq!(registry.font_size(), 26.0);
        assert_eq!(registry.runtime_font_size(), Some(26.0));
        assert!(registry.metrics().line_height > base_metrics.line_height);

        // Reloading config (even with identical baseline font.size) clears runtime zoom override.
        registry.apply_config(baseline.clone());
        assert_eq!(registry.font_size(), 24.0);
        assert_eq!(registry.runtime_font_size(), None);
        assert_eq!(registry.metrics().line_height, base_metrics.line_height);

        // Zoom out and explicit reset also restore baseline.
        assert!(registry.apply_font_zoom(FontZoomAction::Out));
        assert_eq!(registry.font_size(), 22.0);
        assert!(registry.apply_font_zoom(FontZoomAction::Reset));
        assert_eq!(registry.font_size(), 24.0);
        assert_eq!(registry.runtime_font_size(), None);
        assert!(!registry.apply_font_zoom(FontZoomAction::Reset));
    }

    #[test]
    fn paste_confirmation_state_clear_releases_input_gate_and_pending_payload() {
        use std::sync::atomic::Ordering;
        let mut state = PasteConfirmationState::new();
        let gate = state.input_gate();
        assert!(!gate.load(Ordering::Acquire));

        state.open(7, SessionIdDto(1), "line1\nline2".into(), true);
        assert!(gate.load(Ordering::Acquire));
        assert!(state.take_if_matching(6).is_none());
        assert!(gate.load(Ordering::Acquire));

        let ui = WorkspaceUiController::new(Vec::new(), None, 800.0);
        state.clear(&ui);
        assert!(!gate.load(Ordering::Acquire));
        assert!(state.take_if_matching(7).is_none());
    }

    #[test]
    fn host_effects_apply_in_order_requests_focus_before_invalidate_external() {
        let focus = harbor_widget::FocusHandle::new();
        let mut steps = Vec::new();
        let effects = HostEffects {
            focus: Some(focus),
            invalidate_external: true,
            request_frame: true,
        };
        effects.apply_in_order(|step| steps.push(step));
        assert_eq!(
            steps,
            [
                HostEffectStep::RequestFocus(focus),
                HostEffectStep::InvalidateExternal,
                HostEffectStep::RequestFrame,
            ]
        );
    }

    mod gpu {
        use super::*;
        use harbor_ipc::protocol::{
            PaneIdDto, PaneNodeDto, SessionSnapshotDto, SplitAxisDto, TabIdDto, TabSummaryDto,
            TerminalProjectionDto, WorkspaceTopologyDto,
        };
        use harbor_terminal::Terminal;

        fn leaf(pane: u64, session: u64) -> PaneNodeDto {
            PaneNodeDto::Leaf {
                pane_id: PaneIdDto(pane),
                session_id: SessionIdDto(session),
                is_remote_ssh: false,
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
                focused_pane: PaneIdDto(focused),
                maximized_pane: None,
                unread: false,
                command_status: None,
                progress: harbor_terminal::ProgressState::Hidden,
                program_status: None,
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
                },
                false,
                topology.clone(),
                Default::default(),
                Default::default(),
            )
            .expect("init remote pane registry");

            let sessions = (1..=8)
                .map(|id| session_snapshot(id, &format!("pane-{id}")))
                .collect();
            let ui = WorkspaceUiController::new(Vec::new(), None, 800.0);
            registry
                .apply_workspace_snapshot(topology.clone(), sessions, (800, 600), 800.0, &ui)
                .expect("apply snapshot");

            // Only active tab (Tab 1: sessions 1, 2) gets GPU render pipelines.
            assert_eq!(registry.attached_renderer_count(), 2);
            for sid in [1, 2] {
                assert!(registry.has_renderer(SessionIdDto(sid)));
            }
            for sid in 3..=8 {
                assert!(!registry.has_renderer(SessionIdDto(sid)));
            }

            // Adding a pane to an inactive tab must not instantiate a GPU pipeline.
            let mut with_extra_inactive = topology.clone();
            with_extra_inactive.tabs[2].tree =
                split(split(leaf(6, 6), leaf(7, 7)), split(leaf(8, 8), leaf(9, 9)));
            registry.apply_topology_changed(with_extra_inactive.clone(), (800, 600), 800.0, &ui);
            assert_eq!(registry.attached_renderer_count(), 2);
            assert!(!registry.has_renderer(SessionIdDto(9)));

            // Switching to Tab 2 detaches Tab 1 pipelines and lazily attaches Tab 2's 3 panes.
            let mut tab2_active = with_extra_inactive;
            tab2_active.active_tab = Some(TabIdDto(2));
            registry.apply_topology_changed(tab2_active.clone(), (800, 600), 800.0, &ui);
            assert_eq!(registry.attached_renderer_count(), 3);
            for sid in [1, 2, 6, 7, 8, 9] {
                assert!(!registry.has_renderer(SessionIdDto(sid)));
            }
            for sid in [3, 4, 5] {
                assert!(registry.has_renderer(SessionIdDto(sid)));
            }

            // Switching back to Tab 1 re-attaches cleanly while preserving cached projections.
            let mut tab1_active = tab2_active;
            tab1_active.active_tab = Some(TabIdDto(1));
            registry.apply_topology_changed(tab1_active, (800, 600), 800.0, &ui);
            assert_eq!(registry.attached_renderer_count(), 2);
            for sid in [1, 2] {
                assert!(registry.has_renderer(SessionIdDto(sid)));
                let entry = registry.get(&SessionIdDto(sid)).expect("pane exists");
                assert!(entry.remote.latest_projection().is_some());
            }
            for sid in 3..=9 {
                assert!(!registry.has_renderer(SessionIdDto(sid)));
            }
        }

        #[test]
        #[ignore = "gpu: run the matching explicit test recipe"]
        fn remote_pane_registry_single_swap_font_zoom_and_reload_updates_active_panes() {
            use pane_registry::FontZoomAction;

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
                },
                false,
                topology.clone(),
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
            registry
                .apply_workspace_snapshot(topology, sessions, (800, 600), 800.0, &ui)
                .expect("apply snapshot");

            let rev0 = registry.shared_resources().font_revision();
            let m0 = registry.metrics();

            // Font zoom performs a single atomic swap on shared resources.
            assert!(registry.apply_font_zoom(FontZoomAction::In));
            assert_eq!(registry.shared_resources().font_revision(), rev0 + 1);
            assert!(registry.metrics().line_height > m0.line_height);
            assert_eq!(registry.attached_renderer_count(), 2);
            assert!(!registry.has_renderer(SessionIdDto(3)));

            // Config reload also performs a single atomic swap and clears zoom override.
            registry.apply_config(FontSettings {
                family: None,
                size: 20.0,
            });
            assert_eq!(registry.shared_resources().font_revision(), rev0 + 2);
            assert_eq!(registry.font_size(), 20.0);
            assert_eq!(registry.runtime_font_size(), None);
            assert_eq!(registry.attached_renderer_count(), 2);
            assert!(!registry.has_renderer(SessionIdDto(3)));

            // Invalid font reload preserves prior shared resources, metrics, and active font size.
            let metrics_20 = registry.metrics();
            registry.apply_config(FontSettings {
                family: None,
                size: 0.0,
            });
            assert_eq!(registry.shared_resources().font_revision(), rev0 + 2);
            assert_eq!(registry.font_size(), 20.0);
            assert_eq!(registry.metrics().line_height, metrics_20.line_height);
        }

        #[test]
        fn remote_search_state_publishes_busy_status_once_per_delay_window() {
            let start = Instant::now();
            let mut search = RemoteSearchState::default();

            let (_, label) =
                search.apply_matches(SearchStatusDto::Searching, None, 0, HashSet::new(), start);
            assert_eq!(label, "No Result");
            assert_eq!(search.busy, SearchBusyState::Pending(start));

            let (busy, next_deadline) =
                search.advance_busy_timer(start + Duration::from_millis(50));
            assert_eq!(busy, None);
            assert_eq!(next_deadline, Some(start + SEARCH_BUSY_DELAY));

            let (busy, next_deadline) = search.advance_busy_timer(start + SEARCH_BUSY_DELAY);
            assert_eq!(busy.as_deref(), Some("Searching…"));
            assert_eq!(next_deadline, None);
            assert_eq!(search.busy, SearchBusyState::Published);

            // Subsequent timer ticks must not re-publish "Searching…".
            let (busy, next_deadline) = search.advance_busy_timer(start + Duration::from_secs(1));
            assert_eq!(busy, None);
            assert_eq!(next_deadline, None);

            // Completion resets the state to Idle.
            let (_, label) = search.apply_matches(
                SearchStatusDto::Complete,
                Some(0),
                2,
                HashSet::new(),
                start + Duration::from_secs(2),
            );
            assert_eq!(label, "1 / 2");
            assert_eq!(search.busy, SearchBusyState::Idle);
        }

        #[test]
        #[ignore = "gpu: run the matching explicit test recipe"]
        fn remote_pane_registry_retains_scratchpad_bridge_across_tab_switch_and_promote() {
            use harbor_ipc::protocol::ScratchpadSummaryDto;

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
                    progress: harbor_terminal::ProgressState::Hidden,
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
                },
                false,
                base_topology.clone(),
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
            // Hot reattach with existing server scratchpad starts minimized with live bridge/renderer.
            let sync = registry
                .apply_workspace_snapshot(base_topology.clone(), sessions, (800, 600), 800.0, &ui)
                .expect("apply snapshot");
            assert!(!sync.became_expanded);
            assert!(ui.scratchpad().is_minimized());
            assert!(registry.has_renderer(SessionIdDto(90)));
            let original_draw_id = registry.get(&SessionIdDto(90)).unwrap().draw_id;

            // Expand scratchpad, switch tabs, and verify draw_id and bridge survive.
            assert!(ui.scratchpad().expand());
            let mut tab2_active = base_topology.clone();
            tab2_active.active_tab = Some(TabIdDto(2));
            registry.apply_topology_changed(tab2_active.clone(), (800, 600), 800.0, &ui);
            assert!(ui.scratchpad().is_expanded());
            assert_eq!(
                registry.get(&SessionIdDto(90)).unwrap().draw_id,
                original_draw_id
            );
            assert!(registry.has_renderer(SessionIdDto(90)));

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
                registry.get(&SessionIdDto(90)).unwrap().draw_id,
                original_draw_id
            );
            assert!(registry.has_renderer(SessionIdDto(90)));
        }
    }
}
