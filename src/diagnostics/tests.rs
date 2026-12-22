use super::*;
use std::io::Write;

#[test]
fn rolling_log_writer_rotates_within_size_and_file_count_bounds() {
    let temp = tempfile::tempdir().unwrap();
    let mut writer =
        RollingFileWriter::open(temp.path().to_path_buf(), "harbor.log", 64, 2).unwrap();

    for i in 0..12 {
        let line = format!("log-entry-{i:02}-payload-0123456789\n");
        writer.write_all(line.as_bytes()).unwrap();
    }
    writer.flush().unwrap();

    let active = temp.path().join("harbor.log");
    let rot1 = temp.path().join("harbor.log.1");
    let rot2 = temp.path().join("harbor.log.2");
    let rot3 = temp.path().join("harbor.log.3");

    assert!(active.exists());
    assert!(rot1.exists());
    assert!(rot2.exists());
    assert!(!rot3.exists(), "must not exceed max_rotated=2");

    assert!(fs::metadata(&active).unwrap().len() <= 64);
    assert!(fs::metadata(&rot1).unwrap().len() <= 64);
    assert!(fs::metadata(&rot2).unwrap().len() <= 64);
}

#[test]
fn unwritable_log_directory_degrades_without_panicking() {
    let temp = tempfile::tempdir().unwrap();
    let blocker_file = temp.path().join("not_a_directory");
    fs::write(&blocker_file, b"occupied").unwrap();

    // Opening against a file path where directory creation fails must return Err, not panic.
    let err = RollingFileWriter::open(blocker_file.join("logs"), "harbor.log", 1024, 3);
    assert!(err.is_err());

    let (_guard, active_dir, init_error) = init_tracing_with_dir(Ok(blocker_file.join("logs")));
    assert!(active_dir.is_none());
    assert!(init_error.is_some());

    // Crash persistence to an unwritable path also returns None cleanly.
    assert!(
        persist_crash_record_in_dir(
            &blocker_file.join("logs"),
            "startup",
            "failed",
            "details",
            DEFAULT_MAX_CRASH_FILES,
        )
        .is_none()
    );
}

#[test]
fn crash_record_retention_prunes_oldest_and_formats_redaction_notice() {
    let temp = tempfile::tempdir().unwrap();
    let mut created = Vec::new();
    for i in 0..5 {
        let path = persist_crash_record_in_dir(
            temp.path(),
            "gpu",
            &format!("fault #{i}"),
            "details without secrets",
            3,
        )
        .unwrap();
        created.push(path);
    }

    let retained = fs::read_dir(temp.path())
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect::<Vec<_>>();
    assert_eq!(retained.len(), 3);
    assert!(!created[0].exists());
    assert!(!created[1].exists());
    assert!(created[2].exists());
    assert!(created[3].exists());
    assert!(created[4].exists());

    let latest = fs::read_to_string(&created[4]).unwrap();
    assert!(latest.contains("category: gpu"));
    assert!(latest.contains("terminal screen/scrollback, clipboard contents, and environment variable values are excluded by default"));
}

#[test]
fn fatal_dialog_suppression_honors_test_mode_and_env_switch() {
    assert!(!should_show_fatal_dialog());
    assert!(!should_show_fatal_dialog_with_env(Some("1")));
    assert!(!should_show_fatal_dialog_with_env(Some("true")));
    assert!(!should_show_fatal_dialog_with_env(Some("YES")));

    if cfg!(target_os = "windows") {
        assert!(should_show_fatal_dialog_with_env(None));
        assert!(should_show_fatal_dialog_with_env(Some("0")));
    } else {
        assert!(!should_show_fatal_dialog_with_env(None));
    }
}

#[test]
fn fatal_dialog_message_names_category_path_and_redaction() {
    let crash = PathBuf::from(r"C:\Users\demo\.harbor\crash-20261212-120000Z-0000.log");
    let msg = format_fatal_dialog_message("startup", "window init failed", Some(&crash), None);
    assert!(msg.contains("startup"));
    assert!(msg.contains("window init failed"));
    assert!(msg.contains("crash-20261212-120000Z-0000.log"));
    assert!(msg.contains(
        "Terminal contents, clipboard data, and environment values are excluded by default."
    ));
}

#[test]
fn utc_formatting_handles_known_epoch_timestamps() {
    let epoch = UNIX_EPOCH;
    assert_eq!(format_utc_compact(epoch), "19700101-000000Z");
    assert_eq!(format_utc_iso(epoch), "1970-01-01T00:00:00Z");

    let sample = UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    assert_eq!(format_utc_compact(sample), "20231114-221320Z");
    assert_eq!(format_utc_iso(sample), "2023-11-14T22:13:20Z");
}

