#![cfg(windows)]

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, mpsc};
use std::time::{Duration, Instant};

use harbor_ipc::IpcError;
use harbor_ipc::codec::{read_message, write_message};
use harbor_ipc::endpoint::{InstallMode, PIPE_ENV_VAR, resolve_pipe_name_for};
use harbor_ipc::protocol::{
    ClientMessage, ConnectMode, GroupActionDto, HandshakeOutcome, PaneActionDto, PaneDirectionDto,
    PaneIdDto, PaneNodeDto, RailItemDto, ServerMessage, SessionIdDto, SplitAxisDto, SplitBranchDto,
    TabActionDto, TabIdDto, WorkspaceTopologyDto,
};
use harbor_ipc::transport::{PipeReader, PipeStream, PipeWriter, client_handshake};
use harbor_terminal::TerminalSnapshot;
use harbor_terminal::input::{
    Preedit, TerminalEvent, TerminalKey, TerminalKeyboardEvent, TerminalModifiers,
};

static PIPE_SEQ: AtomicU64 = AtomicU64::new(1);
static SERVER_BIN_BUILD: OnceLock<PathBuf> = OnceLock::new();

fn next_unique_pipe(label: &str) -> String {
    let seq = PIPE_SEQ.fetch_add(1, Ordering::Relaxed);
    format!(r"\\.\pipe\harbor-e2e-{label}-{}-{seq}", std::process::id())
}

fn ensure_server_binary() -> &'static PathBuf {
    SERVER_BIN_BUILD.get_or_init(|| {
        let client_exe = Path::new(env!("CARGO_BIN_EXE_harbor"));
        let bin_dir = client_exe.parent().expect("harbor binary parent dir");
        let server_exe = bin_dir.join("harbor-server.exe");
        let status = Command::new("cargo")
            .args([
                "build",
                "--locked",
                "-p",
                "harbor",
                "-p",
                "harbor-server",
                "--bin",
                "harbor-server",
            ])
            .status()
            .expect("invoke cargo build for harbor-server");
        assert!(status.success(), "cargo build harbor-server failed");
        assert!(
            server_exe.is_file(),
            "expected built harbor-server.exe at {}",
            server_exe.display()
        );
        server_exe
    })
}

fn copy_dir_recursive(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap() {
        let entry = entry.unwrap();
        let src_path = entry.path();
        let dst_path = dst.join(entry.file_name());
        if src_path.is_dir() {
            copy_dir_recursive(&src_path, &dst_path);
        } else {
            fs::copy(&src_path, &dst_path).unwrap();
        }
    }
}

fn stage_conpty(app_dir: &Path) {
    let dst_conpty = app_dir.join("conpty");
    let current_exe = std::env::current_exe().ok();
    let deps_conpty = current_exe
        .as_deref()
        .and_then(Path::parent)
        .map(|dir| dir.join("conpty"));
    if let Some(src) = deps_conpty.filter(|p| p.join("conpty.dll").is_file()) {
        copy_dir_recursive(&src, &dst_conpty);
        return;
    }

    let client_conpty = Path::new(env!("CARGO_BIN_EXE_harbor"))
        .parent()
        .map(|dir| dir.join("conpty"));
    if let Some(src) = client_conpty.filter(|p| p.join("conpty.dll").is_file()) {
        copy_dir_recursive(&src, &dst_conpty);
        return;
    }

    let repo_conpty = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("third_party/conpty");
    fs::create_dir_all(dst_conpty.join("x64")).unwrap();
    fs::copy(
        repo_conpty.join("x64/conpty.dll"),
        dst_conpty.join("conpty.dll"),
    )
    .unwrap();
    fs::copy(
        repo_conpty.join("x64/OpenConsole.exe"),
        dst_conpty.join("x64/OpenConsole.exe"),
    )
    .unwrap();
    let _ = fs::copy(repo_conpty.join("LICENSE"), dst_conpty.join("LICENSE"));
    let _ = fs::copy(repo_conpty.join("VERSION"), dst_conpty.join("VERSION"));
}

struct IsolatedAppDir {
    _temp: tempfile::TempDir,
    app_dir: PathBuf,
    server_exe: PathBuf,
    client_exe: PathBuf,
}

impl IsolatedAppDir {
    fn new(portable: bool) -> Self {
        let temp = tempfile::tempdir().unwrap();
        let app_dir = temp.path().join("harbor");
        fs::create_dir_all(&app_dir).unwrap();

        let src_client = Path::new(env!("CARGO_BIN_EXE_harbor"));
        let src_server = ensure_server_binary();
        let client_exe = app_dir.join("harbor.exe");
        let server_exe = app_dir.join("harbor-server.exe");
        fs::copy(src_client, &client_exe).unwrap();
        fs::copy(src_server, &server_exe).unwrap();
        stage_conpty(&app_dir);

        if portable {
            fs::write(app_dir.join("harbor.portable"), b"").unwrap();
        }
        fs::write(
            app_dir.join("config.toml"),
            "[shell]\nprogram = \"cmd.exe\"\nargs = []\n",
        )
        .unwrap();

        Self {
            _temp: temp,
            app_dir,
            server_exe,
            client_exe,
        }
    }

