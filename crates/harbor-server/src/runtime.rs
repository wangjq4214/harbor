//! Main `harbor-server` event loop, Named Pipe listener, and single-client session coordinator.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use harbor_ipc::PROTOCOL_VERSION;
use harbor_ipc::codec::{read_message, write_message};
use harbor_ipc::endpoint::{PipeEndpoint, resolve_pipe_name_with_overrides};
use harbor_ipc::protocol::{
    ClientMessage, ConfigUpdateDto, ConnectMode, ControlRequest, ControlResponse, HandshakeOutcome,
    HostEffectDto, ServerMessage, ServerStatusDto, SessionIdDto,
};
use harbor_ipc::transport::{
    PipeListener, PipeStream, PipeWriter, server_read_hello, server_send_hello,
};

use crate::config_watch::ServerConfigWatch;
use crate::updater::coordinator::{UpdateCoordinator, UpdateWorkerEvent, from_channel_dto};
use crate::workspace::ServerWorkspace;

/// Environment variable disabling the system tray icon in headless server runs.
pub const NO_TRAY_ENV_VAR: &str = "HARBOR_SERVER_NO_TRAY";

const MAX_CONCURRENT_CONTROL_WORKERS: usize = 16;

#[derive(Clone)]
struct ControlWorkerPool {
    active: Arc<AtomicUsize>,
    max_workers: usize,
}

impl ControlWorkerPool {
    fn new(max_workers: usize) -> Self {
        Self {
            active: Arc::new(AtomicUsize::new(0)),
            max_workers,
        }
    }

    fn try_acquire(&self) -> Option<ControlWorkerPermit> {
        self.active
            .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                (current < self.max_workers).then_some(current + 1)
            })
            .ok()?;
        Some(ControlWorkerPermit {
            active: Arc::clone(&self.active),
        })
    }

    #[cfg(test)]
    fn active_count(&self) -> usize {
        self.active.load(Ordering::Acquire)
    }
}

struct ControlWorkerPermit {
    active: Arc<AtomicUsize>,
}

impl Drop for ControlWorkerPermit {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Configuration options for starting `harbor-server`.
#[derive(Clone, Debug)]
pub struct ServerOptions {
    pub instance_override: Option<String>,
    pub pipe_override: Option<String>,
    pub config_path_override: Option<PathBuf>,
    pub enable_tray: bool,
}

impl Default for ServerOptions {
    fn default() -> Self {
        Self {
            instance_override: None,
            pipe_override: None,
            config_path_override: None,
            enable_tray: true,
        }
    }
}

/// Control messages routed into the authoritative server event loop.
pub enum ServerControl {
    IncomingClient {
        stream: PipeStream,
        mode: ConnectMode,
        client_pid: u32,
        reply: mpsc::Sender<HandshakeOutcome>,
    },
    ControlRequest {
        request: ControlRequest,
        reply: mpsc::Sender<ControlResponse>,
    },
    ClientMessage {
        client_id: u64,
        message: Box<ClientMessage>,
    },
    ClientDisconnected {
        client_id: u64,
    },
    PtyOutput(SessionIdDto),
    PtyExited(SessionIdDto),
    ConfigChanged,
    TrayOpenOrFocus,
    TrayNewTab,
    TrayFocusSession(SessionIdDto),
    TrayCheckForUpdates,
    TraySwitchChannel(harbor_ipc::protocol::UpdateChannelDto),
    UpdateEvent(Box<UpdateWorkerEvent>),
    TrayQuit,
    Shutdown,
}

struct AttachedClient {
    id: u64,
    client_pid: u32,
    writer: PipeWriter,
    reader_thread: Option<JoinHandle<()>>,
    write_broken: bool,
}

impl AttachedClient {
    fn send(&mut self, msg: &ServerMessage) -> bool {
        if self.write_broken {
            return false;
        }
        if let Err(err) = write_message(&mut self.writer, msg) {
            tracing::warn!(%err, client_id = self.id, "failed to write IPC message to client");
            self.write_broken = true;
            return false;
        }
        true
    }

    fn close(mut self) {
        self.writer.close();
        if let Some(handle) = self.reader_thread.take() {
            let _ = handle.join();
        }
    }
}

/// Handle to an in-process running server instance (primarily for integration tests).
pub struct ServerHandle {
    pub pipe_name: String,
    control_tx: mpsc::Sender<ServerControl>,
    join_handle: Option<JoinHandle<Result<()>>>,
}

impl ServerHandle {
    pub fn shutdown(&self) {
        let _ = self.control_tx.send(ServerControl::Shutdown);
    }

