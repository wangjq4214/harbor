use super::*;

#[test]
fn installed_and_portable_modes_produce_distinct_pipe_names() {
    let temp =
        std::env::temp_dir().join(format!("harbor-ipc-endpoint-test-{}", std::process::id()));
    let installed_dir = temp.join("installed");
    let portable_dir = temp.join("portable");
    std::fs::create_dir_all(&installed_dir).unwrap();
    std::fs::create_dir_all(&portable_dir).unwrap();
    std::fs::write(portable_dir.join("harbor.portable"), b"").unwrap();

    let installed_exe = installed_dir.join("harbor.exe");
    let portable_exe = portable_dir.join("harbor.exe");

    let installed = resolve_pipe_name_for(Some(&installed_exe), "DOMAIN\\Alice");
    let portable = resolve_pipe_name_for(Some(&portable_exe), "DOMAIN\\Alice");

    assert_eq!(installed.mode, InstallMode::Installed);
    assert_eq!(portable.mode, InstallMode::Portable);
    assert_ne!(installed.pipe_name, portable.pipe_name);
    assert!(installed.pipe_name.starts_with(r"\\.\pipe\harbor-server-"));
    assert!(portable.pipe_name.starts_with(r"\\.\pipe\harbor-server-"));

    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn distinct_portable_directories_do_not_collide() {
    let temp =
        std::env::temp_dir().join(format!("harbor-ipc-portable-dirs-{}", std::process::id()));
    let dir_a = temp.join("copy-a");
    let dir_b = temp.join("copy-b");
    std::fs::create_dir_all(&dir_a).unwrap();
    std::fs::create_dir_all(&dir_b).unwrap();
    std::fs::write(dir_a.join("harbor.portable"), b"").unwrap();
    std::fs::write(dir_b.join("harbor.portable"), b"").unwrap();

    let ep_a = resolve_pipe_name_for(Some(&dir_a.join("harbor.exe")), "DOMAIN\\Alice");
    let ep_b = resolve_pipe_name_for(Some(&dir_b.join("harbor.exe")), "DOMAIN\\Alice");

    assert_eq!(ep_a.mode, InstallMode::Portable);
    assert_eq!(ep_b.mode, InstallMode::Portable);
    assert_ne!(ep_a.pipe_name, ep_b.pipe_name);

    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn distinct_users_produce_distinct_pipe_names() {
    let alice = resolve_pipe_name_for(None, "DOMAIN\\Alice");
    let bob = resolve_pipe_name_for(None, "DOMAIN\\Bob");

    assert_eq!(alice.mode, InstallMode::Installed);
    assert_eq!(bob.mode, InstallMode::Installed);
    assert_ne!(alice.pipe_name, bob.pipe_name);
}

#[test]
fn same_user_case_variation_resolves_deterministically() {
    let lower = resolve_pipe_name_for(None, "domain\\alice");
    let upper = resolve_pipe_name_for(None, "DOMAIN\\ALICE");
    assert_eq!(lower, upper);
}

#[test]
fn endpoint_precedence_enforces_pipe_over_instance_over_portable_over_dev_over_installed() {
    let temp =
        std::env::temp_dir().join(format!("harbor-ipc-precedence-test-{}", std::process::id()));
    let normal_dir = temp.join("normal");
    let other_dir = temp.join("other-worktree");
    let portable_dir = temp.join("portable");
    std::fs::create_dir_all(&normal_dir).unwrap();
    std::fs::create_dir_all(&other_dir).unwrap();
    std::fs::create_dir_all(&portable_dir).unwrap();
    std::fs::write(portable_dir.join("harbor.portable"), b"").unwrap();

    let normal_exe = normal_dir.join("harbor.exe");
    let other_exe = other_dir.join("harbor.exe");
    let portable_exe = portable_dir.join("harbor.exe");

    // 5. Release non-portable default -> Installed
    let installed = resolve_endpoint_for(Some(&normal_exe), "DOMAIN\\Alice", false, None, None);
    assert_eq!(installed.mode, InstallMode::Installed);
    assert_eq!(installed.instance_key, None);
    assert_eq!(installed.instance_name, None);
    assert!(!installed.pipe_overridden);
    assert_eq!(installed.tray_tooltip(), "Harbor");

    // 4. Debug non-portable -> Dev, scoped by executable dir and distinct from Installed / other worktree
    let dev_a = resolve_endpoint_for(Some(&normal_exe), "DOMAIN\\Alice", true, None, None);
    let dev_b = resolve_endpoint_for(Some(&other_exe), "DOMAIN\\Alice", true, None, None);
    assert_eq!(dev_a.mode, InstallMode::Dev);
    assert!(
        dev_a
            .instance_key
            .as_deref()
            .is_some_and(|k| k.starts_with("dev-"))
    );
    assert_ne!(dev_a.pipe_name, installed.pipe_name);
    assert_ne!(dev_a.pipe_name, dev_b.pipe_name);
    assert_ne!(dev_a.instance_key, dev_b.instance_key);
    assert_eq!(dev_a.tray_tooltip(), "Harbor (Dev)");

    // 3. Portable outranks Debug auto-isolation
    let portable_debug =
        resolve_endpoint_for(Some(&portable_exe), "DOMAIN\\Alice", true, None, None);
    assert_eq!(portable_debug.mode, InstallMode::Portable);
    assert!(portable_debug.is_portable());
    assert_eq!(portable_debug.instance_key, None);
    assert_eq!(portable_debug.tray_tooltip(), "Harbor (Portable)");

    // 2. Named instance outranks Portable and Debug
    let named_a = resolve_endpoint_for(
        Some(&portable_exe),
        "DOMAIN\\Alice",
        true,
        Some("Dev-Debug-123"),
        None,
    );
    let named_a_lower = resolve_endpoint_for(
        Some(&normal_exe),
        "DOMAIN\\Alice",
        false,
        Some("  dev-debug-123  "),
        None,
    );
    let named_b = resolve_endpoint_for(
        Some(&normal_exe),
        "DOMAIN\\Alice",
        false,
        Some("dev-release-456"),
        None,
    );
    assert_eq!(named_a.mode, InstallMode::NamedInstance);
    assert_eq!(named_a.pipe_name, named_a_lower.pipe_name);
    assert_eq!(named_a.instance_key, named_a_lower.instance_key);
    assert_ne!(named_a.pipe_name, named_b.pipe_name);
    assert_eq!(named_a.instance_name.as_deref(), Some("Dev-Debug-123"));
    assert_eq!(named_a.tray_tooltip(), "Harbor (Dev-Debug-123)");

    // 1. Raw pipe override wins pipe_name and isolates Installed/Dev tab-groups state consistently
    let raw_on_installed = resolve_endpoint_for(
        Some(&normal_exe),
        "DOMAIN\\Alice",
        false,
        None,
        Some("custom-test-pipe"),
    );
    assert_eq!(raw_on_installed.pipe_name, r"\\.\pipe\custom-test-pipe");
    assert!(raw_on_installed.pipe_overridden);
    assert_eq!(raw_on_installed.mode, InstallMode::Installed);
    assert!(
        raw_on_installed
            .instance_key
            .as_deref()
            .is_some_and(|k| k.starts_with("pipe-"))
    );
    assert_eq!(raw_on_installed.tray_tooltip(), "Harbor (Dev)");

    let raw_on_dev = resolve_endpoint_for(
        Some(&normal_exe),
        "DOMAIN\\Alice",
        true,
        None,
        Some("custom-test-pipe"),
    );
    let raw_on_dev_other = resolve_endpoint_for(
        Some(&normal_exe),
        "DOMAIN\\Alice",
        true,
        None,
        Some("other-test-pipe"),
    );
    assert_eq!(raw_on_dev.mode, InstallMode::Dev);
    assert!(raw_on_dev.pipe_overridden);
    assert!(
        raw_on_dev
            .instance_key
            .as_deref()
            .is_some_and(|k| k.starts_with("pipe-"))
    );
    assert_eq!(raw_on_dev.instance_key, raw_on_installed.instance_key);
    assert_ne!(raw_on_dev.instance_key, raw_on_dev_other.instance_key);

    let raw_on_named = resolve_endpoint_for(
        Some(&portable_exe),
        "DOMAIN\\Alice",
        true,
        Some("my-inst"),
        Some(r"\\.\pipe\explicit"),
    );
    assert_eq!(raw_on_named.pipe_name, r"\\.\pipe\explicit");
    assert!(raw_on_named.pipe_overridden);
    assert_eq!(raw_on_named.mode, InstallMode::NamedInstance);

    let raw_on_portable = resolve_endpoint_for(
        Some(&portable_exe),
        "DOMAIN\\Alice",
        true,
        None,
        Some("portable-test-pipe"),
    );
    assert_eq!(raw_on_portable.pipe_name, r"\\.\pipe\portable-test-pipe");
    assert!(raw_on_portable.is_portable());
    assert_eq!(raw_on_portable.instance_key, None);

    // Blank overrides are ignored.
    let blank = resolve_endpoint_for(
        Some(&normal_exe),
        "DOMAIN\\Alice",
        false,
        Some("  "),
        Some(""),
    );
    assert_eq!(blank, installed);

    let _ = std::fs::remove_dir_all(&temp);
}

#[test]
fn apply_to_command_propagates_instance_and_pipe() {
    let mut cmd = std::process::Command::new("harbor-sibling.exe");
    let ep = PipeEndpoint {
        pipe_name: r"\\.\pipe\custom-pipe".to_owned(),
        mode: InstallMode::NamedInstance,
        instance_key: Some("named-123".to_owned()),
        instance_name: Some("dev-debug-abc".to_owned()),
        pipe_overridden: true,
    };
    ep.apply_to_command(&mut cmd);
    let args: Vec<_> = cmd
        .get_args()
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    assert_eq!(
        args,
        vec![
            "--pipe",
            r"\\.\pipe\custom-pipe",
            "--instance",
            "dev-debug-abc"
        ]
    );
    let envs: Vec<_> = cmd
        .get_envs()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.map(|val| val.to_string_lossy().into_owned()),
            )
        })
        .collect();
    assert!(envs.contains(&(
        PIPE_ENV_VAR.to_owned(),
        Some(r"\\.\pipe\custom-pipe".to_owned())
    )));
    assert!(envs.contains(&(
        INSTANCE_ENV_VAR.to_owned(),
        Some("dev-debug-abc".to_owned())
    )));
}
