//! Crash-safe local persistence and lifecycle tracking for OSC 7577 resume records.
//!
//! Designed as a standalone boundary reusable by future `#250` workspace layout persistence.
use std::collections::{HashMap, HashSet};
use std::fmt::Write as _;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context as _, Result, anyhow, bail};

use harbor_config::state_json::{JsonValue, find_field, parse_json, push_json_string};

const STATE_SCHEMA_VERSION: u64 = 1;
/// Grace window preserving processes that exited right before server shutdown/reboot.
pub const EXIT_GRACE_MS: u64 = 2_000;

/// Lifecycle status of a verified OSC 7577 resume record.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ResumeRecordStatus {
    /// Owned by a live process in the current server instance.
    Active,
    /// Restored from disk after restart; awaiting confirmation or allowlist launch.
    Pending,
    /// A previous resume attempt failed; never retried automatically.
    Failed,
}

impl ResumeRecordStatus {
    fn as_str(self) -> &'static str {
        match self {
            Self::Active => "active",
            Self::Pending => "pending",
            Self::Failed => "failed",
        }
    }

    fn parse(raw: &str) -> Option<Self> {
        match raw {
            "active" => Some(Self::Active),
            "pending" => Some(Self::Pending),
            "failed" => Some(Self::Failed),
            _ => None,
        }
    }
}

/// Verified OSC 7577 resume record. `Debug` intentionally redacts `argv` and `cwd`.
#[derive(Clone, Eq, PartialEq)]
pub struct PersistedResumeRecord {
    pub id: u64,
    pub session_id: u64,
    pub pid: u32,
    pub parent_pid: Option<u32>,
    pub process_start_time_100ns: u64,
    pub report_time: u64,
    pub argv: Vec<String>,
    pub report_cwd: Option<String>,
    pub os_cwd: Option<String>,
    pub exited_at_unix_ms: Option<u64>,
    pub status: ResumeRecordStatus,
}

impl std::fmt::Debug for PersistedResumeRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PersistedResumeRecord")
            .field("id", &self.id)
            .field("session_id", &self.session_id)
            .field("pid", &self.pid)
            .field("parent_pid", &self.parent_pid)
            .field("report_time", &self.report_time)
            .field("arg_count", &self.argv.len())
            .field("has_report_cwd", &self.report_cwd.is_some())
            .field("has_os_cwd", &self.os_cwd.is_some())
            .field("exited_at_unix_ms", &self.exited_at_unix_ms)
            .field("status", &self.status)
            .finish()
    }
}

/// Verified OSC 7577 resume report payload for recording in [`ResumeRecordStore`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResumeReport {
    pub session_id: u64,
    pub pid: u32,
    pub parent_pid: Option<u32>,
    pub process_start_time_100ns: u64,
    pub report_time: u64,
    pub argv: Vec<String>,
    pub report_cwd: Option<String>,
    pub os_cwd: Option<String>,
}

/// Authoritative in-memory and on-disk store for OSC 7577 resume records.
pub struct ResumeRecordStore {
    path: Option<PathBuf>,
    owner_sid: String,
    active: Vec<PersistedResumeRecord>,
    pending: Vec<PersistedResumeRecord>,
    next_id: u64,
}

impl ResumeRecordStore {
    /// Creates an empty store bound to `path` and `owner_sid`, without reading disk.
    pub fn empty(path: Option<PathBuf>, owner_sid: String) -> Self {
        Self {
            path,
            owner_sid,
            active: Vec::new(),
            pending: Vec::new(),
            next_id: 1,
        }
    }

    /// Loads surviving records from `path`, enforcing owner SID verification and exit grace.
    pub fn load(path: Option<PathBuf>, owner_sid: String) -> Self {
        let Some(ref file_path) = path else {
            return Self::empty(None, owner_sid);
        };
        let (pending, next_id) = load_records_from_path(file_path, &owner_sid);
        Self {
            path,
            owner_sid,
            active: Vec::new(),
            pending,
            next_id,
        }
    }

    /// Returns the resolved persistence path, if any.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Returns currently pending records restored from a previous server lifetime.
    pub fn pending_records(&self) -> &[PersistedResumeRecord] {
        &self.pending
    }

    /// Returns active records owned by live sessions in this server instance.
    #[cfg(test)]
    pub(crate) fn active_records(&self) -> &[PersistedResumeRecord] {
        &self.active
    }