#[test]
fn cli_parser_supports_diagnostics_quit_instance_pipe_and_output() {
    use std::ffi::OsString;

    let args = |items: &[&str]| items.iter().map(OsString::from).collect::<Vec<_>>();

    assert_eq!(
        parse_cli_args(args(&[])),
        Ok(CliAction::RunApp {
            endpoint: CliEndpointArgs::default()
        })
    );
    assert_eq!(
        parse_cli_args(args(&["--instance", "dev-1", "--pipe=p1"])),
        Ok(CliAction::RunApp {
            endpoint: CliEndpointArgs {
                instance: Some("dev-1".to_owned()),
                pipe: Some("p1".to_owned()),
            }
        })
    );
    assert_eq!(
        parse_cli_args(args(&["--quit-server", "--instance=dev-2"])),
        Ok(CliAction::QuitServer {
            endpoint: CliEndpointArgs {
                instance: Some("dev-2".to_owned()),
                pipe: None,
            }
        })
    );
    assert_eq!(
        parse_cli_args(args(&["--diagnostics"])),
        Ok(CliAction::ExportDiagnostics {
            output: None,
            endpoint: CliEndpointArgs::default(),
        })
    );
    assert_eq!(
        parse_cli_args(args(&[
            "--diagnostics",
            "--output",
            "C:\\temp\\diag",
            "--instance",
            "wt-a"
        ])),
        Ok(CliAction::ExportDiagnostics {
            output: Some(PathBuf::from("C:\\temp\\diag")),
            endpoint: CliEndpointArgs {
                instance: Some("wt-a".to_owned()),
                pipe: None,
            },
        })
    );
    assert_eq!(
        parse_cli_args(args(&["--diagnostics", "--output=/tmp/diag"])),
        Ok(CliAction::ExportDiagnostics {
            output: Some(PathBuf::from("/tmp/diag")),
            endpoint: CliEndpointArgs::default(),
        })
    );

    assert!(parse_cli_args(args(&["--output", "C:\\temp"])).is_err());
    assert!(parse_cli_args(args(&["--diagnostics", "--output"])).is_err());
    assert!(parse_cli_args(args(&["--diagnostics", "--quit-server"])).is_err());
    assert!(parse_cli_args(args(&["--instance"])).is_err());
    assert!(parse_cli_args(args(&["--instance=   "])).is_err());
    assert!(parse_cli_args(args(&["--pipe"])).is_err());
    assert!(parse_cli_args(args(&["--pipe="])).is_err());
    assert!(parse_cli_args(args(&["--unknown-flag"])).is_err());
}