    pub fn join(mut self) -> Result<()> {
        self.shutdown();
        if let Some(handle) = self.join_handle.take() {
            return handle
                .join()
                .map_err(|_| anyhow::anyhow!("server thread panicked"))?;
        }
        Ok(())
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        let _ = self.control_tx.send(ServerControl::Shutdown);
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

/// Spawns `harbor-server` on a background thread (useful for integration tests).
pub fn spawn_server_in_process(options: ServerOptions) -> Result<ServerHandle> {
    let endpoint = resolve_endpoint(&options);
    let pipe_name = endpoint.pipe_name.clone();
    let listener = Arc::new(PipeListener::bind(&pipe_name)?);
    let (control_tx, control_rx) = mpsc::channel();
    let loop_tx = control_tx.clone();
    let join_handle = thread::Builder::new()
        .name("harbor-server-main".into())
        .spawn(move || run_server_loop(listener, endpoint, options, loop_tx, control_rx))?;

    Ok(ServerHandle {
        pipe_name,
        control_tx,
        join_handle: Some(join_handle),
    })
}

/// Runs `harbor-server` synchronously on the calling thread until Quit or Shutdown.
pub fn run_server(options: ServerOptions) -> Result<()> {
    let endpoint = resolve_endpoint(&options);
    let listener = match PipeListener::bind(&endpoint.pipe_name) {
        Ok(listener) => Arc::new(listener),
        Err(harbor_ipc::IpcError::ServerAlreadyRunning(pipe)) => {
            tracing::info!(%pipe, "harbor-server already running for this instance");
            return Ok(());
        }
        Err(err) => return Err(err.into()),
    };

    let (control_tx, control_rx) = mpsc::channel();
    run_server_loop(listener, endpoint, options, control_tx, control_rx)
}

fn resolve_endpoint(options: &ServerOptions) -> PipeEndpoint {
    resolve_pipe_name_with_overrides(
        options.instance_override.as_deref(),
        options.pipe_override.as_deref(),
    )
}

struct ServerState {
    workspace: ServerWorkspace,
    updater: UpdateCoordinator,
    attached: Option<AttachedClient>,
    client_window_focused: bool,
    next_client_id: u64,
    control_tx: mpsc::Sender<ServerControl>,
    quitting: Arc<AtomicBool>,
    endpoint: PipeEndpoint,
    #[cfg(windows)]
    tray_handle: Option<crate::tray::TrayHandle>,
}

impl ServerState {
    fn has_writable_client(&self) -> bool {
        self.attached.as_ref().is_some_and(|c| !c.write_broken)
    }

    fn send(&mut self, msg: &ServerMessage) -> bool {
        let Some(client) = self.attached.as_mut() else {
            return false;
        };
        // Keep the reader half open after a write failure so buffered ClientMessages
        // (e.g. TerminalInput + Detach) finish draining before disconnect cleanup.
        client.send(msg)
    }

    fn send_error_notice(&mut self, message: String) {
        self.send(&ServerMessage::HostEffect(HostEffectDto::Notice {
            is_error: true,
            message,
        }));
    }

    fn send_all(&mut self, messages: &[ServerMessage]) -> bool {
        for msg in messages {
            if !self.send(msg) {
                return false;
            }
        }
        true
    }

    fn send_effects(&mut self, effects: Vec<HostEffectDto>) -> bool {
        for eff in effects {
            if !self.send(&ServerMessage::HostEffect(eff)) {
                return false;
            }
        }
        true
    }

    fn detach_client(&mut self) {
        self.client_window_focused = false;
        self.workspace.reset_client_image_sync();
        self.workspace.cancel_quick_save();
        if let Some(client) = self.attached.take() {
            client.close();
        }
    }

    fn broadcast_config_reload(&mut self, cfg: ConfigUpdateDto, updates: Vec<ServerMessage>) {
        if self.send(&ServerMessage::ConfigReloaded(cfg)) {
            self.send_all(&updates);
        }
    }

    fn send_topology_and_title(&mut self) -> bool {
        let topology = self.workspace.topology();
        let title = self.workspace.active_window_title();
        self.send(&ServerMessage::WorkspaceTopologyChanged(topology))
            && self.send(&ServerMessage::HostEffect(HostEffectDto::SetWindowTitle(
                title,
            )))
    }

    fn sync_session_to_client(&mut self, session_id: SessionIdDto, now: Instant) -> bool {
        let images = self
            .workspace
            .collect_session_image_sync_messages(session_id);
        if !self.send_all(&images) {
            return false;
        }
        if let Some(msg) = self.workspace.request_full_sync(session_id, now) {
            return self.send(&msg);
        }
        true
    }

    fn send_pending_resumes(&mut self) {
        let records = self.workspace.pending_resume_dtos();
        let open_overlay = !records.is_empty();
        self.send(&ServerMessage::PendingResumes {
            records,
            open_overlay,
        });
    }

    fn start_update_check(&mut self) {
        let settings = self.workspace.update_settings();
        if let Err(err) = self
            .updater
            .start_manual_check(settings, true, &self.control_tx)
        {
            self.send_update_notice(true, err);
        } else {
            self.send_update_status();
        }
    }

    fn start_update_channel_switch(&mut self, channel: harbor_ipc::protocol::UpdateChannelDto) {
        let settings = self.workspace.update_settings();
        if let Err(err) =
            self.updater
                .start_channel_switch(settings, from_channel_dto(channel), &self.control_tx)
        {
            self.send_update_notice(true, err);
        } else {
            self.send_update_status();
        }
    }

    fn handle_control_spawn(
        &mut self,
        result: anyhow::Result<harbor_ipc::protocol::ControlSpawnResult>,
        now: Instant,
        wrap: fn(harbor_ipc::protocol::ControlSpawnResult) -> ControlResponse,
    ) -> ControlResponse {
        match result {
            Ok(spawned) => {
                if self.has_writable_client() {
                    self.send_topology_and_title();
                    self.sync_session_to_client(spawned.session_id, now);
                }
                wrap(spawned)
            }
            Err(err) => ControlResponse::Error {
                message: format!("{err:#}"),
            },
        }
    }

    fn broadcast_topology_or_close(&mut self, changed: bool, last_closed: bool) {
        if last_closed {
            if let Some(mut client) = self.attached.take() {
                let _ = client.send(&ServerMessage::LastTabClosed);
                client.close();
            }
        } else if changed && self.has_writable_client() {
            self.send_topology_and_title();
        }
    }

    fn send_update_notice(&mut self, is_error: bool, message: String) {
        self.send(&ServerMessage::HostEffect(HostEffectDto::UpdateNotice {
            is_error,
            message,
        }));
    }

    fn send_update_status(&mut self) {
        let available = self.updater.available_summary();
        let busy = self.updater.is_busy();
        self.send(&ServerMessage::UpdateStatusChanged { available, busy });
    }

    fn handle_config_reload(&mut self, now: Instant, warn_on_error: bool) {
        match self.workspace.reload_config_from_disk(now) {
            Ok((cfg, updates)) => {
                self.updater
                    .on_config_reloaded(self.workspace.update_settings(), now);
                self.broadcast_config_reload(cfg, updates);
            }
            Err(err) => {
                if warn_on_error {
                    tracing::warn!(%err, "ignored invalid config.toml reload");
                }
                self.send_error_notice(format!("Configuration reload failed: {err:#}"));
            }
        }
    }

    fn handle_incoming_client(
        &mut self,
        mut stream: PipeStream,
        mode: ConnectMode,
        client_pid: u32,
        reply: mpsc::Sender<HandshakeOutcome>,
    ) {
        match mode {
            ConnectMode::ProbeStatus => {
                let status = ServerStatusDto {
                    server_pid: std::process::id(),
                    tab_count: self.workspace.tab_count(),
                    attached: self.attached.is_some(),
                    portable: self.endpoint.is_portable(),
                };
                let _ = server_send_hello(&mut stream, HandshakeOutcome::Status(status));
                let _ = reply.send(HandshakeOutcome::Status(status));
            }
            ConnectMode::RequestQuit => {
                let _ = server_send_hello(&mut stream, HandshakeOutcome::Quitting);
                let _ = reply.send(HandshakeOutcome::Quitting);
                let _ = self.control_tx.send(ServerControl::TrayQuit);
            }
            ConnectMode::Control => {
                unreachable!("control connections are handled directly by the accept thread");
            }
            ConnectMode::FocusOnly => {
                if self.send(&ServerMessage::FocusWindow) {
                    let _ = server_send_hello(&mut stream, HandshakeOutcome::FocusedExisting);
                    let _ = reply.send(HandshakeOutcome::FocusedExisting);
                } else {
                    let _ = server_send_hello(&mut stream, HandshakeOutcome::Accepted);
                    let _ = reply.send(HandshakeOutcome::Accepted);
                }
            }
            ConnectMode::Attach => {
                if self.send(&ServerMessage::FocusWindow) {
                    let _ = server_send_hello(&mut stream, HandshakeOutcome::FocusedExisting);
                    let _ = reply.send(HandshakeOutcome::FocusedExisting);
                    return;
                }
                if let Some(dead) = self.attached.take() {
                    dead.close();
                }

                if let Err(err) = self.workspace.ensure_default_tab(&self.control_tx) {
                    tracing::error!(%err, "failed to create default tab on attach");
                    let _ = server_send_hello(&mut stream, HandshakeOutcome::Quitting);
                    let _ = reply.send(HandshakeOutcome::Quitting);
                    return;
                }

                if server_send_hello(&mut stream, HandshakeOutcome::Accepted).is_err() {
                    let _ = reply.send(HandshakeOutcome::AlreadyAttached);
                    return;
                }
                let _ = reply.send(HandshakeOutcome::Accepted);

                let (mut reader, writer) = match stream.try_split() {
                    Ok(parts) => parts,
                    Err(err) => {
                        tracing::warn!(%err, "failed to split client pipe stream");
                        return;
                    }
                };
                let client_id = self.next_client_id;
                self.next_client_id += 1;
                let reader_tx = self.control_tx.clone();
                let reader_thread = thread::Builder::new()
                    .name(format!("harbor-server-client-{client_id}"))
                    .spawn(move || {
                        loop {
                            match read_message::<_, ClientMessage>(&mut reader) {
                                Ok(message) => {
                                    let is_detach = matches!(message, ClientMessage::Detach);
                                    if reader_tx
                                        .send(ServerControl::ClientMessage {
                                            client_id,
                                            message: Box::new(message),
                                        })
                                        .is_err()
                                    {
                                        break;
                                    }
                                    if is_detach {
                                        break;
                                    }
                                }
                                Err(_) => {
                                    let _ = reader_tx
                                        .send(ServerControl::ClientDisconnected { client_id });
                                    break;
                                }
                            }
                        }
                    })
                    .ok();

                let mut client = AttachedClient {
                    id: client_id,
                    client_pid,
                    writer,
                    reader_thread,
                    write_broken: false,
                };
                self.workspace.reset_client_image_sync();
                self.workspace.cancel_quick_save();
                let snapshot = self.workspace.build_workspace_snapshot(Instant::now());
                if client.send(&snapshot) {
                    self.attached = Some(client);
                    self.client_window_focused = true;
                    let images = self.workspace.collect_all_image_sync_messages();
                    if !self.send_all(&images) {
                        return;
                    }
                    let title = self.workspace.active_window_title();
                    self.send(&ServerMessage::HostEffect(HostEffectDto::SetWindowTitle(
                        title,
                    )));
                    let notices = self.workspace.take_pending_startup_notices();
                    if !notices.is_empty() {
                        self.send_effects(notices);
                    }
                    let pending = self.workspace.pending_resume_dtos();
                    if !pending.is_empty()
                        && self.workspace.resume_policy() != harbor_config::ResumePolicy::Deny
                    {
                        self.send(&ServerMessage::PendingResumes {
                            records: pending,
                            open_overlay: true,
                        });
                    }
                    self.send_update_status();
                    if let Some(confirm) = self.updater.pending_confirmation_dto() {
                        self.send(&ServerMessage::UpdateConfirmationRequested(confirm));
                    }
                } else {
                    client.close();
                }
            }
        }
    }

    fn handle_client_message(&mut self, client_id: u64, message: ClientMessage, now: Instant) {
        if self.attached.as_ref().is_none_or(|c| c.id != client_id) {
            return;
        }
        match message {
            ClientMessage::Detach => self.detach_client(),
            ClientMessage::QuitServer => {
                let _ = self.control_tx.send(ServerControl::TrayQuit);
            }
            ClientMessage::TerminalInput { session_id, event } => {
                match self.workspace.handle_terminal_input(session_id, event, now) {
                    Ok((updates, effects)) => {
                        if self.send_all(&updates) {
                            self.send_effects(effects);
                        }
                    }
                    Err(err) => {
                        tracing::warn!(%err, "terminal input error");
                    }
                }
            }
            ClientMessage::PasteText { session_id, text } => {
                if let Err(err) = self.workspace.handle_paste(session_id, &text) {
                    self.send_error_notice(format!("Paste failed: {err}"));
                }
            }
            ClientMessage::DropPaths { pane_id, paths } => {
                match self.workspace.handle_drop_paths(pane_id, &paths) {
                    Ok(changed) => {
                        self.broadcast_topology_or_close(changed, false);
                    }
                    Err(err) => {
                        self.send_error_notice(format!("Drop failed: {err}"));
                    }
                }
            }
            ClientMessage::PasteImagePath { session_id, path } => {
                if let Err(err) = self.workspace.handle_paste_image_path(session_id, &path) {
                    self.send_error_notice(format!("Clipboard image paste failed: {err}"));
                }
            }
            ClientMessage::ResizePanes(resizes) => {
                self.workspace.resize_panes(resizes);
            }
            ClientMessage::AcknowledgeUpdate {
                session_id,
                update_id,
            } => {
                self.workspace.acknowledge_update(session_id, update_id);
            }
            ClientMessage::RequestFullSync { session_id } => {
                self.sync_session_to_client(session_id, now);
            }
            ClientMessage::TabAction(action) => {
                match self.workspace.execute_tab_action(action, &self.control_tx) {
                    Ok((changed, last_closed)) => {
                        self.broadcast_topology_or_close(changed, last_closed);
                    }
                    Err(err) => {
                        self.send_error_notice(format!("Tab action failed: {err:#}"));
                    }
                }
            }
            ClientMessage::PaneAction(action) => {
                match self.workspace.execute_pane_action(action, &self.control_tx) {
                    Ok((changed, last_closed)) => {
                        self.broadcast_topology_or_close(changed, last_closed);
                    }
                    Err(err) => {
                        self.send_error_notice(format!("Pane action failed: {err:#}"));
                    }
                }
            }
            ClientMessage::ScratchpadAction(action) => {
                match self
                    .workspace
                    .execute_scratchpad_action(action, &self.control_tx)
                {
                    Ok((changed, spawned_session)) => {
                        self.broadcast_topology_or_close(changed, false);
                        if let Some(sid) = spawned_session {
                            self.sync_session_to_client(sid, now);
                        }
                    }
                    Err(err) => {
                        self.send_error_notice(format!("Scratchpad action failed: {err:#}"));
                    }
                }
            }
            ClientMessage::LaunchProfile {
                profile_id,
                in_new_tab,
                source_session,
                target_group,
            } => {
                if let Err(err) = self.workspace.launch_profile(
                    &profile_id,
                    in_new_tab,
                    source_session,
                    target_group,
                    &self.control_tx,
                ) {
                    self.send_error_notice(format!("Profile launch failed: {err:#}"));
                } else {
                    self.broadcast_topology_or_close(true, false);
                }
            }
            ClientMessage::SessionAction { session_id, action } => {
                let outcome = self
                    .workspace
                    .execute_session_action(session_id, action, now);
                if let Some(clear_sid) = outcome.clear_search_session
                    && !self.send(&crate::workspace::empty_search_matches(
                        clear_sid,
                        harbor_ipc::protocol::SearchStatusDto::Idle,
                    ))
                {
                    return;
                }
                if !self.send_all(&outcome.image_messages) {
                    return;
                }
                if let Some(m) = outcome.update
                    && !self.send(&m)
                {
                    return;
                }
                if !self.send_effects(outcome.effects) {
                    return;
                }
                self.broadcast_topology_or_close(outcome.topology_changed, false);
            }
            ClientMessage::SearchQuery {
                session_id,
                query,
                options,
                scope,
                step,
            } => {
                let outcome = self.workspace.search_query(
                    session_id,
                    query.as_deref(),
                    options,
                    scope,
                    step,
                    now,
                );
                self.send_all(&outcome.messages);
                self.broadcast_topology_or_close(outcome.topology_changed, false);
            }
            ClientMessage::ReloadConfiguration => self.handle_config_reload(now, false),
            ClientMessage::SetBackdropAvailable(available) => {
                let msgs = self.workspace.set_backdrop_available(available, now);
                self.send_all(&msgs);
            }
            ClientMessage::Ping { seq } => {
                self.send(&ServerMessage::Pong { seq });
            }
            ClientMessage::SetPaneGeometry(geometries) => {
                self.workspace.set_pane_geometries(geometries);
            }
            ClientMessage::RequestImageData {
                session_id,
                image_id,
                image_revision,
            } => {
                if let Some(msg) =
                    self.workspace
                        .handle_request_image_data(session_id, image_id, image_revision)
                {
                    self.send(&msg);
                }
            }
            ClientMessage::CaptureQuickSave { session_id } => {
                let result = self.workspace.capture_quick_save(session_id);
                self.send(&ServerMessage::QuickSaveCaptured { result });
            }
            ClientMessage::RefreshQuickSaveBaseline => {
                self.workspace.refresh_quick_save_baseline();
            }
            ClientMessage::CommitQuickSave {
                generation,
                profile,
            } => match self.workspace.commit_quick_save(&profile, now) {
                Ok((cfg, updates)) => {
                    self.broadcast_config_reload(cfg, updates);
                    self.send(&ServerMessage::QuickSaveFinished {
                        generation,
                        result: Ok(()),
                    });
                }
                Err(err) => {
                    self.send(&ServerMessage::QuickSaveFinished {
                        generation,
                        result: Err(err),
                    });
                }
            },
            ClientMessage::CancelQuickSave => {
                self.workspace.cancel_quick_save();
            }
            ClientMessage::GroupAction(action) => {
                match self.workspace.execute_group_action(action) {
                    Ok(changed) => {
                        self.broadcast_topology_or_close(changed, false);
                    }
                    Err(err) => {
                        self.send_error_notice(format!("Group action failed: {err:#}"));
                    }
                }
            }
            ClientMessage::SetWindowFocused(focused) => {
                self.client_window_focused = focused;
                if focused && self.workspace.clear_active_pane_attention() {
                    self.broadcast_topology_or_close(true, false);
                }
            }
            ClientMessage::NextAttentionPane => {
                if self.workspace.next_attention_pane() {
                    self.broadcast_topology_or_close(true, false);
                }
            }
            ClientMessage::RequestPendingResumes => {
                let records = self.workspace.pending_resume_dtos();
                if records.is_empty() {
                    self.send(&ServerMessage::HostEffect(HostEffectDto::Notice {
                        is_error: false,
                        message: "No interrupted sessions available to resume.".to_owned(),
                    }));
                } else {
                    self.send(&ServerMessage::PendingResumes {
                        records,
                        open_overlay: true,
                    });
                }
            }
            ClientMessage::ResumeRecord { record_id } => {
                match self
                    .workspace
                    .launch_resume_record(record_id, &self.control_tx)
                {
                    Ok(Some(_)) => {
                        self.broadcast_topology_or_close(true, false);
                    }
                    Ok(None) => {}
                    Err(err) => {
                        self.send_error_notice(format!("Resume failed: {err:#}"));
                    }
                }
                self.send_pending_resumes();
            }
            ClientMessage::ResumeAllRecords => {
                let ids: Vec<u64> = self
                    .workspace
                    .pending_resume_dtos()
                    .into_iter()
                    .map(|r| r.id)
                    .collect();
                let mut any_launched = false;
                let mut errors = Vec::new();
                for id in ids {
                    match self.workspace.launch_resume_record(id, &self.control_tx) {
                        Ok(Some(_)) => any_launched = true,
                        Ok(None) => {}
                        Err(err) => errors.push(format!("{err:#}")),
                    }
                }
                if any_launched {
                    self.broadcast_topology_or_close(true, false);
                }
                if !errors.is_empty() {
                    self.send_error_notice(format!(
                        "Some sessions failed to resume: {}",
                        errors.join("; ")
                    ));
                }
                self.send_pending_resumes();
            }
            ClientMessage::DiscardResumeRecord { record_id } => {
                self.workspace.discard_resume_record(record_id);
                self.send_pending_resumes();
            }
            ClientMessage::DiscardAllResumeRecords => {
                self.workspace.discard_all_resume_records();
                self.send(&ServerMessage::PendingResumes {
                    records: Vec::new(),
                    open_overlay: false,
                });
            }
            ClientMessage::CheckForUpdates => self.start_update_check(),
            ClientMessage::SwitchUpdateChannel { channel } => {
                self.start_update_channel_switch(channel);
            }
            ClientMessage::RequestInstallUpdate => {
                match self.updater.request_install_available(
                    self.workspace.active_session_count(),
                    self.workspace.restore_session_enabled(),
                ) {
                    Ok(dto) => {
                        self.send(&ServerMessage::UpdateConfirmationRequested(dto));
                    }
                    Err(err) => {
                        self.send_update_notice(true, err);
                    }
                }
            }
            ClientMessage::RespondUpdateConfirmation {
                generation,
                confirmed,
            } => {
                let client_pid = self.attached.as_ref().map(|c| c.client_pid);
                if let Some((is_error, msg)) = self.updater.respond_confirmation(
                    generation,
                    confirmed,
                    client_pid,
                    &self.endpoint,
                    &self.control_tx,
                ) {
                    self.send_update_notice(is_error, msg);
                    self.send_update_status();
                }
            }
        }
    }

    fn flush_drain_outcome(&mut self, outcome: crate::workspace::DrainOutcome) -> bool {
        #[cfg(windows)]
        if let Some(tray) = self.tray_handle.as_ref() {
            for notif in outcome.tray_notifications {
                tray.show_notification(notif);
            }
        }
        if !self.send_all(&outcome.image_messages) {
            return false;
        }
        if let Some(msg) = outcome.terminal_update
            && !self.send(&msg)
        {
            return false;
        }
        self.send_effects(outcome.host_effects)
    }

    fn handle_pty_output(&mut self, session_id: SessionIdDto, now: Instant) {
        let outcome = self.workspace.drain_session_output(
            session_id,
            self.has_writable_client(),
            self.client_window_focused,
            now,
        );
        if outcome.more_pending {
            let _ = self.control_tx.send(ServerControl::PtyOutput(session_id));
        }
        let topology_changed = outcome.topology_changed;
        let send_ok = self.flush_drain_outcome(outcome);
        if send_ok && topology_changed {
            self.send(&ServerMessage::WorkspaceTopologyChanged(
                self.workspace.topology(),
            ));
        }
        if self.workspace.is_session_closed(session_id) {
            let _ = self.control_tx.send(ServerControl::PtyExited(session_id));
        }
    }

    fn handle_pty_exited(&mut self, session_id: SessionIdDto, now: Instant) {
        // Drain any remaining buffered output before closing the pane.
        let outcome = self.workspace.drain_session_output(
            session_id,
            self.has_writable_client(),
            self.client_window_focused,
            now,
        );
        let _ = self.flush_drain_outcome(outcome);
        if self.workspace.is_session_closed(session_id) {
            let (removed, last_closed) = self.workspace.remove_session_pane(session_id);
            self.broadcast_topology_or_close(removed, last_closed);
        }
    }

    fn handle_control_request(&mut self, request: ControlRequest, now: Instant) -> ControlResponse {
        match request {
            ControlRequest::Ls => ControlResponse::Ls(self.workspace.control_ls()),
            ControlRequest::New {
                group_id,
                profile_id,
                directory,
            } => {
                let result = self.workspace.control_new(
                    group_id,
                    profile_id.as_deref(),
                    directory.as_deref(),
                    &self.control_tx,
                );
                self.handle_control_spawn(result, now, ControlResponse::New)
            }
            ControlRequest::Split {
                target_pane,
                direction,
                profile_id,
                directory,
            } => {
                let result = self.workspace.control_split(
                    target_pane,
                    direction,
                    profile_id.as_deref(),
                    directory.as_deref(),
                    &self.control_tx,
                );
                self.handle_control_spawn(result, now, ControlResponse::Split)
            }
            ControlRequest::Send {
                target_pane,
                payload,
            } => match self.workspace.control_send(target_pane, payload, now) {
                Ok((pane_id, session_id, updates)) => {
                    if self.has_writable_client() && !updates.is_empty() {
                        self.send_all(&updates);
                    }
                    ControlResponse::Sent {
                        pane_id,
                        session_id,
                    }
                }
                Err(err) => ControlResponse::Error {
                    message: format!("{err:#}"),
                },
            },
            ControlRequest::Capture { target_pane, mode } => {
                match self.workspace.control_capture(target_pane, mode) {
                    Ok(payload) => ControlResponse::Capture(payload),
                    Err(err) => ControlResponse::Error {
                        message: format!("{err:#}"),
                    },
                }
            }
            ControlRequest::Focus { target } => match self.workspace.control_focus(target) {
                Ok((result, changed)) => {
                    if self.has_writable_client() {
                        if changed {
                            self.send_topology_and_title();
                        }
                        self.send(&ServerMessage::FocusWindow);
                    }
                    ControlResponse::Focused(result)
                }
                Err(err) => ControlResponse::Error {
                    message: format!("{err:#}"),
                },
            },
        }
    }

    fn handle_tray_open_or_focus(&mut self) {
        if self.send(&ServerMessage::FocusWindow) {
            return;
        }
        if let Err(err) = self.workspace.ensure_default_tab(&self.control_tx) {
            tracing::warn!(%err, "tray open failed to create default tab");
        }
        spawn_sibling_frontend(&self.endpoint);
    }

    fn handle_tray_focus_session(&mut self, session_id: SessionIdDto) {
        let changed = self.workspace.focus_session(session_id);
        let mut notified = true;
        if changed {
            notified &= self.send_topology_and_title();
        }
        notified &= self.send(&ServerMessage::FocusWindow);
        if !notified {
            spawn_sibling_frontend(&self.endpoint);
        }
    }

    fn handle_tray_new_tab(&mut self) {
        if let Err(err) = self.workspace.create_tab(None, &self.control_tx) {
            tracing::warn!(%err, "tray new tab failed");
            return;
        }
        let notified = self.send_topology_and_title() && self.send(&ServerMessage::FocusWindow);
        if !notified {
            spawn_sibling_frontend(&self.endpoint);
        }
    }

    fn handle_tray_check_for_updates(&mut self) {
        self.start_update_check();
    }

    fn handle_tray_switch_channel(&mut self, channel: harbor_ipc::protocol::UpdateChannelDto) {
        self.start_update_channel_switch(channel);
    }

    fn handle_update_event(&mut self, event: UpdateWorkerEvent) -> bool {
        match event {
            UpdateWorkerEvent::CheckCompleted {
                interactive,
                open_confirm,
                requested_channel,
                config_pinned_channel,
                result,
            } => {
                let outcome = self.updater.handle_check_completed(
                    interactive,
                    open_confirm,
                    requested_channel,
                    config_pinned_channel,
                    result,
                    self.workspace.active_session_count(),
                    self.workspace.restore_session_enabled(),
                );
                self.send_update_status();
                if let Some((is_error, msg)) = outcome.notice {
                    if self.has_writable_client() {
                        self.send_update_notice(is_error, msg);
                    } else {
                        #[cfg(windows)]
                        if let Some(tray) = self.tray_handle.as_ref() {
                            tray.show_notification(crate::workspace::TrayNotification {
                                session_id: SessionIdDto(0),
                                title: "Harbor Update".to_owned(),
                                body: msg,
                            });
                        }
                    }
                }
                if let Some(dto) = outcome.confirmation {
                    let sent = self.send(&ServerMessage::UpdateConfirmationRequested(dto));
                    if sent {
                        let _ = self.send(&ServerMessage::FocusWindow);
                    } else if outcome.spawn_frontend {
                        spawn_sibling_frontend(&self.endpoint);
                    }
                }
                false
            }
            UpdateWorkerEvent::DownloadFinished { result, .. } => {
                match self.updater.handle_download_finished(result) {
                    Ok(()) => {
                        self.begin_shutdown();
                        true
                    }
                    Err(err) => {
                        self.send_update_notice(true, format!("Update failed: {err}"));
                        self.send_update_status();
                        false
                    }
                }
            }
        }
    }

    fn begin_shutdown(&mut self) {
        self.quitting.store(true, Ordering::Release);
        // Flush workspace layout and resume state synchronously BEFORE retire_all() clears tabs/sessions.
        self.workspace.flush_workspace_state_if_enabled();
        self.workspace.persist_resume_for_shutdown();
        if let Some(mut client) = self.attached.take() {
            let _ = client.send(&ServerMessage::ServerQuitting);
            client.close();
        }
        self.workspace.retire_all();
    }
}

fn push_coalesced_control(queue: &mut VecDeque<ServerControl>, incoming: ServerControl) {
    if let ServerControl::ClientMessage {
        client_id,
        message: incoming_msg,
    } = incoming
    {
        if let ClientMessage::TerminalInput {
            session_id,
            event: harbor_terminal::input::TerminalEvent::Pointer(next_p),
        } = *incoming_msg
            && next_p.phase == harbor_terminal::input::TerminalPointerPhase::Move
            && let Some(ServerControl::ClientMessage {
                client_id: prev_client_id,
                message: prev_msg,
            }) = queue.back_mut()
            && *prev_client_id == client_id
            && let ClientMessage::TerminalInput {
                session_id: prev_session_id,
                event: harbor_terminal::input::TerminalEvent::Pointer(prev_p),
            } = prev_msg.as_mut()
            && *prev_session_id == session_id
            && prev_p.phase == harbor_terminal::input::TerminalPointerPhase::Move
            && prev_p.pointer_id == next_p.pointer_id
            && prev_p.button == next_p.button
            && prev_p.modifiers == next_p.modifiers
        {
            *prev_p = next_p;
            return;
        }
        queue.push_back(ServerControl::ClientMessage {
            client_id,
            message: incoming_msg,
        });
    } else {
        queue.push_back(incoming);
    }
}

fn run_server_loop(
    listener: Arc<PipeListener>,
    endpoint: PipeEndpoint,
    options: ServerOptions,
    control_tx: mpsc::Sender<ServerControl>,
    control_rx: mpsc::Receiver<ServerControl>,
) -> Result<()> {
    let (config_path, loaded) = match &options.config_path_override {
        Some(path) => (Some(path.clone()), harbor_config::load_from_path(path)),
        None => harbor_config::load_with_path(),
    };

    let mut workspace = ServerWorkspace::new_with_instance_key(
        config_path.clone(),
        loaded,
        endpoint.instance_key.as_deref(),
    );
    workspace.restore_workspace_if_enabled(&control_tx);
    workspace.run_startup_auto_resumes(&control_tx);

    let config_tx = control_tx.clone();
    let _config_watch = ServerConfigWatch::start(config_path, move || {
        config_tx.send(ServerControl::ConfigChanged).is_ok()
    })
    .ok();

    #[cfg(windows)]
    let tray_handle = if options.enable_tray && std::env::var_os(NO_TRAY_ENV_VAR).is_none() {
        match crate::tray::TrayHandle::start(control_tx.clone(), endpoint.tray_tooltip()) {
            Ok(handle) => Some(handle),
            Err(err) => {
                tracing::warn!(%err, "failed to initialize system tray icon");
                None
            }
        }
    } else {
        None
    };

    let quitting = Arc::new(AtomicBool::new(false));

    // Spawn accept loop thread.
    let accept_listener = Arc::clone(&listener);
    let accept_tx = control_tx.clone();
    let accept_quitting = Arc::clone(&quitting);
    let control_workers = ControlWorkerPool::new(MAX_CONCURRENT_CONTROL_WORKERS);
    let accept_handle = thread::Builder::new()
        .name("harbor-server-accept".into())
        .spawn(move || {
            loop {
                let mut stream = match accept_listener.accept() {
                    Ok(stream) => stream,
                    Err(harbor_ipc::IpcError::PipeClosed) => break,
                    Err(err) => {
                        tracing::warn!(%err, "pipe accept error");
                        if accept_quitting.load(Ordering::Acquire) {
                            break;
                        }
                        continue;
                    }
                };
                if accept_quitting.load(Ordering::Acquire) {
                    break;
                }
                let hello = match server_read_hello(&mut stream) {
                    Ok(h) => h,
                    Err(err) => {
                        tracing::debug!(%err, "client closed before hello");
                        continue;
                    }
                };
                if hello.protocol_version != PROTOCOL_VERSION {
                    let _ = server_send_hello(
                        &mut stream,
                        HandshakeOutcome::VersionMismatch {
                            server_version: PROTOCOL_VERSION,
                        },
                    );
                    continue;
                }
                if hello.mode == ConnectMode::Control {
                    if server_send_hello(&mut stream, HandshakeOutcome::Accepted).is_err() {
                        continue;
                    }
                    let Some(permit) = control_workers.try_acquire() else {
                        let _ = write_message(
                            &mut stream,
                            &ControlResponse::Error {
                                message: "server busy: too many concurrent control requests"
                                    .to_owned(),
                            },
                        );
                        continue;
                    };
                    let ctrl_tx = accept_tx.clone();
                    if let Err(err) = thread::Builder::new()
                        .name("harbor-server-ctl".into())
                        .spawn(move || {
                            let _permit = permit;
                            let request: ControlRequest = match read_message(&mut stream) {
                                Ok(req) => req,
                                Err(err) => {
                                    tracing::debug!(%err, "control client closed before request");
                                    return;
                                }
                            };
                            let (reply_tx, reply_rx) = mpsc::channel();
                            if ctrl_tx
                                .send(ServerControl::ControlRequest {
                                    request,
                                    reply: reply_tx,
                                })
                                .is_err()
                            {
                                return;
                            }
                            let response = reply_rx
                                .recv_timeout(Duration::from_secs(15))
                                .unwrap_or_else(|_| ControlResponse::Error {
                                    message: "server control request timed out".to_owned(),
                                });
                            let _ = write_message(&mut stream, &response);
                        })
                    {
                        tracing::warn!(%err, "failed to spawn control worker thread");
                    }
                    continue;
                }
                let (reply_tx, reply_rx) = mpsc::channel();
                if accept_tx
                    .send(ServerControl::IncomingClient {
                        stream,
                        mode: hello.mode,
                        client_pid: hello.client_pid,
                        reply: reply_tx,
                    })
                    .is_err()
                {
                    break;
                }
                let _ = reply_rx.recv_timeout(Duration::from_secs(5));
            }
        })
        .context("spawn pipe accept thread")?;

    let updater = UpdateCoordinator::new(
        workspace.update_settings(),
        endpoint.instance_key.as_deref(),
    );

    let mut state = ServerState {
        workspace,
        updater,
        attached: None,
        client_window_focused: false,
        next_client_id: 1,
        control_tx,
        quitting: Arc::clone(&quitting),
        endpoint,
        #[cfg(windows)]
        tray_handle,
    };

    let mut last_resume_reap = Instant::now();
    let mut pending_controls = VecDeque::new();
    loop {
        let timeout = if !pending_controls.is_empty()
            || state.workspace.has_pending_search()
            || state.workspace.has_ready_resize()
        {
            Duration::from_millis(1)
        } else {
            state
                .workspace
                .earliest_deadline()
                .map(|d| {
                    d.saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(50))
                })
                .unwrap_or_else(|| Duration::from_millis(100))
        };

        if pending_controls.is_empty() {
            match control_rx.recv_timeout(timeout) {
                Ok(ev) => push_coalesced_control(&mut pending_controls, ev),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => break,
            }
        }
        while pending_controls.len() < 4096 {
            match control_rx.try_recv() {
                Ok(ev) => push_coalesced_control(&mut pending_controls, ev),
                Err(_) => break,
            }
        }

        let now = Instant::now();
        if now.duration_since(last_resume_reap) >= Duration::from_secs(1) {
            last_resume_reap = now;
            state
                .workspace
                .reap_exited_resume_records(crate::resume_state::current_unix_ms());
        }
        for msg in state
            .workspace
            .poll_pending_resizes(state.has_writable_client(), now)
        {
            if !state.send(&msg) {
                break;
            }
        }
        state.workspace.poll_workspace_state_save(now);
        state.updater.poll_background_check(
            state.workspace.update_settings(),
            now,
            &state.control_tx,
        );
        if state.workspace.has_pending_search() {
            let search_msgs = state.workspace.advance_search();
            if state.has_writable_client() {
                state.send_all(&search_msgs);
            }
        }
        if state.has_writable_client() {
            while let Some(dirty_msg) = state.workspace.take_dirty_search_update() {
                state.send(&dirty_msg);
            }
        }

        let Some(event) = pending_controls.pop_front() else {
            continue;
        };

        match event {
            ServerControl::IncomingClient {
                stream,
                mode,
                client_pid,
                reply,
            } => state.handle_incoming_client(stream, mode, client_pid, reply),
            ServerControl::ControlRequest { request, reply } => {
                let response = state.handle_control_request(request, now);
                let _ = reply.send(response);
            }
            ServerControl::ClientMessage { client_id, message } => {
                state.handle_client_message(client_id, *message, now);
            }
            ServerControl::ClientDisconnected { client_id } => {
                if state.attached.as_ref().is_some_and(|c| c.id == client_id) {
                    state.detach_client();
                }
            }
            ServerControl::PtyOutput(session_id) => state.handle_pty_output(session_id, now),
            ServerControl::PtyExited(session_id) => state.handle_pty_exited(session_id, now),
            ServerControl::ConfigChanged => state.handle_config_reload(now, true),
            ServerControl::TrayOpenOrFocus => state.handle_tray_open_or_focus(),
            ServerControl::TrayNewTab => state.handle_tray_new_tab(),
            ServerControl::TrayFocusSession(session_id) => {
                state.handle_tray_focus_session(session_id);
            }
            ServerControl::TrayCheckForUpdates => state.handle_tray_check_for_updates(),
            ServerControl::TraySwitchChannel(channel) => {
                state.handle_tray_switch_channel(channel);
            }
            ServerControl::UpdateEvent(event) => {
                if state.handle_update_event(*event) {
                    break;
                }
            }
            ServerControl::TrayQuit | ServerControl::Shutdown => {
                state.begin_shutdown();
                break;
            }
        }
    }

    quitting.store(true, Ordering::Release);
    #[cfg(windows)]
    if let Some(mut tray) = state.tray_handle.take() {
        tray.shutdown();
    }
    listener.shutdown();
    let _ = accept_handle.join();
    Ok(())
}

/// Resolves the sibling `harbor.exe` binary path next to `server_exe`.
#[cfg(any(windows, test))]
pub fn resolve_sibling_frontend_exe(server_exe: &Path) -> Option<PathBuf> {
    let dir = server_exe.parent()?;
    Some(dir.join("harbor.exe"))
}

fn spawn_sibling_frontend(endpoint: &PipeEndpoint) {
    #[cfg(windows)]
    {
        let Ok(current_exe) = std::env::current_exe() else {
            return;
        };
        let Some(frontend) = resolve_sibling_frontend_exe(&current_exe) else {
            return;
        };
        if !frontend.is_file() {
            tracing::warn!(path = %frontend.display(), "sibling harbor.exe not found");
            return;
        }
        let mut cmd = std::process::Command::new(&frontend);
        endpoint.apply_to_command(&mut cmd);
        if let Err(err) = cmd.spawn() {
            tracing::warn!(%err, path = %frontend.display(), "failed to spawn sibling harbor.exe");
        }
    }
    #[cfg(not(windows))]
    let _ = endpoint;
}

#[cfg(test)]
mod tests {
    use super::*;
    use harbor_ipc::endpoint::InstallMode;

