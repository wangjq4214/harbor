//! Server-authoritative shell-aware path translation and escaping for drag-and-drop
//! file insertion and clipboard image path injection (ADR 0137).

use std::fmt;

/// Path quoting and translation rules selected from a session's launch provenance.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ShellPathFlavor {
    PowerShell,
    Cmd,
    Wsl,
    GitBash,
    RemoteSsh,
}

/// Errors returned when rejecting unsafe or unsupported path injection requests.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum PathEscapeError {
    EmptyPaths,
    ControlCharacter,
    RemoteSshUnsupported,
}

impl fmt::Display for PathEscapeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::EmptyPaths => f.write_str("no paths were provided"),
            Self::ControlCharacter => {
                f.write_str("path contains disallowed control characters (NUL, CR, or LF)")
            }
            Self::RemoteSshUnsupported => f.write_str(
                "Remote SSH sessions do not support local path injection or automatic upload.",
            ),
        }
    }
}

impl std::error::Error for PathEscapeError {}

fn program_basename(program: &str) -> &str {
    program
        .rsplit(['\\', '/'])
        .find(|part| !part.is_empty())
        .unwrap_or(program)
}

/// Returns `true` when `program` launches an SSH session (`ssh` / `ssh.exe`).
pub(super) fn is_ssh_program(program: Option<&str>) -> bool {
    program.is_some_and(|p| {
        let base = program_basename(p);
        base.eq_ignore_ascii_case("ssh") || base.eq_ignore_ascii_case("ssh.exe")
    })
}

/// Classifies the shell path formatting rules from the session's launched executable.
pub(super) fn classify_shell_flavor(program: Option<&str>) -> ShellPathFlavor {
    let Some(program) = program else {
        return ShellPathFlavor::PowerShell;
    };
    let base = program_basename(program).to_ascii_lowercase();
    match base.as_str() {
        "ssh" | "ssh.exe" => ShellPathFlavor::RemoteSsh,
        "wsl" | "wsl.exe" => ShellPathFlavor::Wsl,
        "bash" | "bash.exe" | "sh" | "sh.exe" | "zsh" | "zsh.exe" => ShellPathFlavor::GitBash,
        "cmd" | "cmd.exe" => ShellPathFlavor::Cmd,
        _ => ShellPathFlavor::PowerShell,
    }
}

/// Validates, translates, escapes, and joins one or more local paths with single spaces.
pub(super) fn format_paths_for_shell(
    flavor: ShellPathFlavor,
    paths: &[String],
) -> Result<String, PathEscapeError> {
    if paths.is_empty() {
        return Err(PathEscapeError::EmptyPaths);
    }
    if flavor == ShellPathFlavor::RemoteSsh {
        return Err(PathEscapeError::RemoteSshUnsupported);
    }
    let mut formatted = Vec::with_capacity(paths.len());
    for path in paths {
        formatted.push(format_single_path(flavor, path)?);
    }
    Ok(formatted.join(" "))
}

fn format_single_path(flavor: ShellPathFlavor, raw: &str) -> Result<String, PathEscapeError> {
    if raw.bytes().any(|b| matches!(b, b'\0' | b'\r' | b'\n')) {
        return Err(PathEscapeError::ControlCharacter);
    }
    Ok(match flavor {
        ShellPathFlavor::PowerShell => escape_powershell(raw),
        ShellPathFlavor::Cmd => escape_cmd(raw),
        ShellPathFlavor::Wsl => escape_posix(&translate_for_wsl(raw)),
        ShellPathFlavor::GitBash => escape_posix(&translate_for_git_bash(raw)),
        ShellPathFlavor::RemoteSsh => return Err(PathEscapeError::RemoteSshUnsupported),
    })
}

