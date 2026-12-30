#[path = "tests/pty.rs"]
mod pty;

use std::{
    thread,
    time::{Duration, Instant},
};

use super::*;
use std::io;

use ::windows::Win32::System::Pipes::PeekNamedPipe;
#[test]
fn named_executable_failure_never_attempts_a_substitute() {
    let command = ShellCommand {
        executable_policy: crate::ExecutablePolicy::Strict,
        ..ShellCommand::new(Some("missing-named.exe".into()), vec!["arg".into()])
    };
    let mut attempts = Vec::new();
    let error =
        create_shell_process_with::<()>(&command, Some("cmd.exe".into()), |program, args| {
            attempts.push((program.to_owned(), args.to_vec()));
            anyhow::bail!("synthetic creation failure")
        })
        .unwrap_err();
    assert_eq!(
        attempts,
        [(OsString::from("missing-named.exe"), vec!["arg".to_owned()])]
    );
    assert!(format!("{error:#}").contains("no fallback"));
}
#[test]
fn cancelled_read_maps_to_interrupted_io_error() {
    let error =
        ::windows::core::Error::from_hresult(HRESULT::from_win32(ERROR_OPERATION_ABORTED.0));

    assert_eq!(
        reader_io_error(anyhow::Error::new(error)).kind(),
        io::ErrorKind::Interrupted
    );
}

#[test]
fn pipe_accepts_32kib_burst_without_reader_blocking() {
    let (read, write) = OwnedHandle::pipe().expect("pipe creation must succeed");
    let (done_tx, done_rx) = mpsc::channel();
    let payload = vec![b'a'; 32 * 1024];

    let writer = thread::spawn(move || {
        let mut total = 0;
        while total < payload.len() {
            total += write.write(&payload[total..])?;
        }
        let _ = done_tx.send(total);
        anyhow::Ok(())
    });

    let written = done_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("64 KiB pipe must absorb 32 KiB without a reader");
    assert_eq!(written, 32 * 1024);
    writer.join().unwrap().unwrap();
    drop(read);
}

#[test]
fn cancel_thread_io_unblocks_writer_blocked_on_full_pipe() {
    let (_read, write) = OwnedHandle::pipe().expect("pipe creation must succeed");
    let (blocking_tx, blocking_rx) = mpsc::channel();
    let (result_tx, result_rx) = mpsc::channel();

    let writer = thread::spawn(move || {
        let chunk = [b'x'; 8192];
        let mut notified = false;
        loop {
            if !notified {
                // Signal once we are about to hammer WriteFile until the 64 KiB pipe fills.
                notified = true;
                let _ = blocking_tx.send(());
            }
            if let Err(err) = write.write(&chunk) {
                let kind = reader_io_error(err).kind();
                let _ = result_tx.send(kind);
                break;
            }
        }
    });

    blocking_rx.recv_timeout(Duration::from_secs(2)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let cancelled_kind = loop {
        let _ = Pty::cancel_thread_io(writer.as_raw_handle(), "writer");
        match result_rx.recv_timeout(Duration::from_millis(10)) {
            Ok(kind) => break kind,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                assert!(
                    Instant::now() < deadline,
                    "CancelSynchronousIo did not unblock blocked pipe writer"
                );
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                panic!("writer exited without reporting WriteFile error");
            }
        }
    };
    assert_eq!(cancelled_kind, io::ErrorKind::Interrupted);
    writer.join().unwrap();
}

#[test]
fn default_shells_are_tried_in_priority_order_and_report_the_started_shell() {
    let programs = [
        "pwsh.exe",
        "powershell.exe",
        r"C:\Windows\System32\cmd.exe",
        "cmd.exe",
    ];
    let titles = ["pwsh", "powershell", "cmd", "cmd"];
    for selected in 0..programs.len() {
        let mut attempted = Vec::new();
        let (process, title) = create_shell_process_with(
            &ShellCommand::default(),
            Some(OsString::from(programs[2])),
            |program, args| {
                assert!(args.is_empty());
                attempted.push(program.to_string_lossy().into_owned());
                if attempted.len() == selected + 1 {
                    Ok(42)
                } else {
                    anyhow::bail!("unavailable")
                }
            },
        )
        .unwrap();
        assert_eq!(attempted, programs[..=selected]);
        assert_eq!(process, 42);
        assert_eq!(title, titles[selected]);
    }
}