    fn spawn_server(&self, pipe_name: &str, extra_env: &[(&str, &str)]) -> ServerGuard {
        let mut cmd = Command::new(&self.server_exe);
        cmd.current_dir(&self.app_dir)
            .env(PIPE_ENV_VAR, pipe_name)
            .env("HARBOR_SERVER_NO_TRAY", "1")
            .env("HARBOR_SUPPRESS_FATAL_DIALOG", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        for (k, v) in extra_env {
            cmd.env(k, v);
        }
        let child = cmd.spawn().expect("spawn isolated harbor-server.exe");
        wait_for_server_ready(pipe_name, Duration::from_secs(5));
        ServerGuard {
            child: Some(child),
            pipe_name: pipe_name.to_owned(),
        }
    }

    fn spawn_server_for_kill(&self, pipe_name: &str) -> ServerGuard {
        // Redirect coverage output outside CARGO_TARGET_DIR and app_dir so an
        // intentional TerminateProcess never leaves a truncated .profraw for
        // llvm-profdata merge or pollutes app_dir with default.profraw.
        if std::env::var_os("LLVM_PROFILE_FILE").is_some() {
            let discard_profile = self._temp.path().join("killed-server-%p-%m.profraw");
            let discard_str = discard_profile.to_string_lossy();
            self.spawn_server(pipe_name, &[("LLVM_PROFILE_FILE", discard_str.as_ref())])
        } else {
            self.spawn_server(pipe_name, &[])
        }
    }
}

struct ServerGuard {
    child: Option<Child>,
    pipe_name: String,
}

impl ServerGuard {
    fn kill_and_wait(&mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn try_wait(&mut self) -> Option<std::process::ExitStatus> {
        self.child
            .as_mut()
            .and_then(|child| child.try_wait().ok().flatten())
    }

    fn wait_exit(&mut self, timeout: Duration) -> std::process::ExitStatus {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(status) = self.try_wait() {
                return status;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for harbor-server to exit"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }
}

impl Drop for ServerGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take()
            && let Ok(None) = child.try_wait()
        {
            if let Ok(mut stream) = PipeStream::connect(&self.pipe_name, Duration::from_millis(500))
            {
                let _ = client_handshake(&mut stream, ConnectMode::RequestQuit);
            }
            let deadline = Instant::now() + Duration::from_secs(10);
            while Instant::now() < deadline {
                if child.try_wait().ok().flatten().is_some() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            if let Ok(None) = child.try_wait() {
                let _ = child.kill();
            }
            let _ = child.wait();
        }
    }
}

fn wait_for_server_ready(pipe_name: &str, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        match PipeStream::connect(pipe_name, Duration::from_millis(100)) {
            Ok(mut stream) => {
                if let Ok(hello) = client_handshake(&mut stream, ConnectMode::ProbeStatus)
                    && matches!(hello.outcome, HandshakeOutcome::Status(_))
                {
                    return;
                }
            }
            Err(IpcError::ServerUnavailable(_)) => {}
            Err(err) => panic!("unexpected connect error while waiting for server: {err}"),
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for server on {pipe_name}"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn probe_status(pipe_name: &str) -> harbor_ipc::protocol::ServerStatusDto {
    let mut stream =
        PipeStream::connect(pipe_name, Duration::from_secs(2)).expect("connect for status probe");
    let hello = client_handshake(&mut stream, ConnectMode::ProbeStatus).expect("probe handshake");
    match hello.outcome {
        HandshakeOutcome::Status(status) => status,
        other => panic!("expected Status outcome, got {other:?}"),
    }
}

fn wait_for_status(
    pipe_name: &str,
    timeout: Duration,
    pred: impl Fn(&harbor_ipc::protocol::ServerStatusDto) -> bool,
) -> harbor_ipc::protocol::ServerStatusDto {
    let deadline = Instant::now() + timeout;
    loop {
        let status = probe_status(pipe_name);
        if pred(&status) {
            return status;
        }
        if Instant::now() >= deadline {
            panic!("timed out waiting for expected server status; last observed: {status:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

struct TestClient {
    writer: PipeWriter,
    rx: mpsc::Receiver<Result<ServerMessage, String>>,
    _reader_thread: Option<std::thread::JoinHandle<()>>,
    snapshots: HashMap<SessionIdDto, Arc<TerminalSnapshot>>,
}

impl TestClient {
    fn attach(pipe_name: &str) -> (Self, ServerMessage) {
        let mut stream =
            PipeStream::connect(pipe_name, Duration::from_secs(2)).expect("connect to pipe");
        let hello = client_handshake(&mut stream, ConnectMode::Attach).expect("attach handshake");
        assert_eq!(hello.outcome, HandshakeOutcome::Accepted);
        let (mut reader, writer) = stream.try_split().expect("split pipe");
        let initial_snapshot: ServerMessage =
            read_message(&mut reader).expect("read initial WorkspaceSnapshot");

        let (tx, rx) = mpsc::channel();
        let reader_thread = std::thread::spawn(move || {
            let mut reader: PipeReader = reader;
            loop {
                match read_message::<_, ServerMessage>(&mut reader) {
                    Ok(msg) => {
                        if tx.send(Ok(msg)).is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        let _ = tx.send(Err(err.to_string()));
                        break;
                    }
                }
            }
        });

        let mut client = Self {
            writer,
            rx,
            _reader_thread: Some(reader_thread),
            snapshots: HashMap::new(),
        };
        client.ingest_message(&initial_snapshot);
        (client, initial_snapshot)
    }

    fn ingest_message(&mut self, msg: &ServerMessage) {
        match msg {
            ServerMessage::WorkspaceSnapshot { sessions, .. } => {
                self.snapshots.clear();
                for sess in sessions {
                    let prev = self.snapshots.get(&sess.session_id).map(Arc::as_ref);
                    if let Ok((proj, _)) = sess
                        .projection
                        .clone()
                        .into_projection(prev, Instant::now())
                    {
                        self.snapshots.insert(sess.session_id, proj.snapshot);
                    }
                }
            }
            ServerMessage::TerminalUpdate {
                session_id,
                update_id,
                projection,
            } => {
                let prev = self.snapshots.get(session_id).map(Arc::as_ref);
                if let Ok((proj, _)) = projection.clone().into_projection(prev, Instant::now()) {
                    self.snapshots.insert(*session_id, proj.snapshot);
                }
                let _ = write_message(
                    &mut self.writer,
                    &ClientMessage::AcknowledgeUpdate {
                        session_id: *session_id,
                        update_id: *update_id,
                    },
                );
            }
            _ => {}
        }
    }

    fn send(&mut self, msg: &ClientMessage) {
        write_message(&mut self.writer, msg).expect("write ClientMessage");
    }

    fn send_command_line(&mut self, session_id: SessionIdDto, command: &str) {
        self.send(&ClientMessage::TerminalInput {
            session_id,
            event: TerminalEvent::Keyboard(TerminalKeyboardEvent::Ime(command.to_owned())),
        });
        self.send(&ClientMessage::TerminalInput {
            session_id,
            event: TerminalEvent::Keyboard(TerminalKeyboardEvent::key_down(
                TerminalKey::Enter,
                TerminalModifiers::default(),
            )),
        });
    }

    fn visible_text(&self, session_id: SessionIdDto) -> String {
        let Some(snap) = self.snapshots.get(&session_id) else {
            return String::new();
        };
        let mut out = String::new();
        for row in 0..snap.rows {
            for col in 0..snap.cols {
                out.push(snap.cell(row, col).ch);
            }
            out.push('\n');
        }
        out
    }

    fn recv_until<T>(
        &mut self,
        timeout: Duration,
        mut pred: impl FnMut(&ServerMessage) -> Option<T>,
    ) -> T {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(!remaining.is_zero(), "timed out waiting for ServerMessage");
            match self.rx.recv_timeout(remaining) {
                Ok(Ok(msg)) => {
                    self.ingest_message(&msg);
                    if let Some(found) = pred(&msg) {
                        return found;
                    }
                }
                Ok(Err(err)) => panic!("pipe disconnected unexpectedly while waiting: {err}"),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    panic!("timed out waiting for expected ServerMessage");
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    panic!("reader channel closed unexpectedly");
                }
            }
        }
    }

    fn wait_for_text(&mut self, session_id: SessionIdDto, needle: &str, timeout: Duration) {
        if self.visible_text(session_id).contains(needle) {
            return;
        }
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                panic!(
                    "timed out waiting for {needle:?} in terminal session {session_id:?}; got:\n{}",
                    self.visible_text(session_id)
                );
            }
            match self.rx.recv_timeout(remaining) {
                Ok(Ok(msg)) => {
                    self.ingest_message(&msg);
                    if self.visible_text(session_id).contains(needle) {
                        return;
                    }
                }
                Ok(Err(err)) => panic!("unexpected disconnect waiting for text: {err}"),
                Err(_) => panic!(
                    "timed out waiting for {needle:?} in terminal session {session_id:?}; got:\n{}",
                    self.visible_text(session_id)
                ),
            }
        }
    }

    fn wait_for_disconnect(&self, timeout: Duration) -> String {
        let deadline = Instant::now() + timeout;
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            assert!(
                !remaining.is_zero(),
                "timed out waiting for client disconnect"
            );
            match self.rx.recv_timeout(remaining) {
                Ok(Ok(_)) => {}
                Ok(Err(err)) => return err,
                Err(mpsc::RecvTimeoutError::Disconnected) => return "channel closed".to_owned(),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    panic!("timed out waiting for disconnect event");
                }
            }
        }
    }

    fn detach(mut self) {
        let _ = write_message(&mut self.writer, &ClientMessage::Detach);
        self.writer.close();
        if let Some(handle) = self._reader_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for TestClient {
    fn drop(&mut self) {
        self.writer.close();
        if let Some(handle) = self._reader_thread.take() {
            let _ = handle.join();
        }
    }
}

fn first_session_id(snapshot: &ServerMessage) -> SessionIdDto {
    match snapshot {
        ServerMessage::WorkspaceSnapshot { sessions, .. } => sessions[0].session_id,
        other => panic!("expected WorkspaceSnapshot, got {other:?}"),
    }
}

#[test]
fn cold_launch_spawns_server_attaches_and_runs_interactive_terminal() {
    let app = IsolatedAppDir::new(true);
    let pipe = next_unique_pipe("cold-launch");
    let _server = app.spawn_server(&pipe, &[]);

    let (mut client, snapshot) = TestClient::attach(&pipe);
    let session_id = first_session_id(&snapshot);

    let marker = "HARBOR_E2E_COLD_ECHO_7711";
    client.send_command_line(session_id, &format!("echo {marker}"));
    client.wait_for_text(session_id, marker, Duration::from_secs(6));
    client.detach();
}

#[test]
fn window_close_detaches_while_terminal_continues_and_reattaches() {
    let app = IsolatedAppDir::new(true);
    let pipe = next_unique_pipe("detach-reattach");
    let mut server = app.spawn_server(&pipe, &[]);

    let (mut client, snapshot) = TestClient::attach(&pipe);
    let session1 = first_session_id(&snapshot);

    // Split vertically and add a second tab so topology must survive detach.
    client.send(&ClientMessage::PaneAction(PaneActionDto::SplitVertical));
    let split_topo = client.recv_until(Duration::from_secs(5), |msg| match msg {
        ServerMessage::WorkspaceTopologyChanged(topo)
            if matches!(topo.tabs[0].tree, PaneNodeDto::Split { .. }) =>
        {
            Some(topo.clone())
        }
        _ => None,
    });
    assert!(matches!(split_topo.tabs[0].tree, PaneNodeDto::Split { .. }));

    client.send(&ClientMessage::TabAction(TabActionDto::New));
    let two_tab_topo = client.recv_until(Duration::from_secs(5), |msg| match msg {
        ServerMessage::WorkspaceTopologyChanged(topo) if topo.tabs.len() == 2 => Some(topo.clone()),
        _ => None,
    });
    assert_eq!(two_tab_topo.tabs.len(), 2);

    let marker = "HARBOR_E2E_PERSISTED_AFTER_DETACH_8822";
    client.send_command_line(session1, &format!("echo {marker}"));
    client.wait_for_text(session1, marker, Duration::from_secs(6));

    // Closing the frontend detaches cleanly; server stays running with both tabs intact.
    client.detach();
    let status = wait_for_status(&pipe, Duration::from_secs(2), |s| !s.attached);
    assert!(!status.attached);
    assert_eq!(status.tab_count, 2);
    assert!(server.try_wait().is_none());

    // Re-attaching restores both tabs, the vertical split, and preserved terminal output.
    let (client2, reattach_snapshot) = TestClient::attach(&pipe);
    match &reattach_snapshot {
        ServerMessage::WorkspaceSnapshot {
            topology, sessions, ..
        } => {
            assert_eq!(topology.tabs.len(), 2);
            assert!(matches!(topology.tabs[0].tree, PaneNodeDto::Split { .. }));
            assert!(sessions.len() >= 3);
        }
        other => panic!("expected WorkspaceSnapshot, got {other:?}"),
    }
    assert!(
        client2.visible_text(session1).contains(marker),
        "reattached snapshot lost prior terminal output:\n{}",
        client2.visible_text(session1)
    );
    client2.detach();
}

#[test]
fn closing_last_tab_leaves_server_alive_with_zero_sessions_and_reattach_creates_default_tab() {
    let app = IsolatedAppDir::new(true);
    let pipe = next_unique_pipe("last-tab");
    let mut server = app.spawn_server(&pipe, &[]);

    let (mut client, _snapshot) = TestClient::attach(&pipe);
    client.send(&ClientMessage::TabAction(TabActionDto::CloseActive));
    client.recv_until(Duration::from_secs(5), |msg| {
        matches!(msg, ServerMessage::LastTabClosed).then_some(())
    });
    client.detach();

    let status = wait_for_status(&pipe, Duration::from_secs(2), |s| {
        !s.attached && s.tab_count == 0
    });
    assert!(!status.attached);
    assert_eq!(status.tab_count, 0);
    assert!(server.try_wait().is_none());

    // Re-attaching to a zero-session server opens a fresh default tab.
    let (client2, snapshot2) = TestClient::attach(&pipe);
    match &snapshot2 {
        ServerMessage::WorkspaceSnapshot {
            topology, sessions, ..
        } => {
            assert_eq!(topology.tabs.len(), 1);
            assert_eq!(sessions.len(), 1);
        }
        other => panic!("expected WorkspaceSnapshot, got {other:?}"),
    }
    client2.detach();
}

#[test]
fn duplicate_attach_focuses_existing_attached_client() {
    let app = IsolatedAppDir::new(true);
    let pipe = next_unique_pipe("duplicate-focus");
    let _server = app.spawn_server(&pipe, &[]);

    let (mut client1, _snapshot) = TestClient::attach(&pipe);

    let mut second_stream =
        PipeStream::connect(&pipe, Duration::from_secs(2)).expect("second connect");
    let hello =
        client_handshake(&mut second_stream, ConnectMode::Attach).expect("second handshake");
    assert_eq!(hello.outcome, HandshakeOutcome::FocusedExisting);

    client1.recv_until(Duration::from_secs(4), |msg| {
        matches!(msg, ServerMessage::FocusWindow).then_some(())
    });
    client1.detach();
}

#[test]
fn quit_request_terminates_server_cleanly_and_notifies_attached_client() {
    let app = IsolatedAppDir::new(true);
    let pipe = next_unique_pipe("quit-clean");
    let mut server = app.spawn_server(&pipe, &[]);

    let (mut client1, _snapshot) = TestClient::attach(&pipe);

    let mut quit_stream = PipeStream::connect(&pipe, Duration::from_secs(2)).expect("quit connect");
    let hello =
        client_handshake(&mut quit_stream, ConnectMode::RequestQuit).expect("quit handshake");
    assert_eq!(hello.outcome, HandshakeOutcome::Quitting);

    client1.recv_until(Duration::from_secs(4), |msg| {
        matches!(msg, ServerMessage::ServerQuitting).then_some(())
    });
    let exit_status = server.wait_exit(Duration::from_secs(5));
    assert!(
        exit_status.success(),
        "expected clean exit after quit, got {exit_status:?}"
    );
}

#[test]
fn installed_and_portable_instances_stay_isolated() {
    let installed_app = IsolatedAppDir::new(false);
    let portable_a = IsolatedAppDir::new(true);
    let portable_b = IsolatedAppDir::new(true);

    let installed_ep = resolve_pipe_name_for(Some(&installed_app.client_exe), "e2e-user");
    let portable_a_ep = resolve_pipe_name_for(Some(&portable_a.client_exe), "e2e-user");
    let portable_b_ep = resolve_pipe_name_for(Some(&portable_b.client_exe), "e2e-user");

    assert_eq!(installed_ep.mode, InstallMode::Installed);
    assert_eq!(portable_a_ep.mode, InstallMode::Portable);
    assert_eq!(portable_b_ep.mode, InstallMode::Portable);
    assert_ne!(installed_ep.pipe_name, portable_a_ep.pipe_name);
    assert_ne!(portable_a_ep.pipe_name, portable_b_ep.pipe_name);

    let pipe_installed = next_unique_pipe("isolated-installed");
    let pipe_portable = next_unique_pipe("isolated-portable");
    let _srv_installed = installed_app.spawn_server(&pipe_installed, &[]);
    let _srv_portable = portable_a.spawn_server(&pipe_portable, &[]);

    let st_installed = probe_status(&pipe_installed);
    let st_portable = probe_status(&pipe_portable);
    assert!(!st_installed.portable);
    assert!(st_portable.portable);
    assert_ne!(st_installed.server_pid, st_portable.server_pid);

    let (mut client_i, snap_i) = TestClient::attach(&pipe_installed);
    let (mut client_p, snap_p) = TestClient::attach(&pipe_portable);
    let sess_i = first_session_id(&snap_i);
    let sess_p = first_session_id(&snap_p);

    client_i.send_command_line(sess_i, "echo INSTALLED_ONLY_MARKER");
    client_p.send_command_line(sess_p, "echo PORTABLE_ONLY_MARKER");
    client_i.wait_for_text(sess_i, "INSTALLED_ONLY_MARKER", Duration::from_secs(6));
    client_p.wait_for_text(sess_p, "PORTABLE_ONLY_MARKER", Duration::from_secs(6));

    assert!(
        !client_i
            .visible_text(sess_i)
            .contains("PORTABLE_ONLY_MARKER")
    );
    assert!(
        !client_p
            .visible_text(sess_p)
            .contains("INSTALLED_ONLY_MARKER")
    );

    client_i.detach();
    client_p.detach();
}

#[test]
fn unexpected_server_exit_surfaces_disconnect_and_allows_relaunch() {
    let app = IsolatedAppDir::new(true);
    let pipe = next_unique_pipe("unexpected-exit");
    let mut server = app.spawn_server_for_kill(&pipe);

    let (client, _snapshot) = TestClient::attach(&pipe);
    server.kill_and_wait();

    // Attached reader must observe disconnect immediately instead of hanging.
    let err = client.wait_for_disconnect(Duration::from_secs(3));
    assert!(!err.is_empty());
    drop(client);

    // Launching a fresh server on the same endpoint allows immediate recovery.
    let _restarted = app.spawn_server(&pipe, &[]);
    let (client2, snapshot2) = TestClient::attach(&pipe);
    match snapshot2 {
        ServerMessage::WorkspaceSnapshot { topology, .. } => assert_eq!(topology.tabs.len(), 1),
        other => panic!("expected WorkspaceSnapshot after restart, got {other:?}"),
    }
    client2.detach();
}

#[test]
fn diagnostics_cli_collects_server_and_client_logs_and_live_server_status() {
    let app = IsolatedAppDir::new(true);
    let pipe = next_unique_pipe("diag-unified");
    let out_dir = app._temp.path().join("diag-out");
    fs::create_dir_all(&out_dir).unwrap();

    // Run server with info-level logs so harbor-server.log is actively written in app_dir.
    let _server = app.spawn_server(&pipe, &[("RUST_LOG", "info")]);
    let (mut client, snapshot) = TestClient::attach(&pipe);
    let session_id = first_session_id(&snapshot);
    let terminal_secret = "HARBOR_DIAG_TERMINAL_SECRET_4455";
    client.send_command_line(session_id, &format!("echo {terminal_secret}"));
    client.wait_for_text(session_id, terminal_secret, Duration::from_secs(6));
    client.detach();

    // Wait briefly for server tracing_appender background flush to write harbor-server.log.
    let server_log = app.app_dir.join("harbor-server.log");
    let deadline = Instant::now() + Duration::from_secs(3);
    while !server_log.exists() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
    }

    fs::write(
        app.app_dir.join("harbor.log"),
        "{\"level\":\"INFO\",\"fields\":{\"message\":\"client ok\"}}\n",
    )
    .unwrap();

    let output = Command::new(&app.client_exe)
        .args(["--diagnostics", "--output"])
        .arg(&out_dir)
        .current_dir(&app.app_dir)
        .env(PIPE_ENV_VAR, &pipe)
        .env("HARBOR_SUPPRESS_FATAL_DIALOG", "1")
        .output()
        .expect("run harbor --diagnostics");
    assert!(
        output.status.success(),
        "harbor --diagnostics failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let bundle_path = PathBuf::from(String::from_utf8_lossy(&output.stdout).trim());
    assert!(bundle_path.is_dir());
    let summary = fs::read_to_string(bundle_path.join("summary.json")).unwrap();
    assert!(summary.contains("\"server\": {"));
    assert!(summary.contains("\"reachable\": true"));
    assert!(summary.contains("\"tab_count\": 1"));
    assert!(summary.contains("\"portable\": true"));
    assert!(bundle_path.join("harbor.log").is_file());
    assert!(
        bundle_path.join("harbor-server.log").is_file(),
        "expected harbor-server.log in {}",
        bundle_path.display()
    );
    assert!(!summary.contains(terminal_secret));
    let server_log_copy = fs::read_to_string(bundle_path.join("harbor-server.log")).unwrap();
    assert!(!server_log_copy.contains(terminal_secret));
}

fn first_leaf_session(tree: &PaneNodeDto) -> SessionIdDto {
    match tree {
        PaneNodeDto::Leaf { session_id, .. } => *session_id,
        PaneNodeDto::Split { first, .. } => first_leaf_session(first),
    }
}

fn recv_topology(
    client: &mut TestClient,
    timeout: Duration,
    mut pred: impl FnMut(&WorkspaceTopologyDto) -> bool,
) -> WorkspaceTopologyDto {
    client.recv_until(timeout, |msg| match msg {
        ServerMessage::WorkspaceTopologyChanged(topo) if pred(topo) => Some(topo.clone()),
        _ => None,
    })
}

fn toml_literal_path(path: &Path) -> String {
    format!("'{}'", path.display())
}

#[test]
fn tab_groups_e2e_crud_directory_inheritance_and_reattach() {
    let app = IsolatedAppDir::new(true);
    let base = app._temp.path();
    let shell_dir = base.join("e2e_shell_ws");
    let group_dir = base.join("e2e_grp_ws");
    let profile_dir = base.join("e2e_prof_ws");
    fs::create_dir_all(&shell_dir).unwrap();
    fs::create_dir_all(&group_dir).unwrap();
    fs::create_dir_all(&profile_dir).unwrap();

    fs::write(
        app.app_dir.join("config.toml"),
        format!(
            "[shell]\nprogram = \"cmd.exe\"\nargs = []\ndirectory = {}\n\n\
             [profiles.explicit]\nname = \"Explicit Dir\"\nprogram = \"cmd.exe\"\nargs = []\ndirectory = {}\n\n\
             [profiles.inherit]\nname = \"Inherit Group Dir\"\nprogram = \"cmd.exe\"\nargs = []\n",
            toml_literal_path(&shell_dir),
            toml_literal_path(&profile_dir),
        ),
    )
    .unwrap();

    let pipe = next_unique_pipe("tab-groups-crud");
    let _server = app.spawn_server(&pipe, &[]);
    let (mut client, snapshot) = TestClient::attach(&pipe);
    let initial_tab_id = match &snapshot {
        ServerMessage::WorkspaceSnapshot { topology, .. } => topology.tabs[0].id,
        other => panic!("expected WorkspaceSnapshot, got {other:?}"),
    };

    // E1: Create a group with default_directory and launch a new tab inside it.
    let group_dir_str = group_dir.to_string_lossy().into_owned();
    client.send(&ClientMessage::GroupAction(GroupActionDto::Create {
        name: "Repo".to_owned(),
        default_directory: Some(group_dir_str.clone()),
        persistent: false,
    }));
    let topo = recv_topology(&mut client, Duration::from_secs(3), |t| t.groups.len() == 1);
    let g1 = topo.groups[0].id;
    assert_eq!(
        topo.groups[0].default_directory.as_deref(),
        Some(group_dir_str.as_str())
    );

    client.send(&ClientMessage::TabAction(TabActionDto::NewInGroup(g1)));
    let topo = recv_topology(&mut client, Duration::from_secs(4), |t| {
        t.tabs.iter().any(|tab| tab.group_id == Some(g1))
    });
    let g1_tab = topo
        .tabs
        .iter()
        .find(|tab| tab.group_id == Some(g1))
        .expect("g1 tab");
    let g1_tab_id = g1_tab.id;
    let g1_sess = first_leaf_session(&g1_tab.tree);
    client.send_command_line(g1_sess, "cd");
    client.wait_for_text(g1_sess, "e2e_grp_ws", Duration::from_secs(6));

    // E2: Named profile with explicit directory overrides group directory; profile without directory inherits group directory.
    client.send(&ClientMessage::LaunchProfile {
        profile_id: "explicit".to_owned(),
        in_new_tab: true,
        source_session: None,
        target_group: Some(g1),
    });
    let topo = recv_topology(&mut client, Duration::from_secs(4), |t| {
        t.tabs.iter().filter(|tab| tab.group_id == Some(g1)).count() == 2
    });
    let explicit_tab = topo
        .tabs
        .iter()
        .find(|tab| tab.group_id == Some(g1) && tab.id != g1_tab_id)
        .expect("explicit profile tab");
    let explicit_tab_id = explicit_tab.id;
    let explicit_sess = first_leaf_session(&explicit_tab.tree);
    client.send_command_line(explicit_sess, "cd");
    client.wait_for_text(explicit_sess, "e2e_prof_ws", Duration::from_secs(6));

    client.send(&ClientMessage::LaunchProfile {
        profile_id: "inherit".to_owned(),
        in_new_tab: true,
        source_session: None,
        target_group: Some(g1),
    });
    let topo = recv_topology(&mut client, Duration::from_secs(4), |t| {
        t.tabs.iter().filter(|tab| tab.group_id == Some(g1)).count() == 3
    });
    let inherit_tab = topo
        .tabs
        .iter()
        .find(|tab| tab.group_id == Some(g1) && tab.id != g1_tab_id && tab.id != explicit_tab_id)
        .expect("inherit profile tab");
    let inherit_sess = first_leaf_session(&inherit_tab.tree);
    client.send_command_line(inherit_sess, "cd");
    client.wait_for_text(inherit_sess, "e2e_grp_ws", Duration::from_secs(6));

    // E4 & E5: New tab while g1 tab is active inherits g1; MoveTab extracts it to ungrouped; CreateFromTabs merges two ungrouped tabs into a new group.
    client.send(&ClientMessage::TabAction(TabActionDto::New));
    let topo = recv_topology(&mut client, Duration::from_secs(4), |t| {
        t.tabs.iter().filter(|tab| tab.group_id == Some(g1)).count() == 4
    });
    let extra_tab = topo
        .tabs
        .iter()
        .find(|tab| {
            tab.group_id == Some(g1)
                && tab.id != g1_tab_id
                && tab.id != explicit_tab_id
                && tab.id != inherit_tab.id
        })
        .expect("new tab inheriting active g1 group")
        .id;

    client.send(&ClientMessage::GroupAction(GroupActionDto::MoveTab {
        tab_id: extra_tab,
        group_id: None,
        index: Some(1),
    }));
    let topo = recv_topology(&mut client, Duration::from_secs(3), |t| {
        t.tabs
            .iter()
            .any(|tab| tab.id == extra_tab && tab.group_id.is_none())
    });
    assert_eq!(
        topo.tabs
            .iter()
            .filter(|tab| tab.group_id.is_none())
            .count(),
        2
    );

    client.send(&ClientMessage::GroupAction(
        GroupActionDto::CreateFromTabs {
            dragged_tab: extra_tab,
            target_tab: initial_tab_id,
        },
    ));
    let topo = recv_topology(&mut client, Duration::from_secs(3), |t| t.groups.len() == 2);
    let g2 = topo
        .groups
        .iter()
        .find(|g| g.id != g1)
        .expect("auto-created hover group")
        .id;
    assert_eq!(
        topo.tabs
            .iter()
            .filter(|tab| tab.group_id == Some(g2))
            .count(),
        2
    );

    client.send(&ClientMessage::GroupAction(GroupActionDto::SetCollapsed {
        group_id: g1,
        collapsed: true,
    }));
    let expected_topo = recv_topology(&mut client, Duration::from_secs(3), |t| {
        t.groups.iter().any(|g| g.id == g1 && g.collapsed)
    });

    // E8: Client detach and fresh reattach preserves complete group, collapse, member, and rail order state.
    client.detach();
    let (mut client2, reattach_snap) = TestClient::attach(&pipe);
    let ServerMessage::WorkspaceSnapshot {
        topology: re_topo, ..
    } = reattach_snap
    else {
        panic!("expected WorkspaceSnapshot on reattach");
    };
    assert_eq!(re_topo.groups, expected_topo.groups);
    assert_eq!(re_topo.rail_order, expected_topo.rail_order);
    assert_eq!(re_topo.tabs.len(), expected_topo.tabs.len());

    // E7: Closing all member tabs leaves g2 as an empty group; deleting g1 ungroups its members cleanly.
    let g2_members: Vec<TabIdDto> = re_topo
        .tabs
        .iter()
        .filter(|tab| tab.group_id == Some(g2))
        .map(|tab| tab.id)
        .collect();
    for tab_id in g2_members {
        client2.send(&ClientMessage::TabAction(TabActionDto::Close(tab_id)));
    }
    let after_close = recv_topology(&mut client2, Duration::from_secs(4), |t| {
        t.tabs.iter().all(|tab| tab.group_id != Some(g2))
    });
    assert!(
        after_close.groups.iter().any(|g| g.id == g2),
        "empty group g2 must remain in rail until deleted"
    );

    let g1_member_count = after_close
        .tabs
        .iter()
        .filter(|tab| tab.group_id == Some(g1))
        .count();
    let total_tabs_before_delete = after_close.tabs.len();
    client2.send(&ClientMessage::GroupAction(GroupActionDto::Delete {
        group_id: g1,
    }));
    let after_delete = recv_topology(&mut client2, Duration::from_secs(3), |t| {
        t.groups.iter().all(|g| g.id != g1)
    });
    assert_eq!(after_delete.tabs.len(), total_tabs_before_delete);
    assert_eq!(
        after_delete
            .tabs
            .iter()
            .filter(|tab| tab.group_id.is_none())
            .count(),
        g1_member_count
    );
    assert!(
        !after_delete.rail_order.contains(&RailItemDto::Group(g1)),
        "deleted group must leave rail_order"
    );

    client2.detach();
}

#[test]
fn tab_groups_e2e_persistence_and_portable_isolation() {
    let portable_a = IsolatedAppDir::new(true);
    let portable_b = IsolatedAppDir::new(true);
    let config_path = portable_a.app_dir.join("config.toml");
    let config_before = fs::read_to_string(&config_path).unwrap();
    let saved_dir = portable_a._temp.path().join("persisted_ws");
    fs::create_dir_all(&saved_dir).unwrap();
    let saved_dir_str = saved_dir.to_string_lossy().into_owned();

    let pipe_a = next_unique_pipe("tab-groups-persist-a");
    let mut server_a = portable_a.spawn_server(&pipe_a, &[]);
    let (mut client_a, _) = TestClient::attach(&pipe_a);

    client_a.send(&ClientMessage::GroupAction(GroupActionDto::Create {
        name: "Persisted".to_owned(),
        default_directory: Some(saved_dir_str.clone()),
        persistent: true,
    }));
    let topo = recv_topology(&mut client_a, Duration::from_secs(3), |t| {
        t.groups.iter().any(|g| g.name == "Persisted")
    });
    let persisted_id = topo
        .groups
        .iter()
        .find(|g| g.name == "Persisted")
        .unwrap()
        .id;

    client_a.send(&ClientMessage::GroupAction(GroupActionDto::SetCollapsed {
        group_id: persisted_id,
        collapsed: true,
    }));
    client_a.send(&ClientMessage::GroupAction(GroupActionDto::Create {
        name: "Ephemeral".to_owned(),
        default_directory: None,
        persistent: false,
    }));
    let _ = recv_topology(&mut client_a, Duration::from_secs(3), |t| {
        t.groups.len() == 2 && t.groups.iter().any(|g| g.id == persisted_id && g.collapsed)
    });

    // State file lives in portable_a's isolated dir and never mutates config.toml.
    let state_file_a = portable_a.app_dir.join("tab-groups.json");
    assert!(
        state_file_a.is_file(),
        "expected isolated portable tab-groups.json at {}",
        state_file_a.display()
    );
    assert_eq!(fs::read_to_string(&config_path).unwrap(), config_before);

    // Portable B runs isolated and must not see Portable A's persisted groups.
    let pipe_b = next_unique_pipe("tab-groups-persist-b");
    let server_b = portable_b.spawn_server(&pipe_b, &[]);
    let (client_b, snap_b) = TestClient::attach(&pipe_b);
    match snap_b {
        ServerMessage::WorkspaceSnapshot { topology, .. } => {
            assert!(topology.groups.is_empty());
        }
        other => panic!("expected WorkspaceSnapshot for portable_b, got {other:?}"),
    }
    client_b.detach();
    drop(server_b);

    // Restart server A cleanly and verify only the persistent group returns (collapsed + default_directory, empty).
    client_a.send(&ClientMessage::QuitServer);
    assert!(server_a.wait_exit(Duration::from_secs(5)).success());
    drop(client_a);

    let pipe_a2 = next_unique_pipe("tab-groups-persist-a2");
    let mut server_a2 = portable_a.spawn_server(&pipe_a2, &[]);
    let (mut client_a2, snap_a2) = TestClient::attach(&pipe_a2);
    let restored_id = match snap_a2 {
        ServerMessage::WorkspaceSnapshot { topology, .. } => {
            assert_eq!(topology.groups.len(), 1);
            let grp = &topology.groups[0];
            assert_eq!(grp.name, "Persisted");
            assert_eq!(
                grp.default_directory.as_deref(),
                Some(saved_dir_str.as_str())
            );
            assert!(grp.collapsed);
            assert!(grp.persistent);
            assert!(topology.tabs.iter().all(|t| t.group_id != Some(grp.id)));
            grp.id
        }
        other => panic!("expected WorkspaceSnapshot after restart, got {other:?}"),
    };

    // Disabling persistence removes the group from future restarts.
    client_a2.send(&ClientMessage::GroupAction(GroupActionDto::SetPersistent {
        group_id: restored_id,
        persistent: false,
    }));
    let _ = recv_topology(&mut client_a2, Duration::from_secs(3), |t| {
        t.groups
            .iter()
            .any(|g| g.id == restored_id && !g.persistent)
    });
    client_a2.send(&ClientMessage::QuitServer);
    assert!(server_a2.wait_exit(Duration::from_secs(5)).success());
    drop(client_a2);

    let pipe_a3 = next_unique_pipe("tab-groups-persist-a3");
    let _server_a3 = portable_a.spawn_server(&pipe_a3, &[]);
    let (client_a3, snap_a3) = TestClient::attach(&pipe_a3);
    match snap_a3 {
        ServerMessage::WorkspaceSnapshot { topology, .. } => {
            assert!(
                topology.groups.is_empty(),
                "disabling persistence must exclude group on next restart"
            );
        }
        other => panic!("expected WorkspaceSnapshot on third boot, got {other:?}"),
    }
    client_a3.detach();
}

fn find_pane_session(node: &PaneNodeDto, target: PaneIdDto) -> Option<SessionIdDto> {
    match node {
        PaneNodeDto::Leaf {
            pane_id,
            session_id,
            ..
        } if *pane_id == target => Some(*session_id),
        PaneNodeDto::Leaf { .. } => None,
        PaneNodeDto::Split { first, second, .. } => {
            find_pane_session(first, target).or_else(|| find_pane_session(second, target))
        }
    }
}

#[test]
fn e1_e2_spatial_focus_and_authoritative_resizing_survive_reattach() {
    let app = IsolatedAppDir::new(true);
    let pipe = next_unique_pipe("e1-e2-focus-resize");
    let _server = app.spawn_server(&pipe, &[]);

    let (mut client, snapshot) = TestClient::attach(&pipe);
    let p1 = match &snapshot {
        ServerMessage::WorkspaceSnapshot { topology, .. } => topology.tabs[0].focused_pane,
        other => panic!("expected WorkspaceSnapshot, got {other:?}"),
    };

    // Split horizontally -> P1 (left), P2 (right, focused).
    client.send(&ClientMessage::PaneAction(PaneActionDto::SplitHorizontal));
    let topo2 = recv_topology(&mut client, Duration::from_secs(5), |t| {
        matches!(t.tabs[0].tree, PaneNodeDto::Split { .. })
    });
    let p2 = topo2.tabs[0].focused_pane;
    assert_ne!(p1, p2);

    // Split P2 vertically -> P2 (top-right), P3 (bottom-right, focused).
    client.send(&ClientMessage::PaneAction(PaneActionDto::SplitVertical));
    let topo3 = recv_topology(&mut client, Duration::from_secs(5), |t| {
        matches!(
            &t.tabs[0].tree,
            PaneNodeDto::Split { second, .. } if matches!(&**second, PaneNodeDto::Split { .. })
        )
    });
    let p3 = topo3.tabs[0].focused_pane;
    assert_ne!(p3, p2);

    // E1: Up moves to P2; Up again is an outer-edge no-op (verified via Ping/Pong).
    client.send(&ClientMessage::PaneAction(PaneActionDto::FocusDirection(
        PaneDirectionDto::Up,
    )));
    let topo_up = recv_topology(&mut client, Duration::from_secs(5), |t| {
        t.tabs[0].focused_pane == p2
    });
    assert_eq!(topo_up.tabs[0].focused_pane, p2);

    client.send(&ClientMessage::PaneAction(PaneActionDto::FocusDirection(
        PaneDirectionDto::Up,
    )));
    client.send(&ClientMessage::Ping { seq: 101 });
    client.recv_until(Duration::from_secs(3), |msg| match msg {
        ServerMessage::WorkspaceTopologyChanged(_) => {
            panic!("outer-edge FocusDirection(Up) must be a no-op")
        }
        ServerMessage::Pong { seq: 101 } => Some(()),
        _ => None,
    });

    // Left moves from P2 to P1; Right moves back to P2 (tie-broken deterministically); Down moves to P3.
    client.send(&ClientMessage::PaneAction(PaneActionDto::FocusDirection(
        PaneDirectionDto::Left,
    )));
    recv_topology(&mut client, Duration::from_secs(5), |t| {
        t.tabs[0].focused_pane == p1
    });

    client.send(&ClientMessage::PaneAction(PaneActionDto::FocusDirection(
        PaneDirectionDto::Right,
    )));
    recv_topology(&mut client, Duration::from_secs(5), |t| {
        t.tabs[0].focused_pane == p2
    });

    client.send(&ClientMessage::PaneAction(PaneActionDto::FocusDirection(
        PaneDirectionDto::Down,
    )));
    recv_topology(&mut client, Duration::from_secs(5), |t| {
        t.tabs[0].focused_pane == p3
    });

    // E2: Keyboard ResizeDirection steps nearest matching-axis ancestor split by ±0.05 when viewport_size is None.
    client.send(&ClientMessage::PaneAction(PaneActionDto::ResizeDirection {
        direction: PaneDirectionDto::Up,
        viewport_size: None,
    }));
    let resized_inner = recv_topology(&mut client, Duration::from_secs(5), |t| {
        matches!(
            &t.tabs[0].tree,
            PaneNodeDto::Split { second, .. }
                if matches!(&**second, PaneNodeDto::Split { ratio, .. } if (*ratio - 0.45).abs() < 1e-4)
        )
    });
    assert!(matches!(
        &resized_inner.tabs[0].tree,
        PaneNodeDto::Split {
            axis: SplitAxisDto::Horizontal,
            ratio,
            ..
        } if (*ratio - 0.5).abs() < 1e-4
    ));

    client.send(&ClientMessage::PaneAction(PaneActionDto::ResizeDirection {
        direction: PaneDirectionDto::Left,
        viewport_size: None,
    }));
    recv_topology(
        &mut client,
        Duration::from_secs(5),
        |t| matches!(&t.tabs[0].tree, PaneNodeDto::Split { ratio, .. } if (*ratio - 0.45).abs() < 1e-4),
    );

    // Mouse-drag SetSplitRatio updates authoritative server tree and survives detach/reattach.
    client.send(&ClientMessage::PaneAction(PaneActionDto::SetSplitRatio {
        path: Vec::new(),
        ratio: 0.30,
    }));
    recv_topology(
        &mut client,
        Duration::from_secs(5),
        |t| matches!(&t.tabs[0].tree, PaneNodeDto::Split { ratio, .. } if (*ratio - 0.30).abs() < 1e-4),
    );
    client.send(&ClientMessage::PaneAction(PaneActionDto::SetSplitRatio {
        path: vec![SplitBranchDto::Second],
        ratio: 0.70,
    }));
    recv_topology(&mut client, Duration::from_secs(5), |t| {
        matches!(
            &t.tabs[0].tree,
            PaneNodeDto::Split { second, .. }
                if matches!(&**second, PaneNodeDto::Split { ratio, .. } if (*ratio - 0.70).abs() < 1e-4)
        )
    });

    client.detach();
    let _ = wait_for_status(&pipe, Duration::from_secs(2), |s| !s.attached);

    let (mut client2, reattached) = TestClient::attach(&pipe);
    match &reattached {
        ServerMessage::WorkspaceSnapshot { topology, .. } => match &topology.tabs[0].tree {
            PaneNodeDto::Split { ratio, second, .. } => {
                assert!((*ratio - 0.30).abs() < 1e-4);
                match &**second {
                    PaneNodeDto::Split { ratio: inner, .. } => {
                        assert!((*inner - 0.70).abs() < 1e-4)
                    }
                    other => panic!("expected inner split after reattach, got {other:?}"),
                }
            }
            other => panic!("expected root split after reattach, got {other:?}"),
        },
        other => panic!("expected WorkspaceSnapshot, got {other:?}"),
    }

    // Closing P3 preserves the authoritative 0.30 root split ratio.
    client2.send(&ClientMessage::PaneAction(PaneActionDto::Close));
    let after_close = recv_topology(
        &mut client2,
        Duration::from_secs(5),
        |t| matches!(&t.tabs[0].tree, PaneNodeDto::Split { second, .. } if matches!(&**second, PaneNodeDto::Leaf { .. })),
    );
    match &after_close.tabs[0].tree {
        PaneNodeDto::Split { ratio, .. } => assert!((*ratio - 0.30).abs() < 1e-4),
        other => panic!("expected surviving root split, got {other:?}"),
    }

    // Maximize auto-restores when FocusDirection runs, then ResizeDirection applies.
    client2.send(&ClientMessage::PaneAction(PaneActionDto::Maximize));
    recv_topology(&mut client2, Duration::from_secs(5), |t| {
        t.tabs[0].maximized_pane.is_some()
    });
    client2.send(&ClientMessage::PaneAction(PaneActionDto::FocusDirection(
        PaneDirectionDto::Right,
    )));
    let after_restore = recv_topology(&mut client2, Duration::from_secs(5), |t| {
        t.tabs[0].maximized_pane.is_none()
    });
    assert!(after_restore.tabs[0].maximized_pane.is_none());
    client2.send(&ClientMessage::PaneAction(PaneActionDto::ResizeDirection {
        direction: PaneDirectionDto::Right,
        viewport_size: None,
    }));
    client2.send(&ClientMessage::Ping { seq: 102 });
    client2.recv_until(Duration::from_secs(3), |msg| match msg {
        ServerMessage::Pong { seq: 102 } => Some(()),
        _ => None,
    });
    client2.detach();
}

#[test]
fn e3_e4_broadcast_routing_isolation_and_safety_shutoffs() {
    let app = IsolatedAppDir::new(true);
    let pipe = next_unique_pipe("e3-e4-broadcast");
    let _server = app.spawn_server(&pipe, &[]);

    let (mut client, snapshot) = TestClient::attach(&pipe);
    let (tab1_id, p1, s1) = match &snapshot {
        ServerMessage::WorkspaceSnapshot { topology, .. } => {
            let tab = &topology.tabs[0];
            let s1 = find_pane_session(&tab.tree, tab.focused_pane).unwrap();
            (tab.id, tab.focused_pane, s1)
        }
        other => panic!("expected WorkspaceSnapshot, got {other:?}"),
    };

    // Split Tab 1 -> P1 (S1) and P2 (S2).
    client.send(&ClientMessage::PaneAction(PaneActionDto::SplitHorizontal));
    let topo_split = recv_topology(&mut client, Duration::from_secs(5), |t| {
        matches!(t.tabs[0].tree, PaneNodeDto::Split { .. })
    });
    let s2 = find_pane_session(&topo_split.tabs[0].tree, topo_split.tabs[0].focused_pane).unwrap();
    assert_ne!(s1, s2);

    // Create Tab 2 -> S3 (must stay isolated from Tab 1 broadcast).
    client.send(&ClientMessage::TabAction(TabActionDto::New));
    let topo_tab2 = recv_topology(&mut client, Duration::from_secs(5), |t| t.tabs.len() == 2);
    let tab2 = topo_tab2.tabs.iter().find(|t| t.id != tab1_id).unwrap();
    let s3 = find_pane_session(&tab2.tree, tab2.focused_pane).unwrap();

    // Activate Tab 1 and enable broadcast_input.
    client.send(&ClientMessage::TabAction(TabActionDto::Activate(tab1_id)));
    recv_topology(&mut client, Duration::from_secs(5), |t| {
        t.active_tab == Some(tab1_id)
    });
    client.send(&ClientMessage::PaneAction(
        PaneActionDto::ToggleBroadcastInput,
    ));
    let topo_bc = recv_topology(&mut client, Duration::from_secs(5), |t| {
        t.tabs
            .iter()
            .any(|tab| tab.id == tab1_id && tab.broadcast_input)
    });
    assert!(
        !topo_bc
            .tabs
            .iter()
            .find(|t| t.id != tab1_id)
            .unwrap()
            .broadcast_input
    );

    // E3: IME commit + Enter fans out to S1 & S2 while isolating Tab 2 (S3).
    client.send_command_line(s1, "echo HARBOR_BC_IME_9911");
    client.wait_for_text(s1, "HARBOR_BC_IME_9911", Duration::from_secs(6));
    client.wait_for_text(s2, "HARBOR_BC_IME_9911", Duration::from_secs(6));
    assert!(!client.visible_text(s3).contains("HARBOR_BC_IME_9911"));

    // E3: PasteText fans out to S1 & S2 while isolating Tab 2 (S3).
    client.send(&ClientMessage::PasteText {
        session_id: s1,
        text: "echo HARBOR_BC_PASTE_9922\r\n".to_owned(),
    });
    client.wait_for_text(s1, "HARBOR_BC_PASTE_9922", Duration::from_secs(6));
    client.wait_for_text(s2, "HARBOR_BC_PASTE_9922", Duration::from_secs(6));
    assert!(!client.visible_text(s3).contains("HARBOR_BC_PASTE_9922"));

    // E3: Preedit and Search stay isolated to S1.
    client.send(&ClientMessage::TerminalInput {
        session_id: s1,
        event: TerminalEvent::Preedit(Preedit {
            text: "PRE_LOCAL".to_owned(),
            cursor_range: Some((0, 9)),
        }),
    });
    client.recv_until(Duration::from_secs(3), |msg| match msg {
        ServerMessage::TerminalUpdate {
            session_id,
            projection,
            ..
        } if *session_id == s1 => projection
            .preedit
            .as_ref()
            .is_some_and(|p| p.text == "PRE_LOCAL")
            .then_some(()),
        ServerMessage::TerminalUpdate {
            session_id,
            projection,
            ..
        } if *session_id == s2
            && projection
                .preedit
                .as_ref()
                .is_some_and(|p| p.text == "PRE_LOCAL") =>
        {
            panic!("Preedit leaked into sibling broadcast pane")
        }
        _ => None,
    });
    client.send(&ClientMessage::TerminalInput {
        session_id: s1,
        event: TerminalEvent::Preedit(Preedit {
            text: String::new(),
            cursor_range: None,
        }),
    });

    client.send(&ClientMessage::SearchQuery {
        session_id: s1,
        query: Some("HARBOR_BC_IME_9911".to_owned()),
        options: harbor_ipc::protocol::SearchOptionsDto::default(),
        scope: harbor_ipc::protocol::SearchScopeDto::CurrentPane,
        step: None,
    });
    client.recv_until(Duration::from_secs(3), |msg| match msg {
        ServerMessage::SearchMatches {
            session_id, total, ..
        } if *session_id == s1 && *total >= 1 => Some(()),
        ServerMessage::SearchMatches { session_id, .. } if *session_id == s2 => {
            panic!("SearchMatches leaked to sibling pane")
        }
        _ => None,
    });

    // E4: Maximize automatically turns off broadcast_input.
    client.send(&ClientMessage::PaneAction(PaneActionDto::Maximize));
    let topo_max = recv_topology(&mut client, Duration::from_secs(5), |t| {
        t.tabs
            .iter()
            .any(|tab| tab.id == tab1_id && tab.maximized_pane.is_some())
    });
    assert!(
        !topo_max
            .tabs
            .iter()
            .find(|t| t.id == tab1_id)
            .unwrap()
            .broadcast_input
    );

    // Unmaximize, re-enable broadcast, then close focused pane -> dropping to 1 pane shuts off broadcast.
    client.send(&ClientMessage::PaneAction(PaneActionDto::Maximize));
    recv_topology(&mut client, Duration::from_secs(5), |t| {
        t.tabs
            .iter()
            .any(|tab| tab.id == tab1_id && tab.maximized_pane.is_none())
    });
    client.send(&ClientMessage::PaneAction(
        PaneActionDto::ToggleBroadcastInput,
    ));
    recv_topology(&mut client, Duration::from_secs(5), |t| {
        t.tabs
            .iter()
            .any(|tab| tab.id == tab1_id && tab.broadcast_input)
    });
    client.send(&ClientMessage::PaneAction(PaneActionDto::Close));
    let topo_single = recv_topology(&mut client, Duration::from_secs(5), |t| {
        t.tabs.iter().any(|tab| {
            tab.id == tab1_id
                && matches!(tab.tree, PaneNodeDto::Leaf { pane_id, .. } if pane_id == p1)
        })
    });
    assert!(
        !topo_single
            .tabs
            .iter()
            .find(|t| t.id == tab1_id)
            .unwrap()
            .broadcast_input
    );

    client.detach();
}

#[test]
fn portable_mode_outranks_debug_auto_isolation() {
    let portable = IsolatedAppDir::new(true);
    let non_portable = IsolatedAppDir::new(false);

    let portable_ep = harbor_ipc::endpoint::resolve_endpoint_for(
        Some(&portable.client_exe),
        "e2e-user",
        true,
        None,
        None,
    );
    assert_eq!(portable_ep.mode, InstallMode::Portable);
    assert!(portable_ep.is_portable());
    assert_eq!(portable_ep.instance_key, None);

    let dev_ep = harbor_ipc::endpoint::resolve_endpoint_for(
        Some(&non_portable.client_exe),
        "e2e-user",
        true,
        None,
        None,
    );
    let installed_ep = harbor_ipc::endpoint::resolve_endpoint_for(
        Some(&non_portable.client_exe),
        "e2e-user",
        false,
        None,
        None,
    );
    assert_eq!(dev_ep.mode, InstallMode::Dev);
    assert_ne!(dev_ep.pipe_name, installed_ep.pipe_name);
    assert!(dev_ep.instance_key.is_some());
}

#[test]
fn named_instances_run_concurrently_and_quit_server_targets_only_matching_instance() {
    let app = IsolatedAppDir::new(false);
    let temp_home = app._temp.path().join("home");
    let temp_cfg_dir = temp_home.join(".harbor");
    fs::create_dir_all(&temp_cfg_dir).unwrap();
    let cfg_path = temp_cfg_dir.join("config.toml");
    fs::write(&cfg_path, "[shell]\nprogram = \"cmd.exe\"\nargs = []\n").unwrap();

    let inst_a = format!("e2e-named-a-{}", std::process::id());
    let inst_b = format!("e2e-named-b-{}", std::process::id());
    let ep_a = harbor_ipc::endpoint::resolve_pipe_name_with_overrides(Some(&inst_a), None);
    let ep_b = harbor_ipc::endpoint::resolve_pipe_name_with_overrides(Some(&inst_b), None);
    assert_ne!(ep_a.pipe_name, ep_b.pipe_name);

    let spawn_named = |inst: &str, pipe_name: &str| -> ServerGuard {
        let child = Command::new(&app.server_exe)
            .args(["--instance", inst, "--no-tray"])
            .current_dir(&app.app_dir)
            .env("USERPROFILE", &temp_home)
            .env("HOME", &temp_home)
            .env_remove(PIPE_ENV_VAR)
            .env_remove(harbor_ipc::endpoint::INSTANCE_ENV_VAR)
            .env("HARBOR_SUPPRESS_FATAL_DIALOG", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn named harbor-server.exe");
        wait_for_server_ready(pipe_name, Duration::from_secs(5));
        ServerGuard {
            child: Some(child),
            pipe_name: pipe_name.to_owned(),
        }
    };

    let mut srv_a = spawn_named(&inst_a, &ep_a.pipe_name);
    let mut srv_b = spawn_named(&inst_b, &ep_b.pipe_name);

    let st_a = probe_status(&ep_a.pipe_name);
    let st_b = probe_status(&ep_b.pipe_name);
    assert_ne!(st_a.server_pid, st_b.server_pid);
    assert!(!st_a.portable);
    assert!(!st_b.portable);

    // Targeted --quit-server shuts down only inst_a while leaving inst_b alive.
    let status = Command::new(&app.client_exe)
        .args(["--quit-server", "--instance", &inst_a])
        .current_dir(&app.app_dir)
        .env("USERPROFILE", &temp_home)
        .env("HOME", &temp_home)
        .env_remove(PIPE_ENV_VAR)
        .env_remove(harbor_ipc::endpoint::INSTANCE_ENV_VAR)
        .env("HARBOR_SUPPRESS_FATAL_DIALOG", "1")
        .status()
        .expect("run harbor --quit-server");
    assert!(status.success(), "--quit-server failed: {status:?}");
    let exit_a = srv_a.wait_exit(Duration::from_secs(5));
    assert!(exit_a.success(), "expected clean exit for inst_a");
    assert!(
        srv_b.try_wait().is_none(),
        "inst_b must remain alive after quitting inst_a"
    );

    // Cleanly quit inst_b as well.
    let status_b = Command::new(&app.client_exe)
        .args(["--quit-server", "--instance", &inst_b])
        .current_dir(&app.app_dir)
        .env("USERPROFILE", &temp_home)
        .env("HOME", &temp_home)
        .env_remove(PIPE_ENV_VAR)
        .env_remove(harbor_ipc::endpoint::INSTANCE_ENV_VAR)
        .env("HARBOR_SUPPRESS_FATAL_DIALOG", "1")
        .status()
        .expect("run harbor --quit-server for inst_b");
    assert!(status_b.success());
    let exit_b = srv_b.wait_exit(Duration::from_secs(5));
    assert!(exit_b.success());
}

#[test]
fn named_instance_isolates_tab_groups_without_polluting_default_state() {
    // Portable directory keeps config.toml isolated from the developer's real ~/.harbor/,
    // while --instance exercises NamedInstance tab-groups isolation in the real binary.
    let app = IsolatedAppDir::new(true);
    let default_groups = app.app_dir.join(harbor_config::TAB_GROUPS_FILENAME);
    let seeded = br#"{"version":1,"groups":[{"id":7,"name":"DailyKeep","default_directory":null,"collapsed":false}]}"#;
    fs::write(&default_groups, seeded).unwrap();

    let inst = format!("e2e-groups-{}", std::process::id());
    let ep = harbor_ipc::endpoint::resolve_pipe_name_with_overrides(Some(&inst), None);
    let instance_key = ep.instance_key.clone().expect("named instance key");
    let child = Command::new(&app.server_exe)
        .args(["--instance", &inst, "--no-tray"])
        .current_dir(&app.app_dir)
        .env_remove(PIPE_ENV_VAR)
        .env_remove(harbor_ipc::endpoint::INSTANCE_ENV_VAR)
        .env("HARBOR_SUPPRESS_FATAL_DIALOG", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn named harbor-server.exe");
    wait_for_server_ready(&ep.pipe_name, Duration::from_secs(5));
    let mut server = ServerGuard {
        child: Some(child),
        pipe_name: ep.pipe_name.clone(),
    };

    let (mut client, _) = TestClient::attach(&ep.pipe_name);
    client.send(&ClientMessage::GroupAction(GroupActionDto::Create {
        name: "NamedOnly".to_owned(),
        default_directory: None,
        persistent: true,
    }));
    let topo = recv_topology(&mut client, Duration::from_secs(5), |t| {
        t.groups.iter().any(|g| g.name == "NamedOnly")
    });
    assert!(topo.groups.iter().all(|g| g.name != "DailyKeep"));
    client.detach();

    let mut quit_stream = PipeStream::connect(&ep.pipe_name, Duration::from_secs(2)).unwrap();
    let _ = client_handshake(&mut quit_stream, ConnectMode::RequestQuit).unwrap();
    let exit_status = server.wait_exit(Duration::from_secs(5));
    assert!(exit_status.success());

    assert_eq!(fs::read(&default_groups).unwrap(), seeded);
    let isolated_file = harbor_config::tab_groups_path_in_dir(&app.app_dir, Some(&instance_key));
    let isolated_text = fs::read_to_string(&isolated_file).expect("read isolated tab-groups.json");
    assert!(isolated_text.contains("NamedOnly"));
}

#[test]
fn osc7577_restart_confirm_flow_and_portable_isolation() {
    let app = IsolatedAppDir::new(true);
    let work_dir = app._temp.path().join("osc7577_work");
    fs::create_dir_all(&work_dir).unwrap();
    let echo_script = work_dir.join("echo_resume.ps1");
    fs::write(
        &echo_script,
        "param([Parameter(ValueFromRemainingArguments=$true)][string[]]$Rest)\n\
         Write-Output (\"RESUMED_ARG0=\" + $Rest[0])\n",
    )
    .unwrap();
    let emitter_script = work_dir.join("emit_7577.ps1");
    fs::write(
        &emitter_script,
        format!(
            "$tok = $env:OSC7577_TOKEN\n\
             if ([string]::IsNullOrEmpty($tok)) {{ Write-Output 'NO_TOKEN'; exit 1 }}\n\
             $ts = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()\n\
             $b0 = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes('{}'))\n\
             $b1 = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes('$(Write-Host pwn); ok'))\n\
             $cwd = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes('{}'))\n\
             $body = \"pid=${{PID}}:time=${{ts}}:argv=${{b0}},${{b1}}:cwd=${{cwd}}\"\n\
             $sha = [System.Security.Cryptography.SHA256]::Create()\n\
             $hashBytes = $sha.ComputeHash([Text.Encoding]::UTF8.GetBytes(\"${{body}}:${{tok}}\"))\n\
             $mac = ([BitConverter]::ToString($hashBytes)).Replace('-','').ToLowerInvariant()\n\
             [Console]::Write([char]27 + \"]7577;${{body}}:mac=${{mac}}\" + [char]27 + \"\\\")\n\
             Write-Output 'OSC7577_EMITTED'\n",
            echo_script.display().to_string().replace('\'', "''"),
            work_dir.display().to_string().replace('\'', "''"),
        ),
    )
    .unwrap();

    fs::write(
        app.app_dir.join("config.toml"),
        "[resume]\npolicy = \"confirm\"\nallow_elevated = true\n",
    )
    .unwrap();
    let pipe1 = next_unique_pipe("osc7577-confirm-1");
    let mut server1 = app.spawn_server(&pipe1, &[]);
    let (mut client1, snap1) = TestClient::attach(&pipe1);
    let sid1 = first_session_id(&snap1);
    client1.send_command_line(sid1, &format!("& '{}'", emitter_script.display()));
    client1.wait_for_text(sid1, "OSC7577_EMITTED", Duration::from_secs(25));

    let records_path = app.app_dir.join(harbor_config::RESUME_RECORDS_FILENAME);
    let deadline = Instant::now() + Duration::from_secs(5);
    while !records_path.is_file() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(25));
    }
    assert!(
        records_path.is_file(),
        "expected portable resume-records.json at {}",
        records_path.display()
    );
    client1.detach();

    let mut quit_stream = PipeStream::connect(&pipe1, Duration::from_secs(2)).unwrap();
    let _ = client_handshake(&mut quit_stream, ConnectMode::RequestQuit).unwrap();
    assert!(server1.wait_exit(Duration::from_secs(5)).success());

    // Restart server against the same portable directory and verify PendingResumes arrives.
    let pipe2 = next_unique_pipe("osc7577-confirm-2");
    let mut server2 = app.spawn_server(&pipe2, &[]);
    let (mut client2, _snap2) = TestClient::attach(&pipe2);
    let (records, open_overlay) = client2.recv_until(Duration::from_secs(6), |msg| match msg {
        ServerMessage::PendingResumes {
            records,
            open_overlay,
        } => Some((records.clone(), *open_overlay)),
        _ => None,
    });
    assert!(open_overlay);
    assert_eq!(records.len(), 1);
    assert!(records[0].escaped_command.contains("echo_resume.ps1"));
    assert!(!records[0].escaped_command.contains("OSC7577_TOKEN"));

    // Confirm resume and verify new tab spawns with verbatim metacharacter argument.
    let record_id = records[0].id;
    client2.send(&ClientMessage::ResumeRecord { record_id });
    let topo = recv_topology(&mut client2, Duration::from_secs(8), |t| t.tabs.len() >= 2);
    let resumed_sid = first_leaf_session(&topo.tabs.last().unwrap().tree);
    client2.wait_for_text(
        resumed_sid,
        "RESUMED_ARG0=$(Write-Host pwn); ok",
        Duration::from_secs(25),
    );
    client2.detach();

    let mut quit_stream2 = PipeStream::connect(&pipe2, Duration::from_secs(2)).unwrap();
    let _ = client_handshake(&mut quit_stream2, ConnectMode::RequestQuit).unwrap();
    assert!(server2.wait_exit(Duration::from_secs(5)).success());
}

#[test]
fn osc7577_allowlist_auto_resumes_safe_and_routes_credentials_to_confirm() {
    let app = IsolatedAppDir::new(true);
    let work_dir = app._temp.path().join("osc7577_allow");
    fs::create_dir_all(&work_dir).unwrap();
    let safe_script = work_dir.join("safe_tool.ps1");
    fs::write(&safe_script, "Write-Output 'AUTO_RESUMED_SAFE_OK'\n").unwrap();

    let safe_path_toml = safe_script.display().to_string().replace('\\', "\\\\");
    fs::write(
        app.app_dir.join("config.toml"),
        format!(
            "[resume]\npolicy = \"allowlist\"\nallow_elevated = true\ntrusted_programs = [\"{safe_path_toml}\", \"other.exe\"]\n"
        ),
    )
    .unwrap();

    let whoami = Command::new("whoami")
        .args(["/user", "/fo", "csv", "/nh"])
        .output()
        .expect("run whoami");
    assert!(whoami.status.success());
    let whoami_text = String::from_utf8_lossy(&whoami.stdout);
    let sid = whoami_text
        .trim()
        .rsplit(',')
        .next()
        .unwrap()
        .trim_matches('"')
        .to_owned();
    assert!(sid.starts_with("S-1-"), "unexpected SID: {sid}");
    let safe_json = safe_script.display().to_string().replace('\\', "\\\\");
    let work_json = work_dir.display().to_string().replace('\\', "\\\\");
    let seeded = format!(
        r#"{{
  "version": 1,
  "owner_sid": "{sid}",
  "shutdown_at_unix_ms": null,
  "records": [
    {{
      "id": 1,
      "session_id": 1,
      "pid": 100,
      "parent_pid": null,
      "process_start_time_100ns": 1,
      "report_time": 1000,
      "argv": ["{safe_json}"],
      "report_cwd": "{work_json}",
      "os_cwd": null,
      "exited_at_unix_ms": null,
      "status": "pending"
    }},
    {{
      "id": 2,
      "session_id": 2,
      "pid": 200,
      "parent_pid": null,
      "process_start_time_100ns": 2,
      "report_time": 1000,
      "argv": ["other.exe", "--token=secret123"],
      "report_cwd": "{work_json}",
      "os_cwd": null,
      "exited_at_unix_ms": null,
      "status": "pending"
    }}
  ]
}}"#
    );
    fs::write(
        app.app_dir.join(harbor_config::RESUME_RECORDS_FILENAME),
        seeded,
    )
    .unwrap();

    let pipe = next_unique_pipe("osc7577-allowlist");
    let mut server = app.spawn_server(&pipe, &[]);
    let (mut client, snap) = TestClient::attach(&pipe);
    let resumed_sid = first_session_id(&snap);
    client.wait_for_text(resumed_sid, "AUTO_RESUMED_SAFE_OK", Duration::from_secs(25));
    // `wait_for_text` discards non-terminal messages; query pending resumes explicitly (also tests RequestPendingResumes).
    client.send(&ClientMessage::RequestPendingResumes);
    let (records, open_overlay) = client.recv_until(Duration::from_secs(6), |msg| match msg {
        ServerMessage::PendingResumes {
            records,
            open_overlay,
        } => Some((records.clone(), *open_overlay)),
        _ => None,
    });
    assert!(open_overlay);
    assert_eq!(records.len(), 1);
    assert_eq!(records[0].id, 2);
    assert!(records[0].suspected_credentials);
    assert!(records[0].warning.is_some());
    client.detach();

    let mut quit_stream = PipeStream::connect(&pipe, Duration::from_secs(2)).unwrap();
    let _ = client_handshake(&mut quit_stream, ConnectMode::RequestQuit).unwrap();
    assert!(server.wait_exit(Duration::from_secs(5)).success());
}

#[test]
fn osc7577_deny_policy_omits_token_from_child_environment() {
    let app = IsolatedAppDir::new(true);
    fs::write(
        app.app_dir.join("config.toml"),
        "[resume]\npolicy = \"deny\"\n",
    )
    .unwrap();
    let pipe = next_unique_pipe("osc7577-deny");
    let mut server = app.spawn_server(&pipe, &[]);
    let (mut client, snap) = TestClient::attach(&pipe);
    let sid = first_session_id(&snap);
    let marker = app.app_dir.join("deny_token_check.txt");
    client.send_command_line(
        sid,
        &format!(
            "Set-Content -LiteralPath '{}' -Value ([string]::IsNullOrEmpty($env:OSC7577_TOKEN)); Write-Host ('DENY_' + 'DONE')",
            marker.display()
        ),
    );
    client.wait_for_text(sid, "DENY_DONE", Duration::from_secs(25));
    let result = fs::read_to_string(&marker).unwrap();
    assert_eq!(result.trim(), "True", "deny policy must omit OSC7577_TOKEN");
    client.detach();

    let mut quit_stream = PipeStream::connect(&pipe, Duration::from_secs(2)).unwrap();
    let _ = client_handshake(&mut quit_stream, ConnectMode::RequestQuit).unwrap();
    assert!(server.wait_exit(Duration::from_secs(5)).success());
}

#[test]
fn osc7577_child_process_report_persists_under_default_shell() {
    let app = IsolatedAppDir::new(true);
    let work_dir = app._temp.path().join("osc7577_child");
    fs::create_dir_all(&work_dir).unwrap();
    let echo_script = work_dir.join("child_target.ps1");
    fs::write(&echo_script, "Write-Output 'CHILD_TARGET_OK'\n").unwrap();
    let child_pid_file = work_dir.join("child_pid.txt");
    let child_emitter = work_dir.join("emit_child_7577.ps1");
    fs::write(
        &child_emitter,
        format!(
            "$tok = $env:OSC7577_TOKEN\n\
             if ([string]::IsNullOrEmpty($tok)) {{ Write-Output 'NO_CHILD_TOKEN'; exit 1 }}\n\
             Set-Content -LiteralPath '{}' -Value $PID\n\
             $ts = [DateTimeOffset]::UtcNow.ToUnixTimeSeconds()\n\
             $b0 = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes('{}'))\n\
             $cwd = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes('{}'))\n\
             $body = \"pid=${{PID}}:time=${{ts}}:argv=${{b0}}:cwd=${{cwd}}\"\n\
             $sha = [System.Security.Cryptography.SHA256]::Create()\n\
             $hashBytes = $sha.ComputeHash([Text.Encoding]::UTF8.GetBytes(\"${{body}}:${{tok}}\"))\n\
             $mac = ([BitConverter]::ToString($hashBytes)).Replace('-','').ToLowerInvariant()\n\
             [Console]::Write([char]27 + \"]7577;${{body}}:mac=${{mac}}\" + [char]27 + \"\\\")\n\
             Write-Output 'CHILD_OSC7577_EMITTED'\n\
             Start-Sleep -Seconds 20\n",
            child_pid_file.display().to_string().replace('\'', "''"),
            echo_script.display().to_string().replace('\'', "''"),
            work_dir.display().to_string().replace('\'', "''"),
        ),
    )
    .unwrap();

    fs::write(
        app.app_dir.join("config.toml"),
        "[resume]\npolicy = \"confirm\"\nallow_elevated = true\n",
    )
    .unwrap();
    let pipe1 = next_unique_pipe("osc7577-child-1");
    let mut server1 = app.spawn_server(&pipe1, &[]);
    let (mut client1, snap1) = TestClient::attach(&pipe1);
    let sid1 = first_session_id(&snap1);
    client1.send_command_line(
        sid1,
        &format!(
            "& powershell.exe -NoProfile -ExecutionPolicy Bypass -File '{}'",
            child_emitter.display()
        ),
    );
    client1.wait_for_text(sid1, "CHILD_OSC7577_EMITTED", Duration::from_secs(30));

    let child_pid: u32 = fs::read_to_string(&child_pid_file)
        .expect("read child pid")
        .trim()
        .parse()
        .expect("parse child pid");
    let records_path = app.app_dir.join(harbor_config::RESUME_RECORDS_FILENAME);
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut persisted_text = String::new();
    while Instant::now() < deadline {
        if let Ok(text) = fs::read_to_string(&records_path)
            && text.contains(&format!("\"pid\": {child_pid}"))
        {
            persisted_text = text;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        persisted_text.contains(&format!("\"pid\": {child_pid}")),
        "expected resume-records.json to persist child process PID {child_pid}, got: {persisted_text}"
    );
    assert!(persisted_text.contains("child_target.ps1"));
    client1.detach();

    let mut quit_stream = PipeStream::connect(&pipe1, Duration::from_secs(2)).unwrap();
    let _ = client_handshake(&mut quit_stream, ConnectMode::RequestQuit).unwrap();
    assert!(server1.wait_exit(Duration::from_secs(5)).success());

    let pipe2 = next_unique_pipe("osc7577-child-2");
    let mut server2 = app.spawn_server(&pipe2, &[]);
    let (mut client2, _snap2) = TestClient::attach(&pipe2);
    let (records, open_overlay) = client2.recv_until(Duration::from_secs(6), |msg| match msg {
        ServerMessage::PendingResumes {
            records,
            open_overlay,
        } => Some((records.clone(), *open_overlay)),
        _ => None,
    });
    assert!(open_overlay);
    assert_eq!(records.len(), 1);
    assert!(records[0].escaped_command.contains("child_target.ps1"));
    client2.detach();

    let mut quit_stream2 = PipeStream::connect(&pipe2, Duration::from_secs(2)).unwrap();
    let _ = client_handshake(&mut quit_stream2, ConnectMode::RequestQuit).unwrap();
    assert!(server2.wait_exit(Duration::from_secs(5)).success());
}

// ── Daemonized server & Job Object breakaway tests ──────────────────────────

struct OwnedWinHandle(windows::Win32::Foundation::HANDLE);

impl Drop for OwnedWinHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() && !self.0.0.is_null() {
            // SAFETY: `OwnedWinHandle` uniquely owns a valid Win32 handle.
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(self.0);
            }
        }
    }
}