    #[test]
    fn sibling_frontend_resolves_beside_server_exe() {
        let server = Path::new(r"C:\Apps\Harbor\harbor-server.exe");
        assert_eq!(
            resolve_sibling_frontend_exe(server).as_deref(),
            Some(Path::new(r"C:\Apps\Harbor\harbor.exe"))
        );
    }

    #[test]
    fn flush_drain_outcome_sends_host_effects_even_without_terminal_update() {
        let pipe = format!(r"\\.\pipe\harbor-server-flush-test-{}", std::process::id());
        let listener = PipeListener::bind(&pipe).expect("bind test pipe");
        let client_handle = thread::spawn(move || {
            let mut client = PipeStream::connect(&pipe, Duration::from_secs(2)).expect("connect");
            let msg: ServerMessage = read_message(&mut client).expect("read host effect");
            msg
        });

        let server_stream = listener.accept().expect("accept");
        let (_reader, writer) = server_stream.try_split().expect("split");
        let (control_tx, _control_rx) = mpsc::channel();
        let mut state = ServerState {
            workspace: ServerWorkspace::new(
                None,
                harbor_config::SettingsLoad {
                    settings: harbor_config::Settings::default(),
                    diagnostics: Vec::new(),
                },
            ),
            updater: UpdateCoordinator::new(harbor_config::UpdateSettings::default(), None),
            attached: Some(AttachedClient {
                id: 1,
                client_pid: std::process::id(),
                writer,
                reader_thread: None,
                write_broken: false,
            }),
            client_window_focused: true,
            next_client_id: 2,
            control_tx,
            quitting: Arc::new(AtomicBool::new(false)),
            endpoint: PipeEndpoint {
                pipe_name: r"\\.\pipe\harbor-server-flush-test".to_owned(),
                mode: InstallMode::Dev,
                instance_key: Some("dev-test".to_owned()),
                instance_name: None,
                pipe_overridden: true,
            },
            #[cfg(windows)]
            tray_handle: None,
        };

        let sent = state.flush_drain_outcome(crate::workspace::DrainOutcome {
            terminal_update: None,
            image_messages: Vec::new(),
            host_effects: vec![HostEffectDto::SetWindowTitle("final-title".into())],
            tray_notifications: Vec::new(),
            topology_changed: false,
            more_pending: false,
        });
        assert!(sent);
        if let Some(client) = state.attached.take() {
            client.close();
        }
        let received = client_handle.join().expect("client join");
        assert_eq!(
            received,
            ServerMessage::HostEffect(HostEffectDto::SetWindowTitle("final-title".into()))
        );
    }