    /// Removes and returns a single pending record by ID, persisting immediately.
    pub fn take_pending_by_id(&mut self, record_id: u64) -> Option<PersistedResumeRecord> {
        let pos = self.pending.iter().position(|r| r.id == record_id)?;
        let record = self.pending.remove(pos);
        self.persist_best_effort(None);
        Some(record)
    }

    /// Removes all pending records and returns them, persisting immediately.
    pub fn take_all_pending(&mut self) -> Vec<PersistedResumeRecord> {
        if self.pending.is_empty() {
            return Vec::new();
        }
        let taken = std::mem::take(&mut self.pending);
        self.persist_best_effort(None);
        taken
    }

    /// Marks a record failed and removes it so subsequent restarts never retry it.
    pub fn mark_failed_and_remove(&mut self, record_id: u64) -> bool {
        let before = self.pending.len();
        self.pending.retain(|r| r.id != record_id);
        let removed = self.pending.len() != before;
        if removed {
            self.persist_best_effort(None);
        }
        removed
    }

    /// Records or replaces a verified OSC 7577 report for `(session_id, pid)`.
    pub fn record_report(&mut self, report: ResumeReport) {
        let ResumeReport {
            session_id,
            pid,
            parent_pid,
            process_start_time_100ns,
            report_time,
            argv,
            report_cwd,
            os_cwd,
        } = report;
        self.active
            .retain(|r| !(r.session_id == session_id && r.pid == pid));
        let id = self.alloc_id();
        self.active.push(PersistedResumeRecord {
            id,
            session_id,
            pid,
            parent_pid,
            process_start_time_100ns,
            report_time,
            argv,
            report_cwd,
            os_cwd,
            exited_at_unix_ms: None,
            status: ResumeRecordStatus::Active,
        });
        self.persist_best_effort(None);
    }

    /// Removes all records owned by `(session_id, pid)` on `clear=1` or post-MAC rejection.
    pub fn remove_pid(&mut self, session_id: u64, pid: u32) -> bool {
        let before = self.active.len();
        self.active
            .retain(|r| !(r.session_id == session_id && r.pid == pid));
        let removed = self.active.len() != before;
        if removed {
            self.persist_best_effort(None);
        }
        removed
    }

    /// Removes all records for an intentionally closed session (tab or pane close).
    pub fn discard_session(&mut self, session_id: u64) -> bool {
        let before = self.active.len();
        self.active.retain(|r| r.session_id != session_id);
        let removed = self.active.len() != before;
        if removed {
            self.persist_best_effort(None);
        }
        removed
    }

    /// Selects the preferred verified active record for a session (ancestor over descendant).
    pub fn record_for_session(&self, session_id: u64) -> Option<&PersistedResumeRecord> {
        let session_records: Vec<&PersistedResumeRecord> = self
            .active
            .iter()
            .filter(|r| r.session_id == session_id)
            .collect();
        select_preferred_record(&session_records)
    }

    /// Marks dead processes with `exited_at_unix_ms` and removes records past `EXIT_GRACE_MS`.
    pub fn reap_exited_processes(
        &mut self,
        now_unix_ms: u64,
        mut is_alive: impl FnMut(u32, u64) -> bool,
    ) -> bool {
        let mut changed = false;
        let mut kept = Vec::with_capacity(self.active.len());
        for mut record in self.active.drain(..) {
            if is_alive(record.pid, record.process_start_time_100ns) {
                if record.exited_at_unix_ms.take().is_some() {
                    changed = true;
                }
                kept.push(record);
            } else {
                let exited_at = *record.exited_at_unix_ms.get_or_insert_with(|| {
                    changed = true;
                    now_unix_ms
                });
                if now_unix_ms.saturating_sub(exited_at) <= EXIT_GRACE_MS {
                    kept.push(record);
                } else {
                    changed = true;
                }
            }
        }
        self.active = kept;
        if changed {
            self.persist_best_effort(None);
        }
        changed
    }

    /// Persists current state with an explicit shutdown timestamp for grace-window evaluation.
    pub fn persist_for_shutdown(&self, shutdown_at_unix_ms: u64) {
        self.persist_best_effort(Some(shutdown_at_unix_ms));
    }