struct DetachedServerGuard {
    pipe_name: String,
    active: bool,
}

impl DetachedServerGuard {
    fn new(pipe_name: String) -> Self {
        Self {
            pipe_name,
            active: true,
        }
    }

    fn quit_and_wait(&mut self, timeout: Duration) {
        if !self.active {
            return;
        }
        self.active = false;
        if let Ok(mut stream) = PipeStream::connect(&self.pipe_name, Duration::from_millis(500)) {
            let _ = client_handshake(&mut stream, ConnectMode::RequestQuit);
        }
        wait_for_server_unavailable(&self.pipe_name, timeout);
    }
}

impl Drop for DetachedServerGuard {
    fn drop(&mut self) {
        if self.active {
            self.quit_and_wait(Duration::from_secs(5));
        }
    }
}

fn wait_for_server_unavailable(pipe_name: &str, timeout: Duration) {
    let deadline = Instant::now() + timeout;
    loop {
        match PipeStream::connect(pipe_name, Duration::ZERO) {
            Err(IpcError::ServerUnavailable(_)) => return,
            Ok(stream) => drop(stream),
            Err(_) => {}
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for server on {pipe_name} to stop"
        );
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[repr(C)]
struct ProcessBasicInformation {
    exit_status: i32,
    peb_base_address: usize,
    affinity_mask: usize,
    base_priority: i32,
    unique_process_id: usize,
    inherited_from_unique_process_id: usize,
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationProcess(
        process_handle: *mut core::ffi::c_void,
        process_information_class: u32,
        process_information: *mut core::ffi::c_void,
        process_information_length: u32,
        return_length: *mut u32,
    ) -> i32;
}

fn query_parent_pid(pid: u32) -> Option<u32> {
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};

    if pid == 0 {
        return None;
    }
    // SAFETY: `OpenProcess` returns a valid handle on success, wrapped in `OwnedWinHandle`.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }.ok()?;
    let handle = OwnedWinHandle(raw);

    let mut info = ProcessBasicInformation {
        exit_status: 0,
        peb_base_address: 0,
        affinity_mask: 0,
        base_priority: 0,
        unique_process_id: 0,
        inherited_from_unique_process_id: 0,
    };
    let mut return_length = 0_u32;
    const PROCESS_BASIC_INFORMATION_CLASS: u32 = 0;
    // SAFETY: `info` matches Windows `PROCESS_BASIC_INFORMATION` layout on this arch.
    let status = unsafe {
        NtQueryInformationProcess(
            handle.0.0,
            PROCESS_BASIC_INFORMATION_CLASS,
            (&raw mut info).cast(),
            size_of::<ProcessBasicInformation>() as u32,
            &mut return_length,
        )
    };
    if status < 0 || info.unique_process_id != pid as usize {
        return None;
    }
    u32::try_from(info.inherited_from_unique_process_id).ok()
}

fn create_test_job(allow_breakaway: bool) -> OwnedWinHandle {
    use windows::Win32::System::JobObjects::{
        CreateJobObjectW, JOB_OBJECT_LIMIT_BREAKAWAY_OK, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject,
    };
    use windows::core::PCWSTR;

    // SAFETY: Creates an unnamed Job Object wrapped immediately in `OwnedWinHandle`.
    let job = unsafe { CreateJobObjectW(None, PCWSTR::null()) }.expect("CreateJobObjectW");
    let job = OwnedWinHandle(job);

    let mut limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    if allow_breakaway {
        limits.BasicLimitInformation.LimitFlags |= JOB_OBJECT_LIMIT_BREAKAWAY_OK;
    }
    // SAFETY: `limits` points to a properly sized initialized struct.
    unsafe {
        SetInformationJobObject(
            job.0,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    }
    .expect("SetInformationJobObject");
    job
}

fn quote_win_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
        return arg.to_owned();
    }
    let mut out = String::with_capacity(arg.len() + 2);
    out.push('"');
    let mut backslashes = 0usize;
    for ch in arg.chars() {
        if ch == '\\' {
            backslashes += 1;
        } else if ch == '"' {
            for _ in 0..(backslashes * 2 + 1) {
                out.push('\\');
            }
            out.push('"');
            backslashes = 0;
        } else {
            for _ in 0..backslashes {
                out.push('\\');
            }
            backslashes = 0;
            out.push(ch);
        }
    }
    for _ in 0..(backslashes * 2) {
        out.push('\\');
    }
    out.push('"');
    out
}

