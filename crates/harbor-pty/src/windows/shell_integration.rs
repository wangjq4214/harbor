//! Pure launch-time argument and environment augmentation for automatic shell integration.
//!
//! Runs strictly on the spawned child command line and environment block so
//! [`crate::LaunchProvenance`] stays free of internal Harbor bootstrap arguments.

use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    path::Path,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct AugmentedLaunch {
    pub args: Vec<String>,
    pub extra_env: BTreeMap<String, String>,
}

/// Computes launch-time shell integration augmentation for `program` and `args`.
///
/// Returns `None` when the shell is unsupported or the launch arguments indicate
/// a non-interactive, custom-entry, or conflicting invocation.
pub(super) fn augment_launch(
    program: &OsStr,
    args: &[String],
    configured_env: &BTreeMap<String, String>,
    inherited_env: &[(OsString, OsString)],
    integration_dir: &Path,
) -> Option<AugmentedLaunch> {
    let basename = program_basename(&program.to_string_lossy()).to_ascii_lowercase();
    match basename.as_str() {
        "pwsh" | "pwsh.exe" | "powershell" | "powershell.exe" => {
            augment_powershell(args, integration_dir)
        }
        "cmd" | "cmd.exe" => augment_cmd(args, configured_env, inherited_env),
        "wsl" | "wsl.exe" => augment_wsl(args, configured_env, inherited_env, integration_dir),
        "bash" | "bash.exe" => augment_git_bash(args, integration_dir),
        _ => None,
    }
}

fn program_basename(program: &str) -> &str {
    program
        .rsplit(['\\', '/'])
        .find(|part| !part.is_empty())
        .unwrap_or(program)
}

fn lookup_env_value(
    configured_env: &BTreeMap<String, String>,
    inherited_env: &[(OsString, OsString)],
    target: &str,
) -> Option<String> {
    configured_env
        .iter()
        .find(|(k, _)| k.eq_ignore_ascii_case(target))
        .map(|(_, v)| v.clone())
        .or_else(|| {
            inherited_env
                .iter()
                .find(|(k, _)| k.to_string_lossy().eq_ignore_ascii_case(target))
                .map(|(_, v)| v.to_string_lossy().into_owned())
        })
}

fn augment_powershell(args: &[String], integration_dir: &Path) -> Option<AugmentedLaunch> {
    for arg in args {
        let lower = arg.to_ascii_lowercase();
        if !lower.starts_with('-') && !lower.starts_with('/') {
            // Positional script/command argument.
            return None;
        }
        let flag = lower
            .trim_start_matches(['-', '/'])
            .split(':')
            .next()
            .unwrap_or("");
        if matches!(
            flag,
            "command"
                | "c"
                | "file"
                | "f"
                | "encodedcommand"
                | "e"
                | "ec"
                | "noninteractive"
                | "noni"
                | "noprofile"
                | "nop"
                | "noexit"
                | "noe"
                | "version"
                | "v"
                | "help"
                | "h"
                | "?"
        ) {
            return None;
        }
    }

    let script_path = integration_dir.join("harbor.ps1");
    let escaped = script_path.to_string_lossy().replace('\'', "''");
    let bootstrap = format!(
        "try {{ Invoke-Expression ([IO.File]::ReadAllText('{escaped}', [Text.Encoding]::UTF8)) }} catch {{}}"
    );
    let mut new_args = args.to_vec();
    new_args.push("-NoExit".to_owned());
    new_args.push("-Command".to_owned());
    new_args.push(bootstrap);

    Some(AugmentedLaunch {
        args: new_args,
        extra_env: BTreeMap::new(),
    })
}

