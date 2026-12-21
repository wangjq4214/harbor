//! Bounded parser for `OSC 9;4` progress indicators and `OSC 9` notifications.
//!
//! `OSC 9;4` and `OSC 9;4;...` are strictly reserved for progress reporting;
//! malformed `9;4;...` payloads are consume-ignored and never fall back to a
//! notification message.

use crate::{ProgressState, TerminalNotification};

const MAX_MESSAGE_BYTES: usize = 1024;

#[derive(Debug, Eq, PartialEq)]
pub(super) enum Action {
    Progress(ProgressState),
    Notification(TerminalNotification),
}

pub(super) fn parse(payload: &[u8]) -> Option<Action> {
    if payload == b"4" || payload.starts_with(b"4;") {
        let rest = payload.strip_prefix(b"4;").unwrap_or_default();
        return parse_progress(rest).map(Action::Progress);
    }

    let message = bounded_non_empty_control_free_utf8(payload, MAX_MESSAGE_BYTES)?;
    Some(Action::Notification(TerminalNotification {
        title: None,
        body: message.to_owned(),
    }))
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
    }
}
