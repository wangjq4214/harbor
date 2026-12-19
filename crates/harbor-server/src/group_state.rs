//! Atomic local JSON persistence for opt-in (`persistent = true`) vertical tab groups.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::path::Path;

use anyhow::{Context as _, Result, anyhow, bail};
use harbor_ipc::protocol::GroupIdDto;

const STATE_SCHEMA_VERSION: u64 = 1;

/// Serializable definition of a persisted vertical tab group.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PersistedTabGroup {
    pub id: GroupIdDto,
    pub name: String,
    pub default_directory: Option<String>,
    pub collapsed: bool,
}

/// Loads persisted tab groups from `path`.
///
/// Missing files yield an empty list silently; unreadable or malformed files log a
/// warning and recover cleanly to an empty list without mutating disk state.
pub(crate) fn load_persisted_groups(path: &Path) -> Vec<PersistedTabGroup> {
    let source = match fs::read_to_string(path) {
        Ok(source) => source,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(err) => {
            tracing::warn!(
                path = %path.display(),
                %err,
                "ignoring unreadable tab-groups state file"
            );
            return Vec::new();
        }
    };

    match parse_persisted_groups(&source) {
        Ok(groups) => groups,
        Err(err) => {
            tracing::warn!(
                path = %path.display(),
                %err,
                "ignoring malformed tab-groups state file"
            );
            Vec::new()
        }
    }
}

/// Atomically writes `groups` as versioned JSON to `path`.
pub(crate) fn save_persisted_groups(path: &Path, groups: &[PersistedTabGroup]) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("tab-groups path '{}' has no parent", path.display()))?;
    fs::create_dir_all(parent)
        .with_context(|| format!("create parent directory for '{}'", path.display()))?;

    let payload = serialize_persisted_groups(groups);
    let mut staged = tempfile::Builder::new()
        .prefix(".harbor-tab-groups-")
        .tempfile_in(parent)
        .with_context(|| format!("stage temp file in '{}'", parent.display()))?;
    staged
        .write_all(payload.as_bytes())
        .and_then(|_| staged.as_file().sync_all())
        .with_context(|| {
            format!(
                "write/sync staged tab-groups state for '{}'",
                path.display()
            )
        })?;
    staged
        .persist(path)
        .map_err(|err| err.error)
        .with_context(|| format!("persist tab-groups state to '{}'", path.display()))?;
    Ok(())
}

