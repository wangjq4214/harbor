#[path = "tests/pty.rs"]
mod pty;

use super::*;

#[test]
fn pty_size_from_terminal_accepts_bounds_and_rejects_overflow() {
    let min = PtySize::from_terminal(TerminalSize { rows: 0, cols: 0 }).unwrap();
    assert_eq!(min.rows, 0);
    assert_eq!(min.cols, 0);

    let max = PtySize::from_terminal(TerminalSize {
        rows: i16::MAX as usize,
        cols: i16::MAX as usize,
    })
    .unwrap();
    assert_eq!(max.rows, i16::MAX);
    assert_eq!(max.cols, i16::MAX);
}

#[test]
fn pty_size_overflow_rejected() {
    assert!(
        PtySize::from_terminal(TerminalSize {
            rows: i16::MAX as usize + 1,
            cols: 80,
        })
        .is_err()
    );
    assert!(
        PtySize::from_terminal(TerminalSize {
            rows: 24,
            cols: i16::MAX as usize + 1,
        })
        .is_err()
    );
}

#[test]
fn reader_stop_acknowledges_after_normal_read_without_reentry() {
    use std::{
        sync::{
            atomic::{AtomicUsize, Ordering},
            mpsc,
        },
        time::Duration,
    };

    let (shutdown, completion) = EndpointShutdown::new();
    let stopping = shutdown.stopping();
    let reads = Arc::new(AtomicUsize::new(0));
    let (normal_read_finished, wait_for_stop) = mpsc::channel();
    let (allow_reentry, reentry_allowed) = mpsc::channel();
    let thread_reads = Arc::clone(&reads);
    let reader = std::thread::spawn(move || {
        let _completion = completion;
        thread_reads.fetch_add(1, Ordering::Relaxed);
        normal_read_finished.send(()).unwrap();
        reentry_allowed.recv().unwrap();

        if !stopping.load(Ordering::Acquire) {
            thread_reads.fetch_add(1, Ordering::Relaxed);
        }
    });

    wait_for_stop.recv_timeout(Duration::from_secs(1)).unwrap();
    shutdown.request_stop();
    allow_reentry.send(()).unwrap();
    assert!(
        shutdown.wait_for_completion(Duration::from_secs(1)),
        "reader must acknowledge that it will not re-enter ReadFile"
    );
    reader.join().unwrap();
    assert_eq!(reads.load(Ordering::Relaxed), 1);
}

#[test]
fn shell_command_and_launch_provenance_debug_redact_environment_values() {
    let secret = "SUPER_SECRET_TOKEN_98765";
    let mut env = std::collections::BTreeMap::new();
    env.insert("API_TOKEN".into(), secret.into());

    let cmd = ShellCommand {
        executable_policy: ExecutablePolicy::Strict,
        program: Some("pwsh.exe".into()),
        args: vec!["-NoProfile".into()],
        environment: env.clone(),
        directory: None,
        inject_osc7577_token: false,
        pane_id: None,
        shell_integration_dir: None,
    };
    let prov = LaunchProvenance {
        program: "pwsh.exe".into(),
        args: vec!["-NoProfile".into()],
        initial_directory: std::path::PathBuf::from("."),
        configured_environment: env,
    };

    let cmd_dbg = format!("{cmd:?}");
    let prov_dbg = format!("{prov:?}");
    assert!(!cmd_dbg.contains(secret));
    assert!(cmd_dbg.contains("<redacted>"));
    assert!(!prov_dbg.contains(secret));
    assert!(!prov_dbg.contains("API_TOKEN"));
}

#[test]
fn reader_shutdown_wait_for_completion_times_out_until_completion_drops() {
    let (shutdown, completion) = EndpointShutdown::new();
    assert!(!shutdown.wait_for_completion(std::time::Duration::from_millis(10)));
    drop(completion);
    assert!(shutdown.wait_for_completion(std::time::Duration::from_millis(100)));
}

#[test]
fn osc7577_token_validates_alphabet_length_entropy_and_redacts_debug() {
    let first = Osc7577Token::generate().unwrap();
    let second = Osc7577Token::generate().unwrap();
    assert_eq!(first.as_str().len(), 43);
    assert_eq!(second.as_str().len(), 43);
    assert_ne!(first, second);
    assert!(
        first
            .as_str()
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    );
    let debug = format!("{first:?}");
    assert_eq!(debug, "<redacted>");
    assert!(!debug.contains(first.as_str()));

    assert!(Osc7577Token::new("a".repeat(21)).is_none());
    assert!(Osc7577Token::new("a".repeat(22)).is_some());
    assert!(Osc7577Token::new("a".repeat(64)).is_some());
    assert!(Osc7577Token::new("a".repeat(65)).is_none());
    assert!(Osc7577Token::new(format!("{}=", "a".repeat(21))).is_none());
    assert!(Osc7577Token::new(format!("{}+", "a".repeat(21))).is_none());
    assert!(Osc7577Token::new(format!("{}/", "a".repeat(21))).is_none());
}
