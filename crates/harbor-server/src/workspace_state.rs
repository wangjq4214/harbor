//! Atomic local JSON persistence for opt-in workspace layout and launch metadata.
//!
//! Deliberately excludes resolved environment variables, secrets, command history,
//! and `broadcast_input`. Reserves an optional opaque `resume` slot per pane for
//! future authenticated OSC 7577 descriptors (#292), ignored during restoration.

use std::collections::HashSet;
use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::path::Path;

use anyhow::{Context as _, Result, anyhow, bail};
use harbor_config::{SPLIT_RATIO_MAX, SPLIT_RATIO_MIN};
use harbor_ipc::protocol::{GroupIdDto, PaneIdDto, RailItemDto, SplitAxisDto, TabIdDto};

use crate::group_state::{normalize_group_directory, normalize_group_name};

const STATE_SCHEMA_VERSION: u64 = 1;
const MAX_JSON_DEPTH: usize = 64;

/// Versioned snapshot of server-owned workspace layout and safe launch metadata.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct PersistedWorkspace {
    pub groups: Vec<PersistedWorkspaceGroup>,
    pub rail_order: Vec<RailItemDto>,
    pub tabs: Vec<PersistedTab>,
    pub active_tab: Option<TabIdDto>,
}

/// Serializable definition of a tab group (persistent or temporary with open tabs).
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PersistedWorkspaceGroup {
    pub id: GroupIdDto,
    pub name: String,
    pub default_directory: Option<String>,
    pub collapsed: bool,
    pub persistent: bool,
}

/// Serializable tab topology and pane metadata (`broadcast_input` intentionally omitted).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PersistedTab {
    pub id: TabIdDto,
    pub group_id: Option<GroupIdDto>,
    pub focused_pane: PaneIdDto,
    pub maximized_pane: Option<PaneIdDto>,
    pub tree: PersistedPaneNode,
    pub panes: Vec<PersistedPane>,
}

/// Recursive binary pane split tree using validated split ratios.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PersistedPaneNode {
    Leaf {
        pane_id: PaneIdDto,
    },
    Split {
        axis: SplitAxisDto,
        ratio: f32,
        first: Box<PersistedPaneNode>,
        second: Box<PersistedPaneNode>,
    },
}

/// Per-pane launch metadata excluding environment variables, secrets, and history.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PersistedPane {
    pub id: PaneIdDto,
    pub profile_id: Option<String>,
    pub cwd: Option<String>,
    /// Reserved optional slot for future authenticated OSC 7577 descriptors (#292).
    /// Preserved verbatim across round-trips but never parsed or executed here.
    pub resume: Option<ReservedJson>,
}

/// Opaque JSON value preserved in the reserved `resume` extension slot.
#[derive(Clone, Debug, PartialEq)]
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) enum ReservedJson {
    Null,
    Bool(bool),
    Number(String),
    String(String),
    Array(Vec<ReservedJson>),
    Object(Vec<(String, ReservedJson)>),
}

/// Loads and validates a persisted workspace snapshot from `path`.
///
/// Missing files yield `None` silently; unreadable or invalid files log a warning
/// and yield `None` without mutating disk state.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn load_persisted_workspace(path: &Path) -> Option<PersistedWorkspace> {
    let source = match fs::read_to_string(path) {
        Ok(source) => source,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return None,
        Err(err) => {
            tracing::warn!(
                path = %path.display(),
                %err,
                "ignoring unreadable workspace state file"
            );
            return None;
        }
    };

    match parse_persisted_workspace(&source) {
        Ok(workspace) => Some(workspace),
        Err(err) => {
            tracing::warn!(
                path = %path.display(),
                %err,
                "ignoring invalid workspace state file"
            );
            None
        }
    }
}

/// Atomically writes `workspace` as versioned JSON to `path`.
pub(crate) fn save_persisted_workspace(path: &Path, workspace: &PersistedWorkspace) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("workspace state path '{}' has no parent", path.display()))?;
    fs::create_dir_all(parent)
        .with_context(|| format!("create parent directory for '{}'", path.display()))?;

    let payload = serialize_persisted_workspace(workspace);
    let mut staged = tempfile::Builder::new()
        .prefix(".harbor-workspace-state-")
        .tempfile_in(parent)
        .with_context(|| format!("stage temp file in '{}'", parent.display()))?;
    staged
        .write_all(payload.as_bytes())
        .and_then(|_| staged.as_file().sync_all())
        .with_context(|| format!("write/sync staged workspace state for '{}'", path.display()))?;
    staged
        .persist(path)
        .map_err(|err| err.error)
        .with_context(|| format!("persist workspace state to '{}'", path.display()))?;
    Ok(())
}