fn augment_cmd(
    args: &[String],
    configured_env: &BTreeMap<String, String>,
    inherited_env: &[(OsString, OsString)],
) -> Option<AugmentedLaunch> {
    for arg in args {
        let lower = arg.to_ascii_lowercase();
        if lower == "/c" || lower == "/k" || lower.starts_with("/c") || lower.starts_with("/k") {
            return None;
        }
    }
    if configured_env
        .keys()
        .any(|k| k.eq_ignore_ascii_case("PROMPT"))
    {
        return None;
    }
    if let Some((_, value)) = inherited_env
        .iter()
        .find(|(k, _)| k.to_string_lossy().eq_ignore_ascii_case("PROMPT"))
    {
        let text = value.to_string_lossy();
        if !text.is_empty() && !text.eq_ignore_ascii_case("$P$G") {
            return None;
        }
    }

    let mut extra_env = BTreeMap::new();
    extra_env.insert("PROMPT".to_owned(), "$E]9;9;$P$E\\$P$G".to_owned());
    Some(AugmentedLaunch {
        args: args.to_vec(),
        extra_env,
    })
}

fn is_wsl_value_option(arg: &str) -> bool {
    matches!(
        arg,
        "-d" | "--distribution" | "--distribution-id" | "-u" | "--user" | "--cd" | "--shell-type"
    )
}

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

fn merge_wslenv(existing: Option<&str>, additions: &[&str]) -> String {
    let mut parts: Vec<String> = existing
        .into_iter()
        .flat_map(|s| s.split(':'))
        .filter(|entry| !entry.is_empty())
        .map(str::to_owned)
        .collect();
    for add in additions {
        let add_name = add.split('/').next().unwrap_or(add);
        if !parts.iter().any(|existing_entry| {
            let existing_name = existing_entry.split('/').next().unwrap_or(existing_entry);
            existing_name.eq_ignore_ascii_case(add_name)
        }) {
            parts.push((*add).to_owned());
        }
    }
    parts.join(":")
}

fn has_conflicting_bash_flags(args: &[String]) -> bool {
    args.iter().any(|arg| {
        matches!(
            arg.as_str(),
            "-c" | "--norc" | "--noprofile" | "--rcfile" | "--init-file" | "--version" | "--help"
        ) || arg.starts_with("--rcfile=")
            || arg.starts_with("--init-file=")
    })
}