    /// Persists current state atomically to disk with current-user-only DACL protection.
    pub fn persist(&self, shutdown_at_unix_ms: Option<u64>) -> Result<()> {
        let Some(ref path) = self.path else {
            return Ok(());
        };
        let mut records = Vec::with_capacity(self.active.len() + self.pending.len());
        records.extend(self.pending.iter().cloned());
        records.extend(self.active.iter().cloned());
        save_records_to_path(path, &self.owner_sid, shutdown_at_unix_ms, &records)
    }

    fn persist_best_effort(&self, shutdown_at_unix_ms: Option<u64>) {
        if let Err(err) = self.persist(shutdown_at_unix_ms) {
            tracing::warn!(%err, "failed to persist OSC 7577 resume records");
        }
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1).max(1);
        id
    }
}

/// Prefers an ancestor's record over its descendant's record using `(pid, parent_pid)`.
pub fn select_preferred_record<'a>(
    records: &[&'a PersistedResumeRecord],
) -> Option<&'a PersistedResumeRecord> {
    if records.is_empty() {
        return None;
    }
    let parent_map: HashMap<u32, Option<u32>> =
        records.iter().map(|r| (r.pid, r.parent_pid)).collect();
    let is_descendant_of = |candidate: u32, ancestor: u32| -> bool {
        let mut current = parent_map.get(&candidate).copied().flatten();
        let mut visited = HashSet::new();
        while let Some(ppid) = current {
            if ppid == ancestor {
                return true;
            }
            if !visited.insert(ppid) {
                break;
            }
            current = parent_map.get(&ppid).copied().flatten();
        }
        false
    };

    let mut top_level: Vec<&PersistedResumeRecord> = records
        .iter()
        .copied()
        .filter(|r| {
            !records
                .iter()
                .any(|other| other.pid != r.pid && is_descendant_of(r.pid, other.pid))
        })
        .collect();
    top_level.sort_by(|a, b| b.report_time.cmp(&a.report_time).then(b.id.cmp(&a.id)));
    top_level.first().copied()
}

/// Returns current wall-clock time in milliseconds since Unix epoch.
pub fn current_unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis().min(u128::from(u64::MAX)) as u64)
}

fn load_records_from_path(path: &Path, current_sid: &str) -> (Vec<PersistedResumeRecord>, u64) {
    if let Err(err) = reject_reparse_point(path) {
        tracing::warn!(path = %path.display(), %err, "ignoring linked resume-records file");
        return (Vec::new(), 1);
    }
    let source = match fs::read_to_string(path) {
        Ok(source) => source,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return (Vec::new(), 1),
        Err(err) => {
            tracing::warn!(path = %path.display(), %err, "ignoring unreadable resume-records file");
            return (Vec::new(), 1);
        }
    };
    let parsed = match parse_records_document(&source) {
        Ok(parsed) => parsed,
        Err(err) => {
            tracing::warn!(path = %path.display(), %err, "ignoring malformed resume-records file");
            return (Vec::new(), 1);
        }
    };
    if parsed.owner_sid != current_sid {
        tracing::warn!("discarding resume records owned by a different user SID");
        return (Vec::new(), 1);
    }

    let reference_ms = parsed.shutdown_at_unix_ms.unwrap_or_else(current_unix_ms);
    let mut max_id = 0_u64;
    let mut grouped_by_session: HashMap<u64, Vec<PersistedResumeRecord>> = HashMap::new();
    for mut record in parsed.records {
        max_id = max_id.max(record.id);
        if record.status == ResumeRecordStatus::Failed {
            continue;
        }
        if let Some(exited_at) = record.exited_at_unix_ms
            && reference_ms.saturating_sub(exited_at) > EXIT_GRACE_MS
        {
            continue;
        }
        record.status = ResumeRecordStatus::Pending;
        grouped_by_session
            .entry(record.session_id)
            .or_default()
            .push(record);
    }

    // Preserve ancestor-over-descendant choice per previous session.
    let mut session_ids: Vec<u64> = grouped_by_session.keys().copied().collect();
    session_ids.sort_unstable();
    let mut selected = Vec::new();
    for sid in session_ids {
        let recs = &grouped_by_session[&sid];
        let refs: Vec<&PersistedResumeRecord> = recs.iter().collect();
        if let Some(chosen) = select_preferred_record(&refs) {
            selected.push(chosen.clone());
        }
    }
    selected.sort_by_key(|r| r.id);
    (selected, max_id.saturating_add(1).max(1))
}