#[test]
fn missing_or_blank_comspec_still_falls_back_to_cmd() {
    for comspec in [None, Some(OsString::new()), Some(OsString::from("   "))] {
        let mut attempted = Vec::new();
        let (_, title) =
            create_shell_process_with(&ShellCommand::default(), comspec, |program, _| {
                attempted.push(program.to_string_lossy().into_owned());
                if program == OsStr::new("cmd.exe") {
                    Ok(())
                } else {
                    anyhow::bail!("unavailable")
                }
            })
            .unwrap();
        assert_eq!(attempted, ["pwsh.exe", "powershell.exe", "cmd.exe"]);
        assert_eq!(title, "cmd");
    }
}

#[test]
fn configured_shell_takes_precedence_and_preserves_args() {
    for executable_policy in [
        crate::ExecutablePolicy::LegacyFallback,
        crate::ExecutablePolicy::Strict,
    ] {
        let command = ShellCommand {
            executable_policy,
            ..ShellCommand::new(
                Some(r"C:\Tools\nu.exe".to_owned()),
                ["", "a b", "q'\"\\", "世界", "--resume"]
                    .map(str::to_owned)
                    .to_vec(),
            )
        };
        let mut attempts = 0;
        let ((process, program, args), title) =
            create_shell_process_with(&command, None, |program, args| {
                attempts += 1;
                Ok((42, program.to_owned(), args.to_vec()))
            })
            .unwrap();
        assert_eq!(attempts, 1);
        assert_eq!(process, 42);
        assert_eq!(program, OsStr::new(r"C:\Tools\nu.exe"));
        assert_eq!(args, command.args);
        assert_eq!(title, "nu");
    }
}

#[test]
fn failed_configured_shell_uses_default_order_without_configured_args() {
    let command = ShellCommand::new(Some("missing.exe".to_owned()), vec!["--custom".to_owned()]);
    let mut attempted = Vec::new();
    let ((process, program, args), title) =
        create_shell_process_with(&command, None, |program, args| {
            attempted.push(program.to_string_lossy().into_owned());
            if program == OsStr::new("missing.exe") {
                assert_eq!(args, command.args);
            } else {
                assert!(args.is_empty());
            }
            if program == OsStr::new("powershell.exe") {
                Ok((42, program.to_owned(), args.to_vec()))
            } else {
                anyhow::bail!("unavailable")
            }
        })
        .unwrap();
    assert_eq!(attempted, ["missing.exe", "pwsh.exe", "powershell.exe"]);
    assert_eq!(title, "powershell");
    assert_eq!(process, 42);
    assert_eq!(program, OsStr::new("powershell.exe"));
    assert!(args.is_empty());
}

#[test]
fn args_only_configuration_applies_to_default_shells() {
    for program in [None, Some("   ".to_owned())] {
        let command = ShellCommand::new(program, vec!["-NoLogo".to_owned()]);
        let (_, title) = create_shell_process_with(&command, None, |program, args| {
            assert_eq!(args, command.args);
            if program == OsStr::new("powershell.exe") {
                Ok(())
            } else {
                anyhow::bail!("unavailable")
            }
        })
        .unwrap();
        assert_eq!(title, "powershell");
    }
}

#[test]
fn all_shell_failures_are_reported() {
    let command = ShellCommand::new(Some("missing.exe".to_owned()), Vec::new());
    let error =
        create_shell_process_with::<()>(&command, None, |_, _| anyhow::bail!("unavailable"))
            .unwrap_err();
    let message = format!("{error:#}");
    for program in ["missing.exe", "pwsh.exe", "powershell.exe", "cmd.exe"] {
        assert!(
            message.contains(&format!("{program}: unavailable")),
            "{message}"
        );
    }
}