fn serialize_persisted_groups(groups: &[PersistedTabGroup]) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{{");
    let _ = writeln!(out, "  \"version\": {STATE_SCHEMA_VERSION},");
    if groups.is_empty() {
        let _ = writeln!(out, "  \"groups\": []");
    } else {
        let _ = writeln!(out, "  \"groups\": [");
        for (idx, group) in groups.iter().enumerate() {
            let _ = writeln!(out, "    {{");
            let _ = writeln!(out, "      \"id\": {},", group.id.0);
            let _ = write!(out, "      \"name\": ");
            push_json_string(&mut out, &group.name);
            let _ = writeln!(out, ",");
            let _ = write!(out, "      \"default_directory\": ");
            match &group.default_directory {
                Some(dir) => push_json_string(&mut out, dir),
                None => out.push_str("null"),
            }
            let _ = writeln!(out, ",");
            let _ = writeln!(out, "      \"collapsed\": {}", group.collapsed);
            let comma = if idx + 1 < groups.len() { "," } else { "" };
            let _ = writeln!(out, "    }}{comma}");
        }
        let _ = writeln!(out, "  ]");
    }
    let _ = writeln!(out, "}}");
    out
}

fn push_json_string(out: &mut String, value: &str) {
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

fn parse_persisted_groups(source: &str) -> Result<Vec<PersistedTabGroup>> {
    let root = parse_json(source)?;
    let fields = match root {
        JsonValue::Object(fields) => fields,
        _ => bail!("root JSON value must be an object"),
    };

    let version = find_field(&fields, "version")
        .and_then(JsonValue::as_u64)
        .ok_or_else(|| anyhow!("missing or invalid integer 'version'"))?;
    if version != STATE_SCHEMA_VERSION {
        bail!("unsupported tab-groups schema version {version}");
    }

    let items = find_field(&fields, "groups")
        .and_then(JsonValue::as_array)
        .ok_or_else(|| anyhow!("missing or invalid 'groups' array"))?;

    let mut seen_ids = HashSet::new();
    let mut parsed = Vec::with_capacity(items.len());
    for item in items {
        let entry = match item {
            JsonValue::Object(fields) => fields,
            _ => bail!("group entry must be an object"),
        };
        let raw_id = find_field(entry, "id")
            .and_then(JsonValue::as_u64)
            .ok_or_else(|| anyhow!("group entry missing integer 'id'"))?;
        if raw_id == 0 || !seen_ids.insert(raw_id) {
            continue;
        }
        let id = GroupIdDto(raw_id);
        let raw_name = find_field(entry, "name")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| anyhow!("group entry missing string 'name'"))?;
        let name = normalize_group_name(raw_name, id);
        let raw_dir = match find_field(entry, "default_directory") {
            None | Some(JsonValue::Null) => None,
            Some(JsonValue::String(raw)) => Some(raw.clone()),
            Some(_) => bail!("group 'default_directory' must be string or null"),
        };
        let default_directory = normalize_group_directory(raw_dir);
        let collapsed = find_field(entry, "collapsed")
            .and_then(JsonValue::as_bool)
            .ok_or_else(|| anyhow!("group entry missing boolean 'collapsed'"))?;

        parsed.push(PersistedTabGroup {
            id,
            name,
            default_directory,
            collapsed,
        });
    }

    Ok(parsed)
}

pub(crate) fn normalize_group_name(raw: &str, id: GroupIdDto) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        format!("Group {}", id.0)
    } else {
        trimmed.to_owned()
    }
}

pub(crate) fn normalize_group_directory(raw: Option<String>) -> Option<String> {
    raw.and_then(|value| {
        let trimmed = value.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    })
}

fn find_field<'a>(fields: &'a [(String, JsonValue)], key: &str) -> Option<&'a JsonValue> {
    fields.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
}

const MAX_JSON_DEPTH: usize = 32;

#[derive(Debug)]
enum JsonValue {
    Null,
    Bool(bool),
    UInt(u64),
    OtherNumber,
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

impl JsonValue {
    fn as_u64(&self) -> Option<u64> {
        match self {
            Self::UInt(n) => Some(*n),
            _ => None,
        }
    }

    fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(b) => Some(*b),
            _ => None,
        }
    }

    fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(s) => Some(s.as_str()),
            _ => None,
        }
    }

    fn as_array(&self) -> Option<&[JsonValue]> {
        match self {
            Self::Array(arr) => Some(arr.as_slice()),
            _ => None,
        }
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
    depth: usize,
}

