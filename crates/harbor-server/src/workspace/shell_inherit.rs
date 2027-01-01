//! Helpers for profile-aware split-pane inheritance, WSL `--cd`, and MSYS/Git Bash paths.

use harbor_config::{ProfileId, ProjectEnvironment, SessionProfile};
use harbor_pty::{ExecutablePolicy, ShellCommand};
use harbor_terminal::events::WorkingDirectoryMetadata;

/// Builds the base split command and propagated `profile_id` according to ADR 0136:
///
/// - `OSC 7577` resumed sessions fall back to the latest accepted `[shell]`.
/// - Project Recipe profiles never clone one-shot `-Command` / `-lc` agent args; they
///   spawn clean interactive shells (`LocalPwsh` -> `pwsh.exe -NoLogo`, `Wsl` ->
///   `wsl.exe --distribution <distro>`, `Ssh` -> default `[shell]`).
/// - Named Session Profiles resolve from the current accepted profile, preserving
///   `ExecutablePolicy::Strict` and propagating `profile_id`.
/// - Ordinary `[shell]` tabs (and removed profiles) follow the latest accepted `[shell]`.
///
/// Callers must recompute `inject_osc7577_token` for the returned program.
pub(super) fn base_split_command(
    profile_id: Option<&ProfileId>,
    source_profile: Option<&SessionProfile>,
    is_resumed_session: bool,
    default_cmd: ShellCommand,
) -> (ShellCommand, Option<ProfileId>) {
    if is_resumed_session {
        return (default_cmd, None);
    }
    let (Some(id), Some(profile)) = (profile_id, source_profile) else {
        return (default_cmd, None);
    };
    if let Some(recipe) = &profile.project {
        return match &recipe.environment {
            ProjectEnvironment::LocalPwsh => (
                ShellCommand {
                    executable_policy: ExecutablePolicy::Strict,
                    program: Some("pwsh.exe".to_owned()),
                    args: vec!["-NoLogo".to_owned()],
                    environment: profile.launch.environment.clone(),
                    directory: default_cmd.directory,
                    inject_osc7577_token: false,
                    pane_id: None,
                    shell_integration_dir: None,
                },
                None,
            ),
            ProjectEnvironment::Wsl { distribution } => (
                ShellCommand {
                    executable_policy: ExecutablePolicy::Strict,
                    program: Some(recipe.environment.program().to_owned()),
                    args: vec!["--distribution".to_owned(), distribution.clone()],
                    environment: profile.launch.environment.clone(),
                    directory: default_cmd.directory,
                    inject_osc7577_token: false,
                    pane_id: None,
                    shell_integration_dir: None,
                },
                None,
            ),
            ProjectEnvironment::Ssh { .. } => (default_cmd, None),
        };
    }
    (
        ShellCommand {
            executable_policy: ExecutablePolicy::Strict,
            program: profile.launch.program.clone(),
            args: profile.launch.args.clone(),
            environment: profile.launch.environment.clone(),
            directory: default_cmd.directory,
            inject_osc7577_token: false,
            pane_id: None,
            shell_integration_dir: None,
        },
        Some(id.clone()),
    )
}

fn program_basename(program: &str) -> &str {
    program
        .rsplit(['\\', '/'])
        .find(|part| !part.is_empty())
        .unwrap_or(program)
}

pub(super) fn is_wsl_program(program: Option<&str>) -> bool {
    program.is_some_and(|p| {
        let base = program_basename(p);
        base.eq_ignore_ascii_case("wsl") || base.eq_ignore_ascii_case("wsl.exe")
    })
}

pub(super) fn is_posix_windows_shell(program: Option<&str>) -> bool {
    program.is_some_and(|p| {
        let base = program_basename(p);
        matches!(
            base.to_ascii_lowercase().as_str(),
            "bash" | "bash.exe" | "sh" | "sh.exe" | "zsh" | "zsh.exe"
        )
    })
}

pub(super) fn translate_msys_drive_path(path: &str) -> Option<String> {
    let rest = path.strip_prefix('/')?;
    if rest.starts_with('/') {
        return None;
    }
    let bytes = rest.as_bytes();
    if bytes.is_empty() || !bytes[0].is_ascii_alphabetic() {
        return None;
    }
    let drive = (bytes[0] as char).to_ascii_uppercase();
    match bytes.get(1) {
        None => Some(format!("/{drive}:/")),
        Some(b'/') => Some(format!("/{drive}:{}", &rest[1..])),
        Some(_) => None,
    }
}