fn run_daemonize_in_job(server_exe: &Path, cwd: &Path, pipe: &str, job: &OwnedWinHandle) {
    use std::os::windows::ffi::OsStrExt;
    use windows::Win32::System::JobObjects::AssignProcessToJobObject;
    use windows::Win32::System::Threading::{
        CREATE_SUSPENDED, CreateProcessW, GetExitCodeProcess, PROCESS_INFORMATION, ResumeThread,
        STARTUPINFOW, WaitForSingleObject,
    };
    use windows::core::{PCWSTR, PWSTR};

    let cmdline = [
        server_exe.to_string_lossy().into_owned(),
        "--daemonize".to_owned(),
        "--pipe".to_owned(),
        pipe.to_owned(),
        "--no-tray".to_owned(),
    ]
    .iter()
    .map(|arg| quote_win_arg(arg))
    .collect::<Vec<_>>()
    .join(" ");

    let mut cmdline_w: Vec<u16> = cmdline.encode_utf16().chain(std::iter::once(0)).collect();
    let cwd_w: Vec<u16> = cwd
        .as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut proc_info = PROCESS_INFORMATION::default();

    // SAFETY: All pointers reference live NUL-terminated UTF-16 buffers / stack structs.
    unsafe {
        CreateProcessW(
            PCWSTR::null(),
            Some(PWSTR(cmdline_w.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_SUSPENDED,
            None,
            PCWSTR(cwd_w.as_ptr()),
            &startup,
            &mut proc_info,
        )
    }
    .expect("CreateProcessW suspended harbor-server --daemonize");

    let proc_handle = OwnedWinHandle(proc_info.hProcess);
    let thread_handle = OwnedWinHandle(proc_info.hThread);

    // SAFETY: Assigns the suspended child into `job` before resuming so breakaway rules apply.
    unsafe { AssignProcessToJobObject(job.0, proc_handle.0) }
        .expect("AssignProcessToJobObject for daemonize launcher");
    // SAFETY: Resumes the suspended primary thread of the child we created.
    let resume_rc = unsafe { ResumeThread(thread_handle.0) };
    assert_ne!(resume_rc, u32::MAX, "ResumeThread failed");

    // SAFETY: Waits up to 5s for the short-lived `--daemonize` launcher to exit.
    let wait_rc = unsafe { WaitForSingleObject(proc_handle.0, 5_000) };
    assert_eq!(wait_rc.0, 0, "daemonize launcher did not exit within 5s");

    let mut exit_code = 1_u32;
    // SAFETY: `proc_handle` is a valid exited process handle.
    unsafe { GetExitCodeProcess(proc_handle.0, &mut exit_code) }.expect("GetExitCodeProcess");
    assert_eq!(
        exit_code, 0,
        "harbor-server --daemonize exited with non-zero code {exit_code}"
    );
}

#[test]
fn daemonized_server_detaches_from_launcher_process_tree() {
    let app = IsolatedAppDir::new(true);
    let pipe = next_unique_pipe("daemonize-detach");
    let mut guard = DetachedServerGuard::new(pipe.clone());

    let mut launcher = Command::new(&app.server_exe)
        .args(["--daemonize", "--pipe", &pipe, "--no-tray"])
        .current_dir(&app.app_dir)
        .env("HARBOR_SUPPRESS_FATAL_DIALOG", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn harbor-server --daemonize");
    let launcher_pid = launcher.id();
    let launcher_status = launcher.wait().expect("wait for daemonize launcher");
    assert!(
        launcher_status.success(),
        "expected --daemonize launcher to exit 0, got {launcher_status:?}"
    );

    wait_for_server_ready(&pipe, Duration::from_secs(5));
    let status = probe_status(&pipe);
    assert_ne!(status.server_pid, launcher_pid);
    assert_ne!(status.server_pid, std::process::id());
    assert_ne!(
        query_parent_pid(status.server_pid),
        Some(std::process::id()),
        "daemonized server must not remain a direct child of the test process"
    );

    let (mut client, snapshot) = TestClient::attach(&pipe);
    let session_id = first_session_id(&snapshot);
    let marker = "HARBOR_E2E_DAEMONIZE_ECHO_9933";
    client.send_command_line(session_id, &format!("echo {marker}"));
    client.wait_for_text(session_id, marker, Duration::from_secs(6));
    client.detach();

    guard.quit_and_wait(Duration::from_secs(5));
}

#[test]
fn daemonized_server_breaks_away_from_job_when_allowed() {
    let app = IsolatedAppDir::new(true);
    let pipe = next_unique_pipe("daemonize-job-allow");
    let mut guard = DetachedServerGuard::new(pipe.clone());

    let job = create_test_job(true);
    run_daemonize_in_job(&app.server_exe, &app.app_dir, &pipe, &job);

    wait_for_server_ready(&pipe, Duration::from_secs(5));
    let before = probe_status(&pipe);

    drop(job);
    std::thread::sleep(Duration::from_millis(250));

    let after = probe_status(&pipe);
    assert_eq!(
        after.server_pid, before.server_pid,
        "server should survive closing a Job Object that allows breakaway"
    );

    guard.quit_and_wait(Duration::from_secs(5));
}

#[test]
fn daemonized_server_falls_back_cleanly_when_job_disallows_breakaway() {
    let app = IsolatedAppDir::new(true);
    let pipe = next_unique_pipe("daemonize-job-deny");

    let job = create_test_job(false);
    run_daemonize_in_job(&app.server_exe, &app.app_dir, &pipe, &job);

    wait_for_server_ready(&pipe, Duration::from_secs(5));
    let status = probe_status(&pipe);
    assert_ne!(status.server_pid, 0);

    // Closing the non-breakaway KILL_ON_JOB_CLOSE job must tear down the fallback server.
    drop(job);
    wait_for_server_unavailable(&pipe, Duration::from_secs(5));
}
