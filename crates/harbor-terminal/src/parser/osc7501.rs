//! Strict-allowlist bounded parser for `OSC 7501;<state>[;<message>]`.

use crate::types::{ProgramStatus, ProgramStatusKind};

const MAX_MESSAGE_BYTES: usize = 256;

/// Parses `OSC 7501` payload following `7501;`.
///
/// Only `running`, `waiting_input`, `idle`, and `error` states are accepted.
/// Unknown states, oversized messages, invalid UTF-8, or control characters are
/// consume-ignored.
pub(super) fn parse(payload: &[u8]) -> Option<ProgramStatus> {
    let (state_bytes, message_bytes) = match payload.iter().position(|&b| b == b';') {
        Some(sep) => (&payload[..sep], Some(&payload[sep + 1..])),
        None => (payload, None),
    };

    let kind = match state_bytes {
        b"running" => ProgramStatusKind::Running,
        b"waiting_input" => ProgramStatusKind::WaitingInput,
        b"idle" => ProgramStatusKind::Idle,
        b"error" => ProgramStatusKind::Error,
        _ => return None,
    };

    let message = match message_bytes {
        None | Some(b"") => None,
        Some(bytes) => Some(bounded_control_free_utf8(bytes, MAX_MESSAGE_BYTES)?.to_owned()),
    };

    Some(ProgramStatus { kind, message })
}

fn bounded_control_free_utf8(bytes: &[u8], limit: usize) -> Option<&str> {
    if bytes.len() > limit {
        return None;
    }
    let value = std::str::from_utf8(bytes).ok()?;
    (!value.chars().any(char::is_control)).then_some(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_allowlisted_states_and_optional_message() {
        for (payload, expected_kind) in [
            (b"running".as_slice(), ProgramStatusKind::Running),
            (b"waiting_input", ProgramStatusKind::WaitingInput),
            (b"idle", ProgramStatusKind::Idle),
            (b"error", ProgramStatusKind::Error),
        ] {
            assert_eq!(
                parse(payload),
                Some(ProgramStatus {
                    kind: expected_kind,
                    message: None,
                })
            );
        }

        assert_eq!(
            parse(b"waiting_input;Approve tool call; rm?"),
            Some(ProgramStatus {
                kind: ProgramStatusKind::WaitingInput,
                message: Some("Approve tool call; rm?".to_owned()),
            })
        );
        assert_eq!(
            parse(b"running;"),
            Some(ProgramStatus {
                kind: ProgramStatusKind::Running,
                message: None,
            })
        );
    }

    #[test]
    fn rejects_unknown_states_control_chars_and_oversized_messages() {
        for payload in [
            b"".as_slice(),
            b"unknown",
            b"RUNNING",
            b"waiting",
            b"state=running",
            b"running;bad\nmsg",
            b"error;bad\x00msg",
            b"idle;bad\x07msg",
            b"waiting_input;\xff",
        ] {
            assert_eq!(parse(payload), None, "must reject {payload:?}");
        }

        let exact = [b"running;".to_vec(), vec![b'm'; MAX_MESSAGE_BYTES]].concat();
        assert!(parse(&exact).is_some());
        let over = [b"running;".to_vec(), vec![b'm'; MAX_MESSAGE_BYTES + 1]].concat();
        assert_eq!(parse(&over), None);
    }
}
