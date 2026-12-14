use super::*;
use std::io::Write;

#[test]
fn rolling_log_writer_rotates_harbor_server_logs_within_bounds() {
    let temp = tempfile::tempdir().unwrap();
    let mut writer =
        RollingFileWriter::open(temp.path().to_path_buf(), "harbor-server.log", 64, 2).unwrap();

    for i in 0..12 {
        let line = format!("server-entry-{i:02}-payload-0123456789\n");
        writer.write_all(line.as_bytes()).unwrap();
    }
    writer.flush().unwrap();

    let active = temp.path().join("harbor-server.log");
    let rot1 = temp.path().join("harbor-server.log.1");
    let rot2 = temp.path().join("harbor-server.log.2");
    let rot3 = temp.path().join("harbor-server.log.3");

    assert!(active.exists());
    assert!(rot1.exists());
    assert!(rot2.exists());
    assert!(!rot3.exists());
}

#[test]
fn unwritable_log_directory_degrades_without_panicking() {
    let temp = tempfile::tempdir().unwrap();
    let blocker_file = temp.path().join("not_a_directory");
    fs::write(&blocker_file, b"occupied").unwrap();

    let (_guard, active_dir, init_error) = init_tracing_with_dir(Ok(blocker_file.join("logs")));
    assert!(active_dir.is_none());
    assert!(init_error.is_some());

    assert!(
        persist_crash_record_in_dir(
            &blocker_file.join("logs"),
            "panic",
            "failed",
            "details",
            DEFAULT_MAX_CRASH_FILES,
        )
        .is_none()
    );
}

#[test]
fn server_crash_record_retention_prunes_oldest_and_marks_redaction() {
    let temp = tempfile::tempdir().unwrap();
    let mut created = Vec::new();
    for i in 0..5 {
        let path =
            persist_crash_record_in_dir(temp.path(), "panic", &format!("fault #{i}"), "details", 3)
                .unwrap();
        created.push(path);
    }

    let retained: Vec<_> = fs::read_dir(temp.path())
        .unwrap()
        .filter_map(Result::ok)
        .collect();
    assert_eq!(retained.len(), 3);
    assert!(!created[0].exists());
    assert!(!created[1].exists());
    assert!(created[4].exists());

    let latest = fs::read_to_string(&created[4]).unwrap();
    assert!(latest.contains("Harbor Server Crash Report"));
    assert!(latest.contains("terminal screen/scrollback, clipboard contents, and environment variable values are excluded by default"));
}
