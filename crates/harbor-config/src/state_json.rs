//! Shared lightweight JSON parser/serializer and atomic file helpers for local state files.
//!
//! Keeps state persistence free of extra external JSON dependencies while ensuring
//! consistent RFC 8259 string escaping, UTF-16 surrogate pair decoding, strict number
//! handling, nesting limits, and temp-file + `sync_all` + `persist` atomic writes.

use std::fmt::Write as _;
use std::fs;
use std::io::{ErrorKind, Write as _};
use std::path::Path;

/// Parsed JSON value preserving raw numeric text for exact domain validation and round-tripping.
#[derive(Clone, Debug, PartialEq)]
pub enum JsonValue {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

impl JsonValue {
    /// Returns this value as an unsigned 64-bit integer (rejecting negatives, fractions, and exponents).
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Number(raw) if !raw.starts_with('-') && !raw.contains(['.', 'e', 'E']) => {
                raw.parse::<u64>().ok()
            }
            _ => None,
        }
    }

    /// Returns this value as a signed 32-bit integer (rejecting fractions and exponents).
    pub fn as_i32(&self) -> Option<i32> {
        match self {
            Self::Number(raw) if !raw.contains(['.', 'e', 'E']) => raw.parse::<i32>().ok(),
            _ => None,
        }
    }

    /// Returns this value as a finite 64-bit floating-point number.
    pub fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number(raw) => raw.parse::<f64>().ok().filter(|v| v.is_finite()),
            _ => None,
        }
    }

    /// Returns this value as a boolean.
    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    /// Returns this value as a string slice.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    /// Returns this value as an array slice.
    pub fn as_array(&self) -> Option<&[JsonValue]> {
        match self {
            Self::Array(arr) => Some(arr.as_slice()),
            _ => None,
        }
    }

    /// Returns this value as object key/value pairs.
    pub fn as_object(&self) -> Option<&[(String, JsonValue)]> {
        match self {
            Self::Object(fields) => Some(fields.as_slice()),
            _ => None,
        }
    }

    /// Appends a compact RFC 8259 representation of this value to `out`.
    pub fn push_compact(&self, out: &mut String) {
        match self {
            Self::Null => out.push_str("null"),
            Self::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
            Self::Number(raw) => out.push_str(raw),
            Self::String(s) => push_json_string(out, s),
            Self::Array(items) => {
                out.push('[');
                for (idx, item) in items.iter().enumerate() {
                    if idx > 0 {
                        out.push_str(", ");
                    }
                    item.push_compact(out);
                }
                out.push(']');
            }
            Self::Object(fields) => {
                out.push('{');
                for (idx, (key, val)) in fields.iter().enumerate() {
                    if idx > 0 {
                        out.push_str(", ");
                    }
                    push_json_string(out, key);
                    out.push_str(": ");
                    val.push_compact(out);
                }
                out.push('}');
            }
        }
    }
}

/// Looks up the last occurrence of `key` in an object's field list (standard JSON duplicate-key semantics).
pub fn find_field<'a>(fields: &'a [(String, JsonValue)], key: &str) -> Option<&'a JsonValue> {
    fields.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
}

/// Appends a properly escaped JSON string literal (including surrounding quotes) to `out`.
pub fn push_json_string(out: &mut String, value: &str) {
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0C}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Parses a single JSON value from `source`, rejecting trailing data and nesting beyond `max_depth`.
pub fn parse_json(source: &str, max_depth: usize) -> Result<JsonValue, String> {
    let mut parser = JsonParser {
        bytes: source.as_bytes(),
        pos: 0,
        depth: 0,
        max_depth,
    };
    let value = parser.parse_value()?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        return Err(format!("unexpected trailing data at byte {}", parser.pos));
    }
    Ok(value)
}

/// Reads an optional UTF-8 state file, mapping `NotFound` to `Ok(None)`.
pub fn read_optional_state_file(path: &Path) -> std::io::Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(source) => Ok(Some(source)),
        Err(err) if err.kind() == ErrorKind::NotFound => Ok(None),
        Err(err) => Err(err),
    }
}

/// Atomically writes `payload` to `path` via a sibling temporary file, `sync_all`, and `persist`.
pub fn write_atomic_state_file(
    path: &Path,
    temp_prefix: &str,
    payload: &str,
) -> std::io::Result<()> {
    write_atomic_state_file_with(path, temp_prefix, payload, |_| Ok(()))
}