fn augment_wsl(
    args: &[String],
    configured_env: &BTreeMap<String, String>,
    inherited_env: &[(OsString, OsString)],
    integration_dir: &Path,
) -> Option<AugmentedLaunch> {
    let options_end = wsl_options_end(args);
    for arg in &args[..options_end] {
        let lower = arg.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "--install"
                | "--list"
                | "-l"
                | "--status"
                | "--shutdown"
                | "--terminate"
                | "-t"
                | "--import"
                | "--export"
                | "--version"
                | "-v"
                | "--help"
                | "-h"
        ) {
            return None;
        }
    }

    let mut extra_env = BTreeMap::new();
    let orig_zdotdir = lookup_env_value(configured_env, inherited_env, "ZDOTDIR");
    let mut wslenv_additions = vec![
        "HARBOR_SHELL_INTEGRATION_DIR/p",
        "ZDOTDIR/p",
        "XDG_DATA_DIRS/p",
    ];
    extra_env.insert(
        "HARBOR_SHELL_INTEGRATION_DIR".to_owned(),
        integration_dir.to_string_lossy().into_owned(),
    );
    extra_env.insert(
        "ZDOTDIR".to_owned(),
        integration_dir.join("zsh").to_string_lossy().into_owned(),
    );
    extra_env.insert(
        "XDG_DATA_DIRS".to_owned(),
        integration_dir
            .join("fish_xdg")
            .to_string_lossy()
            .into_owned(),
    );
    if let Some(orig) = orig_zdotdir.filter(|v| !v.is_empty()) {
        extra_env.insert("HARBOR_ORIG_ZDOTDIR".to_owned(), orig);
        wslenv_additions.push("HARBOR_ORIG_ZDOTDIR/p");
    }
    let existing_wslenv = lookup_env_value(configured_env, inherited_env, "WSLENV");
    extra_env.insert(
        "WSLENV".to_owned(),
        merge_wslenv(existing_wslenv.as_deref(), &wslenv_additions),
    );

    let rest = &args[options_end..];
    if rest.is_empty() {
        let mut new_args = args.to_vec();
        new_args.push("--".to_owned());
        new_args.push("sh".to_owned());
        new_args.push("-c".to_owned());
        new_args.push(
            "s=\"$(getent passwd \"$(id -un)\" 2>/dev/null | cut -d: -f7)\"; \
             [ -n \"$s\" ] || s=\"${SHELL:-/bin/bash}\"; \
             case \"${s##*/}\" in \
             bash) HARBOR_BASH_LOGIN=1 exec \"$s\" --rcfile \"$HARBOR_SHELL_INTEGRATION_DIR/harbor.bash\" -i ;; \
             *) exec \"$s\" -l ;; \
             esac"
                .to_owned(),
        );
        return Some(AugmentedLaunch {
            args: new_args,
            extra_env,
        });
    }

    let cmd_start = if matches!(rest[0].as_str(), "--" | "-e" | "--exec") {
        1
    } else {
        0
    };
    let cmd = rest.get(cmd_start)?;
    let cmd_args = &rest[cmd_start + 1..];
    let cmd_base = program_basename(cmd).to_ascii_lowercase();
    match cmd_base.as_str() {
        "zsh" | "fish" => {
            if cmd_args
                .iter()
                .any(|a| matches!(a.as_str(), "-c" | "-l" | "--version" | "--help"))
            {
                // Allow `-l` for login zsh/fish; skip `-c` / `--version` / `--help`.
                if cmd_args
                    .iter()
                    .any(|a| matches!(a.as_str(), "-c" | "--version" | "--help"))
                {
                    return None;
                }
            }
            Some(AugmentedLaunch {
                args: args.to_vec(),
                extra_env,
            })
        }
        "bash" => {
            if has_conflicting_bash_flags(cmd_args) {
                return None;
            }
            let mut login = false;
            let mut filtered = Vec::with_capacity(cmd_args.len());
            for a in cmd_args {
                if a == "-l" || a == "--login" {
                    login = true;
                } else if !a.starts_with('-') {
                    // Positional script file.
                    return None;
                } else {
                    filtered.push(a.clone());
                }
            }
            let mut new_args = args[..options_end].to_vec();
            new_args.push("--".to_owned());
            new_args.push("sh".to_owned());
            new_args.push("-c".to_owned());
            let login_prefix = if login { "HARBOR_BASH_LOGIN=1 " } else { "" };
            new_args.push(format!(
                "b=\"$1\"; shift; {login_prefix}exec \"$b\" --rcfile \"$HARBOR_SHELL_INTEGRATION_DIR/harbor.bash\" -i \"$@\""
            ));
            new_args.push("harbor-wsl-bash".to_owned());
            new_args.push(cmd.clone());
            new_args.extend(filtered);
            Some(AugmentedLaunch {
                args: new_args,
                extra_env,
            })
        }
        _ => None,
    }
}

