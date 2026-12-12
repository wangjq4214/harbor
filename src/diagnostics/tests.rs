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