    #[test]
    fn control_channel_serves_requests_without_displacing_attached_client() {
        use harbor_ipc::transport::client_handshake;

        let pipe = format!(r"\\.\pipe\harbor-server-ctl-test-{}", std::process::id());
        let handle = spawn_server_in_process(ServerOptions {
            instance_override: None,
            pipe_override: Some(pipe.clone()),
            config_path_override: Some(PathBuf::from(r"C:\nonexistent-harbor-ctl-test.toml")),
            enable_tray: false,
        })
        .expect("spawn server");

        let mut gui = PipeStream::connect(&pipe, Duration::from_secs(2)).expect("gui connect");
        let gui_hello = client_handshake(&mut gui, ConnectMode::Attach).expect("gui hello");
        assert_eq!(gui_hello.outcome, HandshakeOutcome::Accepted);
        let (mut gui_reader, mut gui_writer) = gui.try_split().expect("split gui");
        let initial: ServerMessage = read_message(&mut gui_reader).expect("initial snapshot");
        assert!(matches!(initial, ServerMessage::WorkspaceSnapshot { .. }));
        // Drain GUI pipe continuously so PTY output never backpressures the server event loop.
        let (focus_tx, focus_rx) = mpsc::channel();
        let gui_drain = thread::spawn(move || {
            while let Ok(msg) = read_message::<_, ServerMessage>(&mut gui_reader) {
                if matches!(msg, ServerMessage::FocusWindow) {
                    let _ = focus_tx.send(());
                }
            }
        });

        // Run a one-shot ctl ls while GUI stays attached.
        let mut ctl = PipeStream::connect(&pipe, Duration::from_secs(2)).expect("ctl connect");
        let ctl_hello = client_handshake(&mut ctl, ConnectMode::Control).expect("ctl hello");
        assert_eq!(ctl_hello.outcome, HandshakeOutcome::Accepted);
        write_message(&mut ctl, &ControlRequest::Ls).expect("write ctl ls");
        let resp: ControlResponse = read_message(&mut ctl).expect("read ctl ls");
        let ControlResponse::Ls(payload) = resp else {
            panic!("expected ControlResponse::Ls, got {resp:?}");
        };
        assert_eq!(payload.tabs.len(), 1);
        let target_pane = payload.tabs[0].focused_pane;
        let target_tab = payload.tabs[0].id;
        drop(ctl);

        // Run ctl focus while GUI remains attached and verify FocusWindow arrives.
        let mut ctl = PipeStream::connect(&pipe, Duration::from_secs(2)).expect("ctl connect 2");
        let ctl_hello = client_handshake(&mut ctl, ConnectMode::Control).expect("ctl hello 2");
        assert_eq!(ctl_hello.outcome, HandshakeOutcome::Accepted);
        write_message(
            &mut ctl,
            &ControlRequest::Focus {
                target: harbor_ipc::protocol::ControlFocusTarget::Pane(target_pane),
            },
        )
        .expect("write ctl focus");
        let focus_resp: ControlResponse = read_message(&mut ctl).expect("read ctl focus");
        assert!(matches!(
            focus_resp,
            ControlResponse::Focused(r) if r.tab_id == target_tab && r.pane_id == target_pane
        ));
        drop(ctl);

        assert!(
            focus_rx.recv_timeout(Duration::from_secs(5)).is_ok(),
            "attached GUI should stay connected and receive FocusWindow"
        );

        let _ = write_message(&mut gui_writer, &ClientMessage::Detach);
        drop(gui_writer);
        handle.join().expect("server clean shutdown");
        let _ = gui_drain.join();
    }