fn save_records_to_path(
    path: &Path,
    owner_sid: &str,
    shutdown_at_unix_ms: Option<u64>,
    records: &[PersistedResumeRecord],
) -> Result<()> {
    reject_reparse_point(path)?;
    let parent = path
        .parent()
        .ok_or_else(|| anyhow!("resume-records path '{}' has no parent", path.display()))?;
    fs::create_dir_all(parent)
        .with_context(|| format!("create parent directory for '{}'", path.display()))?;
    reject_reparse_point(parent)?;

    let payload = serialize_records_document(owner_sid, shutdown_at_unix_ms, records);
    let mut staged = tempfile::Builder::new()
        .prefix(".harbor-resume-")
        .tempfile_in(parent)
        .with_context(|| format!("stage temp file in '{}'", parent.display()))?;

    // Restrict permissions to the owning user BEFORE writing potentially sensitive argv bytes.
    apply_owner_only_dacl(staged.path(), owner_sid)?;

    staged
        .write_all(payload.as_bytes())
        .and_then(|_| staged.as_file().sync_all())
        .with_context(|| {
            format!(
                "write/sync staged resume-records state for '{}'",
                path.display()
            )
        })?;
    staged
        .persist(path)
        .map_err(|err| err.error)
        .with_context(|| format!("persist resume-records state to '{}'", path.display()))?;
    Ok(())
}

struct ParsedDocument {
    owner_sid: String,
    shutdown_at_unix_ms: Option<u64>,
    records: Vec<PersistedResumeRecord>,
}

fn serialize_records_document(
    owner_sid: &str,
    shutdown_at_unix_ms: Option<u64>,
    records: &[PersistedResumeRecord],
) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "{{");
    let _ = writeln!(out, "  \"version\": {STATE_SCHEMA_VERSION},");
    let _ = write!(out, "  \"owner_sid\": ");
    push_json_string(&mut out, owner_sid);
    let _ = writeln!(out, ",");
    let _ = write!(out, "  \"shutdown_at_unix_ms\": ");
    match shutdown_at_unix_ms {
        Some(ts) => {
            let _ = write!(out, "{ts}");
        }
        None => out.push_str("null"),
    }
    let _ = writeln!(out, ",");
    if records.is_empty() {
        let _ = writeln!(out, "  \"records\": []");
    } else {
        let _ = writeln!(out, "  \"records\": [");
        for (idx, record) in records.iter().enumerate() {
            let _ = writeln!(out, "    {{");
            let _ = writeln!(out, "      \"id\": {},", record.id);
            let _ = writeln!(out, "      \"session_id\": {},", record.session_id);
            let _ = writeln!(out, "      \"pid\": {},", record.pid);
            let _ = write!(out, "      \"parent_pid\": ");
            match record.parent_pid {
                Some(ppid) => {
                    let _ = write!(out, "{ppid}");
                }
                None => out.push_str("null"),
            }
            let _ = writeln!(out, ",");
            let _ = writeln!(
                out,
                "      \"process_start_time_100ns\": {},",
                record.process_start_time_100ns
            );
            let _ = writeln!(out, "      \"report_time\": {},", record.report_time);
            let _ = write!(out, "      \"argv\": [");
            for (i, arg) in record.argv.iter().enumerate() {
                if i > 0 {
                    out.push_str(", ");
                }
                push_json_string(&mut out, arg);
            }
            let _ = writeln!(out, "],");
            let _ = write!(out, "      \"report_cwd\": ");
            push_opt_string(&mut out, record.report_cwd.as_deref());
            let _ = writeln!(out, ",");
            let _ = write!(out, "      \"os_cwd\": ");
            push_opt_string(&mut out, record.os_cwd.as_deref());
            let _ = writeln!(out, ",");
            let _ = write!(out, "      \"exited_at_unix_ms\": ");
            match record.exited_at_unix_ms {
                Some(ts) => {
                    let _ = write!(out, "{ts}");
                }
                None => out.push_str("null"),
            }
            let _ = writeln!(out, ",");
            let _ = write!(out, "      \"status\": ");
            push_json_string(&mut out, record.status.as_str());
            let _ = writeln!(out);
            let comma = if idx + 1 < records.len() { "," } else { "" };
            let _ = writeln!(out, "    }}{comma}");
        }
        let _ = writeln!(out, "  ]");
    }
    let _ = writeln!(out, "}}");
    out
}

