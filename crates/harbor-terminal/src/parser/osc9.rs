//! Bounded parser for `OSC 9;4` progress indicators, `OSC 9;9` working directories,
//! and `OSC 9` notifications.
//!
//! `OSC 9;4` / `OSC 9;4;...` and `OSC 9;9` / `OSC 9;9;...` are strictly reserved;
//! malformed payloads are consume-ignored and never fall back to a notification message.

use crate::{ProgressState, TerminalNotification, WorkingDirectoryMetadata};

const MAX_MESSAGE_BYTES: usize = 1024;

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Action {
    Progress(ProgressState),
    WorkingDirectory(super::osc7::Action),
    Notification(TerminalNotification),
}

pub(super) fn parse(payload: &[u8]) -> Option<Action> {
    if payload == b"4" || payload.starts_with(b"4;") {
        let rest = payload.strip_prefix(b"4;").unwrap_or_default();
        return parse_progress(rest).map(Action::Progress);
    }

    if payload == b"9" || payload.starts_with(b"9;") {
        let rest = payload.strip_prefix(b"9;")?;
        return parse_working_directory(rest).map(Action::WorkingDirectory);
    }

    let message = bounded_non_empty_control_free_utf8(payload, MAX_MESSAGE_BYTES)?;
    Some(Action::Notification(TerminalNotification {
        title: None,
        body: message.to_owned(),
    }))
}

fn parse_working_directory(rest: &[u8]) -> Option<super::osc7::Action> {
    if rest.is_empty() {
        return Some(super::osc7::Action::Reset);
    }

    let unquoted = if rest.starts_with(b"\"") || rest.ends_with(b"\"") {
        if rest.len() < 2 || rest[0] != b'"' || rest[rest.len() - 1] != b'"' {
            return None;
        }
        let inner = &rest[1..rest.len() - 1];
        if inner.is_empty() {
            return None;
        }
        inner
    } else {
        rest
    };

    if unquoted.contains(&b'"') || unquoted.len() > super::osc7::MAX_PATH_BYTES {
        return None;
    }

    let raw = std::str::from_utf8(unquoted).ok()?;
    if raw.chars().any(char::is_control) {
        return None;
    }

    let bytes = raw.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
    {
        let mut path = String::with_capacity(raw.len() + 1);
        path.push('/');
        for ch in raw.chars() {
            path.push(if ch == '\\' { '/' } else { ch });
        }
        return Some(super::osc7::Action::Change(WorkingDirectoryMetadata {
            host: None,
            path,
        }));
    }

    if raw.starts_with('/') && !raw.starts_with("//") && !raw.contains('\\') {
        return Some(super::osc7::Action::Change(WorkingDirectoryMetadata {
            host: None,
            path: raw.to_owned(),
        }));
    }

    parse_wsl_unc_path(raw).map(super::osc7::Action::Change)
}

fn parse_wsl_unc_path(raw: &str) -> Option<WorkingDirectoryMetadata> {
    let bytes = raw.as_bytes();
    let rest = if bytes.len() >= 16 && bytes[..16].eq_ignore_ascii_case(br"\\wsl.localhost\") {
        &raw[16..]
    } else if bytes.len() >= 7 && bytes[..7].eq_ignore_ascii_case(br"\\wsl$\") {
        &raw[7..]
    } else {
        return None;
    };

    let (distro, tail) = match rest.find(['\\', '/']) {
        Some(idx) => (&rest[..idx], &rest[idx + 1..]),
        None => (rest, ""),
    };

    if distro.is_empty()
        || distro == "."
        || distro == ".."
        || distro.contains([':', '?', '*', '<', '>', '|', '"'])
    {
        return None;
    }

    let mut path = format!("/{distro}");
    if !tail.is_empty() {
        let mut segments = Vec::new();
        for seg in tail.split(['\\', '/']) {
            if seg.is_empty() {
                continue;
            }
            if seg == "." || seg == ".." {
                return None;
            }
            segments.push(seg);
        }
        if !segments.is_empty() {
            path.push('/');
            path.push_str(&segments.join("/"));
        }
    }

    Some(WorkingDirectoryMetadata {
        host: Some("wsl.localhost".to_owned()),
        path,
    })
}