fn serialize_persisted_workspace(workspace: &PersistedWorkspace) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{{");
    let _ = writeln!(out, "  \"version\": {STATE_SCHEMA_VERSION},");

    // groups
    if workspace.groups.is_empty() {
        let _ = writeln!(out, "  \"groups\": [],");
    } else {
        let _ = writeln!(out, "  \"groups\": [");
        for (idx, group) in workspace.groups.iter().enumerate() {
            let _ = writeln!(out, "    {{");
            let _ = writeln!(out, "      \"id\": {},", group.id.0);
            let _ = write!(out, "      \"name\": ");
            push_json_string(&mut out, &group.name);
            let _ = writeln!(out, ",");
            let _ = write!(out, "      \"default_directory\": ");
            push_opt_string(&mut out, group.default_directory.as_deref());
            let _ = writeln!(out, ",");
            let _ = writeln!(out, "      \"collapsed\": {},", group.collapsed);
            let _ = writeln!(out, "      \"persistent\": {}", group.persistent);
            let comma = if idx + 1 < workspace.groups.len() {
                ","
            } else {
                ""
            };
            let _ = writeln!(out, "    }}{comma}");
        }
        let _ = writeln!(out, "  ],");
    }

    // rail_order
    if workspace.rail_order.is_empty() {
        let _ = writeln!(out, "  \"rail_order\": [],");
    } else {
        let _ = writeln!(out, "  \"rail_order\": [");
        for (idx, item) in workspace.rail_order.iter().enumerate() {
            let (kind, id) = match *item {
                RailItemDto::Tab(tid) => ("tab", tid.0),
                RailItemDto::Group(gid) => ("group", gid.0),
            };
            let comma = if idx + 1 < workspace.rail_order.len() {
                ","
            } else {
                ""
            };
            let _ = writeln!(out, "    {{ \"type\": \"{kind}\", \"id\": {id} }}{comma}");
        }
        let _ = writeln!(out, "  ],");
    }

    // tabs
    if workspace.tabs.is_empty() {
        let _ = writeln!(out, "  \"tabs\": [],");
    } else {
        let _ = writeln!(out, "  \"tabs\": [");
        for (idx, tab) in workspace.tabs.iter().enumerate() {
            let _ = writeln!(out, "    {{");
            let _ = writeln!(out, "      \"id\": {},", tab.id.0);
            let _ = write!(out, "      \"group_id\": ");
            match tab.group_id {
                Some(gid) => {
                    let _ = write!(out, "{}", gid.0);
                }
                None => out.push_str("null"),
            }
            let _ = writeln!(out, ",");
            let _ = writeln!(out, "      \"focused_pane\": {},", tab.focused_pane.0);
            let _ = write!(out, "      \"maximized_pane\": ");
            match tab.maximized_pane {
                Some(pid) => {
                    let _ = write!(out, "{}", pid.0);
                }
                None => out.push_str("null"),
            }
            let _ = writeln!(out, ",");
            let _ = write!(out, "      \"tree\": ");
            push_pane_node(&mut out, &tab.tree, 3);
            let _ = writeln!(out, ",");
            let _ = writeln!(out, "      \"panes\": [");
            for (pidx, pane) in tab.panes.iter().enumerate() {
                let _ = writeln!(out, "        {{");
                let _ = writeln!(out, "          \"id\": {},", pane.id.0);
                let _ = write!(out, "          \"profile_id\": ");
                push_opt_string(&mut out, pane.profile_id.as_deref());
                let _ = writeln!(out, ",");
                let _ = write!(out, "          \"cwd\": ");
                push_opt_string(&mut out, pane.cwd.as_deref());
                if let Some(resume) = &pane.resume {
                    let _ = writeln!(out, ",");
                    let _ = write!(out, "          \"resume\": ");
                    push_reserved_json(&mut out, resume);
                    let _ = writeln!(out);
                } else {
                    let _ = writeln!(out);
                }
                let pcomma = if pidx + 1 < tab.panes.len() { "," } else { "" };
                let _ = writeln!(out, "        }}{pcomma}");
            }
            let _ = writeln!(out, "      ]");
            let comma = if idx + 1 < workspace.tabs.len() {
                ","
            } else {
                ""
            };
            let _ = writeln!(out, "    }}{comma}");
        }
        let _ = writeln!(out, "  ],");
    }

    // active_tab
    let _ = write!(out, "  \"active_tab\": ");
    match workspace.active_tab {
        Some(tid) => {
            let _ = writeln!(out, "{}", tid.0);
        }
        None => {
            let _ = writeln!(out, "null");
        }
    }
    let _ = writeln!(out, "}}");
    out
}

fn push_pane_node(out: &mut String, node: &PersistedPaneNode, indent: usize) {
    match node {
        PersistedPaneNode::Leaf { pane_id } => {
            let _ = write!(out, "{{ \"type\": \"leaf\", \"pane_id\": {} }}", pane_id.0);
        }
        PersistedPaneNode::Split {
            axis,
            ratio,
            first,
            second,
        } => {
            let axis_name = match axis {
                SplitAxisDto::Horizontal => "horizontal",
                SplitAxisDto::Vertical => "vertical",
            };
            let pad = "  ".repeat(indent);
            let child_pad = "  ".repeat(indent + 1);
            let clamped = if ratio.is_finite() {
                ratio.clamp(SPLIT_RATIO_MIN, SPLIT_RATIO_MAX)
            } else {
                0.5
            };
            let _ = writeln!(out, "{{");
            let _ = writeln!(out, "{child_pad}\"type\": \"split\",");
            let _ = writeln!(out, "{child_pad}\"axis\": \"{axis_name}\",");
            let _ = writeln!(out, "{child_pad}\"ratio\": {clamped},");
            let _ = write!(out, "{child_pad}\"first\": ");
            push_pane_node(out, first, indent + 1);
            let _ = writeln!(out, ",");
            let _ = write!(out, "{child_pad}\"second\": ");
            push_pane_node(out, second, indent + 1);
            let _ = writeln!(out);
            let _ = write!(out, "{pad}}}");
        }
    }
}

fn push_opt_string(out: &mut String, value: Option<&str>) {
    match value {
        Some(s) => push_json_string(out, s),
        None => out.push_str("null"),
    }
}

fn push_reserved_json(out: &mut String, value: &ReservedJson) {
    match value {
        ReservedJson::Null => out.push_str("null"),
        ReservedJson::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        ReservedJson::Number(raw) => out.push_str(raw),
        ReservedJson::String(s) => push_json_string(out, s),
        ReservedJson::Array(items) => {
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push_str(", ");
                }
                push_reserved_json(out, item);
            }
            out.push(']');
        }
        ReservedJson::Object(fields) => {
            out.push('{');
            for (idx, (key, val)) in fields.iter().enumerate() {
                if idx > 0 {
                    out.push_str(", ");
                }
                push_json_string(out, key);
                out.push_str(": ");
                push_reserved_json(out, val);
            }
            out.push('}');
        }
    }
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