fn augment_git_bash(args: &[String], integration_dir: &Path) -> Option<AugmentedLaunch> {
    if has_conflicting_bash_flags(args) {
        return None;
    }
    let mut login = false;
    let mut has_interactive = false;
    let mut filtered = Vec::with_capacity(args.len());
    for arg in args {
        if arg == "-l" || arg == "--login" {
            login = true;
        } else if arg == "-i" || arg == "--interactive" {
            has_interactive = true;
            filtered.push(arg.clone());
        } else if arg == "-li" || arg == "-il" {
            login = true;
            has_interactive = true;
            filtered.push("-i".to_owned());
        } else if !arg.starts_with('-') {
            // Positional script path.
            return None;
        } else {
            filtered.push(arg.clone());
        }
    }

    let script_path = integration_dir
        .join("harbor.bash")
        .to_string_lossy()
        .replace('\\', "/");
    let mut new_args = Vec::with_capacity(filtered.len() + 3);
    new_args.push("--rcfile".to_owned());
    new_args.push(script_path);
    if !has_interactive {
        new_args.push("-i".to_owned());
    }
    new_args.extend(filtered);

    let mut extra_env = BTreeMap::new();
    if login {
        extra_env.insert("HARBOR_BASH_LOGIN".to_owned(), "1".to_owned());
    }
    Some(AugmentedLaunch {
        args: new_args,
        extra_env,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn dir() -> PathBuf {
        PathBuf::from(r"C:\Users\alice\.harbor\shell-integration")
    }

    #[test]
    fn powershell_injects_bootstrap_and_preserves_nologo() {
        let aug = augment_launch(
            OsStr::new("pwsh.exe"),
            &["-NoLogo".to_owned()],
            &BTreeMap::new(),
            &[],
            &dir(),
        )
        .expect("should augment pwsh -NoLogo");
        assert_eq!(aug.args[0], "-NoLogo");
        assert_eq!(aug.args[1], "-NoExit");
        assert_eq!(aug.args[2], "-Command");
        assert!(aug.args[3].contains("harbor.ps1"));
        assert!(aug.args[3].contains("Invoke-Expression"));

        // Single quote in path is escaped for PowerShell single-quoted string.
        let quoted_dir = PathBuf::from(r"C:\Users\O'Brien\.harbor\shell-integration");
        let aug_q = augment_launch(
            OsStr::new("powershell.exe"),
            &[],
            &BTreeMap::new(),
            &[],
            &quoted_dir,
        )
        .expect("should augment powershell.exe");
        assert!(aug_q.args[2].contains("O''Brien"));
    }

    #[test]
    fn powershell_skips_non_interactive_and_custom_flags() {
        for skip in [
            vec!["-Command", "Write-Host hi"],
            vec!["-c", "echo hi"],
            vec!["-File", "script.ps1"],
            vec!["-f", "script.ps1"],
            vec!["-EncodedCommand", "AAA"],
            vec!["-e", "AAA"],
            vec!["-NonInteractive"],
            vec!["-NoProfile"],
            vec!["-nop"],
            vec!["-NoExit"],
            vec!["script.ps1"],
        ] {
            let args: Vec<String> = skip.into_iter().map(str::to_owned).collect();
            assert!(
                augment_launch(OsStr::new("pwsh.exe"), &args, &BTreeMap::new(), &[], &dir())
                    .is_none(),
                "expected skip for {args:?}"
            );
        }
    }

    #[test]
    fn cmd_injects_default_prompt_only_when_unset_and_interactive() {
        let aug = augment_launch(OsStr::new("cmd.exe"), &[], &BTreeMap::new(), &[], &dir())
            .expect("should augment stock cmd.exe");
        assert_eq!(
            aug.extra_env.get("PROMPT").map(String::as_str),
            Some("$E]9;9;$P$E\\$P$G")
        );

        // Existing inherited custom or configured PROMPT is preserved.
        assert!(
            augment_launch(
                OsStr::new("cmd.exe"),
                &[],
                &BTreeMap::new(),
                &[(OsString::from("PROMPT"), OsString::from("$P>"))],
                &dir(),
            )
            .is_none()
        );
        // Stock inherited "$P$G" still receives OSC 9;9.
        assert_eq!(
            augment_launch(
                OsStr::new("cmd.exe"),
                &[],
                &BTreeMap::new(),
                &[(OsString::from("PROMPT"), OsString::from("$P$G"))],
                &dir(),
            )
            .unwrap()
            .extra_env
            .get("PROMPT")
            .map(String::as_str),
            Some("$E]9;9;$P$E\\$P$G")
        );
        assert!(
            augment_launch(
                OsStr::new("cmd.exe"),
                &[],
                &BTreeMap::from([("prompt".to_owned(), "$G ".to_owned())]),
                &[],
                &dir(),
            )
            .is_none()
        );

        // /C and /K skip injection.
        for skip in [vec!["/C", "dir"], vec!["/k", "echo hi"], vec!["/cdir"]] {
            let args: Vec<String> = skip.into_iter().map(str::to_owned).collect();
            assert!(
                augment_launch(OsStr::new("cmd.exe"), &args, &BTreeMap::new(), &[], &dir())
                    .is_none()
            );
        }
    }

    #[test]
    fn wsl_merges_wslenv_and_handles_shells_and_skips() {
        let aug = augment_launch(
            OsStr::new("wsl.exe"),
            &["-d".to_owned(), "Ubuntu".to_owned()],
            &BTreeMap::new(),
            &[(OsString::from("WSLENV"), OsString::from("FOO/u:PATH/l"))],
            &dir(),
        )
        .expect("should augment plain wsl.exe -d Ubuntu");
        assert_eq!(aug.args[0], "-d");
        assert_eq!(aug.args[1], "Ubuntu");
        assert_eq!(aug.args[2], "--");
        assert_eq!(aug.args[3], "sh");
        let wslenv = aug.extra_env.get("WSLENV").unwrap();
        assert!(wslenv.starts_with("FOO/u:PATH/l:"));
        assert!(wslenv.contains("HARBOR_SHELL_INTEGRATION_DIR/p"));
        assert!(wslenv.contains("ZDOTDIR/p"));
        assert!(wslenv.contains("XDG_DATA_DIRS/p"));

        // Non-shell command skips.
        assert!(
            augment_launch(
                OsStr::new("wsl.exe"),
                &["-e".to_owned(), "htop".to_owned()],
                &BTreeMap::new(),
                &[],
                &dir(),
            )
            .is_none()
        );
        // Management flag skips.
        assert!(
            augment_launch(
                OsStr::new("wsl.exe"),
                &["--list".to_owned()],
                &BTreeMap::new(),
                &[],
                &dir(),
            )
            .is_none()
        );
        // Explicit zsh keeps command and injects ZDOTDIR via WSLENV.
        let aug_zsh = augment_launch(
            OsStr::new("wsl.exe"),
            &["-d".to_owned(), "Ubuntu".to_owned(), "zsh".to_owned()],
            &BTreeMap::new(),
            &[(OsString::from("ZDOTDIR"), OsString::from(r"C:\zdot"))],
            &dir(),
        )
        .expect("should augment wsl zsh");
        assert_eq!(aug_zsh.args, vec!["-d", "Ubuntu", "zsh"]);
        assert_eq!(
            aug_zsh
                .extra_env
                .get("HARBOR_ORIG_ZDOTDIR")
                .map(String::as_str),
            Some(r"C:\zdot")
        );
        assert!(
            aug_zsh
                .extra_env
                .get("WSLENV")
                .unwrap()
                .contains("HARBOR_ORIG_ZDOTDIR/p")
        );
        // Explicit bash with -c skips.
        assert!(
            augment_launch(
                OsStr::new("wsl.exe"),
                &[
                    "--exec".to_owned(),
                    "bash".to_owned(),
                    "-c".to_owned(),
                    "echo hi".to_owned()
                ],
                &BTreeMap::new(),
                &[],
                &dir(),
            )
            .is_none()
        );
    }

    #[test]
    fn git_bash_strips_login_and_skips_conflicting_flags() {
        let aug = augment_launch(
            OsStr::new(r"C:\Program Files\Git\bin\bash.exe"),
            &["--login".to_owned()],
            &BTreeMap::new(),
            &[],
            &dir(),
        )
        .expect("should augment git bash --login");
        assert_eq!(aug.args[0], "--rcfile");
        assert_eq!(
            aug.args[1],
            "C:/Users/alice/.harbor/shell-integration/harbor.bash"
        );
        assert_eq!(aug.args[2], "-i");
        assert_eq!(
            aug.extra_env.get("HARBOR_BASH_LOGIN").map(String::as_str),
            Some("1")
        );

        for skip in [
            vec!["-c", "ls"],
            vec!["--norc"],
            vec!["--noprofile"],
            vec!["--rcfile", "custom.rc"],
            vec!["script.sh"],
        ] {
            let args: Vec<String> = skip.into_iter().map(str::to_owned).collect();
            assert!(
                augment_launch(OsStr::new("bash.exe"), &args, &BTreeMap::new(), &[], &dir())
                    .is_none(),
                "expected skip for {args:?}"
            );
        }
    }
}
