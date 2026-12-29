//! Frontend Named Pipe client, sibling server auto-start, and background IPC reader.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow};
use harbor_ipc::IpcError;
use harbor_ipc::codec::{read_message, write_message};
use harbor_ipc::endpoint::PipeEndpoint;
use harbor_ipc::protocol::{
    ClientMessage, ConfigUpdateDto, ConnectMode, ControlRequest, ControlResponse, HandshakeOutcome,
    ServerMessage, SessionSnapshotDto, WorkspaceTopologyDto,
};
use harbor_ipc::transport::{PipeReader, PipeStream, PipeWriter, client_handshake};

const SERVER_START_TIMEOUT: Duration = Duration::from_secs(5);

/// Resolves the sibling `harbor-server.exe` path next to `client_exe`.
pub(crate) fn resolve_sibling_server_exe(client_exe: &Path) -> Option<PathBuf> {
    let dir = client_exe.parent()?;
    Some(dir.join("harbor-server.exe"))
}

/// Result of connecting to (or auto-starting) `harbor-server.exe`.
pub(crate) enum ConnectOutcome {
    Connected(Box<PendingIpcConnection>),
    FocusedExisting,
}

/// Connected stream + initial `WorkspaceSnapshot` ready for `Shell` initialization.
pub(crate) struct PendingIpcConnection {
    writer: PipeWriter,
    reader: PipeReader,
    initial_snapshot: ServerMessage,
}

pub(crate) struct InitialSnapshotPayload {
    pub(crate) topology: WorkspaceTopologyDto,
    pub(crate) sessions: Vec<SessionSnapshotDto>,
    pub(crate) config: ConfigUpdateDto,
}

impl PendingIpcConnection {
    /// Returns the startup GPU preference carried in the server's initial snapshot.
    pub(crate) fn initial_gpu_preference(&self) -> harbor_config::GpuPreference {
        match &self.initial_snapshot {
            ServerMessage::WorkspaceSnapshot { config, .. } => config.gpu.preference,
            _ => harbor_config::GpuPreference::Auto,
        }
    }

    /// Splits off the send handle and starts a background reader forwarding server messages.
    pub(crate) fn into_managed_client(
        self,
        on_message: impl Fn(ServerMessage) + Send + 'static,
        on_disconnect: impl Fn(String) + Send + 'static,
    ) -> Result<(ManagedIpcClient, InitialSnapshotPayload)> {
        let ServerMessage::WorkspaceSnapshot {
            topology,
            sessions,
            config,
        } = self.initial_snapshot
        else {
            anyhow::bail!("server did not send WorkspaceSnapshot");
        };
        let writer = Arc::new(Mutex::new(self.writer));
        let closed = Arc::new(AtomicBool::new(false));
        let reader_closed = Arc::clone(&closed);
        let mut reader = self.reader;
        let reader_thread = std::thread::Builder::new()
            .name("harbor-ipc-reader".into())
            .spawn(move || {
                loop {
                    match read_message::<_, ServerMessage>(&mut reader) {
                        Ok(message) => on_message(message),
                        Err(err) => {
                            if !reader_closed.load(Ordering::Acquire) {
                                on_disconnect(err.to_string());
                            }
                            break;
                        }
                    }
                }
            })
            .ok();

        Ok((
            ManagedIpcClient {
                client: IpcClient { writer, closed },
                reader_thread,
            },
            InitialSnapshotPayload {
                topology,
                sessions,
                config,
            },
        ))
    }
}

/// Thread-safe handle for sending `ClientMessage`s to `harbor-server.exe`.
#[derive(Clone)]
pub(crate) struct IpcClient {
    writer: Arc<Mutex<PipeWriter>>,
    closed: Arc<AtomicBool>,
}

impl IpcClient {
    pub(crate) fn send(&self, message: &ClientMessage) -> bool {
        if self.closed.load(Ordering::Acquire) {
            return false;
        }
        let Ok(mut writer) = self.writer.lock() else {
            return false;
        };
        if let Err(err) = write_message(&mut *writer, message) {
            tracing::debug!(%err, "failed to send IPC client message");
            return false;
        }
        true
    }