fn push_opt_string(out: &mut String, value: Option<&str>) {
    match value {
        Some(s) => push_json_string(out, s),
        None => out.push_str("null"),
    }
}

fn parse_records_document(source: &str) -> Result<ParsedDocument> {
    let root = parse_json(source, 32).map_err(|err| anyhow!(err))?;
    let fields = match root {
        JsonValue::Object(fields) => fields,
        _ => bail!("root JSON value must be an object"),
    };
    let version = find_field(&fields, "version")
        .and_then(JsonValue::as_u64)
        .ok_or_else(|| anyhow!("missing or invalid integer 'version'"))?;
    if version != STATE_SCHEMA_VERSION {
        bail!("unsupported resume-records schema version {version}");
    }
    let owner_sid = find_field(&fields, "owner_sid")
        .and_then(JsonValue::as_str)
        .ok_or_else(|| anyhow!("missing or invalid string 'owner_sid'"))?
        .to_owned();
    let shutdown_at_unix_ms = match find_field(&fields, "shutdown_at_unix_ms") {
        None | Some(JsonValue::Null) => None,
        Some(val) => Some(
            val.as_u64()
                .ok_or_else(|| anyhow!("'shutdown_at_unix_ms' must be integer or null"))?,
        ),
    };
    let items = find_field(&fields, "records")
        .and_then(JsonValue::as_array)
        .ok_or_else(|| anyhow!("missing or invalid 'records' array"))?;

    let mut seen_ids = HashSet::new();
    let mut records = Vec::with_capacity(items.len());
    for item in items {
        let entry = match item {
            JsonValue::Object(fields) => fields,
            _ => bail!("record entry must be an object"),
        };
        let id = find_field(entry, "id")
            .and_then(JsonValue::as_u64)
            .ok_or_else(|| anyhow!("record missing integer 'id'"))?;
        if id == 0 || !seen_ids.insert(id) {
            continue;
        }
        let session_id = find_field(entry, "session_id")
            .and_then(JsonValue::as_u64)
            .ok_or_else(|| anyhow!("record missing integer 'session_id'"))?;
        let pid_u64 = find_field(entry, "pid")
            .and_then(JsonValue::as_u64)
            .ok_or_else(|| anyhow!("record missing integer 'pid'"))?;
        let pid = u32::try_from(pid_u64).map_err(|_| anyhow!("record 'pid' out of range"))?;
        if pid == 0 {
            continue;
        }
        let parent_pid = match find_field(entry, "parent_pid") {
            None | Some(JsonValue::Null) => None,
            Some(val) => {
                let n = val
                    .as_u64()
                    .ok_or_else(|| anyhow!("record 'parent_pid' must be integer or null"))?;
                Some(u32::try_from(n).map_err(|_| anyhow!("bad ppid"))?)
            }
        };
        let process_start_time_100ns = find_field(entry, "process_start_time_100ns")
            .and_then(JsonValue::as_u64)
            .ok_or_else(|| anyhow!("record missing 'process_start_time_100ns'"))?;
        let report_time = find_field(entry, "report_time")
            .and_then(JsonValue::as_u64)
            .ok_or_else(|| anyhow!("record missing 'report_time'"))?;
        let raw_argv = find_field(entry, "argv")
            .and_then(JsonValue::as_array)
            .ok_or_else(|| anyhow!("record missing 'argv' array"))?;
        let mut argv = Vec::with_capacity(raw_argv.len());
        for val in raw_argv {
            let s = val
                .as_str()
                .ok_or_else(|| anyhow!("record argv item must be a string"))?;
            argv.push(s.to_owned());
        }
        if argv.is_empty() || argv[0].is_empty() {
            continue;
        }
        let report_cwd = parse_opt_string(entry, "report_cwd")?;
        let os_cwd = parse_opt_string(entry, "os_cwd")?;
        let exited_at_unix_ms = match find_field(entry, "exited_at_unix_ms") {
            None | Some(JsonValue::Null) => None,
            Some(val) => Some(
                val.as_u64()
                    .ok_or_else(|| anyhow!("record 'exited_at_unix_ms' must be integer or null"))?,
            ),
        };
        let status_raw = find_field(entry, "status")
            .and_then(JsonValue::as_str)
            .ok_or_else(|| anyhow!("record missing string 'status'"))?;
        let status = ResumeRecordStatus::parse(status_raw)
            .ok_or_else(|| anyhow!("record has invalid status '{status_raw}'"))?;
        records.push(PersistedResumeRecord {
            id,
            session_id,
            pid,
            parent_pid,
            process_start_time_100ns,
            report_time,
            argv,
            report_cwd,
            os_cwd,
            exited_at_unix_ms,
            status,
        });
    }

    Ok(ParsedDocument {
        owner_sid,
        shutdown_at_unix_ms,
        records,
    })
}

