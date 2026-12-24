//! Bounded parser for `OSC 777;notify;<title>;<body>` terminal notifications.

use crate::events::TerminalNotification;

const MAX_TITLE_BYTES: usize = 256;
const MAX_BODY_BYTES: usize = 1024;
pub(super) const MAX_EXTENSION_BYTES: usize = 4096;

/// Returns a bounded copy of a non-`notify;` `OSC 777` extension payload.
pub(super) fn parse_extension(payload: &[u8]) -> Option<Vec<u8>> {
    (!payload.is_empty() && payload.len() <= MAX_EXTENSION_BYTES).then(|| payload.to_vec())
}

/// Parses the slice following `777;notify;`.
///
/// Semicolons inside `<body>` are preserved. Invalid UTF-8, control characters,
/// empty bodies, missing separators, or oversized titles/bodies are consume-ignored.
pub(super) fn parse_notify(rest: &[u8]) -> Option<TerminalNotification> {
    let separator = rest.iter().position(|&b| b == b';')?;
    let (title_bytes, body_with_sep) = rest.split_at(separator);
    let body_bytes = &body_with_sep[1..];

    let title = if title_bytes.is_empty() {
        None
    } else {
        Some(bounded_control_free_utf8(title_bytes, MAX_TITLE_BYTES)?.to_owned())
    };
    if body_bytes.is_empty() {
        return None;
    }
    let body = bounded_control_free_utf8(body_bytes, MAX_BODY_BYTES)?.to_owned();

    Some(TerminalNotification { title, body })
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
    fn parses_notify_and_preserves_body_semicolons() {
        assert_eq!(
            parse_notify(b"Agent;Need approval; press y"),
            Some(TerminalNotification {
                title: Some("Agent".to_owned()),
                body: "Need approval; press y".to_owned(),
            })
        );
        assert_eq!(
            parse_notify(b";Done"),
            Some(TerminalNotification {
                title: None,
                body: "Done".to_owned(),
            })
        );
    }

    #[test]
    fn rejects_invalid_and_oversized_notify_payloads() {
        assert_eq!(parse_notify(b"no-separator"), None);
        assert_eq!(parse_notify(b"title;"), None);
        assert_eq!(parse_notify(b";"), None);
        assert_eq!(parse_notify(b"bad\ntitle;body"), None);
        assert_eq!(parse_notify(b"title;bad\x00body"), None);
        assert_eq!(parse_notify(b"title;bad\x1bbody"), None);
        assert_eq!(parse_notify(b"\xff;body"), None);
        assert_eq!(parse_notify(b"title;\xff"), None);

        let exact_title = [vec![b't'; MAX_TITLE_BYTES], b";ok".to_vec()].concat();
        assert!(parse_notify(&exact_title).is_some());
        let over_title = [vec![b't'; MAX_TITLE_BYTES + 1], b";ok".to_vec()].concat();
        assert_eq!(parse_notify(&over_title), None);

        let exact_body = [b"t;".to_vec(), vec![b'b'; MAX_BODY_BYTES]].concat();
        assert!(parse_notify(&exact_body).is_some());
        let over_body = [b"t;".to_vec(), vec![b'b'; MAX_BODY_BYTES + 1]].concat();
        assert_eq!(parse_notify(&over_body), None);
    }

    #[test]
    fn bounds_osc777_extension_payloads() {
        assert_eq!(parse_extension(b""), None);
        assert_eq!(parse_extension(b"vendor;ok"), Some(b"vendor;ok".to_vec()));
        let exact = vec![b'x'; MAX_EXTENSION_BYTES];
        assert_eq!(parse_extension(&exact), Some(exact));
        let oversized = vec![b'x'; MAX_EXTENSION_BYTES + 1];
        assert_eq!(parse_extension(&oversized), None);
    }
}