fn parse_json(source: &str) -> Result<JsonValue> {
    let mut parser = JsonParser {
        bytes: source.as_bytes(),
        pos: 0,
        depth: 0,
    };
    let value = parser.parse_value()?;
    parser.skip_ws();
    if parser.pos != parser.bytes.len() {
        bail!("unexpected trailing data at byte {}", parser.pos);
    }
    Ok(value)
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

    fn expect_byte(&mut self, expected: u8) -> Result<()> {
        self.skip_ws();
        match self.bytes.get(self.pos).copied() {
            Some(b) if b == expected => {
                self.pos += 1;
                Ok(())
            }
            Some(other) => bail!("expected '{}', found '{}'", expected as char, other as char),
            None => bail!("unexpected EOF looking for '{}'", expected as char),
        }
    }

    fn parse_value(&mut self) -> Result<JsonValue> {
        let Some(b) = self.peek() else {
            bail!("unexpected EOF in JSON value");
        };
        match b {
            b'{' => self.parse_object(),
            b'[' => self.parse_array(),
            b'"' => self.parse_string().map(JsonValue::String),
            b't' => self.parse_literal(b"true", JsonValue::Bool(true)),
            b'f' => self.parse_literal(b"false", JsonValue::Bool(false)),
            b'n' => self.parse_literal(b"null", JsonValue::Null),
            b'-' | b'0'..=b'9' => self.parse_number(),
            other => bail!("unexpected JSON token '{}'", other as char),
        }
    }

    fn parse_literal(&mut self, lit: &[u8], val: JsonValue) -> Result<JsonValue> {
        if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            Ok(val)
        } else {
            bail!("invalid JSON literal at byte {}", self.pos);
        }
    }

    fn parse_number(&mut self) -> Result<JsonValue> {
        let start = self.pos;
        let negative = self.bytes.get(self.pos) == Some(&b'-');
        if negative {
            self.pos += 1;
        }
        match self.bytes.get(self.pos).copied() {
            Some(b'0') => {
                self.pos += 1;
                if self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                    bail!("leading zeros not allowed in JSON integer");
                }
            }
            Some(b'1'..=b'9') => {
                while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                    self.pos += 1;
                }
            }
            _ => bail!("invalid JSON number at byte {}", self.pos),
        }
        let mut is_uint = !negative;
        if self.bytes.get(self.pos) == Some(&b'.') {
            is_uint = false;
            self.pos += 1;
            if !self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                bail!("invalid JSON fraction at byte {}", self.pos);
            }
            while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                self.pos += 1;
            }
        }
        if matches!(self.bytes.get(self.pos), Some(b'e' | b'E')) {
            is_uint = false;
            self.pos += 1;
            if matches!(self.bytes.get(self.pos), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            if !self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                bail!("invalid JSON exponent at byte {}", self.pos);
            }
            while self.bytes.get(self.pos).is_some_and(u8::is_ascii_digit) {
                self.pos += 1;
            }
        }
        if is_uint {
            let slice = std::str::from_utf8(&self.bytes[start..self.pos])?;
            if let Ok(value) = slice.parse::<u64>() {
                return Ok(JsonValue::UInt(value));
            }
        }
        Ok(JsonValue::OtherNumber)
    }

    fn parse_string(&mut self) -> Result<String> {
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
                    .ok_or_else(|| anyhow!("unterminated escape in JSON string"))?;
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
                                bail!("unpaired high UTF-16 surrogate in JSON string");
                            }
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                bail!("invalid low UTF-16 surrogate in JSON string");
                            }
                            let combined = 0x10000
                                + (((u32::from(code) - 0xD800) << 10) | (u32::from(low) - 0xDC00));
                            let ch = char::from_u32(combined)
                                .ok_or_else(|| anyhow!("invalid Unicode scalar from surrogates"))?;
                            out.push(ch);
                        } else {
                            let ch = char::from_u32(u32::from(code))
                                .ok_or_else(|| anyhow!("invalid \\uXXXX codepoint"))?;
                            out.push(ch);
                        }
                    }
                    other => bail!("invalid JSON escape '\\{}'", other as char),
                }
                continue;
            }
            if b < 0x20 {
                bail!("unescaped control character in JSON string");
            }
            let rest = std::str::from_utf8(&self.bytes[self.pos..])?;
            let ch = rest
                .chars()
                .next()
                .ok_or_else(|| anyhow!("unterminated UTF-8 character"))?;
            out.push(ch);
            self.pos += ch.len_utf8();
        }
        bail!("unterminated JSON string")
    }

    fn parse_hex4(&mut self) -> Result<u16> {
        let slice = self
            .bytes
            .get(self.pos..self.pos + 4)
            .ok_or_else(|| anyhow!("truncated \\uXXXX escape"))?;
        let hex = std::str::from_utf8(slice)?;
        self.pos += 4;
        u16::from_str_radix(hex, 16).with_context(|| format!("invalid hex escape '{hex}'"))
    }

    fn parse_array(&mut self) -> Result<JsonValue> {
        if self.depth >= MAX_JSON_DEPTH {
            bail!("JSON nesting depth exceeds limit");
        }
        self.depth += 1;
        let result = self.parse_array_inner();
        self.depth -= 1;
        result
    }

    fn parse_array_inner(&mut self) -> Result<JsonValue> {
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
                _ => bail!("expected ',' or ']' in JSON array"),
            }
        }
    }

    fn parse_object(&mut self) -> Result<JsonValue> {
        if self.depth >= MAX_JSON_DEPTH {
            bail!("JSON nesting depth exceeds limit");
        }
        self.depth += 1;
        let result = self.parse_object_inner();
        self.depth -= 1;
        result
    }

    fn parse_object_inner(&mut self) -> Result<JsonValue> {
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
                _ => bail!("expected ',' or '}}' in JSON object"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_groups_with_special_paths_quotes_unicode_and_order() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("nested").join("tab-groups.json");

        let groups = vec![
            PersistedTabGroup {
                id: GroupIdDto(2),
                name: "Work \"Main\" — 港口".to_owned(),
                default_directory: Some(r"D:\Code\harbor\sub\dir".to_owned()),
                collapsed: false,
            },
            PersistedTabGroup {
                id: GroupIdDto(5),
                name: "Scratch\tLine".to_owned(),
                default_directory: None,
                collapsed: true,
            },
        ];

        save_persisted_groups(&path, &groups).unwrap();
        let loaded = load_persisted_groups(&path);
        assert_eq!(loaded, groups);

        // Overwriting atomically leaves no stray temp files beside tab-groups.json.
        save_persisted_groups(&path, &groups[..1]).unwrap();
        let loaded2 = load_persisted_groups(&path);
        assert_eq!(loaded2, &groups[..1]);
        let entries: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].file_name(), "tab-groups.json");
    }

    #[test]
    fn missing_and_corrupted_state_files_recover_to_empty_without_panicking() {
        let temp = tempfile::tempdir().unwrap();
        let missing = temp.path().join("absent.json");
        assert!(load_persisted_groups(&missing).is_empty());

        for bad in [
            b"{not valid json".as_slice(),
            br#"{"version":99,"groups":[]}"#,
            br#"{"version":1,"groups":"oops"}"#,
            br#"{"version":1,"groups":[{"id":1,"name":"x","collapsed":false}]} trailing"#,
            b"\xff\xfe\x00\x01",
        ] {
            let corrupt = temp.path().join("corrupt.json");
            fs::write(&corrupt, bad).unwrap();
            assert!(load_persisted_groups(&corrupt).is_empty());
        }
    }

    #[test]
    fn deduplicates_ids_ignores_zero_and_normalizes_blank_names_and_dirs() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("tab-groups.json");
        fs::write(
            &path,
            r#"{
  "version": 1,
  "groups": [
    { "id": 0, "name": "Zero", "default_directory": null, "collapsed": false },
    { "id": 3, "name": "  ", "default_directory": "  ", "collapsed": true },
    { "id": 3, "name": "Duplicate", "default_directory": "~", "collapsed": false },
    { "id": 7, "name": "  Alpha \uD83D\uDE80 ", "default_directory": "~/alpha", "collapsed": false }
  ]
}"#,
        )
        .unwrap();

        let loaded = load_persisted_groups(&path);
        assert_eq!(
            loaded,
            vec![
                PersistedTabGroup {
                    id: GroupIdDto(3),
                    name: "Group 3".to_owned(),
                    default_directory: None,
                    collapsed: true,
                },
                PersistedTabGroup {
                    id: GroupIdDto(7),
                    name: "Alpha 🚀".to_owned(),
                    default_directory: Some("~/alpha".to_owned()),
                    collapsed: false,
                },
            ]
        );
    }

    #[test]
    fn skips_unknown_negative_and_float_fields_and_rejects_excessive_nesting() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("tab-groups.json");
        fs::write(
            &path,
            r#"{
  "version": 1,
  "extra_float": -12.5e+2,
  "groups": [
    { "id": 1, "name": "Dev", "default_directory": null, "collapsed": false, "order": -1 }
  ]
}"#,
        )
        .unwrap();
        let loaded = load_persisted_groups(&path);
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].name, "Dev");

        let deep = format!(
            "{}{}",
            "[".repeat(MAX_JSON_DEPTH + 4),
            "]".repeat(MAX_JSON_DEPTH + 4)
        );
        assert!(parse_json(&deep).is_err());
    }
}
