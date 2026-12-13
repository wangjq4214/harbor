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