fn parse_persisted_workspace(source: &str) -> Result<PersistedWorkspace> {
    let root = parse_json(source)?;
    let fields = match root {
        JsonValue::Object(fields) => fields,
        _ => bail!("root JSON value must be an object"),
    };

    let version = find_field(&fields, "version")
        .and_then(JsonValue::as_u64)
        .ok_or_else(|| anyhow!("missing or invalid integer 'version'"))?;
    if version != STATE_SCHEMA_VERSION {
        bail!("unsupported workspace state schema version {version}");
    }

    // Parse groups
    let group_items = find_field(&fields, "groups")
        .and_then(JsonValue::as_array)
        .ok_or_else(|| anyhow!("missing or invalid 'groups' array"))?;
    let mut group_ids = HashSet::with_capacity(group_items.len());
    let mut groups = Vec::with_capacity(group_items.len());
    for item in group_items {
        let entry = item
            .as_object()
            .ok_or_else(|| anyhow!("group entry must be an object"))?;
        let raw_id = require_nonzero_u64(entry, "id", "group")?;
        if !group_ids.insert(raw_id) {
            bail!("duplicate group id {raw_id}");
        }
        let id = GroupIdDto(raw_id);
        let raw_name = find_field(entry, "name")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| anyhow!("group {raw_id} missing string 'name'"))?;
        let default_directory = optional_string(entry, "default_directory", "group")?;
        let collapsed = find_field(entry, "collapsed")
            .and_then(JsonValue::as_bool)
            .ok_or_else(|| anyhow!("group {raw_id} missing boolean 'collapsed'"))?;
        let persistent = find_field(entry, "persistent")
            .and_then(JsonValue::as_bool)
            .ok_or_else(|| anyhow!("group {raw_id} missing boolean 'persistent'"))?;

        groups.push(PersistedWorkspaceGroup {
            id,
            name: normalize_group_name(raw_name, id),
            default_directory: normalize_group_directory(default_directory),
            collapsed,
            persistent,
        });
    }

    // Parse tabs and panes
    let tab_items = find_field(&fields, "tabs")
        .and_then(JsonValue::as_array)
        .ok_or_else(|| anyhow!("missing or invalid 'tabs' array"))?;
    let mut tab_ids = HashSet::with_capacity(tab_items.len());
    let mut ungrouped_tab_ids = HashSet::new();
    let mut global_pane_ids = HashSet::new();
    let mut tabs = Vec::with_capacity(tab_items.len());

    for item in tab_items {
        let entry = item
            .as_object()
            .ok_or_else(|| anyhow!("tab entry must be an object"))?;
        let raw_tab_id = require_nonzero_u64(entry, "id", "tab")?;
        if !tab_ids.insert(raw_tab_id) {
            bail!("duplicate tab id {raw_tab_id}");
        }
        let tab_id = TabIdDto(raw_tab_id);

        let group_id = match find_field(entry, "group_id") {
            None | Some(JsonValue::Null) => None,
            Some(val) => {
                let raw_gid = val
                    .as_u64()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| anyhow!("tab {raw_tab_id} has invalid 'group_id'"))?;
                if !group_ids.contains(&raw_gid) {
                    bail!("tab {raw_tab_id} references unknown group_id {raw_gid}");
                }
                Some(GroupIdDto(raw_gid))
            }
        };
        if group_id.is_none() {
            ungrouped_tab_ids.insert(raw_tab_id);
        }

        let pane_items = find_field(entry, "panes")
            .and_then(JsonValue::as_array)
            .ok_or_else(|| anyhow!("tab {raw_tab_id} missing 'panes' array"))?;
        if pane_items.is_empty() {
            bail!("tab {raw_tab_id} must contain at least one pane");
        }
        let mut tab_pane_ids = HashSet::with_capacity(pane_items.len());
        let mut panes = Vec::with_capacity(pane_items.len());
        for pitem in pane_items {
            let pentry = pitem
                .as_object()
                .ok_or_else(|| anyhow!("pane entry in tab {raw_tab_id} must be an object"))?;
            let raw_pid = require_nonzero_u64(pentry, "id", "pane")?;
            if !global_pane_ids.insert(raw_pid) {
                bail!("duplicate pane id {raw_pid}");
            }
            tab_pane_ids.insert(raw_pid);
            let profile_id = normalize_nonempty(optional_string(pentry, "profile_id", "pane")?);
            let cwd = normalize_nonempty(optional_string(pentry, "cwd", "pane")?);
            let resume = match find_field(pentry, "resume") {
                None | Some(JsonValue::Null) => None,
                Some(value) => Some(value.to_reserved()),
            };
            panes.push(PersistedPane {
                id: PaneIdDto(raw_pid),
                profile_id,
                cwd,
                resume,
            });
        }

        let raw_focused = require_nonzero_u64(entry, "focused_pane", "tab")?;
        if !tab_pane_ids.contains(&raw_focused) {
            bail!("tab {raw_tab_id} focused_pane {raw_focused} is not in tab panes");
        }
        let maximized_pane = match find_field(entry, "maximized_pane") {
            None | Some(JsonValue::Null) => None,
            Some(val) => {
                let raw_mid = val
                    .as_u64()
                    .filter(|&n| n > 0)
                    .ok_or_else(|| anyhow!("tab {raw_tab_id} has invalid 'maximized_pane'"))?;
                if !tab_pane_ids.contains(&raw_mid) {
                    bail!("tab {raw_tab_id} maximized_pane {raw_mid} is not in tab panes");
                }
                Some(PaneIdDto(raw_mid))
            }
        };

        let tree_val =
            find_field(entry, "tree").ok_or_else(|| anyhow!("tab {raw_tab_id} missing 'tree'"))?;
        let tree = parse_pane_node(tree_val)?;
        let mut leaf_ids = HashSet::with_capacity(panes.len());
        validate_tree_leaves(&tree, &tab_pane_ids, &mut leaf_ids, raw_tab_id)?;
        if leaf_ids.len() != tab_pane_ids.len() {
            bail!("tab {raw_tab_id} tree leaves do not cover all panes");
        }

        tabs.push(PersistedTab {
            id: tab_id,
            group_id,
            focused_pane: PaneIdDto(raw_focused),
            maximized_pane,
            tree,
            panes,
        });
    }

    // Parse rail_order
    let rail_items = find_field(&fields, "rail_order")
        .and_then(JsonValue::as_array)
        .ok_or_else(|| anyhow!("missing or invalid 'rail_order' array"))?;
    let mut seen_rail: HashSet<(u8, u64)> = HashSet::with_capacity(rail_items.len());
    let mut rail_order = Vec::with_capacity(rail_items.len());
    for item in rail_items {
        let entry = item
            .as_object()
            .ok_or_else(|| anyhow!("rail_order entry must be an object"))?;
        let kind = find_field(entry, "type")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| anyhow!("rail_order entry missing string 'type'"))?;
        let raw_id = require_nonzero_u64(entry, "id", "rail_order")?;
        let (key, rail_item) = match kind {
            "tab" => {
                if !ungrouped_tab_ids.contains(&raw_id) {
                    bail!("rail_order references unknown or grouped tab id {raw_id}");
                }
                ((0u8, raw_id), RailItemDto::Tab(TabIdDto(raw_id)))
            }
            "group" => {
                if !group_ids.contains(&raw_id) {
                    bail!("rail_order references unknown group id {raw_id}");
                }
                ((1u8, raw_id), RailItemDto::Group(GroupIdDto(raw_id)))
            }
            other => bail!("unknown rail_order type '{other}'"),
        };
        if !seen_rail.insert(key) {
            bail!("duplicate rail_order entry {kind} {raw_id}");
        }
        rail_order.push(rail_item);
    }

    // Parse active_tab
    let active_tab = match find_field(&fields, "active_tab") {
        None | Some(JsonValue::Null) => {
            if !tabs.is_empty() {
                bail!("non-empty workspace missing 'active_tab'");
            }
            None
        }
        Some(val) => {
            let raw_tid = val
                .as_u64()
                .filter(|&n| n > 0)
                .ok_or_else(|| anyhow!("invalid 'active_tab'"))?;
            if !tab_ids.contains(&raw_tid) {
                bail!("active_tab {raw_tid} references unknown tab");
            }
            Some(TabIdDto(raw_tid))
        }
    };

    Ok(PersistedWorkspace {
        groups,
        rail_order,
        tabs,
        active_tab,
    })
}

