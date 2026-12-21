//! Helpers for split-pane source-shell inheritance, WSL `--cd`, and MSYS/Git Bash paths.

use harbor_pty::{ExecutablePolicy, LaunchProvenance, ShellCommand};
use harbor_terminal::WorkingDirectoryMetadata;

pub(super) fn base_split_command(
    provenance: Option<&LaunchProvenance>,
    default_cmd: ShellCommand,
) -> ShellCommand {
    match provenance {
        Some(prov) => ShellCommand {
            executable_policy: ExecutablePolicy::LegacyFallback,
            program: Some(prov.program.to_string_lossy().into_owned()),
            args: prov.args.clone(),
            environment: prov.configured_environment.clone(),
            directory: default_cmd.directory,
        },
        None => default_cmd,
    }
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

fn wsl_options_end(args: &[String]) -> usize {
    args.iter()
        .position(|arg| matches!(arg.as_str(), "--" | "-e" | "--exec"))
        .unwrap_or(args.len())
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
    } else if meta.host().is_none() {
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
    use std::collections::BTreeMap;
    use std::ffi::OsString;
    use std::path::PathBuf;

    fn wd_from_seq(seq: &str) -> WorkingDirectoryMetadata {
        let mut terminal = harbor_terminal::Terminal::new_headless(4, 80);
        terminal.put_str(seq);
        terminal
            .drain_output_events()
            .into_iter()
            .find_map(|event| match event {
                harbor_terminal::TerminalOutputEvent::WorkingDirectoryChanged(meta) => Some(meta),
                _ => None,
            })
            .unwrap_or_else(|| panic!("expected WorkingDirectoryChanged from {seq:?}"))
    }

    #[test]
    fn base_split_command_inherits_provenance_or_uses_default() {
        let default = ShellCommand {
            program: Some("pwsh.exe".into()),
            args: vec!["-NoLogo".into()],
            directory: Some(PathBuf::from(r"C:\default")),
            ..ShellCommand::default()
        };
        assert_eq!(base_split_command(None, default.clone()), default);

        let mut env = BTreeMap::new();
        env.insert("FOO".to_owned(), "bar".to_owned());
        let prov = LaunchProvenance {
            program: OsString::from(r"C:\Windows\System32\cmd.exe"),
            args: vec!["/K".into(), "echo hi".into()],
            initial_directory: PathBuf::from(r"C:\start"),
            configured_environment: env.clone(),
        };
        let cmd = base_split_command(Some(&prov), default);
        assert_eq!(cmd.program.as_deref(), Some(r"C:\Windows\System32\cmd.exe"));
        assert_eq!(cmd.args, vec!["/K", "echo hi"]);
        assert_eq!(cmd.environment, env);
        assert_eq!(cmd.directory, Some(PathBuf::from(r"C:\default")));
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
    fn applies_wsl_working_directory_and_rejects_mismatch_or_traversal() {
        let mut args = vec!["--cd".into(), "/old".into(), "--exec".into(), "bash".into()];
        assert!(apply_wsl_working_directory(
            &mut args,
            &wd_from_seq("\x1b]9;9;\\\\wsl.localhost\\Ubuntu\\home\\alice\x07")
        ));
        assert_eq!(
            args,
            vec!["-d", "Ubuntu", "--cd", "/home/alice", "--exec", "bash"]
        );

        let mut args = vec!["--distribution=Ubuntu".into()];
        assert!(apply_wsl_working_directory(
            &mut args,
            &wd_from_seq("\x1b]9;9;\\\\wsl$\\ubuntu\x07")
        ));
        assert_eq!(args, vec!["--distribution=Ubuntu", "--cd", "/"]);

        let mut args = vec!["-d".into(), "Debian".into()];
        assert!(!apply_wsl_working_directory(
            &mut args,
            &wd_from_seq("\x1b]9;9;\\\\wsl.localhost\\Ubuntu\\home\\alice\x07")
        ));
        assert_eq!(args, vec!["-d", "Debian"]);

        let mut args = vec!["--cd=/old".into(), "--".into(), "zsh".into()];
        assert!(apply_wsl_working_directory(
            &mut args,
            &wd_from_seq("\x1b]9;9;/home/bob\x07")
        ));
        assert_eq!(args, vec!["--cd", "/home/bob", "--", "zsh"]);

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