    pub(crate) fn close(&self) {
        self.closed.store(true, Ordering::Release);
        if let Ok(writer) = self.writer.lock() {
            writer.close();
        }
    }

    pub(crate) fn detach_and_close(&self) {
        let _ = self.send(&ClientMessage::Detach);
        self.close();
    }
}

/// Connects to an existing server or auto-starts sibling `harbor-server.exe` on Windows.
pub(crate) fn connect_or_start_server(endpoint: &PipeEndpoint) -> Result<ConnectOutcome> {
    connect_or_start_with(endpoint, || spawn_sibling_server(endpoint))
}

pub(crate) fn connect_or_start_with(
    endpoint: &PipeEndpoint,
    spawn_server: impl FnOnce() -> Result<()>,
) -> Result<ConnectOutcome> {
    match try_connect_once(&endpoint.pipe_name, Duration::ZERO)? {
        Some(outcome) => return Ok(outcome),
        None => {
            spawn_server()?;
        }
    }

    let deadline = Instant::now() + SERVER_START_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if let Some(outcome) = try_connect_once(&endpoint.pipe_name, remaining)? {
            return Ok(outcome);
        }
        if Instant::now() >= deadline {
            anyhow::bail!(
                "timed out waiting for harbor-server on {}",
                endpoint.pipe_name
            );
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn try_connect_once(pipe_name: &str, wait_timeout: Duration) -> Result<Option<ConnectOutcome>> {
    let mut stream = match PipeStream::connect(pipe_name, wait_timeout) {
        Ok(stream) => stream,
        Err(IpcError::ServerUnavailable(_)) => return Ok(None),
        Err(err) => return Err(err.into()),
    };

    let hello = client_handshake(&mut stream, ConnectMode::Attach).context("IPC handshake")?;
    match hello.outcome {
        HandshakeOutcome::FocusedExisting => Ok(Some(ConnectOutcome::FocusedExisting)),
        HandshakeOutcome::Accepted => {
            let (mut reader, writer) = stream.try_split().context("split IPC pipe")?;
            let initial_snapshot: ServerMessage =
                read_message(&mut reader).context("read initial workspace snapshot")?;
            Ok(Some(ConnectOutcome::Connected(Box::new(
                PendingIpcConnection {
                    writer,
                    reader,
                    initial_snapshot,
                },
            ))))
        }
        HandshakeOutcome::Quitting => Ok(None),
        HandshakeOutcome::AlreadyAttached => Ok(Some(ConnectOutcome::FocusedExisting)),
        HandshakeOutcome::VersionMismatch { server_version } => Err(anyhow!(
            "Harbor server protocol mismatch (server={server_version}, client={})",
            harbor_ipc::PROTOCOL_VERSION
        )),
        HandshakeOutcome::Status(_) => Err(anyhow!("unexpected status handshake reply")),
    }
}

/// Sends a single fail-fast `ConnectMode::Control` request without auto-starting `harbor-server`.
pub(crate) fn send_control_request(
    endpoint: &PipeEndpoint,
    request: &ControlRequest,
) -> Result<ControlResponse> {
    let mut stream = match PipeStream::connect(&endpoint.pipe_name, Duration::from_millis(200)) {
        Ok(stream) => stream,
        Err(IpcError::ServerUnavailable(pipe)) => {
            anyhow::bail!("no harbor-server instance is listening on {pipe}");
        }
        Err(err) => return Err(err.into()),
    };

    let hello =
        client_handshake(&mut stream, ConnectMode::Control).context("IPC control handshake")?;
    match hello.outcome {
        HandshakeOutcome::Accepted => {}
        HandshakeOutcome::VersionMismatch { server_version } => {
            anyhow::bail!(
                "Harbor server protocol mismatch (server={server_version}, client={})",
                harbor_ipc::PROTOCOL_VERSION
            );
        }
        other => anyhow::bail!("unexpected control handshake reply: {other:?}"),
    }

    write_message(&mut stream, request).context("send IPC control request")?;
    read_message::<_, ControlResponse>(&mut stream).context("read IPC control response")
}

/// Sends `ConnectMode::RequestQuit` only to `endpoint`, returning `Ok(false)` if no server is listening.
pub(crate) fn quit_server(endpoint: &PipeEndpoint, timeout: Duration) -> Result<bool> {
    let mut stream = match PipeStream::connect(&endpoint.pipe_name, Duration::from_millis(200)) {
        Ok(stream) => stream,
        Err(IpcError::ServerUnavailable(_)) => return Ok(false),
        Err(err) => return Err(err.into()),
    };

    let hello =
        client_handshake(&mut stream, ConnectMode::RequestQuit).context("IPC quit handshake")?;
    let server_pid = hello.server_pid;
    drop(stream);

    let deadline = Instant::now() + timeout;
    #[cfg(windows)]
    if server_pid != std::process::id() {
        wait_for_process_exit(server_pid, timeout);
    }

    loop {
        match PipeStream::connect(&endpoint.pipe_name, Duration::ZERO) {
            Err(IpcError::ServerUnavailable(_)) => return Ok(true),
            Ok(other) => drop(other),
            Err(_) => {}
        }
        if Instant::now() >= deadline {
            anyhow::bail!(
                "timed out waiting for harbor-server (pid={server_pid}) on {} to exit",
                endpoint.pipe_name
            );
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[cfg(windows)]
fn wait_for_process_exit(pid: u32, timeout: Duration) {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    // SAFETY: `OpenProcess` returns a valid handle on success, immediately wrapped in `OwnedHandle`.
    if let Ok(raw) = unsafe { OpenProcess(PROCESS_SYNCHRONIZE, false, pid) } {
        let handle = unsafe { OwnedHandle::from_raw_handle(raw.0) };
        let ms = timeout.as_millis().min(u32::MAX as u128) as u32;
        unsafe {
            let _ = WaitForSingleObject(HANDLE(handle.as_raw_handle()), ms);
        }
    }
}

fn spawn_sibling_server(endpoint: &PipeEndpoint) -> Result<()> {
    let current_exe = std::env::current_exe().context("resolve current harbor.exe path")?;
    let server_exe = resolve_sibling_server_exe(&current_exe)
        .ok_or_else(|| anyhow!("cannot resolve sibling harbor-server.exe directory"))?;
    if !server_exe.is_file() {
        anyhow::bail!(
            "sibling harbor-server.exe not found at {}",
            server_exe.display()
        );
    }

    let mut cmd = std::process::Command::new(&server_exe);
    cmd.arg("--daemonize");
    endpoint.apply_to_command(&mut cmd);
    #[cfg(windows)]
    let mut child = harbor_ipc::process::spawn_detached_with_breakaway_fallback(&mut cmd)
        .with_context(|| format!("spawn sibling {}", server_exe.display()))?;
    #[cfg(not(windows))]
    let mut child = {
        use std::process::Stdio;
        cmd.stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .with_context(|| format!("spawn sibling {}", server_exe.display()))?
    };
    let status = child
        .wait()
        .with_context(|| format!("wait for {} --daemonize", server_exe.display()))?;
    if !status.success() {
        anyhow::bail!(
            "{} --daemonize exited with status {status}",
            server_exe.display()
        );
    }
    Ok(())
}

pub(crate) struct ManagedIpcClient {
    pub(crate) client: IpcClient,
    reader_thread: Option<JoinHandle<()>>,
}

impl Drop for ManagedIpcClient {
    fn drop(&mut self) {
        self.client.close();
        if let Some(handle) = self.reader_thread.take() {
            let _ = handle.join();
        }
    }
}

#[cfg(test)]
mod tests;