#[test]
fn configured_program_and_args_form_a_quoted_windows_command_line() {
    let command = ShellCommand::new(
        Some(r"C:\Program Files\PowerShell\pwsh.exe".to_owned()),
        vec![
            "-NoLogo".to_owned(),
            "a b".to_owned(),
            r#"say \"hi\""#.to_owned(),
        ],
    );

    let encoded = shell_command_line(
        OsStr::new(command.program.as_deref().unwrap()),
        &command.args,
    );
    let line = String::from_utf16(&encoded[..encoded.len() - 1]).unwrap();

    assert_eq!(
        line,
        "\"C:\\Program Files\\PowerShell\\pwsh.exe\" -NoLogo \"a b\" \"say \\\\\\\"hi\\\\\\\"\""
    );
}
#[test]
fn shell_display_name_uses_basename_without_exe_suffix() {
    assert_eq!(
        shell_display_name(OsStr::new(r"C:\Program Files\PowerShell\pwsh.exe")),
        "pwsh"
    );
    assert_eq!(shell_display_name(OsStr::new("CMD.EXE")), "CMD");
    assert_eq!(shell_display_name(OsStr::new("nu")), "nu");
}

#[test]
fn simple_wsl_options_stay_bare_but_empty_and_spaced_arguments_are_quoted() {
    let encoded = shell_command_line(
        OsStr::new("wsl.exe"),
        &[
            "-d",
            "Ubuntu",
            "--exec",
            "printf",
            "",
            "a b",
            "\t",
            r"C:\path\",
        ]
        .map(str::to_owned),
    );
    assert_eq!(
        String::from_utf16(&encoded[..encoded.len() - 1]).unwrap(),
        "wsl.exe -d Ubuntu --exec printf \"\" \"a b\" \"\t\" C:\\path\\"
    );
}

#[test]
fn trailing_backslashes_are_doubled_before_closing_quote() {
    let mut encoded = Vec::new();
    append_windows_argument(
        &mut encoded,
        &r"C:\a path\".encode_utf16().collect::<Vec<_>>(),
    );
    assert_eq!(String::from_utf16(&encoded).unwrap(), "\"C:\\a path\\\\\"");
}

#[test]
fn environment_block_overlays_ordinal_names_preserves_empty_hidden_and_literal_values() {
    let inherited = [
        ("Path", "inherited"),
        ("Ä", "old"),
        ("TERM", "old-term"),
        ("=C:", r"C:\drive"),
        ("UNCHANGED", "inherited"),
    ]
    .map(|(k, v)| (OsString::from(k), OsString::from(v)));
    let overrides = [
        ("PATH", ""),
        ("ä", "$VAR %VAR% $(echo synthetic)"),
        ("term", "xterm-256color"),
    ]
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .into();
    let block = build_environment_block_from(inherited, &overrides, None, None).unwrap();
    assert!(block.ends_with(&[0, 0]));
    let entries: Vec<_> = block
        .split(|&c| c == 0)
        .filter(|e| !e.is_empty())
        .map(|e| String::from_utf16(e).unwrap())
        .collect();
    let term_program_version = format!("TERM_PROGRAM_VERSION={}", env!("CARGO_PKG_VERSION"));
    assert_eq!(
        entries,
        [
            r"=C:=C:\drive",
            "PATH=",
            "TERM=xterm-256color",
            "TERM_PROGRAM=Harbor",
            term_program_version.as_str(),
            "UNCHANGED=inherited",
            "ä=$VAR %VAR% $(echo synthetic)",
        ]
    );
    for invalid in [
        [("PATH", "SYNTHETIC_SECRET"), ("Path", "other")].as_slice(),
        [("Ä", "SYNTHETIC_SECRET"), ("ä", "other")].as_slice(),
        [("term", "SYNTHETIC_SECRET")].as_slice(),
        [("osc7577_token", "SYNTHETIC_SECRET")].as_slice(),
        [("", "SYNTHETIC_SECRET")].as_slice(),
        [("A=B", "SYNTHETIC_SECRET")].as_slice(),
        [("A", "SYNTHETIC_SECRET\0")].as_slice(),
    ] {
        let overrides = invalid
            .iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let error = build_environment_block_from([], &overrides, None, None).unwrap_err();
        assert!(!format!("{error:#} {error:?}").contains("SYNTHETIC_SECRET"));
    }
}