fn is_wsl_value_option(arg: &str) -> bool {
    matches!(
        arg,
        "-d" | "--distribution" | "--distribution-id" | "-u" | "--user" | "--cd" | "--shell-type"
    )
}

/// Returns the index where `wsl.exe` options end (before `--`, `-e`, `--exec`,
/// or the first positional command token such as `bash` in `wsl.exe -d Ubuntu bash`).
fn wsl_options_end(args: &[String]) -> usize {
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        if matches!(arg, "--" | "-e" | "--exec") {
            return i;
        }
        if is_wsl_value_option(arg) {
            i = (i + 2).min(args.len());
            continue;
        }
        if arg.starts_with('-') {
            i += 1;
            continue;
        }
        return i;
    }
    args.len()
}

fn find_wsl_distro(args: &[String], options_end: usize) -> Option<String> {
    let mut i = 0;
    while i < options_end {
        let arg = args[i].as_str();
        if arg == "-d" || arg == "--distribution" {
            return args.get(i + 1).cloned();
        }
        if let Some(value) = arg.strip_prefix("--distribution=") {
            return Some(value.to_owned());
        }
        if is_wsl_value_option(arg) {
            i += 2;
            continue;
        }
        i += 1;
    }
    None
}

pub(super) fn strip_wsl_cd_args(args: &mut Vec<String>) {
    let end = wsl_options_end(args);
    let mut kept = Vec::with_capacity(args.len());
    let mut i = 0;
    while i < end {
        let arg = args[i].as_str();
        if arg == "--cd" {
            i = (i + 2).min(end);
            continue;
        }
        if arg.starts_with("--cd=") {
            i += 1;
            continue;
        }
        kept.push(args[i].clone());
        if is_wsl_value_option(arg) && i + 1 < end {
            kept.push(args[i + 1].clone());
            i += 2;
            continue;
        }
        i += 1;
    }
    kept.extend(args[end..].iter().cloned());
    *args = kept;
}

fn valid_linux_absolute_path(path: &str) -> bool {
    if !path.starts_with('/') || path.starts_with("//") || path.chars().any(char::is_control) {
        return false;
    }
    !path.split('/').any(|seg| seg == "..")
}