fn parse_pane_node(value: &JsonValue) -> Result<PersistedPaneNode> {
    let entry = value
        .as_object()
        .ok_or_else(|| anyhow!("pane tree node must be an object"))?;
    let kind = find_field(entry, "type")
        .and_then(JsonValue::as_str)
        .ok_or_else(|| anyhow!("pane tree node missing string 'type'"))?;
    match kind {
        "leaf" => {
            let pane_id = require_nonzero_u64(entry, "pane_id", "leaf")?;
            Ok(PersistedPaneNode::Leaf {
                pane_id: PaneIdDto(pane_id),
            })
        }
        "split" => {
            let axis = match find_field(entry, "axis").and_then(JsonValue::as_str) {
                Some("horizontal") => SplitAxisDto::Horizontal,
                Some("vertical") => SplitAxisDto::Vertical,
                _ => bail!("split node missing valid 'axis' ('horizontal' or 'vertical')"),
            };
            let ratio_f64 = find_field(entry, "ratio")
                .and_then(JsonValue::as_f64)
                .ok_or_else(|| anyhow!("split node missing finite numeric 'ratio'"))?;
            let ratio = ratio_f64 as f32;
            if !ratio.is_finite() || !(SPLIT_RATIO_MIN..=SPLIT_RATIO_MAX).contains(&ratio) {
                bail!(
                    "split ratio {ratio_f64} out of allowed range [{SPLIT_RATIO_MIN}, {SPLIT_RATIO_MAX}]"
                );
            }
            let first =
                find_field(entry, "first").ok_or_else(|| anyhow!("split node missing 'first'"))?;
            let second = find_field(entry, "second")
                .ok_or_else(|| anyhow!("split node missing 'second'"))?;
            Ok(PersistedPaneNode::Split {
                axis,
                ratio,
                first: Box::new(parse_pane_node(first)?),
                second: Box::new(parse_pane_node(second)?),
            })
        }
        other => bail!("unknown pane tree node type '{other}'"),
    }
}