/// Atomically writes `payload` to `path`, invoking `prepare_staged` on the empty
/// sibling temp file **before** any payload bytes are written (for example, to
/// apply an owner-only DACL prior to writing sensitive data).
pub fn write_atomic_state_file_with(
    path: &Path,
    temp_prefix: &str,
    payload: &str,
    prepare_staged: impl FnOnce(&Path) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let parent = path.parent().ok_or_else(|| {
        std::io::Error::new(
            ErrorKind::InvalidInput,
            format!("state path '{}' has no parent", path.display()),
        )
    })?;
    fs::create_dir_all(parent)?;

    let mut staged = tempfile::Builder::new()
        .prefix(temp_prefix)
        .tempfile_in(parent)?;
    prepare_staged(staged.path())?;
    staged.write_all(payload.as_bytes())?;
    staged.as_file().sync_all()?;
    staged.persist(path).map_err(|err| err.error)?;
    Ok(())
}

/// Appends an optional JSON string value (`"..."` or `null`) to `out`.
pub fn push_optional_json_string(out: &mut String, value: Option<&str>) {
    match value {
        Some(s) => push_json_string(out, s),
        None => out.push_str("null"),
    }
}

/// Extracts an optional string field (`string`, `null`, or missing) from a JSON object slice.
pub fn optional_string_field(
    fields: &[(String, JsonValue)],
    key: &str,
    ctx: &str,
) -> Result<Option<String>, String> {
    match find_field(fields, key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(JsonValue::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("{ctx} field '{key}' must be string or null")),
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
    max_depth: usize,
}

impl<'a> JsonParser<'a> {
    fn skip_ws(&mut self) {
        while let Some(&b) = self.bytes.get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.bytes.get(self.pos).copied()
    }

    fn expect_byte(&mut self, expected: u8) -> Result<(), String> {
        self.skip_ws();
        match self.bytes.get(self.pos).copied() {
            Some(b) if b == expected => {
                self.pos += 1;
                Ok(())
            }
            Some(other) => Err(format!(
                "expected '{}', found '{}'",
                expected as char, other as char
            )),
            None => Err(format!("unexpected EOF looking for '{}'", expected as char)),
        }
    }

    fn parse_value(&mut self) -> Result<JsonValue, String> {
        let Some(b) = self.peek() else {
            return Err("unexpected EOF in JSON value".to_owned());
        };
        match b {
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b'"' => self.parse_string().map(JsonValue::String),
            b't' => self.parse_literal(b"true", JsonValue::Bool(true)),
            b'f' => self.parse_literal(b"false", JsonValue::Bool(false)),
            b'n' => self.parse_literal(b"null", JsonValue::Null),
            b'-' | b'0'..=b'9' => self.parse_number(),
            other => Err(format!("unexpected JSON token '{}'", other as char)),
        }
    }

    fn parse_literal(&mut self, lit: &[u8], val: JsonValue) -> Result<JsonValue, String> {
        if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            Ok(val)
        } else {
            Err(format!("invalid JSON literal at byte {}", self.pos))
        }
    }

    fn parse_number(&mut self) -> Result<JsonValue, String> {
        let start = self.pos;
        if self.bytes.get(self.pos) == Some(&b'-') {
            self.pos += 1;
        }
        match self.bytes.get(self.pos).copied() {
            Some(b'0') => {
                self.pos += 1;
                if self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                    return Err("leading zeros not allowed in JSON integer".to_owned());
                }
            }
            Some(b'1'..=b'9') => {
                while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                    self.pos += 1;
                }
            }
            _ => return Err(format!("invalid JSON number at byte {}", self.pos)),
        }
        if self.bytes.get(self.pos) == Some(&b'.') {
            self.pos += 1;
            if !self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                return Err(format!("invalid JSON fraction at byte {}", self.pos));
            }
            while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                self.pos += 1;
            }
        }
        if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                return Err(format!("invalid JSON exponent at byte {}", self.pos));
            }
            while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                self.pos += 1;
            }
        }
        let raw = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|err| err.to_string())?
            .to_owned();
        Ok(JsonValue::Number(raw))
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.expect_byte(b'"')?;
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = *self
                    .bytes
                    .get(self.pos)
                    .ok_or_else(|| "unterminated escape in JSON string".to_owned())?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{08}'),
                    b'f' => out.push('\u{0C}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if self.bytes.get(self.pos..self.pos + 2) != Some(b"\\u") {
                                return Err("unpaired high UTF-16 surrogate in JSON string".into());
                            }
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err("invalid low UTF-16 surrogate in JSON string".into());
                            }
                            let combined = 0x10000
                                + (((u32::from(code) - 0xD800) << 10) | (u32::from(low) - 0xDC00));
                            let ch = char::from_u32(combined).ok_or_else(|| {
                                "invalid Unicode scalar from surrogates".to_owned()
                            })?;
                            out.push(ch);
                        } else {
                            let ch = char::from_u32(u32::from(code))
                                .ok_or_else(|| "invalid \\uXXXX codepoint".to_owned())?;
                            out.push(ch);
                        }
                    }
                    other => return Err(format!("invalid JSON escape '\\{}'", other as char)),
                }
                continue;
            }
            if b < 0x20 {
                return Err("unescaped control character in JSON string".to_owned());
            }
            let rest = std::str::from_utf8(&self.bytes[self.pos..]).map_err(|e| e.to_string())?;
            let ch = rest
                .chars()
                .next()
                .ok_or_else(|| "unterminated UTF-8 character".to_owned())?;
            out.push(ch);
            self.pos += ch.len_utf8();
        }
        Err("unterminated JSON string".to_owned())
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        let slice = self
            .bytes
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| "truncated \\uXXXX escape".to_owned())?;
        let hex = std::str::from_utf8(slice).map_err(|e| e.to_string())?;
        self.pos += 4;
        u16::from_str_radix(hex, 16).map_err(|e| format!("invalid hex escape '{hex}': {e}"))
    }

    fn parse_array(&mut self) -> Result<JsonValue, String> {
        if self.depth >= self.max_depth {
            return Err("JSON nesting depth exceeds limit".to_owned());
        }
        self.depth += 1;
        let result = self.parse_array_inner();
        self.depth -= 1;
        result
    }

    fn parse_array_inner(&mut self) -> Result<JsonValue, String> {
        self.expect_byte(b'[')?;
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonValue::Array(items));
        }
        loop {
            items.push(self.parse_value()?);
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonValue::Array(items));
                }
                _ => return Err("expected ',' or ']' in JSON array".to_owned()),
            }
        }
    }

    fn parse_object(&mut self) -> Result<JsonValue, String> {
        if self.depth >= self.max_depth {
            return Err("JSON nesting depth exceeds limit".to_owned());
        }
        self.depth += 1;
        let result = self.parse_object_inner();
        self.depth -= 1;
        result
    }

    fn parse_object_inner(&mut self) -> Result<JsonValue, String> {
        self.expect_byte(b'{')?;
        let mut fields = Vec::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonValue::Object(fields));
        }
        loop {
            self.skip_ws();
            let key = self.parse_string()?;
            self.expect_byte(b':')?;
            let value = self.parse_value()?;
            fields.push((key, value));
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonValue::Object(fields));
                }
                _ => return Err("expected ',' or '}' in JSON object".to_owned()),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_escapes_surrogate_pairs_and_numbers() {
        let input = r#"{ "emoji": "\uD83D\uDE00", "ctrl": "a\nb\tc", "neg": -42, "pos": 7, "flt": 0.5, "dup": 1, "dup": 2 }"#;
        let val = parse_json(input, 8).unwrap();
        let fields = val.as_object().unwrap();
        assert_eq!(
            find_field(fields, "emoji").and_then(JsonValue::as_str),
            Some("😀")
        );
        assert_eq!(
            find_field(fields, "ctrl").and_then(JsonValue::as_str),
            Some("a\nb\tc")
        );
        assert_eq!(
            find_field(fields, "neg").and_then(JsonValue::as_i32),
            Some(-42)
        );
        assert_eq!(find_field(fields, "neg").and_then(JsonValue::as_u64), None);
        assert_eq!(
            find_field(fields, "pos").and_then(JsonValue::as_u64),
            Some(7)
        );
        assert_eq!(find_field(fields, "flt").and_then(JsonValue::as_u64), None);
        assert_eq!(find_field(fields, "flt").and_then(JsonValue::as_i32), None);
        assert_eq!(
            find_field(fields, "flt").and_then(JsonValue::as_f64),
            Some(0.5)
        );
        assert_eq!(
            find_field(fields, "dup").and_then(JsonValue::as_u64),
            Some(2)
        );
    }

    #[test]
    fn rejects_invalid_surrogates_numbers_depth_and_trailing_data() {
        assert!(parse_json(r#""\uD83D""#, 8).is_err());
        assert!(parse_json(r#""\uDC00""#, 8).is_err());
        assert!(parse_json("01", 8).is_err());
        assert!(parse_json("1.", 8).is_err());
        assert!(parse_json("1e", 8).is_err());
        assert!(parse_json("true false", 8).is_err());
        assert!(parse_json("[[[]]]", 2).is_err());
        assert!(parse_json("\"\n\"", 8).is_err());
    }

    #[test]
    fn atomic_state_file_round_trip_and_missing_read() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("state.json");
        assert_eq!(read_optional_state_file(&path).unwrap(), None);

        let mut encoded = String::new();
        push_json_string(&mut encoded, "line1\n\"line2\"");
        write_atomic_state_file(&path, ".harbor-test-", &encoded).unwrap();
        assert_eq!(
            read_optional_state_file(&path).unwrap().as_deref(),
            Some(encoded.as_str())
        );
    }
}