#[test]
fn environment_block_strips_inherited_osc7577_token_and_injects_fresh_token() {
    let inherited = [
        ("osc7577_token", "stale-inherited-token-0000"),
        ("OTHER", "kept"),
    ]
    .map(|(k, v)| (OsString::from(k), OsString::from(v)));
    let overrides = std::collections::BTreeMap::new();

    let omitted = build_environment_block_from(inherited.clone(), &overrides, None, None).unwrap();
    let omitted_entries: Vec<_> = omitted
        .split(|&c| c == 0)
        .filter(|e| !e.is_empty())
        .map(|e| String::from_utf16(e).unwrap())
        .collect();
    let term_program_version = format!("TERM_PROGRAM_VERSION={}", env!("CARGO_PKG_VERSION"));
    assert_eq!(
        omitted_entries,
        [
            "OTHER=kept",
            "TERM=xterm-256color",
            "TERM_PROGRAM=Harbor",
            term_program_version.as_str(),
        ]
    );

    let fresh = crate::Osc7577Token::generate().unwrap();
    let injected = build_environment_block_from(inherited, &overrides, Some(&fresh), None).unwrap();
    let injected_entries: Vec<_> = injected
        .split(|&c| c == 0)
        .filter(|e| !e.is_empty())
        .map(|e| String::from_utf16(e).unwrap())
        .collect();
    assert_eq!(
        injected_entries,
        [
            format!("OSC7577_TOKEN={}", fresh.as_str()),
            "OTHER=kept".to_owned(),
            "TERM=xterm-256color".to_owned(),
            "TERM_PROGRAM=Harbor".to_owned(),
            term_program_version,
        ]
    );
}

#[test]
fn term_program_overrides_inherited_terminal_and_allows_user_override() {
    let inherited = [
        ("TERM_PROGRAM", "vscode"),
        ("TERM_PROGRAM_VERSION", "1.99.0"),
    ]
    .map(|(k, v)| (OsString::from(k), OsString::from(v)));
    let block =
        build_environment_block_from(inherited.clone(), &Default::default(), None, None).unwrap();
    let entries: Vec<_> = block
        .split(|&c| c == 0)
        .filter(|e| !e.is_empty())
        .map(|e| String::from_utf16(e).unwrap())
        .collect();
    assert_eq!(
        entries,
        [
            "TERM=xterm-256color",
            "TERM_PROGRAM=Harbor",
            &format!("TERM_PROGRAM_VERSION={}", env!("CARGO_PKG_VERSION")),
        ]
    );

    let custom = [
        ("term_program", "Custom"),
        ("TERM_PROGRAM_VERSION", "9.9.9"),
    ]
    .map(|(k, v)| (k.to_owned(), v.to_owned()))
    .into();
    let block = build_environment_block_from(inherited, &custom, None, None).unwrap();
    let entries: Vec<_> = block
        .split(|&c| c == 0)
        .filter(|e| !e.is_empty())
        .map(|e| String::from_utf16(e).unwrap())
        .collect();
    assert_eq!(
        entries,
        [
            "TERM=xterm-256color",
            "term_program=Custom",
            "TERM_PROGRAM_VERSION=9.9.9",
        ]
    );
}