#[test]
fn export_diagnostic_bundle_copies_bounded_tails_and_enforces_strict_redaction() {
    let temp = tempfile::tempdir().unwrap();
    let log_dir = temp.path().join("logs");
    let output_dir = temp.path().join("out");
    let conpty_dir = temp.path().join("conpty");
    fs::create_dir_all(&log_dir).unwrap();
    fs::create_dir_all(&conpty_dir).unwrap();
    fs::write(conpty_dir.join("VERSION"), "1.22.260204002\n").unwrap();
    fs::write(conpty_dir.join("conpty.dll"), b"dll").unwrap();

    // Seed an oversized harbor.log (> 128 byte test cap) and a crash file.
    let head = "UNIQUE_INITIAL_HEAD_MARKER_";
    let tail = "RECENT_TAIL_MARKER_0123456789";
    let mut big_log = String::from(head);
    big_log.push_str(&"x".repeat(200));
    big_log.push_str(tail);
    fs::write(log_dir.join("harbor.log"), big_log.as_bytes()).unwrap();
    fs::write(log_dir.join("harbor-server.log"), b"{\"server\":\"ok\"}\n").unwrap();
    fs::write(
        log_dir.join("crash-server-20261213-000000Z-0000.log"),
        b"Harbor Server Crash Report\n",
    )
    .unwrap();
    let crash_path =
        persist_crash_record_in_dir(&log_dir, "startup", "bad config", "details", 10).unwrap();

    // Seed secret config.toml and verify raw contents never enter the bundle.
    let config_path = temp.path().join("config.toml");
    let config_secret = "CONFIG_SECRET_TOKEN_XYZ_999";
    fs::write(
        &config_path,
        format!("# {config_secret}\n[shell.environment]\nAPI_KEY = \"{config_secret}\"\n"),
    )
    .unwrap();

    let input = DiagnosticBundleInput {
        log_dir: Some(log_dir),
        output_parent: Some(output_dir),
        config_path: Some(config_path),
        portable: false,
        config_diagnostics: vec![DiagnosticConfigNotice {
            level: "warning",
            message: "unknown key \"legacy_option\"".to_owned(),
        }],
        gpu: DiagnosticGpuSummary {
            initialized: true,
            adapter_name: Some("Mock \"GPU\"\\Adapter\nLine2".to_owned()),
            backend: Some("Dx12".to_owned()),
            device_type: Some("DiscreteGpu".to_owned()),
        },
        server: DiagnosticServerSummary {
            reachable: true,
            pid: Some(4321),
            tab_count: Some(2),
            attached: Some(true),
            portable: false,
        },
        windows_build: Some(26100),
        conpty_dir: Some(conpty_dir),
        tail_cap_bytes: 128,
    };

    let bundle = export_diagnostic_bundle(&input).unwrap();
    assert!(bundle.is_dir());

    let summary_text = fs::read_to_string(bundle.join("summary.json")).unwrap();
    assert!(summary_text.contains("\"harbor_version\":"));
    assert!(summary_text.contains("\"server\": {"));
    assert!(summary_text.contains("\"pid\": 4321"));
    assert!(summary_text.contains("\"tab_count\": 2"));
    assert!(summary_text.contains("\"version\": \"1.22.260204002\""));
    assert!(summary_text.contains("\"windows_build\": 26100"));
    assert!(summary_text.contains("\"truncated\": true"));
    assert!(summary_text.contains("unknown key \\\"legacy_option\\\""));
    assert!(summary_text.contains("Mock \\\"GPU\\\"\\\\Adapter\\nLine2"));
    assert!(!summary_text.contains(config_secret));

    let copied_log = fs::read_to_string(bundle.join("harbor.log")).unwrap();
    assert!(copied_log.len() <= 128);
    assert!(copied_log.contains(tail));
    assert!(!copied_log.contains(head));

    let crash_name = crash_path.file_name().unwrap();
    assert!(bundle.join(crash_name).exists());
    assert!(bundle.join("harbor-server.log").exists());
    assert!(
        bundle
            .join("crash-server-20261213-000000Z-0000.log")
            .exists()
    );
    assert!(!bundle.join("config.toml").exists());
}

#[test]
fn crash_record_bounds_oversized_details_to_cap() {
    let temp = tempfile::tempdir().unwrap();
    let oversized = "X".repeat(MAX_CRASH_DETAILS_BYTES * 2);
    let path = persist_crash_record_in_dir(
        temp.path(),
        "panic",
        "oversized payload",
        &oversized,
        DEFAULT_MAX_CRASH_FILES,
    )
    .unwrap();

    let metadata = fs::metadata(&path).unwrap();
    assert!(
        metadata.len() <= (MAX_CRASH_DETAILS_BYTES as u64) + 2048,
        "crash record exceeded bounded cap: {} bytes",
        metadata.len()
    );
}

#[test]
fn bundle_export_with_active_terminal_scrollback_and_clipboard_sentinels_never_leaks() {
    let temp = tempfile::tempdir().unwrap();
    let log_dir = temp.path().join("logs");
    let output_dir = temp.path().join("out");
    fs::create_dir_all(&log_dir).unwrap();
    fs::write(log_dir.join("harbor.log"), b"{\"level\":\"INFO\"}\n").unwrap();

    let terminal_sentinel = "TERMINAL_SCROLLBACK_SENTINEL_55555";
    let clipboard_sentinel = "CLIPBOARD_SENTINEL_66666";

    let mut terminal = harbor_terminal::Terminal::new_headless(4, 48);
    terminal.put_bytes(format!("{terminal_sentinel}\r\n").as_bytes());
    let _clipboard_payload =
        harbor_terminal::ClipboardWrite::new(clipboard_sentinel.to_owned()).unwrap();

    let input = DiagnosticBundleInput {
        log_dir: Some(log_dir),
        output_parent: Some(output_dir),
        config_path: None,
        portable: false,
        config_diagnostics: Vec::new(),
        gpu: DiagnosticGpuSummary::default(),
        server: DiagnosticServerSummary::default(),
        windows_build: None,
        conpty_dir: None,
        tail_cap_bytes: DEFAULT_BUNDLE_TAIL_BYTES,
    };

    let bundle = export_diagnostic_bundle(&input).unwrap();
    for entry in fs::read_dir(&bundle).unwrap() {
        let path = entry.unwrap().path();
        let text = fs::read_to_string(&path).unwrap();
        assert!(!text.contains(terminal_sentinel));
        assert!(!text.contains(clipboard_sentinel));
    }
}
