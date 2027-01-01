//! Main `harbor-server` event loop, Named Pipe listener, and single-client session coordinator.

mod accept;
mod dispatch;
#[cfg(test)]
mod tests;

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::Result;
use harbor_ipc::codec::write_message;
use harbor_ipc::endpoint::{PipeEndpoint, resolve_pipe_name_with_overrides};
use harbor_ipc::protocol::{
    ClientMessage, ConfigUpdateDto, ConnectMode, ControlRequest, ControlResponse, HandshakeOutcome,
    HostEffectDto, ServerMessage, SessionIdDto,
};
use harbor_ipc::transport::{PipeListener, PipeStream, PipeWriter};

#[cfg(test)]
use self::accept::ControlWorkerPool;
use self::accept::spawn_accept_thread;
use crate::config_watch::ServerConfigWatch;
use crate::updater::coordinator::{UpdateCoordinator, UpdateWorkerEvent, from_channel_dto};
use crate::workspace::ServerWorkspace;

/// Environment variable disabling the system tray icon in headless server runs.
pub const NO_TRAY_ENV_VAR: &str = "HARBOR_SERVER_NO_TRAY";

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
    TraySelectChannel(harbor_ipc::protocol::UpdateChannelDto),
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

    fn send_topology(&mut self) -> bool {
        let topology = self.workspace.topology();
        self.send(&ServerMessage::WorkspaceTopologyChanged(topology))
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

    fn select_update_channel(&mut self, channel: harbor_ipc::protocol::UpdateChannelDto) {
        if let Err(err) = self.updater.select_channel(from_channel_dto(channel)) {
            self.send_update_notice(true, err);
        } else {
            self.sync_tray_channel();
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
            self.sync_tray_channel();
            self.send_update_status();
        }
    }

    fn sync_tray_channel(&self) {
        #[cfg(windows)]
        if let Some(tray) = self.tray_handle.as_ref() {
            tray.set_active_channel(
                self.updater
                    .effective_channel(self.workspace.update_settings()),
            );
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
                    self.send_topology();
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
            self.send_topology();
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
                self.sync_tray_channel();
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

    let updater = UpdateCoordinator::new(
        workspace.update_settings(),
        endpoint.instance_key.as_deref(),
    );

    #[cfg(windows)]
    let tray_handle = if options.enable_tray && std::env::var_os(NO_TRAY_ENV_VAR).is_none() {
        let tooltip = endpoint.tray_tooltip();
        let build = updater.local_build();
        let header_label = crate::tray::format_tray_header(
            &tooltip,
            &build.version,
            build
                .channel
                .map(crate::updater::coordinator::to_channel_dto),
        );
        let initial_channel = updater.effective_channel(workspace.update_settings());
        match crate::tray::TrayHandle::start(
            control_tx.clone(),
            tooltip,
            header_label,
            initial_channel,
        ) {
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
    let accept_handle = spawn_accept_thread(
        Arc::clone(&listener),
        control_tx.clone(),
        Arc::clone(&quitting),
    )?;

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
            ServerControl::TrayCheckForUpdates => state.start_update_check(),
            ServerControl::TraySelectChannel(channel) => {
                state.select_update_channel(channel);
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