#[test]
fn environment_block_strips_inherited_harbor_pane_id_and_injects_assigned_id() {
    let inherited = [("harbor_pane_id", "999"), ("OTHER", "kept")]
        .map(|(k, v)| (OsString::from(k), OsString::from(v)));
    let configured = [("HARBOR_PANE_ID", "777")]
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .into();
    let term_program_version = format!("TERM_PROGRAM_VERSION={}", env!("CARGO_PKG_VERSION"));

    let stripped =
        build_environment_block_from(inherited.clone(), &Default::default(), None, None).unwrap();
    let stripped_entries: Vec<_> = stripped
        .split(|&c| c == 0)
        .filter(|e| !e.is_empty())
        .map(|e| String::from_utf16(e).unwrap())
        .collect();
    assert_eq!(
        stripped_entries,
        [
            "OTHER=kept",
            "TERM=xterm-256color",
            "TERM_PROGRAM=Harbor",
            term_program_version.as_str(),
        ]
    );

    let assigned = build_environment_block_from(inherited, &configured, None, Some(42)).unwrap();
    let assigned_entries: Vec<_> = assigned
        .split(|&c| c == 0)
        .filter(|e| !e.is_empty())
        .map(|e| String::from_utf16(e).unwrap())
        .collect();
    assert_eq!(
        assigned_entries,
        [
            "HARBOR_PANE_ID=42",
            "OTHER=kept",
            "TERM=xterm-256color",
            "TERM_PROGRAM=Harbor",
            term_program_version.as_str(),
        ]
    );
}

#[test]
fn windows_process_inspection_helpers_work_on_current_process() {
    let pid = std::process::id();
    let (handle, has_vm_read) = open_process_for_inspection(pid).expect("open self");
    let start_time = process_start_time_100ns(handle.handle()).expect("self start time");
    assert!(start_time > 0);
    assert!(is_process_alive_with_start_time(pid, start_time));
    assert!(!is_process_alive_with_start_time(
        pid,
        start_time.wrapping_add(1)
    ));
    assert!(!is_process_alive_with_start_time(0, start_time));

    if has_vm_read && cfg!(target_pointer_width = "64") {
        let info = query_process_basic_info(handle.handle()).expect("self basic info");
        let cwd = read_process_cwd(handle.handle(), info.peb_base_address).expect("self cwd");
        assert_eq!(cwd, std::env::current_dir().unwrap());
    }

    let sid = current_user_sid_string().expect("current user sid");
    assert!(sid.starts_with("S-1-"), "unexpected SID: {sid}");
    let _ = is_current_process_elevated();
}

