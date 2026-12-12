use std::fs;
use std::path::Path;
use std::process::Command;

fn assert_no_secret_in_tree(dir: &Path, forbidden: &[&str]) {
    let mut stack = vec![dir.to_path_buf()];
    let mut file_count = 0usize;
    while let Some(current) = stack.pop() {
        for entry in fs::read_dir(&current).unwrap() {
            let entry = entry.unwrap();
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else {
                file_count += 1;
                let bytes = fs::read(&path).unwrap();
                let text = String::from_utf8_lossy(&bytes);
                for secret in forbidden {
                    assert!(
                        !text.contains(secret),
                        "diagnostic bundle file {} leaked forbidden sentinel {secret:?}",
                        path.display()
                    );
                }
                assert_ne!(
                    path.file_name().and_then(|n| n.to_str()),
                    Some("config.toml"),
                    "raw config.toml must never be copied into diagnostic bundles"
                );
            }
        }
    }
    assert!(file_count > 0, "expected exported diagnostic files");
}

#[test]
fn headless_diagnostics_cli_enforces_strict_redaction_against_env_and_config_sentinels() {
    let temp = tempfile::tempdir().unwrap();
    let app_dir = temp.path().join("app");
    let output_root = temp.path().join("bundle-out");
    fs::create_dir_all(&app_dir).unwrap();
    fs::create_dir_all(&output_root).unwrap();

    // Copy the compiled harbor binary into an isolated portable directory so
    // harbor_config::load_with_path() reads our seeded config.toml rather than ~/.harbor/.
    let src_exe = Path::new(env!("CARGO_BIN_EXE_harbor"));
    let dst_exe = app_dir.join(src_exe.file_name().expect("harbor binary name"));
    fs::copy(src_exe, &dst_exe).unwrap();
    fs::write(app_dir.join("harbor.portable"), b"").unwrap();

    let env_secret = "HARBOR_ENV_SECRET_SENTINEL_98765";
    let config_comment_secret = "HARBOR_CONFIG_COMMENT_SECRET_54321";
    let config_env_secret = "HARBOR_CONFIG_ENV_SECRET_11223";

    fs::write(
        app_dir.join("config.toml"),
        format!(
            "# {config_comment_secret}\n\
             unknown_legacy_setting = true\n\
             [shell.environment]\n\
             SECRET_TOKEN = \"{config_env_secret}\"\n"
        ),
    )
    .unwrap();

    fs::write(
        app_dir.join("harbor.log"),
        "{\"level\":\"INFO\",\"fields\":{\"message\":\"safe log line\"}}\n",
    )
    .unwrap();
    fs::write(
        app_dir.join("crash-20261212-000000Z-0000.log"),
        "Harbor Crash Report\ncategory: startup\n",
    )
    .unwrap();

    let output = Command::new(&dst_exe)
        .args(["--diagnostics", "--output"])
        .arg(&output_root)
        .current_dir(&app_dir)
        .env("HARBOR_SECRET_TEST", env_secret)
        .env("HARBOR_SUPPRESS_FATAL_DIALOG", "1")
        .output()
        .expect("execute harbor --diagnostics");

    assert!(
        output.status.success(),
        "harbor --diagnostics failed: status={:?}, stderr={}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let bundle_path = Path::new(stdout.trim());
    assert!(
        bundle_path.is_dir(),
        "expected stdout to print created bundle directory, got: {stdout:?}"
    );
    assert!(bundle_path.starts_with(&output_root));

    let summary = fs::read_to_string(bundle_path.join("summary.json")).unwrap();
    assert!(summary.contains("\"harbor_version\":"));
    assert!(summary.contains("\"portable\": true"));
    assert!(summary.contains("\"redaction\":"));
    assert!(summary.contains("unknown_legacy_setting"));
    if cfg!(debug_assertions) {
        assert!(bundle_path.join("harbor.log").is_file());
        assert!(
            bundle_path
                .join("crash-20261212-000000Z-0000.log")
                .is_file()
        );
    }

    assert_no_secret_in_tree(
        bundle_path,
        &[env_secret, config_comment_secret, config_env_secret],
    );
}

#[test]
fn headless_diagnostics_cli_rejects_invalid_arguments_with_nonzero_exit() {
    let temp = tempfile::tempdir().unwrap();

    for bad_args in [
        vec!["--output", "C:\\temp"],
        vec!["--diagnostics", "--output"],
        vec!["--unknown-harbor-flag"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_harbor"))
            .args(&bad_args)
            .current_dir(temp.path())
            .env("HARBOR_SUPPRESS_FATAL_DIALOG", "1")
            .output()
            .expect("execute harbor with invalid args");
        assert!(
            !output.status.success(),
            "expected non-zero exit for invalid args {bad_args:?}"
        );
    }
}
