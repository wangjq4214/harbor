use super::*;

#[cfg(windows)]
#[test]
#[ignore = "pty: run the matching explicit test recipe"]
fn windows_endpoints_write_resize_and_shutdown_without_blocking_ui() {
    use std::time::{Duration, Instant};

    let (mut reader, mut writer, mut control) = PtyEndpoints::spawn_shell(
        TerminalSize { rows: 24, cols: 80 },
        &ShellCommand::default(),
    )
    .expect("Windows ConPTY endpoints should start")
    .into_parts();
    let reader_thread = std::thread::spawn(move || {
        let mut buffer = [0_u8; 4096];
        while reader.read(&mut buffer).is_ok_and(|length| length != 0) {}
    });

    writer
        .write_all(b"\r")
        .expect("endpoint writer should forward all bytes");
    control
        .resize(TerminalSize { rows: 25, cols: 81 })
        .expect("endpoint control should forward resize");
    drop(writer);

    let started = Instant::now();
    control.shutdown(reader_thread, None);
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "endpoint shutdown must transfer cleanup rather than block the UI"
    );
}

#[cfg(windows)]
#[test]
#[ignore = "pty: run the matching explicit test recipe"]
fn windows_process_exit_code_reports_zero_and_nonzero() {
    use std::time::{Duration, Instant};

    for expected_code in [0_u32, 42_u32] {
        let command = ShellCommand {
            program: Some("cmd.exe".into()),
            args: vec![
                "/D".into(),
                "/Q".into(),
                "/C".into(),
                format!("exit {expected_code}"),
            ],
            ..Default::default()
        };
        let (mut reader, _writer, control) =
            PtyEndpoints::spawn_shell(TerminalSize { rows: 24, cols: 80 }, &command)
                .expect("Windows ConPTY endpoints should start")
                .into_parts();
        let reader_thread = std::thread::spawn(move || {
            let mut buffer = [0_u8; 4096];
            while reader.read(&mut buffer).is_ok_and(|length| length != 0) {}
        });

        let deadline = Instant::now() + Duration::from_secs(15);
        while !control.process_exited() {
            assert!(
                Instant::now() < deadline,
                "cmd /C exit {expected_code} did not exit before timeout"
            );
            std::thread::sleep(Duration::from_millis(10));
        }

        assert_eq!(control.process_exit_code(), Some(expected_code));
        control.shutdown(reader_thread, None);
    }
}

#[cfg(windows)]
#[test]
#[ignore = "pty: run the matching explicit test recipe"]
fn windows_endpoints_shutdown_cancels_blocked_writer_thread_without_blocking_ui() {
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    let endpoints = PtyEndpoints::spawn_shell(
        TerminalSize { rows: 24, cols: 80 },
        &ShellCommand::default(),
    )
    .expect("Windows ConPTY endpoints should start");
    let receipt = endpoints.shutdown_receipt();
    let (mut reader, mut writer, control) = endpoints.into_parts();

    let reader_thread = std::thread::spawn(move || {
        let mut buffer = [0_u8; 4096];
        while reader.read(&mut buffer).is_ok_and(|length| length != 0) {}
    });

    let (started_tx, started_rx) = mpsc::channel();
    let writer_thread = std::thread::spawn(move || {
        let _ = started_tx.send(());
        let chunk = [b'a'; 8192];
        loop {
            match writer.write(&chunk) {
                Ok(0) => break,
                Ok(_) => {}
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => break,
                Err(_) => break,
            }
        }
    });

    started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    // Give the writer thread a brief moment to fill the 64 KiB pipe and enter WriteFile.
    std::thread::sleep(Duration::from_millis(50));

    let started = Instant::now();
    control.shutdown(reader_thread, Some(writer_thread));
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "endpoint shutdown with blocked writer must not block the UI"
    );

    let deadline = Instant::now() + Duration::from_secs(5);
    while !receipt.is_complete() {
        assert!(
            Instant::now() < deadline,
            "shutdown receipt did not complete for blocked writer thread"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}