fn escape_powershell(path: &str) -> String {
    let needs_quote = path.is_empty()
        || path.chars().any(|ch| {
            ch.is_whitespace()
                || matches!(
                    ch,
                    '\'' | '"'
                        | '`'
                        | '$'
                        | '&'
                        | '|'
                        | ';'
                        | '('
                        | ')'
                        | '{'
                        | '}'
                        | '['
                        | ']'
                        | '<'
                        | '>'
                        | '#'
                        | '@'
                        | ','
                        | '*'
                        | '?'
                        | '~'
                )
        });
    if !needs_quote {
        return path.to_owned();
    }
    let mut out = String::with_capacity(path.len() + 2);
    out.push('\'');
    for ch in path.chars() {
        if ch == '\'' {
            out.push_str("''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn escape_cmd(path: &str) -> String {
    let needs_quote = path.is_empty()
        || path.chars().any(|ch| {
            ch.is_whitespace()
                || matches!(
                    ch,
                    '&' | '|'
                        | '<'
                        | '>'
                        | '^'
                        | '%'
                        | '!'
                        | ';'
                        | '='
                        | '('
                        | ')'
                        | ','
                        | '"'
                        | '\''
                )
        });
    if !needs_quote {
        return path.to_owned();
    }
    let mut out = String::with_capacity(path.len() + 2);
    out.push('"');
    let mut pending_backslashes = 0usize;
    for ch in path.chars() {
        if ch == '\\' {
            pending_backslashes += 1;
            out.push('\\');
        } else if ch == '"' {
            // Escape preceding backslashes and the embedded quote.
            for _ in 0..pending_backslashes {
                out.push('\\');
            }
            pending_backslashes = 0;
            out.push_str("\\\"");
        } else {
            pending_backslashes = 0;
            out.push(ch);
        }
    }
    // Double trailing backslashes so they do not escape the closing quote.
    for _ in 0..pending_backslashes {
        out.push('\\');
    }
    out.push('"');
    out
}

fn escape_posix(path: &str) -> String {
    let needs_quote = path.is_empty()
        || path.chars().any(|ch| {
            ch.is_whitespace()
                || matches!(
                    ch,
                    '\'' | '"'
                        | '\\'
                        | '$'
                        | '`'
                        | '&'
                        | '|'
                        | ';'
                        | '('
                        | ')'
                        | '{'
                        | '}'
                        | '['
                        | ']'
                        | '<'
                        | '>'
                        | '*'
                        | '?'
                        | '!'
                        | '#'
                        | '~'
                )
        });
    if !needs_quote {
        return path.to_owned();
    }
    let mut out = String::with_capacity(path.len() + 2);
    out.push('\'');
    for ch in path.chars() {
        if ch == '\'' {
            out.push_str("'\\''");
        } else {
            out.push(ch);
        }
    }
    out.push('\'');
    out
}

fn split_windows_drive_path(path: &str) -> Option<(char, &str)> {
    let bytes = path.as_bytes();
    if bytes.len() < 2 || !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' {
        return None;
    }
    let drive = (bytes[0] as char).to_ascii_lowercase();
    let rest = &path[2..];
    if rest.is_empty() {
        Some((drive, ""))
    } else if rest.starts_with(['\\', '/']) {
        Some((drive, rest))
    } else {
        None
    }
}

fn translate_wsl_unc_path(path: &str) -> Option<String> {
    let rest = path
        .strip_prefix(r"\\")
        .or_else(|| path.strip_prefix("//"))?;
    let mut parts = rest.split(['\\', '/']);
    let host = parts.next()?;
    if !host.eq_ignore_ascii_case("wsl.localhost") && !host.eq_ignore_ascii_case("wsl$") {
        return None;
    }
    let distro = parts.next()?;
    if distro.is_empty() {
        return None;
    }
    let tail: Vec<&str> = parts.filter(|seg| !seg.is_empty()).collect();
    if tail.is_empty() {
        Some("/".to_owned())
    } else {
        Some(format!("/{}", tail.join("/")))
    }
}

fn translate_for_wsl(path: &str) -> String {
    if let Some(unc) = translate_wsl_unc_path(path) {
        return unc;
    }
    if let Some((drive, rest)) = split_windows_drive_path(path) {
        let slash_rest = rest.replace('\\', "/");
        if slash_rest.is_empty() {
            return format!("/mnt/{drive}");
        }
        return format!("/mnt/{drive}{slash_rest}");
    }
    path.to_owned()
}

fn translate_for_git_bash(path: &str) -> String {
    if let Some((drive, rest)) = split_windows_drive_path(path) {
        let slash_rest = rest.replace('\\', "/");
        if slash_rest.is_empty() {
            return format!("/{drive}");
        }
        return format!("/{drive}{slash_rest}");
    }
    path.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_shell_flavors_case_insensitively() {
        assert_eq!(classify_shell_flavor(None), ShellPathFlavor::PowerShell);
        assert_eq!(
            classify_shell_flavor(Some(r"C:\Program Files\PowerShell\7\pwsh.exe")),
            ShellPathFlavor::PowerShell
        );
        assert_eq!(
            classify_shell_flavor(Some("powershell")),
            ShellPathFlavor::PowerShell
        );
        assert_eq!(
            classify_shell_flavor(Some(r"C:\Windows\System32\cmd.exe")),
            ShellPathFlavor::Cmd
        );
        assert_eq!(classify_shell_flavor(Some("WSL.EXE")), ShellPathFlavor::Wsl);
        assert_eq!(
            classify_shell_flavor(Some(r"C:\Program Files\Git\bin\bash.exe")),
            ShellPathFlavor::GitBash
        );
        assert_eq!(
            classify_shell_flavor(Some(r"C:\Windows\System32\OpenSSH\ssh.exe")),
            ShellPathFlavor::RemoteSsh
        );
        assert!(is_ssh_program(Some("ssh")));
        assert!(is_ssh_program(Some(r"C:\OpenSSH\SSH.EXE")));
        assert!(!is_ssh_program(Some("pwsh.exe")));
    }

    #[test]
    fn powershell_quotes_spaces_metacharacters_and_single_quotes() {
        assert_eq!(
            format_paths_for_shell(ShellPathFlavor::PowerShell, &[r"C:\tmp\plain.txt".into()])
                .unwrap(),
            r"C:\tmp\plain.txt"
        );
        assert_eq!(
            format_paths_for_shell(
                ShellPathFlavor::PowerShell,
                &[r"C:\tmp\a b.txt".into(), r"C:\tmp\it's.txt".into()]
            )
            .unwrap(),
            r"'C:\tmp\a b.txt' 'C:\tmp\it''s.txt'"
        );
        assert_eq!(
            format_paths_for_shell(ShellPathFlavor::PowerShell, &[r"C:\tmp\$var;rm.txt".into()])
                .unwrap(),
            r"'C:\tmp\$var;rm.txt'"
        );
    }

    #[test]
    fn cmd_quotes_spaces_metacharacters_and_trailing_backslashes() {
        assert_eq!(
            format_paths_for_shell(ShellPathFlavor::Cmd, &[r"C:\tmp\plain.txt".into()]).unwrap(),
            r"C:\tmp\plain.txt"
        );
        assert_eq!(
            format_paths_for_shell(ShellPathFlavor::Cmd, &[r"C:\tmp\a & b.txt".into()]).unwrap(),
            r#""C:\tmp\a & b.txt""#
        );
        assert_eq!(
            format_paths_for_shell(ShellPathFlavor::Cmd, &[r"C:\my dir\".into()]).unwrap(),
            r#""C:\my dir\\""#
        );
    }

    #[test]
    fn wsl_translates_drive_and_unc_paths_and_posix_quotes() {
        assert_eq!(
            format_paths_for_shell(ShellPathFlavor::Wsl, &[r"C:\Users\Alice\a.txt".into()])
                .unwrap(),
            "/mnt/c/Users/Alice/a.txt"
        );
        assert_eq!(
            format_paths_for_shell(ShellPathFlavor::Wsl, &[r"D:\it's a dir\中文.png".into()])
                .unwrap(),
            r"'/mnt/d/it'\''s a dir/中文.png'"
        );
        assert_eq!(
            format_paths_for_shell(
                ShellPathFlavor::Wsl,
                &[r"\\wsl.localhost\Ubuntu\home\alice\file.rs".into()]
            )
            .unwrap(),
            "/home/alice/file.rs"
        );
        assert_eq!(
            format_paths_for_shell(
                ShellPathFlavor::Wsl,
                &[r"\\wsl$\Debian\tmp\two words.txt".into()]
            )
            .unwrap(),
            "'/tmp/two words.txt'"
        );
    }

    #[test]
    fn git_bash_translates_drive_paths_and_posix_quotes() {
        assert_eq!(
            format_paths_for_shell(ShellPathFlavor::GitBash, &[r"C:\work\repo\a.rs".into()])
                .unwrap(),
            "/c/work/repo/a.rs"
        );
        assert_eq!(
            format_paths_for_shell(ShellPathFlavor::GitBash, &[r"E:\dir with 'q'\f.png".into()])
                .unwrap(),
            r"'/e/dir with '\''q'\''/f.png'"
        );
    }

    #[test]
    fn rejects_empty_control_chars_and_remote_ssh() {
        assert_eq!(
            format_paths_for_shell(ShellPathFlavor::PowerShell, &[]),
            Err(PathEscapeError::EmptyPaths)
        );
        for bad in ["a\0b", "a\rb", "a\nb"] {
            assert_eq!(
                format_paths_for_shell(ShellPathFlavor::PowerShell, &[bad.into()]),
                Err(PathEscapeError::ControlCharacter)
            );
            assert_eq!(
                format_paths_for_shell(ShellPathFlavor::Wsl, &[bad.into()]),
                Err(PathEscapeError::ControlCharacter)
            );
        }
        assert_eq!(
            format_paths_for_shell(ShellPathFlavor::RemoteSsh, &[r"C:\tmp\a.png".into()]),
            Err(PathEscapeError::RemoteSshUnsupported)
        );
    }
}