    #[test]
    fn push_coalesced_control_merges_consecutive_matching_pointer_moves_only() {
        use harbor_terminal::input::{
            TerminalEvent, TerminalModifiers, TerminalPointerButton, TerminalPointerEvent,
            TerminalPointerPhase,
        };

        let mut queue = VecDeque::new();
        let make_move = |session: u64,
                         x: f32,
                         y: f32,
                         button: TerminalPointerButton,
                         ctrl: bool| {
            let mut modifiers = TerminalModifiers::default();
            modifiers.ctrl = ctrl;
            ServerControl::ClientMessage {
                client_id: 1,
                message: Box::new(ClientMessage::TerminalInput {
                    session_id: SessionIdDto(session),
                    event: TerminalEvent::Pointer(
                        TerminalPointerEvent::new((x, y), TerminalPointerPhase::Move, button, 9)
                            .with_modifiers(modifiers),
                    ),
                }),
            }
        };

        // Consecutive identical-key PointerMoves coalesce to the latest coordinates.
        push_coalesced_control(
            &mut queue,
            make_move(1, 10.0, 20.0, TerminalPointerButton::None, false),
        );
        push_coalesced_control(
            &mut queue,
            make_move(1, 30.0, 40.0, TerminalPointerButton::None, false),
        );
        assert_eq!(queue.len(), 1);

        // Different session_id does not coalesce.
        push_coalesced_control(
            &mut queue,
            make_move(2, 50.0, 60.0, TerminalPointerButton::None, false),
        );
        assert_eq!(queue.len(), 2);

        // Different modifiers or button do not coalesce.
        push_coalesced_control(
            &mut queue,
            make_move(2, 55.0, 65.0, TerminalPointerButton::None, true),
        );
        push_coalesced_control(
            &mut queue,
            make_move(2, 60.0, 70.0, TerminalPointerButton::Left, true),
        );
        assert_eq!(queue.len(), 4);

        // Interleaved Down/Up prevents coalescing across it.
        push_coalesced_control(
            &mut queue,
            ServerControl::ClientMessage {
                client_id: 1,
                message: Box::new(ClientMessage::TerminalInput {
                    session_id: SessionIdDto(2),
                    event: TerminalEvent::Pointer(TerminalPointerEvent::new(
                        (60.0, 70.0),
                        TerminalPointerPhase::Up,
                        TerminalPointerButton::Left,
                        9,
                    )),
                }),
            },
        );
        push_coalesced_control(
            &mut queue,
            make_move(2, 80.0, 90.0, TerminalPointerButton::Left, true),
        );
        assert_eq!(queue.len(), 6);

        let Some(ServerControl::ClientMessage { message, .. }) = queue.front() else {
            panic!("expected client message");
        };
        assert!(matches!(
            message.as_ref(),
            ClientMessage::TerminalInput {
                session_id: SessionIdDto(1),
                event: TerminalEvent::Pointer(p),
            } if p.position == (30.0, 40.0)
        ));
    }

    #[test]
    fn control_worker_pool_enforces_cap_and_releases_on_drop() {
        let pool = ControlWorkerPool::new(2);
        assert_eq!(pool.active_count(), 0);

        let p1 = pool.try_acquire().expect("first permit");
        let p2 = pool.try_acquire().expect("second permit");
        assert_eq!(pool.active_count(), 2);
        assert!(pool.try_acquire().is_none(), "pool must reject over cap");

        drop(p1);
        assert_eq!(pool.active_count(), 1);
        let p3 = pool.try_acquire().expect("reacquired after drop");
        assert_eq!(pool.active_count(), 2);
        drop(p2);
        drop(p3);
        assert_eq!(pool.active_count(), 0);
    }
}