pub(super) fn apply_wsl_working_directory(
    args: &mut Vec<String>,
    meta: &WorkingDirectoryMetadata,
) -> bool {
    let is_wsl_unc = meta
        .host()
        .is_some_and(|h| h.eq_ignore_ascii_case("wsl.localhost") || h.eq_ignore_ascii_case("wsl$"));
    let (target_distro, linux_dir) = if is_wsl_unc {
        let Some(stripped) = meta.path().strip_prefix('/') else {
            return false;
        };
        let (distro, rest) = match stripped.find('/') {
            Some(idx) => (&stripped[..idx], &stripped[idx + 1..]),
            None => (stripped, ""),
        };
        if distro.is_empty()
            || distro == "."
            || distro == ".."
            || distro.chars().any(char::is_control)
        {
            return false;
        }
        let dir = if rest.is_empty() {
            "/".to_owned()
        } else {
            format!("/{rest}")
        };
        if !valid_linux_absolute_path(&dir) {
            return false;
        }
        (Some(distro.to_owned()), dir)
    } else if meta.host().is_none() || meta.host().is_some_and(harbor_pty::is_local_host) {
        let p = meta.path();
        let b = p.as_bytes();
        let is_win_drive = b.len() >= 4
            && b[0] == b'/'
            && b[1].is_ascii_alphabetic()
            && b[2] == b':'
            && b[3] == b'/';
        if is_win_drive || !valid_linux_absolute_path(p) {
            return false;
        }
        (None, p.to_owned())
    } else {
        return false;
    };

    let options_end = wsl_options_end(args);
    let existing_distro = find_wsl_distro(args, options_end);
    if let (Some(existing), Some(target)) = (&existing_distro, &target_distro)
        && !existing.eq_ignore_ascii_case(target)
    {
        return false;
    }

    strip_wsl_cd_args(args);
    let insert_at = wsl_options_end(args);
    let mut to_insert = Vec::with_capacity(4);
    if existing_distro.is_none()
        && let Some(distro) = target_distro
    {
        to_insert.push("-d".to_owned());
        to_insert.push(distro);
    }
    to_insert.push("--cd".to_owned());
    to_insert.push(linux_dir);
    args.splice(insert_at..insert_at, to_insert);
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    use harbor_config::{AgentInvocation, ProjectRecipe, ShellSettings};
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    fn wd_from_seq(seq: &str) -> WorkingDirectoryMetadata {
        let mut terminal = harbor_terminal::Terminal::new_headless(4, 80);
        terminal.put_str(seq);
        terminal
            .drain_output_events()
            .into_iter()
            .find_map(|event| match event {
                harbor_terminal::events::TerminalOutputEvent::WorkingDirectoryChanged(meta) => {
                    Some(meta)
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("expected WorkingDirectoryChanged from {seq:?}"))
    }

    #[test]
    fn base_split_command_handles_shell_profile_recipe_and_resumed_sessions() {
        let default = ShellCommand {
            program: Some("pwsh.exe".into()),
            args: vec!["-NoLogo".into(), "-NoProfile".into()],
            directory: Some(PathBuf::from(r"C:\default")),
            ..ShellCommand::default()
        };

        // Ordinary tab & removed profile follow latest accepted [shell].
        assert_eq!(
            base_split_command(None, None, false, default.clone()),
            (default.clone(), None)
        );
        let work_id = ProfileId::new("work").unwrap();
        assert_eq!(
            base_split_command(Some(&work_id), None, false, default.clone()),
            (default.clone(), None)
        );

        // Named profile preserves Strict policy and propagates profile_id.
        let mut env = BTreeMap::new();
        env.insert("FOO".to_owned(), "bar".to_owned());
        let named = SessionProfile {
            name: "Work".into(),
            launch: ShellSettings {
                program: Some(r"C:\Windows\System32\cmd.exe".into()),
                args: vec!["/K".into()],
                directory: None,
                environment: env.clone(),
                integration: true,
                exit_behavior: harbor_config::ExitBehavior::Close,
            },
            project: None,
            integration: None,
            exit_behavior: None,
        };
        let (cmd, pid) = base_split_command(Some(&work_id), Some(&named), false, default.clone());
        assert_eq!(cmd.executable_policy, ExecutablePolicy::Strict);
        assert_eq!(cmd.program.as_deref(), Some(r"C:\Windows\System32\cmd.exe"));
        assert_eq!(cmd.args, vec!["/K"]);
        assert_eq!(cmd.environment, env);
        assert_eq!(cmd.directory, Some(PathBuf::from(r"C:\default")));
        assert_eq!(pid, Some(work_id.clone()));

        // Resumed OSC 7577 session falls back to default [shell] even if profile_id is set.
        assert_eq!(
            base_split_command(Some(&work_id), Some(&named), true, default.clone()),
            (default.clone(), None)
        );

        // Project recipes never clone one-shot agent args.
        let mk_project = |environment: ProjectEnvironment| SessionProfile {
            name: "Proj".into(),
            launch: ShellSettings {
                program: Some(environment.program().to_owned()),
                args: Vec::new(),
                directory: None,
                environment: env.clone(),
                integration: true,
                exit_behavior: harbor_config::ExitBehavior::Close,
            },
            project: Some(ProjectRecipe {
                environment,
                directory: "/proj".into(),
                agent: Some(AgentInvocation {
                    program: "codex".into(),
                    args: vec!["--resume".into()],
                }),
            }),
            integration: None,
            exit_behavior: None,
        };

        let (pwsh_cmd, pwsh_pid) = base_split_command(
            Some(&work_id),
            Some(&mk_project(ProjectEnvironment::LocalPwsh)),
            false,
            default.clone(),
        );
        assert_eq!(pwsh_cmd.executable_policy, ExecutablePolicy::Strict);
        assert_eq!(pwsh_cmd.program.as_deref(), Some("pwsh.exe"));
        assert_eq!(pwsh_cmd.args, vec!["-NoLogo"]);
        assert_eq!(pwsh_pid, None);

        let (wsl_cmd, wsl_pid) = base_split_command(
            Some(&work_id),
            Some(&mk_project(ProjectEnvironment::Wsl {
                distribution: "Ubuntu".into(),
            })),
            false,
            default.clone(),
        );
        assert_eq!(wsl_cmd.executable_policy, ExecutablePolicy::Strict);
        assert_eq!(wsl_cmd.program.as_deref(), Some("wsl.exe"));
        assert_eq!(wsl_cmd.args, vec!["--distribution", "Ubuntu"]);
        assert_eq!(wsl_pid, None);

        let (ssh_cmd, ssh_pid) = base_split_command(
            Some(&work_id),
            Some(&mk_project(ProjectEnvironment::Ssh {
                destination: "user@host".into(),
            })),
            false,
            default.clone(),
        );
        assert_eq!(ssh_cmd, default);
        assert_eq!(ssh_pid, None);
    }

    #[test]
    fn translates_msys_drive_paths_only() {
        assert_eq!(
            translate_msys_drive_path("/c/Users/Alice"),
            Some("/C:/Users/Alice".to_owned())
        );
        assert_eq!(translate_msys_drive_path("/d"), Some("/D:/".to_owned()));
        assert_eq!(translate_msys_drive_path("/d/"), Some("/D:/".to_owned()));
        assert_eq!(translate_msys_drive_path("/home/alice"), None);
        assert_eq!(translate_msys_drive_path("/ab/foo"), None);
        assert_eq!(translate_msys_drive_path("//server/share"), None);
    }

    #[test]
    fn applies_wsl_working_directory_local_hosts_and_direct_commands() {
        // WSL UNC with --exec
        let mut args = vec!["--cd".into(), "/old".into(), "--exec".into(), "bash".into()];
        assert!(apply_wsl_working_directory(
            &mut args,
            &wd_from_seq("\x1b]9;9;\\\\wsl.localhost\\Ubuntu\\home\\alice\x07")
        ));
        assert_eq!(
            args,
            vec!["-d", "Ubuntu", "--cd", "/home/alice", "--exec", "bash"]
        );

        // Direct command without --exec (e.g., wsl.exe -d Ubuntu bash)
        let mut args = vec![
            "-d".into(),
            "Ubuntu".into(),
            "-u".into(),
            "alice".into(),
            "--cd".into(),
            "/old".into(),
            "bash".into(),
        ];
        assert!(apply_wsl_working_directory(
            &mut args,
            &wd_from_seq("\x1b]7;file://localhost/home/alice/project\x07")
        ));
        assert_eq!(
            args,
            vec![
                "-d",
                "Ubuntu",
                "-u",
                "alice",
                "--cd",
                "/home/alice/project",
                "bash"
            ]
        );

        // Direct command with no distro option yet
        let mut args = vec!["bash".into(), "-l".into()];
        assert!(apply_wsl_working_directory(
            &mut args,
            &wd_from_seq("\x1b]9;9;\\\\wsl.localhost\\Ubuntu\\tmp\x07")
        ));
        assert_eq!(args, vec!["-d", "Ubuntu", "--cd", "/tmp", "bash", "-l"]);

        // --distribution=<name> and wsl$ root
        let mut args = vec!["--distribution=Ubuntu".into()];
        assert!(apply_wsl_working_directory(
            &mut args,
            &wd_from_seq("\x1b]9;9;\\\\wsl$\\ubuntu\x07")
        ));
        assert_eq!(args, vec!["--distribution=Ubuntu", "--cd", "/"]);

        // Distro mismatch rejected
        let mut args = vec!["-d".into(), "Debian".into()];
        assert!(!apply_wsl_working_directory(
            &mut args,
            &wd_from_seq("\x1b]9;9;\\\\wsl.localhost\\Ubuntu\\home\\alice\x07")
        ));
        assert_eq!(args, vec!["-d", "Debian"]);

        // Explicit -- separator
        let mut args = vec!["--cd=/old".into(), "--".into(), "zsh".into()];
        assert!(apply_wsl_working_directory(
            &mut args,
            &wd_from_seq("\x1b]9;9;/home/bob\x07")
        ));
        assert_eq!(args, vec!["--cd", "/home/bob", "--", "zsh"]);

        // Traversal, Windows drive path, and remote host rejected
        let mut args = Vec::new();
        assert!(!apply_wsl_working_directory(
            &mut args,
            &wd_from_seq("\x1b]7;file:///home/../etc\x07")
        ));
        assert!(!apply_wsl_working_directory(
            &mut args,
            &wd_from_seq("\x1b]9;9;C:\\Users\\Alice\x07")
        ));
        assert!(!apply_wsl_working_directory(
            &mut args,
            &wd_from_seq("\x1b]7;file://remote-host/home/alice\x07")
        ));
    }
}
