#![cfg(windows)]

use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use harbor_config::state_json::{JsonValue, find_field, parse_json};
use harbor_ipc::codec::{read_message, write_message};
use harbor_ipc::endpoint::PIPE_ENV_VAR;
use harbor_ipc::protocol::{
    ClientMessage, ConnectMode, HandshakeOutcome, PaneActionDto, ServerMessage,
};
use harbor_ipc::transport::{PipeStream, client_handshake};

static SEQ: AtomicU64 = AtomicU64::new(1);
static SERVER_BIN: OnceLock<PathBuf> = OnceLock::new();

fn next_unique_name(label: &str) -> String {
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("harbor-ctl-e2e-{label}-{}-{seq}", std::process::id())
}

fn ensure_server_binary() -> &'static PathBuf {
    SERVER_BIN.get_or_init(|| {
        let client_exe = Path::new(env!("CARGO_BIN_EXE_harbor"));
        let bin_dir = client_exe.parent().expect("harbor bin dir");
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
            .expect("cargo build harbor-server");
        assert!(status.success(), "cargo build harbor-server failed");
        assert!(
            server_exe.is_file(),
            "missing harbor-server.exe at {}",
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
    let dst = app_dir.join("conpty");
    let client_conpty = Path::new(env!("CARGO_BIN_EXE_harbor"))
        .parent()
        .map(|d| d.join("conpty"));
    if let Some(src) = client_conpty.filter(|p| p.join("conpty.dll").is_file()) {
        copy_dir_recursive(&src, &dst);
        return;
    }
    let repo_conpty = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("third_party/conpty");
    fs::create_dir_all(&dst).unwrap();
    fs::copy(repo_conpty.join("x64/conpty.dll"), dst.join("conpty.dll")).unwrap();
    fs::copy(
        repo_conpty.join("x64/OpenConsole.exe"),
        dst.join("OpenConsole.exe"),
    )
    .unwrap();
    let _ = fs::copy(repo_conpty.join("VERSION"), dst.join("VERSION"));
}

struct RunningServer {
    pipe_name: String,
    child: std::process::Child,
}

impl RunningServer {
    fn spawn(exe: &Path, args: &[&str], pipe_name: String, work_dir: &Path) -> Self {
        let child = Command::new(exe)
            .args(args)
            .current_dir(work_dir)
            .env("HARBOR_SERVER_NO_TRAY", "1")
            .env("HARBOR_SUPPRESS_FATAL_DIALOG", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn harbor-server");

        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Ok(mut stream) = PipeStream::connect(&pipe_name, Duration::from_millis(50))
                && let Ok(hello) = client_handshake(&mut stream, ConnectMode::ProbeStatus)
                && matches!(hello.outcome, HandshakeOutcome::Status(_))
            {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for harbor-server on {pipe_name}"
            );
            std::thread::sleep(Duration::from_millis(25));
        }
        Self { pipe_name, child }
    }
}

impl Drop for RunningServer {
    fn drop(&mut self) {
        if let Ok(mut stream) = PipeStream::connect(&self.pipe_name, Duration::from_millis(200)) {
            let _ = client_handshake(&mut stream, ConnectMode::RequestQuit);
        }
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            if self.child.try_wait().ok().flatten().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn run_harbor(exe: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    run_harbor_with_stdin(exe, args, envs, None)
}

fn run_harbor_with_stdin(
    exe: &Path,
    args: &[&str],
    envs: &[(&str, &str)],
    stdin_payload: Option<&[u8]>,
) -> Output {
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .env("HARBOR_SUPPRESS_FATAL_DIALOG", "1")
        .env_remove("HARBOR_PANE_ID")
        .env_remove("HARBOR_INSTANCE")
        .env_remove(PIPE_ENV_VAR)
        .stdin(if stdin_payload.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in envs {
        cmd.env(k, v);
    }
    let mut child = cmd.spawn().expect("spawn harbor.exe");
    if let Some(payload) = stdin_payload {
        let mut stdin = child.stdin.take().expect("piped stdin");
        stdin.write_all(payload).expect("write stdin");
    }
    child.wait_with_output().expect("wait harbor.exe")
}

fn parse_json_obj(output: &Output) -> Vec<(String, JsonValue)> {
    assert!(
        output.status.success(),
        "expected success, got {:?}\nstdout={}\nstderr={}",
        output.status.code(),
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = std::str::from_utf8(&output.stdout).expect("utf-8 stdout");
    let JsonValue::Object(fields) = parse_json(stdout, 64).expect("valid JSON output") else {
        panic!("expected JSON object, got: {stdout}");
    };
    fields
}

fn field_u64(fields: &[(String, JsonValue)], name: &str) -> u64 {
    find_field(fields, name)
        .and_then(JsonValue::as_u64)
        .unwrap_or_else(|| panic!("missing u64 field '{name}' in {fields:?}"))
}

fn wait_for_capture_contains(
    harbor_exe: &Path,
    pipe: &str,
    pane_id: u64,
    needle: &str,
    envs: &[(&str, &str)],
) -> String {
    let deadline = Instant::now() + Duration::from_secs(12);
    let pane_str = pane_id.to_string();
    loop {
        let cap = parse_json_obj(&run_harbor(
            harbor_exe,
            &[
                "ctl", "capture", "--pane", &pane_str, "--lines", "60", "--json", "--pipe", pipe,
            ],
            envs,
        ));
        let text = find_field(&cap, "text")
            .unwrap()
            .as_str()
            .unwrap()
            .to_owned();
        if text.contains(needle) {
            return text;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for pane {pane_id} to contain {needle:?}; last capture:\n{text}"
        );
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn ctl_usage_errors_and_fail_fast_when_server_absent() {
    let harbor_exe = Path::new(env!("CARGO_BIN_EXE_harbor"));
    let absent_pipe = format!(r"\\.\pipe\{}", next_unique_name("absent"));

    // Usage errors return exit code 2 and empty stdout.
    for bad in [
        &["ctl", "capture", "--lines", "10", "--last-command"][..],
        &["ctl", "focus", "--pane", "1", "--tab", "2"][..],
        &["ctl", "focus"][..],
        &["ctl", "tab"][..],
        &["ctl", "tab", "--tab", "1", "--pane", "2", "--pin"][..],
        &["ctl", "tab", "--title", "a", "--clear-title"][..],
        &["ctl", "tab", "--color", "red", "--clear-color"][..],
        &["ctl", "tab", "--pin", "--unpin"][..],
        &["ctl", "tab", "--color", "pink"][..],
    ] {
        let out = run_harbor(harbor_exe, bad, &[("HARBOR_IPC_PIPE", &absent_pipe)]);
        assert_eq!(out.status.code(), Some(2), "args={bad:?}");
        assert!(out.stdout.is_empty(), "expected empty stdout for {bad:?}");
        assert!(!out.stderr.is_empty(), "expected stderr for {bad:?}");
    }

    // Absent server fails fast with exit code 1 and empty stdout without spawning server.
    let out = run_harbor(
        harbor_exe,
        &["ctl", "ls", "--json", "--pipe", &absent_pipe],
        &[],
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("no harbor-server"), "stderr={stderr}");
    assert!(
        PipeStream::connect(&absent_pipe, Duration::ZERO).is_err(),
        "ctl must not auto-start harbor-server"
    );
}

#[test]
fn ctl_lifecycle_pane_id_broadcast_bypass_stdin_key_and_instance_isolation() {
    let server_exe = ensure_server_binary();
    let harbor_exe = Path::new(env!("CARGO_BIN_EXE_harbor"));
    let temp = tempfile::tempdir().unwrap();
    let work_dir = temp.path();

    let inst_a = next_unique_name("alpha");
    let inst_b = next_unique_name("beta");
    let raw_pipe_a = format!(r"\\.\pipe\{inst_a}");
    let raw_pipe_b = format!(r"\\.\pipe\{inst_b}");

    let _srv_a = RunningServer::spawn(
        server_exe,
        &["--pipe", &raw_pipe_a],
        raw_pipe_a.clone(),
        work_dir,
    );
    let _srv_b = RunningServer::spawn(
        server_exe,
        &["--pipe", &raw_pipe_b],
        raw_pipe_b.clone(),
        work_dir,
    );

    // Create distinct tabs on A and B.
    let dir_str = work_dir.to_str().unwrap();
    let new_a = parse_json_obj(&run_harbor(
        harbor_exe,
        &[
            "ctl",
            "new",
            "--dir",
            dir_str,
            "--json",
            "--pipe",
            &raw_pipe_a,
        ],
        &[],
    ));
    let tab_a = field_u64(&new_a, "tab_id");
    let pane_a = field_u64(&new_a, "pane_id");

    let new_b = parse_json_obj(&run_harbor(
        harbor_exe,
        &[
            "ctl",
            "new",
            "--dir",
            dir_str,
            "--json",
            "--pipe",
            &raw_pipe_b,
        ],
        &[],
    ));
    let tab_b = field_u64(&new_b, "tab_id");
    let pane_b = field_u64(&new_b, "pane_id");

    // Pipe isolation: A sees only tab_a; B sees only tab_b.
    let ls_a = parse_json_obj(&run_harbor(
        harbor_exe,
        &["--json", "ctl", "ls", "--pipe", &raw_pipe_a],
        &[],
    ));
    let tabs_a = find_field(&ls_a, "tabs").unwrap().as_array().unwrap();
    assert_eq!(tabs_a.len(), 1);
    assert_eq!(field_u64(tabs_a[0].as_object().unwrap(), "id"), tab_a);

    let ls_b = parse_json_obj(&run_harbor(
        harbor_exe,
        &["ctl", "ls", "--json", "--pipe", &raw_pipe_b],
        &[],
    ));
    let tabs_b = find_field(&ls_b, "tabs").unwrap().as_array().unwrap();
    assert_eq!(tabs_b.len(), 1);
    assert_eq!(field_u64(tabs_b[0].as_object().unwrap(), "id"), tab_b);

    // Split pane_a vertically (focus moves to pane_a2).
    let split_a = parse_json_obj(&run_harbor(
        harbor_exe,
        &[
            "ctl",
            "split",
            "--pane",
            &pane_a.to_string(),
            "--direction",
            "vertical",
            "--dir",
            dir_str,
            "--json",
            "--pipe",
            &raw_pipe_a,
        ],
        &[],
    ));
    let pane_a2 = field_u64(&split_a, "pane_id");
    assert_ne!(pane_a2, pane_a);

    // Attach a mock GUI client (with a background reader so the pipe never backpressures
    // the server event loop during continuous PTY output) and enable Broadcast Input on tab_a.
    let mut gui = PipeStream::connect(&raw_pipe_a, Duration::from_secs(2)).expect("gui attach");
    let hello = client_handshake(&mut gui, ConnectMode::Attach).expect("gui hello");
    assert_eq!(hello.outcome, HandshakeOutcome::Accepted);
    let (mut gui_reader, mut gui_writer) = gui.try_split().expect("split gui");
    let initial: ServerMessage = read_message(&mut gui_reader).expect("initial snapshot");
    assert!(matches!(initial, ServerMessage::WorkspaceSnapshot { .. }));
    let gui_drain =
        std::thread::spawn(
            move || {
                while read_message::<_, ServerMessage>(&mut gui_reader).is_ok() {}
            },
        );
    write_message(
        &mut gui_writer,
        &ClientMessage::PaneAction(PaneActionDto::ToggleBroadcastInput),
    )
    .expect("enable broadcast");

    let broadcast_deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let ls = parse_json_obj(&run_harbor(
            harbor_exe,
            &["ctl", "ls", "--json", "--pipe", &raw_pipe_a],
            &[],
        ));
        let tabs = find_field(&ls, "tabs").unwrap().as_array().unwrap();
        let enabled = find_field(tabs[0].as_object().unwrap(), "broadcast_input")
            .and_then(JsonValue::as_bool)
            .unwrap_or(false);
        if enabled {
            break;
        }
        assert!(
            Instant::now() < broadcast_deadline,
            "broadcast_input did not enable"
        );
        std::thread::sleep(Duration::from_millis(50));
    }

    // Send a marker command strictly to pane_a via HARBOR_PANE_ID (while pane_a2 is active
    // and broadcast_input is ON).
    let pane_a_str = pane_a.to_string();
    let send_out = run_harbor(
        harbor_exe,
        &[
            "ctl",
            "send",
            "--enter",
            "--no-paste",
            "--pipe",
            &raw_pipe_a,
            "echo ONLY_PANE_A_%HARBOR_PANE_ID%_$env:HARBOR_PANE_ID",
        ],
        &[("HARBOR_PANE_ID", &pane_a_str)],
    );
    assert!(
        send_out.status.success(),
        "send failed: {}",
        String::from_utf8_lossy(&send_out.stderr)
    );

    let expected_cmd = format!("ONLY_PANE_A_{pane_a}_");
    let expected_pwsh = format!("_{pane_a}");
    let deadline = Instant::now() + Duration::from_secs(12);
    let mut matched = false;
    while Instant::now() < deadline {
        let cap = parse_json_obj(&run_harbor(
            harbor_exe,
            &[
                "ctl",
                "capture",
                "--lines",
                "60",
                "--json",
                "--pipe",
                &raw_pipe_a,
            ],
            &[("HARBOR_PANE_ID", &pane_a_str)],
        ));
        assert_eq!(field_u64(&cap, "pane_id"), pane_a);
        let text = find_field(&cap, "text").unwrap().as_str().unwrap();
        if text.contains(&expected_cmd)
            || text.contains(&format!("ONLY_PANE_A_%HARBOR_PANE_ID%{expected_pwsh}"))
        {
            matched = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    assert!(matched, "expected pane {pane_a} to echo HARBOR_PANE_ID");

    // Verify sibling pane_a2 never received the surgical send even with broadcast_input=true.
    let cap_a2 = parse_json_obj(&run_harbor(
        harbor_exe,
        &[
            "ctl",
            "capture",
            "--pane",
            &pane_a2.to_string(),
            "--lines",
            "60",
            "--json",
            "--pipe",
            &raw_pipe_a,
        ],
        &[("HARBOR_PANE_ID", &pane_a_str)],
    ));
    assert_eq!(field_u64(&cap_a2, "pane_id"), pane_a2);
    let text_a2 = find_field(&cap_a2, "text").unwrap().as_str().unwrap();
    assert!(
        !text_a2.contains("ONLY_PANE_A_"),
        "surgical ctl send leaked across broadcast_input to sibling pane: {text_a2}"
    );

    // Verify --stdin delivers piped input strictly to pane_a.
    let stdin_out = run_harbor_with_stdin(
        harbor_exe,
        &[
            "ctl",
            "send",
            "--pane",
            &pane_a_str,
            "--stdin",
            "--enter",
            "--no-paste",
            "--pipe",
            &raw_pipe_a,
        ],
        &[],
        Some(b"echo STDIN_OK_MARKER"),
    );
    assert!(
        stdin_out.status.success(),
        "stdin send failed: {}",
        String::from_utf8_lossy(&stdin_out.stderr)
    );
    let _ = wait_for_capture_contains(harbor_exe, &raw_pipe_a, pane_a, "STDIN_OK_MARKER", &[]);

    // Verify --key with --json succeeds.
    let key_resp = parse_json_obj(&run_harbor(
        harbor_exe,
        &[
            "ctl",
            "send",
            "--pane",
            &pane_a_str,
            "--key",
            "ctrl+c",
            "--json",
            "--pipe",
            &raw_pipe_a,
        ],
        &[],
    ));
    assert_eq!(field_u64(&key_resp, "pane_id"), pane_a);

    // Detach mock GUI cleanly before focusing pane_a.
    let _ = write_message(&mut gui_writer, &ClientMessage::Detach);
    drop(gui_writer);
    let _ = gui_drain.join();

    // Focus pane_a via ctl focus --json.
    let focused = parse_json_obj(&run_harbor(
        harbor_exe,
        &[
            "ctl",
            "focus",
            "--pane",
            &pane_a_str,
            "--json",
            "--pipe",
            &raw_pipe_a,
        ],
        &[],
    ));
    assert_eq!(field_u64(&focused, "pane_id"), pane_a);
    assert_eq!(field_u64(&focused, "tab_id"), tab_a);
    assert_ne!(pane_b, 0);
}

#[test]
fn ctl_respects_named_instance_and_portable_mode_isolation() {
    let server_exe = ensure_server_binary();
    let harbor_exe = Path::new(env!("CARGO_BIN_EXE_harbor"));
    let temp = tempfile::tempdir().unwrap();
    let work_dir = temp.path();

    // Named-instance isolation (--instance alpha vs --instance beta).
    let inst_alpha = next_unique_name("inst-a");
    let inst_beta = next_unique_name("inst-b");
    let mut srv_alpha = Command::new(server_exe)
        .args(["--instance", &inst_alpha])
        .current_dir(work_dir)
        .env("HARBOR_SERVER_NO_TRAY", "1")
        .env("HARBOR_SUPPRESS_FATAL_DIALOG", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn alpha");
    let mut srv_beta = Command::new(server_exe)
        .args(["--instance", &inst_beta])
        .current_dir(work_dir)
        .env("HARBOR_SERVER_NO_TRAY", "1")
        .env("HARBOR_SUPPRESS_FATAL_DIALOG", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn beta");

    let wait_ready = |inst: &str| {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            let out = run_harbor(
                harbor_exe,
                &["ctl", "ls", "--json", "--instance", inst],
                &[],
            );
            if out.status.success() {
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("named instance {inst} did not become ready");
    };
    wait_ready(&inst_alpha);
    wait_ready(&inst_beta);

    let dir_str = work_dir.to_str().unwrap();
    let alpha_new = parse_json_obj(&run_harbor(
        harbor_exe,
        &[
            "ctl",
            "new",
            "--dir",
            dir_str,
            "--json",
            "--instance",
            &inst_alpha,
        ],
        &[],
    ));
    let alpha_tab = field_u64(&alpha_new, "tab_id");
    let beta_ls = parse_json_obj(&run_harbor(
        harbor_exe,
        &["ctl", "ls", "--json", "--instance", &inst_beta],
        &[],
    ));
    let beta_tabs = find_field(&beta_ls, "tabs").unwrap().as_array().unwrap();
    assert!(
        beta_tabs.is_empty(),
        "named instance beta must not see alpha tab {alpha_tab}"
    );

    let _ = run_harbor(
        harbor_exe,
        &["--quit-server", "--instance", &inst_alpha],
        &[],
    );
    let _ = run_harbor(
        harbor_exe,
        &["--quit-server", "--instance", &inst_beta],
        &[],
    );
    for child in [&mut srv_alpha, &mut srv_beta] {
        let d = Instant::now() + Duration::from_secs(10);
        while Instant::now() < d && child.try_wait().ok().flatten().is_none() {
            std::thread::sleep(Duration::from_millis(25));
        }
        if child.try_wait().ok().flatten().is_none() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    // Portable distribution mode isolation (harbor.portable beside executable).
    let portable_dir = temp.path().join("portable");
    fs::create_dir_all(&portable_dir).unwrap();
    fs::write(portable_dir.join("harbor.portable"), b"").unwrap();
    fs::write(portable_dir.join("config.toml"), b"").unwrap();
    stage_conpty(&portable_dir);

    let p_server = portable_dir.join("harbor-server.exe");
    let p_client = portable_dir.join("harbor.exe");
    fs::copy(server_exe, &p_server).unwrap();
    fs::copy(harbor_exe, &p_client).unwrap();

    let mut child = Command::new(&p_server)
        .current_dir(&portable_dir)
        .env("HARBOR_SERVER_NO_TRAY", "1")
        .env("HARBOR_SUPPRESS_FATAL_DIALOG", "1")
        .env_remove("HARBOR_INSTANCE")
        .env_remove(PIPE_ENV_VAR)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn portable server");

    let deadline = Instant::now() + Duration::from_secs(10);
    let mut ok = false;
    while Instant::now() < deadline {
        let out = run_harbor(&p_client, &["ctl", "ls", "--json"], &[]);
        if out.status.success() {
            let obj = parse_json_obj(&out);
            assert!(find_field(&obj, "tabs").is_some());
            ok = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }

    let other_inst = next_unique_name("other");
    let miss = run_harbor(
        harbor_exe,
        &["ctl", "ls", "--json", "--instance", &other_inst],
        &[],
    );
    assert_eq!(miss.status.code(), Some(1));

    let _ = run_harbor(&p_client, &["--quit-server"], &[]);
    let quit_deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < quit_deadline {
        if child.try_wait().ok().flatten().is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(25));
    }
    if child.try_wait().ok().flatten().is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    assert!(
        ok,
        "portable harbor.exe ctl ls should reach portable server"
    );
}

#[test]
fn ctl_tab_updates_metadata_and_ls_exposes_human_and_json_fields() {
    let server_exe = ensure_server_binary();
    let harbor_exe = Path::new(env!("CARGO_BIN_EXE_harbor"));
    let temp = tempfile::tempdir().unwrap();
    let work_dir = temp.path();

    let pipe_name = format!(r"\\.\pipe\{}", next_unique_name("tab-meta"));
    let _srv = RunningServer::spawn(
        server_exe,
        &["--pipe", &pipe_name],
        pipe_name.clone(),
        work_dir,
    );

    let dir_str = work_dir.to_str().unwrap();
    let tab1 = parse_json_obj(&run_harbor(
        harbor_exe,
        &[
            "ctl", "new", "--dir", dir_str, "--json", "--pipe", &pipe_name,
        ],
        &[],
    ));
    let tab1_id = field_u64(&tab1, "tab_id");
    let tab2 = parse_json_obj(&run_harbor(
        harbor_exe,
        &[
            "ctl", "new", "--dir", dir_str, "--json", "--pipe", &pipe_name,
        ],
        &[],
    ));
    let tab2_id = field_u64(&tab2, "tab_id");
    let pane2_id = field_u64(&tab2, "pane_id");

    // Mutate tab1 via explicit --tab.
    let tab1_id_str = tab1_id.to_string();
    let tab1_update = parse_json_obj(&run_harbor(
        harbor_exe,
        &[
            "ctl",
            "tab",
            "--tab",
            &tab1_id_str,
            "--title",
            "Docs",
            "--color",
            "blue",
            "--pin",
            "--json",
            "--pipe",
            &pipe_name,
        ],
        &[],
    ));
    assert_eq!(field_u64(&tab1_update, "tab_id"), tab1_id);
    assert_eq!(
        find_field(&tab1_update, "custom_title").and_then(JsonValue::as_str),
        Some("Docs")
    );
    assert_eq!(
        find_field(&tab1_update, "color_tag").and_then(JsonValue::as_str),
        Some("blue")
    );
    assert_eq!(
        find_field(&tab1_update, "pinned").and_then(JsonValue::as_bool),
        Some(true)
    );

    // Mutate tab2 via HARBOR_PANE_ID fallback.
    let pane2_str = pane2_id.to_string();
    let tab2_update = parse_json_obj(&run_harbor(
        harbor_exe,
        &[
            "ctl", "tab", "--title", "Deploy", "--color", "green", "--json", "--pipe", &pipe_name,
        ],
        &[("HARBOR_PANE_ID", &pane2_str)],
    ));
    assert_eq!(field_u64(&tab2_update, "tab_id"), tab2_id);
    assert_eq!(
        find_field(&tab2_update, "custom_title").and_then(JsonValue::as_str),
        Some("Deploy")
    );
    assert_eq!(
        find_field(&tab2_update, "color_tag").and_then(JsonValue::as_str),
        Some("green")
    );
    assert_eq!(
        find_field(&tab2_update, "pinned").and_then(JsonValue::as_bool),
        Some(false)
    );

    // Verify `ctl ls --json` and human output expose metadata.
    let ls_json = parse_json_obj(&run_harbor(
        harbor_exe,
        &["ctl", "ls", "--json", "--pipe", &pipe_name],
        &[],
    ));
    let tabs = find_field(&ls_json, "tabs").unwrap().as_array().unwrap();
    assert_eq!(tabs.len(), 2);
    let JsonValue::Object(t1) = &tabs[0] else {
        panic!("expected tab1 object");
    };
    assert_eq!(field_u64(t1, "id"), tab1_id);
    assert_eq!(
        find_field(t1, "custom_title").and_then(JsonValue::as_str),
        Some("Docs")
    );
    assert_eq!(
        find_field(t1, "color_tag").and_then(JsonValue::as_str),
        Some("blue")
    );
    assert_eq!(
        find_field(t1, "pinned").and_then(JsonValue::as_bool),
        Some(true)
    );

    let ls_human_out = run_harbor(harbor_exe, &["ctl", "ls", "--pipe", &pipe_name], &[]);
    assert!(ls_human_out.status.success());
    let ls_human = String::from_utf8_lossy(&ls_human_out.stdout);
    assert!(ls_human.contains("custom_title=\"Docs\" color_tag=blue pinned=true"));
    assert!(ls_human.contains("custom_title=\"Deploy\" color_tag=green pinned=false"));

    // Clear tab1 metadata and unpin.
    let cleared = parse_json_obj(&run_harbor(
        harbor_exe,
        &[
            "ctl",
            "tab",
            "--tab",
            &tab1_id_str,
            "--clear-title",
            "--clear-color",
            "--unpin",
            "--json",
            "--pipe",
            &pipe_name,
        ],
        &[],
    ));
    assert!(matches!(
        find_field(&cleared, "custom_title"),
        Some(JsonValue::Null)
    ));
    assert!(matches!(
        find_field(&cleared, "color_tag"),
        Some(JsonValue::Null)
    ));
    assert_eq!(
        find_field(&cleared, "pinned").and_then(JsonValue::as_bool),
        Some(false)
    );
}