fn parse_progress(rest: &[u8]) -> Option<ProgressState> {
    let mut parts = rest.split(|&b| b == b';');
    let state_bytes = parts.next()?;
    let pct_bytes = parts.next();
    if parts.next().is_some() {
        return None;
    }

    let pct = match pct_bytes {
        None | Some(b"") => None,
        Some(bytes) => Some(parse_percent(bytes)?),
    };

    match state_bytes {
        b"0" => Some(ProgressState::Hidden),
        b"1" => Some(ProgressState::Normal(pct)),
        b"2" => Some(ProgressState::Error(pct)),
        b"3" => Some(ProgressState::Indeterminate),
        b"4" => Some(ProgressState::Paused(pct)),
        _ => None,
    }
}

fn parse_percent(bytes: &[u8]) -> Option<u8> {
    if bytes.is_empty() || !bytes.iter().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let value = std::str::from_utf8(bytes).ok()?.parse::<u8>().ok()?;
    (value <= 100).then_some(value)
}

fn bounded_non_empty_control_free_utf8(bytes: &[u8], limit: usize) -> Option<&str> {
    if bytes.is_empty() || bytes.len() > limit {
        return None;
    }
    let value = std::str::from_utf8(bytes).ok()?;
    (!value.chars().any(char::is_control)).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_progress_states_and_optional_percentages() {
        assert_eq!(parse(b"4;0"), Some(Action::Progress(ProgressState::Hidden)));
        assert_eq!(
            parse(b"4;0;0"),
            Some(Action::Progress(ProgressState::Hidden))
        );
        assert_eq!(
            parse(b"4;1"),
            Some(Action::Progress(ProgressState::Normal(None)))
        );
        assert_eq!(
            parse(b"4;1;"),
            Some(Action::Progress(ProgressState::Normal(None)))
        );
        assert_eq!(
            parse(b"4;1;45"),
            Some(Action::Progress(ProgressState::Normal(Some(45))))
        );
        assert_eq!(
            parse(b"4;2;100"),
            Some(Action::Progress(ProgressState::Error(Some(100))))
        );
        assert_eq!(
            parse(b"4;3"),
            Some(Action::Progress(ProgressState::Indeterminate))
        );
        assert_eq!(
            parse(b"4;3;50"),
            Some(Action::Progress(ProgressState::Indeterminate))
        );
        assert_eq!(
            parse(b"4;4;0"),
            Some(Action::Progress(ProgressState::Paused(Some(0))))
        );
    }

    #[test]
    fn rejects_malformed_progress_without_notification_fallback() {
        for payload in [
            b"4".as_slice(),
            b"4;",
            b"4;5",
            b"4;5;10",
            b"4;1;101",
            b"4;1;-1",
            b"4;1;abc",
            b"4;1;+10",
            b"4;1;10;extra",
            b"4;1;10;",
            b"4;x",
            b"4;0;101",
        ] {
            assert_eq!(parse(payload), None, "must reject {payload:?}");
        }
    }

    #[test]
    fn parses_bounded_notifications_and_rejects_invalid_payloads() {
        assert_eq!(
            parse(b"Build finished"),
            Some(Action::Notification(TerminalNotification {
                title: None,
                body: "Build finished".to_owned(),
            }))
        );
        assert_eq!(
            parse(b"42 tasks done"),
            Some(Action::Notification(TerminalNotification {
                title: None,
                body: "42 tasks done".to_owned(),
            }))
        );

        let exact = vec![b'a'; MAX_MESSAGE_BYTES];
        assert!(matches!(parse(&exact), Some(Action::Notification(_))));
        let over = vec![b'a'; MAX_MESSAGE_BYTES + 1];
        assert_eq!(parse(&over), None);

        assert_eq!(parse(b""), None);
        assert_eq!(parse(b"bad\x07bell"), None);
        assert_eq!(parse(b"bad\nline"), None);
        assert_eq!(parse(b"bad\x00nul"), None);
        assert_eq!(parse(b"\xff\xfe"), None);
        assert_eq!(
            parse(b"99 tasks done"),
            Some(Action::Notification(TerminalNotification {
                title: None,
                body: "99 tasks done".to_owned(),
            }))
        );
    }

    fn wd_change(path: &str) -> Option<Action> {
        Some(Action::WorkingDirectory(
            super::super::osc7::Action::Change(WorkingDirectoryMetadata {
                host: None,
                path: path.to_owned(),
            }),
        ))
    }

    #[test]
    fn parses_osc99_windows_quoted_unquoted_and_posix_paths() {
        assert_eq!(parse(br"9;C:\Users\Alice"), wd_change("/C:/Users/Alice"));
        assert_eq!(parse(b"9;C:/Users/Alice"), wd_change("/C:/Users/Alice"));
        assert_eq!(parse(br"9;C:\"), wd_change("/C:/"));
        assert_eq!(parse(b"9;C:/"), wd_change("/C:/"));
        assert_eq!(parse(br"9;C:\Users\Alice\"), wd_change("/C:/Users/Alice/"));
        assert_eq!(
            parse(br"9;C:\Program Files\My App"),
            wd_change("/C:/Program Files/My App")
        );
        assert_eq!(parse(br"9;C:\a;b\c"), wd_change("/C:/a;b/c"));
        assert_eq!(parse(br"9;C:\100%done"), wd_change("/C:/100%done"));
        assert_eq!(
            parse("9;C:\\项目\\文档".as_bytes()),
            wd_change("/C:/项目/文档")
        );

        assert_eq!(
            parse(br#"9;"C:\Program Files\My App""#),
            wd_change("/C:/Program Files/My App")
        );
        assert_eq!(parse(br#"9;"C:/My;Repo""#), wd_change("/C:/My;Repo"));
        assert_eq!(parse(br#"9;"C:\""#), wd_change("/C:/"));

        assert_eq!(parse(b"9;/home/alice"), wd_change("/home/alice"));
        assert_eq!(parse(br#"9;"/home/my dir""#), wd_change("/home/my dir"));

        assert_eq!(
            parse(b"9;"),
            Some(Action::WorkingDirectory(super::super::osc7::Action::Reset))
        );
    }

    #[test]
    fn enforces_osc99_bounds_and_rejects_malformed_without_notification_fallback() {
        let exact_body = "a".repeat(super::super::osc7::MAX_PATH_BYTES - 3);
        let over_body = "a".repeat(super::super::osc7::MAX_PATH_BYTES - 2);
        let exact_unquoted = format!("9;C:/{exact_body}");
        let over_unquoted = format!("9;C:/{over_body}");
        let exact_quoted = format!("9;\"C:/{exact_body}\"");
        let over_quoted = format!("9;\"C:/{over_body}\"");

        assert!(matches!(
            parse(exact_unquoted.as_bytes()),
            Some(Action::WorkingDirectory(
                super::super::osc7::Action::Change(_)
            ))
        ));
        assert_eq!(parse(over_unquoted.as_bytes()), None);
        assert!(matches!(
            parse(exact_quoted.as_bytes()),
            Some(Action::WorkingDirectory(
                super::super::osc7::Action::Change(_)
            ))
        ));
        assert_eq!(parse(over_quoted.as_bytes()), None);

        for invalid in [
            b"9".as_slice(),
            br#"9;"""#,
            br#"9;"C:\tmp"#,
            br#"9;C:\tmp""#,
            br#"9;C:\a"b"#,
            b"9;C:\\bad\x00path",
            b"9;C:\\bad\x07path",
            b"9;C:\\bad\npath",
            b"9;C:\\bad\x7fpath",
            "9;C:\\bad\u{0080}path".as_bytes(),
            b"9;C:\\\xff",
            br"9;foo\bar",
            br"9;.\foo",
            br"9;..\foo",
            b"9;C:foo",
            b"9;C:",
            br"9;\\server\share",
            b"9;//server/share",
            br"9;\\127.0.0.1\c$",
            br"9;\\wsl.localhost\",
            br"9;\\wsl.localhost\..\evil",
            br"9;\\wsl.localhost\Ubuntu\..\etc",
            br"9;\\wsl.localhost\bad:distro\home",
            br"9;\\?\C:\Windows",
            br"9;\\.\pipe\x",
            b"9;file:///C:/Users",
            br"9;/bad\slash",
        ] {
            assert_eq!(parse(invalid), None, "must reject {invalid:?}");
        }
    }

    #[test]
    fn parses_allowlisted_wsl_unc_paths_only() {
        let wsl_change = |path: &str| {
            Some(Action::WorkingDirectory(
                super::super::osc7::Action::Change(WorkingDirectoryMetadata {
                    host: Some("wsl.localhost".to_owned()),
                    path: path.to_owned(),
                }),
            ))
        };
        assert_eq!(
            parse(br"9;\\wsl.localhost\Ubuntu\home\alice"),
            wsl_change("/Ubuntu/home/alice")
        );
        assert_eq!(
            parse(br"9;\\WSL.LOCALHOST\Ubuntu-24.04"),
            wsl_change("/Ubuntu-24.04")
        );
        assert_eq!(parse(br"9;\\wsl$\Debian\tmp\"), wsl_change("/Debian/tmp"));
        assert_eq!(
            parse(br#"9;"\\wsl.localhost\Ubuntu\home\my dir""#),
            wsl_change("/Ubuntu/home/my dir")
        );
    }
}