fn validate_tree_leaves(
    node: &PersistedPaneNode,
    tab_pane_ids: &HashSet<u64>,
    seen: &mut HashSet<u64>,
    tab_id: u64,
) -> Result<()> {
    match node {
        PersistedPaneNode::Leaf { pane_id } => {
            if !tab_pane_ids.contains(&pane_id.0) {
                bail!(
                    "tab {tab_id} tree leaf references unknown pane_id {}",
                    pane_id.0
                );
            }
            if !seen.insert(pane_id.0) {
                bail!("tab {tab_id} tree contains duplicate pane_id {}", pane_id.0);
            }
            Ok(())
        }
        PersistedPaneNode::Split { first, second, .. } => {
            validate_tree_leaves(first, tab_pane_ids, seen, tab_id)?;
            validate_tree_leaves(second, tab_pane_ids, seen, tab_id)
        }
    }
}

fn require_nonzero_u64(fields: &[(String, JsonValue)], key: &str, ctx: &str) -> Result<u64> {
    find_field(fields, key)
        .and_then(JsonValue::as_u64)
        .filter(|&n| n > 0)
        .ok_or_else(|| anyhow!("{ctx} missing positive integer '{key}'"))
}

fn optional_string(fields: &[(String, JsonValue)], key: &str, ctx: &str) -> Result<Option<String>> {
    match find_field(fields, key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(JsonValue::String(s)) => Ok(Some(s.clone())),
        Some(_) => bail!("{ctx} field '{key}' must be string or null"),
    }
}

