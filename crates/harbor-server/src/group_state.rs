//! Atomic local JSON persistence for opt-in (`persistent = true`) vertical tab groups.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::Path;

use anyhow::{Context as _, Result, anyhow, bail};
use harbor_config::state_json::{
    JsonValue, find_field, optional_string_field, parse_json, push_json_string,
    push_optional_json_string, read_optional_state_file, write_atomic_state_file,
};
use harbor_ipc::protocol::{GroupIdDto, TabColorTagDto};

const STATE_SCHEMA_VERSION: u64 = 1;
const MAX_JSON_DEPTH: usize = 32;

/// Serializable definition of a persisted vertical tab group.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PersistedTabGroup {
    pub id: GroupIdDto,
    pub name: String,
    pub default_directory: Option<String>,
    pub color_tag: Option<TabColorTagDto>,
    pub collapsed: bool,
}

/// Loads persisted tab groups from `path`.
///
/// Missing files yield an empty list silently; unreadable or malformed files log a
/// warning and recover cleanly to an empty list without mutating disk state.
pub(crate) fn load_persisted_groups(path: &Path) -> Vec<PersistedTabGroup> {
    let source = match read_optional_state_file(path) {
        Ok(Some(source)) => source,
        Ok(None) => return Vec::new(),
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
    let payload = serialize_persisted_groups(groups);
    write_atomic_state_file(path, ".harbor-tab-groups-", &payload)
        .with_context(|| format!("persist tab-groups state to '{}'", path.display()))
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
            push_optional_json_string(&mut out, group.default_directory.as_deref());
            let _ = writeln!(out, ",");
            let _ = write!(out, "      \"color_tag\": ");
            push_optional_json_string(&mut out, group.color_tag.map(TabColorTagDto::as_str));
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

fn parse_persisted_groups(source: &str) -> Result<Vec<PersistedTabGroup>> {
    let root = parse_json(source, MAX_JSON_DEPTH).map_err(|err| anyhow!(err))?;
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
        let raw_dir =
            optional_string_field(entry, "default_directory", "group").map_err(|e| anyhow!(e))?;
        let default_directory = normalize_group_directory(raw_dir);
        let color_tag = optional_string_field(entry, "color_tag", "group")
            .map_err(|e| anyhow!(e))?
            .as_deref()
            .and_then(TabColorTagDto::from_str_name);
        let collapsed = find_field(entry, "collapsed")
            .and_then(JsonValue::as_bool)
            .ok_or_else(|| anyhow!("group entry missing boolean 'collapsed'"))?;

        parsed.push(PersistedTabGroup {
            id,
            name,
            default_directory,
            color_tag,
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

pub(crate) fn trim_non_empty(raw: Option<String>) -> Option<String> {
    raw.and_then(|value| {
        let trimmed = value.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    })
}

pub(crate) fn normalize_group_directory(raw: Option<String>) -> Option<String> {
    trim_non_empty(raw)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn round_trips_groups_with_special_paths_quotes_unicode_and_order() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("nested").join("tab-groups.json");

        let groups = vec![
            PersistedTabGroup {
                id: GroupIdDto(2),
                name: "Work \"Main\" — 港口".to_owned(),
                default_directory: Some(r"D:\Code\harbor\sub\dir".to_owned()),
                color_tag: Some(TabColorTagDto::Blue),
                collapsed: false,
            },
            PersistedTabGroup {
                id: GroupIdDto(5),
                name: "Scratch\tLine".to_owned(),
                default_directory: None,
                color_tag: None,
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
                    color_tag: None,
                    collapsed: true,
                },
                PersistedTabGroup {
                    id: GroupIdDto(7),
                    name: "Alpha 🚀".to_owned(),
                    default_directory: Some("~/alpha".to_owned()),
                    color_tag: None,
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
        assert!(parse_json(&deep, MAX_JSON_DEPTH).is_err());
    }
}
