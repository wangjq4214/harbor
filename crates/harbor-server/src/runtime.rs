//! Main `harbor-server` event loop, Named Pipe listener, and single-client session coordinator.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use harbor_ipc::PROTOCOL_VERSION;
use harbor_ipc::codec::{read_message, write_message};
use harbor_ipc::endpoint::{InstallMode, resolve_pipe_name};
use harbor_ipc::protocol::{
    ClientMessage, ConnectMode, HandshakeOutcome, HostEffectDto, ServerMessage, ServerStatusDto,
    SessionIdDto,
};
use harbor_ipc::transport::{
    PipeListener, PipeStream, PipeWriter, server_read_hello, server_send_hello,
};

use crate::config_watch::ServerConfigWatch;
use crate::workspace::ServerWorkspace;

/// Configuration options for starting `harbor-server`.
#[derive(Clone, Debug)]
pub struct ServerOptions {
    pub pipe_override: Option<String>,
    pub config_path_override: Option<PathBuf>,
    pub enable_tray: bool,
}

impl Default for ServerOptions {
    fn default() -> Self {
        Self {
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
        reply: mpsc::Sender<HandshakeOutcome>,
    },
    ClientMessage {
        client_id: u64,
        message: ClientMessage,
    },
    ClientDisconnected {
        client_id: u64,
    },
    PtyOutput(SessionIdDto),
    PtyExited(SessionIdDto),
    ConfigChanged,
    TrayOpenOrFocus,
    TrayNewTab,
    TrayQuit,
    Shutdown,
}

struct AttachedClient {
    id: u64,
    writer: PipeWriter,
    reader_thread: Option<JoinHandle<()>>,
}

impl AttachedClient {
    fn send(&mut self, msg: &ServerMessage) -> bool {
        if let Err(err) = write_message(&mut self.writer, msg) {
            tracing::warn!(%err, client_id = self.id, "failed to write IPC message to client");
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
        .spawn(move || {
            run_server_loop(
                listener,
                endpoint.mode == InstallMode::Portable,
                options,
                loop_tx,
                control_rx,
            )
        })?;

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
    run_server_loop(
        listener,
        endpoint.mode == InstallMode::Portable,
        options,
        control_tx,
        control_rx,
    )
}

fn resolve_endpoint(options: &ServerOptions) -> harbor_ipc::endpoint::PipeEndpoint {
    let mut endpoint = resolve_pipe_name();
    if let Some(pipe) = &options.pipe_override {
        endpoint.pipe_name = if pipe.starts_with(r"\\.\pipe\") {
            pipe.clone()
        } else {
            format!(r"\\.\pipe\{pipe}")
        };
    }
    endpoint
}

fn run_server_loop(
    listener: Arc<PipeListener>,
    portable: bool,
    options: ServerOptions,
    control_tx: mpsc::Sender<ServerControl>,
    control_rx: mpsc::Receiver<ServerControl>,
) -> Result<()> {
    let (config_path, loaded) = match &options.config_path_override {
        Some(path) => (Some(path.clone()), harbor_config::load_from_path(path)),
        None => harbor_config::load_with_path(),
    };

    let mut workspace = ServerWorkspace::new(config_path.clone(), loaded);

    let config_tx = control_tx.clone();
    let _config_watch = ServerConfigWatch::start(config_path, move || {
        config_tx.send(ServerControl::ConfigChanged).is_ok()
    })
    .ok();

    #[cfg(windows)]
    let mut tray_handle =
        if options.enable_tray && std::env::var_os("HARBOR_SERVER_NO_TRAY").is_none() {
            match crate::tray::TrayHandle::start(control_tx.clone(), portable) {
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
                let (reply_tx, reply_rx) = mpsc::channel();
                if accept_tx
                    .send(ServerControl::IncomingClient {
                        stream,
                        mode: hello.mode,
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

    let mut attached: Option<AttachedClient> = None;
    let mut next_client_id: u64 = 1;

    loop {
        let timeout = workspace
            .earliest_deadline()
            .map(|d| {
                d.saturating_duration_since(Instant::now())
                    .min(Duration::from_millis(50))
            })
            .unwrap_or_else(|| Duration::from_millis(100));

        let event = match control_rx.recv_timeout(timeout) {
            Ok(ev) => Some(ev),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        };

        let now = Instant::now();
        for msg in workspace.poll_pending_resizes(attached.is_some(), now) {
            if let Some(client) = attached.as_mut()
                && !client.send(&msg)
            {
                if let Some(dead) = attached.take() {
                    dead.close();
                }
                break;
            }
        }

        let Some(event) = event else {
            continue;
        };

        match event {
            ServerControl::IncomingClient {
                mut stream,
                mode,
                reply,
            } => match mode {
                ConnectMode::ProbeStatus => {
                    let status = ServerStatusDto {
                        server_pid: std::process::id(),
                        tab_count: workspace.tab_count(),
                        attached: attached.is_some(),
                        portable,
                    };
                    let _ = server_send_hello(&mut stream, HandshakeOutcome::Status(status));
                    let _ = reply.send(HandshakeOutcome::Status(status));
                }
                ConnectMode::RequestQuit => {
                    let _ = server_send_hello(&mut stream, HandshakeOutcome::Quitting);
                    let _ = reply.send(HandshakeOutcome::Quitting);
                    let _ = control_tx.send(ServerControl::TrayQuit);
                }
                ConnectMode::FocusOnly => {
                    if let Some(client) = attached.as_mut() {
                        if client.send(&ServerMessage::FocusWindow) {
                            let _ =
                                server_send_hello(&mut stream, HandshakeOutcome::FocusedExisting);
                            let _ = reply.send(HandshakeOutcome::FocusedExisting);
                        } else {
                            if let Some(dead) = attached.take() {
                                dead.close();
                            }
                            let _ = server_send_hello(&mut stream, HandshakeOutcome::Accepted);
                            let _ = reply.send(HandshakeOutcome::Accepted);
                        }
                    } else {
                        let _ = server_send_hello(&mut stream, HandshakeOutcome::Accepted);
                        let _ = reply.send(HandshakeOutcome::Accepted);
                    }
                }
                ConnectMode::Attach => {
                    if let Some(client) = attached.as_mut() {
                        if client.send(&ServerMessage::FocusWindow) {
                            let _ =
                                server_send_hello(&mut stream, HandshakeOutcome::FocusedExisting);
                            let _ = reply.send(HandshakeOutcome::FocusedExisting);
                            continue;
                        }
                        if let Some(dead) = attached.take() {
                            dead.close();
                        }
                    }

                    if let Err(err) = workspace.ensure_default_tab(&control_tx) {
                        tracing::error!(%err, "failed to create default tab on attach");
                        let _ = server_send_hello(&mut stream, HandshakeOutcome::Quitting);
                        let _ = reply.send(HandshakeOutcome::Quitting);
                        continue;
                    }

                    if server_send_hello(&mut stream, HandshakeOutcome::Accepted).is_err() {
                        let _ = reply.send(HandshakeOutcome::AlreadyAttached);
                        continue;
                    }
                    let _ = reply.send(HandshakeOutcome::Accepted);

                    let (mut reader, writer) = match stream.try_split() {
                        Ok(parts) => parts,
                        Err(err) => {
                            tracing::warn!(%err, "failed to split client pipe stream");
                            continue;
                        }
                    };
                    let client_id = next_client_id;
                    next_client_id += 1;
                    let reader_tx = control_tx.clone();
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
                                                message,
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
                        writer,
                        reader_thread,
                    };
                    let snapshot = workspace.build_workspace_snapshot(Instant::now());
                    if client.send(&snapshot) {
                        let title = workspace.active_window_title();
                        let _ = client.send(&ServerMessage::HostEffect(
                            HostEffectDto::SetWindowTitle(title),
                        ));
                        attached = Some(client);
                    } else {
                        client.close();
                    }
                }
            },
            ServerControl::ClientMessage { client_id, message } => {
                if attached.as_ref().is_none_or(|c| c.id != client_id) {
                    continue;
                }
                match message {
                    ClientMessage::Detach => {
                        if let Some(client) = attached.take() {
                            client.close();
                        }
                    }
                    ClientMessage::QuitServer => {
                        let _ = control_tx.send(ServerControl::TrayQuit);
                    }
                    ClientMessage::TerminalInput { session_id, event } => {
                        match workspace.handle_terminal_input(session_id, event, now) {
                            Ok((maybe_update, effects)) => {
                                if let Some(client) = attached.as_mut() {
                                    if let Some(msg) = maybe_update {
                                        let _ = client.send(&msg);
                                    }
                                    for eff in effects {
                                        let _ = client.send(&ServerMessage::HostEffect(eff));
                                    }
                                }
                            }
                            Err(err) => {
                                tracing::warn!(%err, "terminal input error");
                            }
                        }
                    }
                    ClientMessage::PasteText { session_id, text } => {
                        if let Err(err) = workspace.handle_paste(session_id, &text)
                            && let Some(client) = attached.as_mut()
                        {
                            let _ =
                                client.send(&ServerMessage::HostEffect(HostEffectDto::Notice {
                                    is_error: true,
                                    message: format!("Paste failed: {err}"),
                                }));
                        }
                    }
                    ClientMessage::ResizePanes(resizes) => {
                        let updates = workspace.resize_panes(resizes, now);
                        if let Some(client) = attached.as_mut() {
                            for msg in updates {
                                let _ = client.send(&msg);
                            }
                        }
                    }
                    ClientMessage::AcknowledgeUpdate {
                        session_id,
                        update_id,
                    } => {
                        workspace.acknowledge_update(session_id, update_id);
                    }
                    ClientMessage::RequestFullSync { session_id } => {
                        if let Some(msg) = workspace.request_full_sync(session_id, now)
                            && let Some(client) = attached.as_mut()
                        {
                            let _ = client.send(&msg);
                        }
                    }
                    ClientMessage::TabAction(action) => {
                        match workspace.execute_tab_action(action, &control_tx) {
                            Ok((changed, last_closed)) => {
                                if last_closed {
                                    if let Some(mut client) = attached.take() {
                                        let _ = client.send(&ServerMessage::LastTabClosed);
                                        client.close();
                                    }
                                } else if changed && let Some(client) = attached.as_mut() {
                                    let _ = client.send(&ServerMessage::WorkspaceTopologyChanged(
                                        workspace.topology(),
                                    ));
                                    let title = workspace.active_window_title();
                                    let _ = client.send(&ServerMessage::HostEffect(
                                        HostEffectDto::SetWindowTitle(title),
                                    ));
                                }
                            }
                            Err(err) => {
                                if let Some(client) = attached.as_mut() {
                                    let _ = client.send(&ServerMessage::HostEffect(
                                        HostEffectDto::Notice {
                                            is_error: true,
                                            message: format!("Tab action failed: {err:#}"),
                                        },
                                    ));
                                }
                            }
                        }
                    }
                    ClientMessage::PaneAction(action) => {
                        match workspace.execute_pane_action(action, &control_tx) {
                            Ok((changed, last_closed)) => {
                                if last_closed {
                                    if let Some(mut client) = attached.take() {
                                        let _ = client.send(&ServerMessage::LastTabClosed);
                                        client.close();
                                    }
                                } else if changed && let Some(client) = attached.as_mut() {
                                    let _ = client.send(&ServerMessage::WorkspaceTopologyChanged(
                                        workspace.topology(),
                                    ));
                                    let title = workspace.active_window_title();
                                    let _ = client.send(&ServerMessage::HostEffect(
                                        HostEffectDto::SetWindowTitle(title),
                                    ));
                                }
                            }
                            Err(err) => {
                                if let Some(client) = attached.as_mut() {
                                    let _ = client.send(&ServerMessage::HostEffect(
                                        HostEffectDto::Notice {
                                            is_error: true,
                                            message: format!("Pane action failed: {err:#}"),
                                        },
                                    ));
                                }
                            }
                        }
                    }
                    ClientMessage::LaunchProfile {
                        profile_id,
                        in_new_tab,
                    } => {
                        if let Err(err) =
                            workspace.launch_profile(&profile_id, in_new_tab, &control_tx)
                        {
                            if let Some(client) = attached.as_mut() {
                                let _ = client.send(&ServerMessage::HostEffect(
                                    HostEffectDto::Notice {
                                        is_error: true,
                                        message: format!("Profile launch failed: {err:#}"),
                                    },
                                ));
                            }
                        } else if let Some(client) = attached.as_mut() {
                            let _ = client.send(&ServerMessage::WorkspaceTopologyChanged(
                                workspace.topology(),
                            ));
                        }
                    }
                    ClientMessage::CopySelection { session_id } => {
                        let (msg, effects) = workspace.copy_selection(session_id, now);
                        if let Some(client) = attached.as_mut() {
                            if let Some(m) = msg {
                                let _ = client.send(&m);
                            }
                            for eff in effects {
                                let _ = client.send(&ServerMessage::HostEffect(eff));
                            }
                        }
                    }
                    ClientMessage::ScrollAction { session_id, action } => {
                        if let Some(msg) = workspace.scroll_action(session_id, action, now)
                            && let Some(client) = attached.as_mut()
                        {
                            let _ = client.send(&msg);
                        }
                    }
                    ClientMessage::SearchQuery {
                        session_id,
                        query,
                        step,
                    } => {
                        let msg = workspace.search_query(session_id, query.as_deref(), step);
                        if let Some(client) = attached.as_mut() {
                            let _ = client.send(&msg);
                        }
                    }
                    ClientMessage::ReloadConfiguration => match workspace
                        .reload_config_from_disk(now)
                    {
                        Ok((cfg, updates)) => {
                            if let Some(client) = attached.as_mut() {
                                let _ = client.send(&ServerMessage::ConfigReloaded(cfg));
                                for msg in updates {
                                    let _ = client.send(&msg);
                                }
                            }
                        }
                        Err(err) => {
                            if let Some(client) = attached.as_mut() {
                                let _ = client.send(&ServerMessage::HostEffect(
                                    HostEffectDto::Notice {
                                        is_error: true,
                                        message: format!("Configuration reload failed: {err:#}"),
                                    },
                                ));
                            }
                        }
                    },
                    ClientMessage::ClipboardReadResponse { .. } => {}
                    ClientMessage::SetBackdropAvailable(available) => {
                        let updates = workspace.set_backdrop_available(available, now);
                        if let Some(client) = attached.as_mut() {
                            for msg in updates {
                                let _ = client.send(&msg);
                            }
                        }
                    }
                    ClientMessage::Ping { seq } => {
                        if let Some(client) = attached.as_mut() {
                            let _ = client.send(&ServerMessage::Pong { seq });
                        }
                    }
                    ClientMessage::SetPaneGeometry(geometries) => {
                        workspace.set_pane_geometries(geometries);
                    }
                }
            }
            ServerControl::ClientDisconnected { client_id } => {
                if attached.as_ref().is_some_and(|c| c.id == client_id)
                    && let Some(client) = attached.take()
                {
                    client.close();
                }
            }
            ServerControl::PtyOutput(session_id) => {
                let outcome = workspace.drain_session_output(session_id, attached.is_some(), now);
                if outcome.more_pending {
                    let _ = control_tx.send(ServerControl::PtyOutput(session_id));
                }
                if let Some(client) = attached.as_mut() {
                    if let Some(msg) = outcome.terminal_update {
                        let _ = client.send(&msg);
                    }
                    for eff in outcome.host_effects {
                        let _ = client.send(&ServerMessage::HostEffect(eff));
                    }
                    if outcome.topology_changed {
                        let _ = client.send(&ServerMessage::WorkspaceTopologyChanged(
                            workspace.topology(),
                        ));
                    }
                }
                if workspace.is_session_closed(session_id) {
                    let _ = control_tx.send(ServerControl::PtyExited(session_id));
                }
            }
            ServerControl::PtyExited(session_id) => {
                // Drain any remaining buffered output before closing the pane.
                let outcome = workspace.drain_session_output(session_id, attached.is_some(), now);
                if let Some(client) = attached.as_mut() {
                    if let Some(msg) = outcome.terminal_update {
                        let _ = client.send(&msg);
                    }
                    for eff in outcome.host_effects {
                        let _ = client.send(&ServerMessage::HostEffect(eff));
                    }
                }
                if workspace.is_session_closed(session_id) {
                    let (removed, last_closed) = workspace.remove_session_pane(session_id);
                    if last_closed {
                        if let Some(mut client) = attached.take() {
                            let _ = client.send(&ServerMessage::LastTabClosed);
                            client.close();
                        }
                    } else if removed && let Some(client) = attached.as_mut() {
                        let _ = client.send(&ServerMessage::WorkspaceTopologyChanged(
                            workspace.topology(),
                        ));
                        let title = workspace.active_window_title();
                        let _ = client.send(&ServerMessage::HostEffect(
                            HostEffectDto::SetWindowTitle(title),
                        ));
                    }
                }
            }
            ServerControl::ConfigChanged => match workspace.reload_config_from_disk(now) {
                Ok((cfg, updates)) => {
                    if let Some(client) = attached.as_mut() {
                        let _ = client.send(&ServerMessage::ConfigReloaded(cfg));
                        for msg in updates {
                            let _ = client.send(&msg);
                        }
                    }
                }
                Err(err) => {
                    tracing::warn!(%err, "ignored invalid config.toml reload");
                    if let Some(client) = attached.as_mut() {
                        let _ = client.send(&ServerMessage::HostEffect(HostEffectDto::Notice {
                            is_error: true,
                            message: format!("Configuration reload failed: {err:#}"),
                        }));
                    }
                }
            },
            ServerControl::TrayOpenOrFocus => {
                let mut focused = false;
                if let Some(client) = attached.as_mut() {
                    if client.send(&ServerMessage::FocusWindow) {
                        focused = true;
                    } else if let Some(dead) = attached.take() {
                        dead.close();
                    }
                }
                if !focused {
                    if let Err(err) = workspace.ensure_default_tab(&control_tx) {
                        tracing::warn!(%err, "tray open failed to create default tab");
                    }
                    spawn_sibling_frontend(options.pipe_override.as_deref());
                }
            }
            ServerControl::TrayNewTab => {
                if let Err(err) = workspace.create_tab(None, &control_tx) {
                    tracing::warn!(%err, "tray new tab failed");
                } else {
                    let mut notified = false;
                    if let Some(client) = attached.as_mut() {
                        let ok = client.send(&ServerMessage::WorkspaceTopologyChanged(
                            workspace.topology(),
                        )) && client.send(&ServerMessage::HostEffect(
                            HostEffectDto::SetWindowTitle(workspace.active_window_title()),
                        )) && client.send(&ServerMessage::FocusWindow);
                        if ok {
                            notified = true;
                        } else if let Some(dead) = attached.take() {
                            dead.close();
                        }
                    }
                    if !notified {
                        spawn_sibling_frontend(options.pipe_override.as_deref());
                    }
                }
            }
            ServerControl::TrayQuit | ServerControl::Shutdown => {
                quitting.store(true, Ordering::Release);
                if let Some(mut client) = attached.take() {
                    let _ = client.send(&ServerMessage::ServerQuitting);
                    client.close();
                }
                workspace.retire_all();
                #[cfg(windows)]
                if let Some(mut tray) = tray_handle.take() {
                    tray.shutdown();
                }
                listener.shutdown();
                break;
            }
        }
    }

    quitting.store(true, Ordering::Release);
    #[cfg(windows)]
    if let Some(mut tray) = tray_handle.take() {
        tray.shutdown();
    }
    listener.shutdown();
    let _ = accept_handle.join();
    Ok(())
}

fn spawn_sibling_frontend(pipe_override: Option<&str>) {
    #[cfg(windows)]
    {
        let Ok(current_exe) = std::env::current_exe() else {
            return;
        };
        let Some(frontend) = crate::tray::resolve_sibling_frontend_exe(&current_exe) else {
            return;
        };
        if !frontend.is_file() {
            tracing::warn!(path = %frontend.display(), "sibling harbor.exe not found");
            return;
        }
        let mut cmd = std::process::Command::new(&frontend);
        if let Some(pipe) = pipe_override {
            cmd.env(harbor_ipc::endpoint::PIPE_ENV_VAR, pipe);
        }
        if let Err(err) = cmd.spawn() {
            tracing::warn!(%err, path = %frontend.display(), "failed to spawn sibling harbor.exe");
        }
    }
    #[cfg(not(windows))]
    let _ = pipe_override;
}