fn parse_opt_string(entry: &[(String, JsonValue)], key: &str) -> Result<Option<String>> {
    match find_field(entry, key) {
        None | Some(JsonValue::Null) => Ok(None),
        Some(JsonValue::String(s)) => Ok(Some(s.clone())),
        Some(_) => bail!("record '{key}' must be string or null"),
    }
}

fn reject_reparse_point(path: &Path) -> Result<()> {
    if let Ok(metadata) = fs::symlink_metadata(path) {
        #[cfg(windows)]
        let linked = {
            use std::os::windows::fs::MetadataExt;
            use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
            metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
        };
        #[cfg(not(windows))]
        let linked = metadata.file_type().is_symlink();
        if linked {
            bail!("reparse points/symlinks are not allowed for resume-records.json");
        }
    }
    Ok(())
}

#[cfg(windows)]
fn apply_owner_only_dacl(path: &Path, owner_sid: &str) -> Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows::{
        Win32::Security::{
            DACL_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
            SetFileSecurityW,
        },
        core::PCWSTR,
    };

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            string_security_descriptor: *const u16,
            string_sd_revision: u32,
            security_descriptor: *mut *mut core::ffi::c_void,
            security_descriptor_size: *mut u32,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LocalFree(hmem: *mut core::ffi::c_void) -> *mut core::ffi::c_void;
    }

    const SDDL_REVISION_1: u32 = 1;
    // Basic SID format guard before interpolating into SDDL.
    if !owner_sid.starts_with("S-1-")
        || !owner_sid
            .bytes()
            .all(|b| b.is_ascii_digit() || b == b'-' || b == b'S')
    {
        bail!("invalid Windows owner SID format");
    }

    let sddl = format!("D:P(A;;FA;;;{owner_sid})");
    let sddl_wide: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
    let path_wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();

    let mut sd_ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    // SAFETY: `sddl_wide` is NUL-terminated UTF-16; `sd_ptr` is freed via `LocalFree` below.
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl_wide.as_ptr(),
            SDDL_REVISION_1,
            &mut sd_ptr,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 || sd_ptr.is_null() {
        return Err(windows::core::Error::from_thread())
            .context("ConvertStringSecurityDescriptorToSecurityDescriptorW failed");
    }
    struct LocalSd(*mut core::ffi::c_void);
    impl Drop for LocalSd {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = LocalFree(self.0);
                }
            }
        }
    }
    let _guard = LocalSd(sd_ptr);

    unsafe {
        SetFileSecurityW(
            PCWSTR(path_wide.as_ptr()),
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            PSECURITY_DESCRIPTOR(sd_ptr),
        )
        .ok()
        .context("SetFileSecurityW failed for owner-only DACL")?;
    }
    Ok(())
}