#[test]
fn verified_descendant_walk_handles_hops_pid_reuse_cycles_and_depth_limit() {
    use std::collections::HashMap;

    let probe_from = |map: HashMap<u32, (bool, u64, Option<u32>)>| {
        move |pid: u32| {
            map.get(&pid)
                .map(|&(in_job, start_time_100ns, parent_pid)| AncestorProbe {
                    in_job,
                    start_time_100ns,
                    parent_pid,
                })
        }
    };

    // Direct parent in job.
    let direct = HashMap::from([(10, (true, 100, Some(1)))]);
    assert!(is_verified_descendant_of_job_with(
        20,
        Some(10),
        200,
        probe_from(direct)
    ));

    // Multi-hop grandparent in job.
    let multi = HashMap::from([(20, (false, 200, Some(10))), (10, (true, 100, Some(1)))]);
    assert!(is_verified_descendant_of_job_with(
        30,
        Some(20),
        300,
        probe_from(multi)
    ));

    // Unrelated root / missing parent.
    let unrelated = HashMap::from([(20, (false, 200, Some(10)))]);
    assert!(!is_verified_descendant_of_job_with(
        30,
        Some(20),
        300,
        probe_from(unrelated)
    ));
    assert!(!is_verified_descendant_of_job_with(
        30,
        None,
        300,
        probe_from(HashMap::new())
    ));

    // PID reuse: ancestor started after its claimed child.
    let reused = HashMap::from([(10, (true, 250, Some(1)))]);
    assert!(!is_verified_descendant_of_job_with(
        20,
        Some(10),
        200,
        probe_from(reused)
    ));
    let reused_mid = HashMap::from([(20, (false, 200, Some(10))), (10, (true, 201, Some(1)))]);
    assert!(!is_verified_descendant_of_job_with(
        30,
        Some(20),
        300,
        probe_from(reused_mid)
    ));

    // Cycles (A -> A and A -> B -> A).
    assert!(!is_verified_descendant_of_job_with(
        10,
        Some(10),
        200,
        probe_from(HashMap::from([(10, (true, 100, Some(10)))]))
    ));
    let cycle = HashMap::from([(20, (false, 200, Some(30))), (30, (false, 190, Some(20)))]);
    assert!(!is_verified_descendant_of_job_with(
        40,
        Some(20),
        300,
        probe_from(cycle)
    ));

    // Exceeding MAX_JOB_ANCESTOR_HOPS stops before reaching the ancestor in job.
    let mut deep = HashMap::new();
    for i in 1..=MAX_JOB_ANCESTOR_HOPS as u32 {
        deep.insert(i + 1, (false, 1000 - u64::from(i), Some(i)));
    }
    deep.insert(1, (true, 500, None));
    assert!(!is_verified_descendant_of_job_with(
        MAX_JOB_ANCESTOR_HOPS as u32 + 2,
        Some(MAX_JOB_ANCESTOR_HOPS as u32 + 1),
        2000,
        probe_from(deep)
    ));
}

#[test]
fn inspect_job_process_rejects_unrelated_pid_and_accepts_job_member() {
    use std::os::windows::io::AsRawHandle;

    let job = unsafe { CreateJobObjectW(None, PCWSTR::null()) }.expect("create job");
    let job = OwnedHandle::new(job);
    let mut limit_info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
    limit_info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    unsafe {
        SetInformationJobObject(
            job.handle(),
            JobObjectExtendedLimitInformation,
            &limit_info as *const _ as *const _,
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )
    }
    .expect("configure job");

    let mut child = std::process::Command::new("cmd.exe")
        .args(["/C", "ping -n 10 127.0.0.1 >nul"])
        .spawn()
        .expect("spawn child");
    let assigned = unsafe { AssignProcessToJobObject(job.handle(), HANDLE(child.as_raw_handle())) };
    if let Err(err) = assigned {
        let _ = child.kill();
        let _ = child.wait();
        panic!("AssignProcessToJobObject failed: {err:?}");
    }

    let snapshot = inspect_job_process_in(job.handle(), child.id());
    let parent_snapshot = inspect_job_process_in(job.handle(), std::process::id());
    let zero_snapshot = inspect_job_process_in(job.handle(), 0);
    let live_names = live_job_process_names_in(job.handle(), child.id());

    let _ = child.kill();
    let _ = child.wait();

    assert!(snapshot.is_some(), "direct job member must be accepted");
    assert!(
        live_names
            .iter()
            .any(|name| name.eq_ignore_ascii_case("cmd.exe")),
        "expected cmd.exe in live job process names, got {live_names:?}"
    );
    assert!(
        parent_snapshot.is_none(),
        "parent outside job must not be accepted as a descendant"
    );
    assert!(zero_snapshot.is_none(), "PID 0 must be rejected");
}

#[test]
fn collect_verified_descendant_names_handles_breakaway_reuse_and_cycles() {
    let seeds = vec![(100, 1000, "pwsh.exe".to_owned())];
    let snapshot = vec![
        // Multi-hop MSIX breakaway chain: pwsh (100) -> wsl (200) -> wsl (300)
        (200, 100, "wsl.exe".to_owned()),
        (300, 200, "wsl.exe".to_owned()),
        // Unrelated sibling outside the tree
        (999, 50, "ssh.exe".to_owned()),
        // PID reuse attempt: claimed child started before parent
        (400, 100, "bash.exe".to_owned()),
        // Cycle back to root
        (100, 300, "pwsh.exe".to_owned()),
    ];
    let starts = std::collections::HashMap::from([
        (200, 2000),
        (300, 3000),
        (400, 500),
        (999, 9000),
        (100, 1000),
    ]);
    let names =
        collect_verified_descendant_names(&seeds, &snapshot, |pid| starts.get(&pid).copied());
    assert_eq!(names, vec!["wsl.exe", "wsl.exe", "pwsh.exe"]);
}