fn normalize_nonempty(raw: Option<String>) -> Option<String> {
    raw.and_then(|s| {
        let trimmed = s.trim();
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    })
}

fn find_field<'a>(fields: &'a [(String, JsonValue)], key: &str) -> Option<&'a JsonValue> {
    fields.iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
}

#[derive(Debug)]
enum JsonValue {
    Null,
    Bool(bool),
    Number { raw: String, uint: Option<u64> },
    String(String),
    Array(Vec<JsonValue>),
    Object(Vec<(String, JsonValue)>),
}

impl JsonValue {
    fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Number { uint, .. } => *uint,
            _ => None,
        }
    }

    fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Number { raw, .. } => raw.parse::<f64>().ok().filter(|v| v.is_finite()),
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

    fn as_object(&self) -> Option<&[(String, JsonValue)]> {
        match self {
            Self::Object(fields) => Some(fields.as_slice()),
            _ => None,
        }
    }

    fn to_reserved(&self) -> ReservedJson {
        match self {
            Self::Null => ReservedJson::Null,
            Self::Bool(b) => ReservedJson::Bool(*b),
            Self::Number { raw, .. } => ReservedJson::Number(raw.clone()),
            Self::String(s) => ReservedJson::String(s.clone()),
            Self::Array(items) => {
                ReservedJson::Array(items.iter().map(Self::to_reserved).collect())
            }
            Self::Object(fields) => ReservedJson::Object(
                fields
                    .iter()
                    .map(|(k, v)| (k.clone(), v.to_reserved()))
                    .collect(),
            ),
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
        let raw = std::str::from_utf8(&self.bytes[start..self.pos])?.to_owned();
        let uint = if is_uint {
            raw.parse::<u64>().ok()
        } else {
            None
        };
        Ok(JsonValue::Number { raw, uint })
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

    fn sample_workspace() -> PersistedWorkspace {
        PersistedWorkspace {
            groups: vec![
                PersistedWorkspaceGroup {
                    id: GroupIdDto(2),
                    name: "Work \"Main\" — 港口".to_owned(),
                    default_directory: Some(r"D:\Code\harbor".to_owned()),
                    collapsed: false,
                    persistent: true,
                },
                PersistedWorkspaceGroup {
                    id: GroupIdDto(5),
                    name: "Scratch".to_owned(),
                    default_directory: None,
                    collapsed: true,
                    persistent: false,
                },
            ],
            rail_order: vec![
                RailItemDto::Tab(TabIdDto(1)),
                RailItemDto::Group(GroupIdDto(2)),
                RailItemDto::Group(GroupIdDto(5)),
            ],
            tabs: vec![
                PersistedTab {
                    id: TabIdDto(1),
                    group_id: None,
                    focused_pane: PaneIdDto(10),
                    maximized_pane: None,
                    tree: PersistedPaneNode::Leaf {
                        pane_id: PaneIdDto(10),
                    },
                    panes: vec![PersistedPane {
                        id: PaneIdDto(10),
                        profile_id: None,
                        cwd: Some(r"C:\Users\Alice".to_owned()),
                        resume: None,
                    }],
                },
                PersistedTab {
                    id: TabIdDto(4),
                    group_id: Some(GroupIdDto(2)),
                    focused_pane: PaneIdDto(21),
                    maximized_pane: Some(PaneIdDto(22)),
                    tree: PersistedPaneNode::Split {
                        axis: SplitAxisDto::Horizontal,
                        ratio: 0.35,
                        first: Box::new(PersistedPaneNode::Leaf {
                            pane_id: PaneIdDto(20),
                        }),
                        second: Box::new(PersistedPaneNode::Split {
                            axis: SplitAxisDto::Vertical,
                            ratio: 0.6,
                            first: Box::new(PersistedPaneNode::Leaf {
                                pane_id: PaneIdDto(21),
                            }),
                            second: Box::new(PersistedPaneNode::Leaf {
                                pane_id: PaneIdDto(22),
                            }),
                        }),
                    },
                    panes: vec![
                        PersistedPane {
                            id: PaneIdDto(20),
                            profile_id: Some("dev-shell".to_owned()),
                            cwd: Some(r"D:\Code\harbor\crates".to_owned()),
                            resume: Some(ReservedJson::Object(vec![
                                (
                                    "protocol".to_owned(),
                                    ReservedJson::Number("7577".to_owned()),
                                ),
                                ("id".to_owned(), ReservedJson::String("abc-123".to_owned())),
                                ("meta".to_owned(), ReservedJson::Null),
                            ])),
                        },
                        PersistedPane {
                            id: PaneIdDto(21),
                            profile_id: Some("pwsh".to_owned()),
                            cwd: None,
                            resume: Some(ReservedJson::String("opaque-token".to_owned())),
                        },
                        PersistedPane {
                            id: PaneIdDto(22),
                            profile_id: None,
                            cwd: Some(r"D:\Code\harbor".to_owned()),
                            resume: None,
                        },
                    ],
                },
            ],
            active_tab: Some(TabIdDto(4)),
        }
    }

    #[test]
    fn round_trips_populated_and_empty_snapshots_atomically() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("nested").join("workspace-state.json");
        let snapshot = sample_workspace();

        save_persisted_workspace(&path, &snapshot).unwrap();
        let raw = fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("broadcast_input"));
        assert!(!raw.contains("\"env\""));
        assert!(!raw.contains("\"environment\""));
        assert!(!raw.contains("\"history\""));
        assert!(!raw.contains("\"command_history\""));
        assert_eq!(load_persisted_workspace(&path), Some(snapshot));

        // Overwriting atomically with empty snapshot leaves no stray temp files.
        let empty = PersistedWorkspace::default();
        save_persisted_workspace(&path, &empty).unwrap();
        assert_eq!(load_persisted_workspace(&path), Some(empty));

        let entries: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].file_name(), "workspace-state.json");
    }

    #[test]
    fn missing_file_returns_none_silently_and_corrupt_inputs_return_none() {
        let temp = tempfile::tempdir().unwrap();
        assert_eq!(
            load_persisted_workspace(&temp.path().join("missing.json")),
            None
        );

        let cases = [
            // Malformed JSON / trailing data / invalid UTF-8
            b"{bad".as_slice(),
            br#"{"version":1,"groups":[],"rail_order":[],"tabs":[],"active_tab":null} x"#,
            b"\xff\xfe\x00\x01",
            // Unsupported version
            br#"{"version":2,"groups":[],"rail_order":[],"tabs":[],"active_tab":null}"#,
            // Non-empty tabs without active_tab
            br#"{"version":1,"groups":[],"rail_order":[{"type":"tab","id":1}],"tabs":[{"id":1,"group_id":null,"focused_pane":1,"maximized_pane":null,"tree":{"type":"leaf","pane_id":1},"panes":[{"id":1,"profile_id":null,"cwd":null}]}],"active_tab":null}"#,
            // Dangling active_tab
            br#"{"version":1,"groups":[],"rail_order":[],"tabs":[],"active_tab":99}"#,
            // Duplicate group ID
            br#"{"version":1,"groups":[{"id":1,"name":"A","default_directory":null,"collapsed":false,"persistent":true},{"id":1,"name":"B","default_directory":null,"collapsed":false,"persistent":false}],"rail_order":[],"tabs":[],"active_tab":null}"#,
            // Dangling group_id on tab
            br#"{"version":1,"groups":[],"rail_order":[],"tabs":[{"id":1,"group_id":9,"focused_pane":1,"maximized_pane":null,"tree":{"type":"leaf","pane_id":1},"panes":[{"id":1,"profile_id":null,"cwd":null}]}],"active_tab":1}"#,
            // Duplicate pane ID across tabs
            br#"{"version":1,"groups":[],"rail_order":[{"type":"tab","id":1},{"type":"tab","id":2}],"tabs":[{"id":1,"group_id":null,"focused_pane":5,"maximized_pane":null,"tree":{"type":"leaf","pane_id":5},"panes":[{"id":5,"profile_id":null,"cwd":null}]},{"id":2,"group_id":null,"focused_pane":5,"maximized_pane":null,"tree":{"type":"leaf","pane_id":5},"panes":[{"id":5,"profile_id":null,"cwd":null}]}],"active_tab":1}"#,
            // Non-finite / out-of-range split ratio
            br#"{"version":1,"groups":[],"rail_order":[{"type":"tab","id":1}],"tabs":[{"id":1,"group_id":null,"focused_pane":1,"maximized_pane":null,"tree":{"type":"split","axis":"horizontal","ratio":1e400,"first":{"type":"leaf","pane_id":1},"second":{"type":"leaf","pane_id":2}},"panes":[{"id":1,"profile_id":null,"cwd":null},{"id":2,"profile_id":null,"cwd":null}]}],"active_tab":1}"#,
            br#"{"version":1,"groups":[],"rail_order":[{"type":"tab","id":1}],"tabs":[{"id":1,"group_id":null,"focused_pane":1,"maximized_pane":null,"tree":{"type":"split","axis":"horizontal","ratio":0.99,"first":{"type":"leaf","pane_id":1},"second":{"type":"leaf","pane_id":2}},"panes":[{"id":1,"profile_id":null,"cwd":null},{"id":2,"profile_id":null,"cwd":null}]}],"active_tab":1}"#,
            br#"{"version":1,"groups":[],"rail_order":[{"type":"tab","id":1}],"tabs":[{"id":1,"group_id":null,"focused_pane":1,"maximized_pane":null,"tree":{"type":"split","axis":"horizontal","ratio":0.01,"first":{"type":"leaf","pane_id":1},"second":{"type":"leaf","pane_id":2}},"panes":[{"id":1,"profile_id":null,"cwd":null},{"id":2,"profile_id":null,"cwd":null}]}],"active_tab":1}"#,
            // Tree leaf missing from panes / orphan pane
            br#"{"version":1,"groups":[],"rail_order":[{"type":"tab","id":1}],"tabs":[{"id":1,"group_id":null,"focused_pane":1,"maximized_pane":null,"tree":{"type":"leaf","pane_id":1},"panes":[{"id":1,"profile_id":null,"cwd":null},{"id":2,"profile_id":null,"cwd":null}]}],"active_tab":1}"#,
            // Dangling maximized_pane
            br#"{"version":1,"groups":[],"rail_order":[{"type":"tab","id":1}],"tabs":[{"id":1,"group_id":null,"focused_pane":1,"maximized_pane":99,"tree":{"type":"leaf","pane_id":1},"panes":[{"id":1,"profile_id":null,"cwd":null}]}],"active_tab":1}"#,
            // Dangling rail_order item
            br#"{"version":1,"groups":[],"rail_order":[{"type":"group","id":42}],"tabs":[],"active_tab":null}"#,
            // Grouped tab listed directly in rail_order
            br#"{"version":1,"groups":[{"id":2,"name":"G","default_directory":null,"collapsed":false,"persistent":false}],"rail_order":[{"type":"group","id":2},{"type":"tab","id":1}],"tabs":[{"id":1,"group_id":2,"focused_pane":1,"maximized_pane":null,"tree":{"type":"leaf","pane_id":1},"panes":[{"id":1,"profile_id":null,"cwd":null}]}],"active_tab":1}"#,
        ];

        let path = temp.path().join("bad.json");
        for (idx, payload) in cases.iter().enumerate() {
            fs::write(&path, payload).unwrap();
            assert_eq!(
                load_persisted_workspace(&path),
                None,
                "case {idx} should fail validation"
            );
        }
    }

    #[test]
    fn reserved_resume_null_is_treated_as_none() {
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("workspace-state.json");
        fs::write(
            &path,
            r#"{
  "version": 1,
  "groups": [],
  "rail_order": [{ "type": "tab", "id": 1 }],
  "tabs": [{
    "id": 1,
    "group_id": null,
    "focused_pane": 1,
    "maximized_pane": null,
    "tree": { "type": "leaf", "pane_id": 1 },
    "panes": [{ "id": 1, "profile_id": null, "cwd": null, "resume": null }]
  }],
  "active_tab": 1
}"#,
        )
        .unwrap();
        let loaded = load_persisted_workspace(&path).unwrap();
        assert_eq!(loaded.tabs[0].panes[0].resume, None);
    }
}