#[cfg(not(windows))]
fn apply_owner_only_dacl(path: &Path, _owner_sid: &str) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_sid() -> String {
        harbor_pty::current_user_sid_string().unwrap_or_else(|_| "S-1-5-21-1-2-3-1000".to_owned())
    }

    #[test]
    fn debug_redacts_argv_and_cwd() {
        let record = PersistedResumeRecord {
            id: 1,
            session_id: 2,
            pid: 3,
            parent_pid: Some(1),
            process_start_time_100ns: 12345,
            report_time: 100,
            argv: vec!["pi".into(), "--token=supersecret".into()],
            report_cwd: Some(r"C:\secret\project".into()),
            os_cwd: Some(r"C:\os\dir".into()),
            exited_at_unix_ms: None,
            status: ResumeRecordStatus::Active,
        };
        let dbg = format!("{record:?}");
        assert!(!dbg.contains("supersecret"));
        assert!(!dbg.contains(r"C:\secret\project"));
        assert!(dbg.contains("arg_count: 2"));
        assert!(dbg.contains("has_report_cwd: true"));
    }

    #[test]
    fn persistence_round_trips_and_discards_foreign_sid_and_failed_records() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("resume-records.json");
        let sid = test_sid();

        let mut store = ResumeRecordStore::empty(Some(path.clone()), sid.clone());
        store.record_report(ResumeReport {
            session_id: 10,
            pid: 500,
            parent_pid: Some(100),
            process_start_time_100ns: 999,
            report_time: 1_000,
            argv: vec!["pi".into(), "--session".into(), "abc".into()],
            report_cwd: Some(r"C:\work".into()),
            os_cwd: None,
        });
        assert_eq!(store.active_records().len(), 1);
        assert!(path.is_file());

        // Reloading under same SID turns Active record into Pending.
        let reloaded = ResumeRecordStore::load(Some(path.clone()), sid.clone());
        assert_eq!(reloaded.pending_records().len(), 1);
        assert_eq!(
            reloaded.pending_records()[0].status,
            ResumeRecordStatus::Pending
        );
        assert_eq!(
            reloaded.pending_records()[0].argv,
            vec!["pi", "--session", "abc"]
        );

        // Reloading under a different SID discards all records.
        let foreign = ResumeRecordStore::load(Some(path.clone()), "S-1-5-21-9-9-9-9999".into());
        assert!(foreign.pending_records().is_empty());

        // Marking failed removes record permanently so next restart never retries it.
        let mut store = reloaded;
        let id = store.pending_records()[0].id;
        assert!(store.mark_failed_and_remove(id));
        let after_fail = ResumeRecordStore::load(Some(path), sid);
        assert!(after_fail.pending_records().is_empty());
    }

    #[test]
    fn exit_grace_window_and_ancestor_preference_work() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("resume-records.json");
        let sid = test_sid();

        let mut store = ResumeRecordStore::empty(Some(path.clone()), sid.clone());
        // Parent (pid 10) and descendant (pid 20 -> ppid 10).
        store.record_report(ResumeReport {
            session_id: 1,
            pid: 10,
            parent_pid: None,
            process_start_time_100ns: 1,
            report_time: 100,
            argv: vec!["parent".into()],
            report_cwd: None,
            os_cwd: None,
        });
        store.record_report(ResumeReport {
            session_id: 1,
            pid: 20,
            parent_pid: Some(10),
            process_start_time_100ns: 2,
            report_time: 200,
            argv: vec!["child".into()],
            report_cwd: None,
            os_cwd: None,
        });
        assert_eq!(store.record_for_session(1).unwrap().pid, 10);

        // Mark pid 10 dead at t=1000ms; pid 20 dead at t=5000ms.
        store.reap_exited_processes(1_000, |pid, _| pid != 10);
        // Shutdown at t=2500ms: pid 10 is within 2000ms grace (1500ms <= 2000ms) so kept!
        store.persist_for_shutdown(2_500);
        let within_grace = ResumeRecordStore::load(Some(path.clone()), sid.clone());
        assert_eq!(within_grace.pending_records().len(), 1);
        assert_eq!(within_grace.pending_records()[0].pid, 10);

        // Reap past grace window (t=3500ms => 2500ms > 2000ms): pid 10 is removed.
        store.reap_exited_processes(3_500, |pid, _| pid != 10);
        assert_eq!(store.active_records().len(), 1);
        assert_eq!(store.active_records()[0].pid, 20);

        // Clean discard removes all session records immediately.
        assert!(store.discard_session(1));
        assert!(store.active_records().is_empty());
        let after_close = ResumeRecordStore::load(Some(path), sid);
        assert!(after_close.pending_records().is_empty());
    }

    #[test]
    fn remove_pid_persists_removal_on_clear_or_reject() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("resume-records.json");
        let sid = test_sid();

        let mut store = ResumeRecordStore::empty(Some(path.clone()), sid.clone());
        store.record_report(ResumeReport {
            session_id: 1,
            pid: 77,
            parent_pid: None,
            process_start_time_100ns: 1,
            report_time: 100,
            argv: vec!["pi".into()],
            report_cwd: None,
            os_cwd: None,
        });
        assert!(store.remove_pid(1, 77));
        assert!(!store.remove_pid(1, 77));
        let reloaded = ResumeRecordStore::load(Some(path), sid);
        assert!(reloaded.pending_records().is_empty());
    }
}