#[test]
fn live_job_process_names_finds_unassigned_descendant_chain() {
    let job = unsafe { CreateJobObjectW(None, PCWSTR::null()) }.expect("create job");
    let job = OwnedHandle::new(job);
    let mut child = std::process::Command::new("cmd.exe")
        .args(["/C", "ping -n 10 127.0.0.1 >nul"])
        .spawn()
        .expect("spawn cmd");
    // Deliberately pass empty job + root_pid to simulate MSIX breakaway.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
    let mut names = Vec::new();
    while std::time::Instant::now() < deadline {
        names = live_job_process_names_in(job.handle(), child.id());
        if names.iter().any(|n| n.eq_ignore_ascii_case("ping.exe")) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let snap_children: Vec<_> = snapshot_process_tree()
        .into_iter()
        .filter(|(_, ppid, _)| *ppid == child.id())
        .collect();
    let _ = child.kill();
    let _ = child.wait();

    let ping_idx = names
        .iter()
        .position(|n| n.eq_ignore_ascii_case("ping.exe"))
        .unwrap_or_else(|| {
            panic!("expected PING.EXE in {names:?}; snap_children={snap_children:?}")
        });
    let cmd_idx = names
        .iter()
        .position(|n| n.eq_ignore_ascii_case("cmd.exe"))
        .unwrap_or_else(|| panic!("expected cmd.exe in {names:?}"));
    assert!(
        ping_idx < cmd_idx,
        "newest descendant should appear before root: {names:?}"
    );
}

#[test]
fn format_windows_sid_decodes_well_known_sids() {
    // S-1-5-18 (Local System)
    let system_sid = [1, 1, 0, 0, 0, 0, 0, 5, 18, 0, 0, 0];
    assert_eq!(format_windows_sid(&system_sid).unwrap(), "S-1-5-18");
    // Truncated SID rejected
    assert!(format_windows_sid(&[1, 1, 0, 0]).is_err());
}
fn contains_shell_prompt(output: &[u8]) -> bool {
    let text = String::from_utf8_lossy(output);
    text.contains("Microsoft Windows") || text.contains('>')
}

fn output_bytes_available(reader: &PtyReader) -> u32 {
    let mut bytes_available = 0_u32;
    unsafe {
        PeekNamedPipe(
            reader.output_read.handle(),
            None,
            0,
            None,
            Some(&mut bytes_available as *mut u32),
            None,
        )
    }
    .unwrap();
    bytes_available
}

#[test]
fn rejects_empty_size() {
    let error = match Pty::spawn_shell(PtySize { rows: 0, cols: 80 }, &ShellCommand::default()) {
        Ok(_) => panic!("zero-row pty size unexpectedly spawned a shell"),
        Err(error) => error,
    };
    assert!(
        format!("{error:#}").contains("pty size must be positive"),
        "{error:#}"
    );
}

#[test]
fn overlapped_read_pipe_name_is_nul_terminated_and_creates_pipe() {
    let name = OwnedHandle::overlapped_read_pipe_name(42, 7);
    assert_eq!(name.last(), Some(&0));
    let body = &name[..name.len() - 1];
    assert!(!body.contains(&0), "unexpected interior NUL in {name:?}");
    assert_eq!(
        String::from_utf16(body).unwrap(),
        r"\\.\pipe\harbor-conpty-out-42-7"
    );
    let (_read, _write) = OwnedHandle::overlapped_read_pipe().unwrap();
}
