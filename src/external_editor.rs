//! Safe external editor resolution, structured launch, and bounded UTF-8 snapshot storage.
//!
//! Snapshots live in Harbor's isolated `editor-snapshots` directory protected by a
//! current-user-only DACL on Windows. Error messages intentionally omit snapshot text
//! and user file paths to avoid leaking terminal contents into logs or notices.

use std::collections::hash_map::RandomState;
use std::ffi::{OsStr, OsString};
use std::fmt;
use std::fs::{self, OpenOptions};
use std::hash::{BuildHasher, Hasher};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use harbor_config::EditorSettings;

use crate::clipboard_image::{ClipboardImageError, ensure_owner_only_dir, to_long_path};

/// Maximum accepted UTF-8 snapshot byte length (`16 MiB`, aligned with `HistoryLimits::MAX_BYTES`).
pub(crate) const MAX_SNAPSHOT_BYTES: usize = 16 * 1024 * 1024;
/// Maximum retained snapshot files in the temporary directory.
pub(crate) const MAX_FILES: usize = 50;
/// Maximum cumulative byte size of retained snapshot files (`128 MiB`).
pub(crate) const MAX_DIR_BYTES: u64 = 128 * 1024 * 1024;
/// Maximum age of retained snapshot files before automatic TTL cleanup (`24 hours`).
pub(crate) const FILE_TTL: Duration = Duration::from_secs(24 * 60 * 60);

const FILE_PREFIX: &str = "harbor-out-";
const FILE_SUFFIX: &str = ".txt";
const MAX_WRITE_ATTEMPTS: usize = 16;
const DEFAULT_WINDOWS_EDITOR: &str = "notepad.exe";
const PATH_PLACEHOLDER: &str = "{path}";

static NAME_COUNTER: AtomicU64 = AtomicU64::new(1);

#[derive(Clone, Copy, Debug)]
struct StoreLimits {
    max_snapshot_bytes: usize,
    max_files: usize,
    max_dir_bytes: u64,
    file_ttl: Duration,
}

impl Default for StoreLimits {
    fn default() -> Self {
        Self {
            max_snapshot_bytes: MAX_SNAPSHOT_BYTES,
            max_files: MAX_FILES,
            max_dir_bytes: MAX_DIR_BYTES,
            file_ttl: FILE_TTL,
        }
    }
}

/// Content-free and path-free errors returned by external editor launch and snapshot storage.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ExternalEditorError {
    SnapshotTooLarge,
    InsecureDirectory,
    IoFailed,
    InvalidEditorCommand,
    BatchShimRejected,
    ExecutableNotFound,
    SpawnFailed,
}

impl fmt::Display for ExternalEditorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SnapshotTooLarge => {
                f.write_str("terminal output exceeds the 16 MiB snapshot limit")
            }
            Self::InsecureDirectory => {
                f.write_str("editor snapshot directory failed security checks")
            }
            Self::IoFailed => f.write_str("could not write temporary editor snapshot file"),
            Self::InvalidEditorCommand => {
                f.write_str("configured $VISUAL/$EDITOR command is invalid")
            }
            Self::BatchShimRejected => f.write_str(
                "batch shims (.cmd/.bat) cannot be launched without a shell; configure [editor].program to the editor's .exe path",
            ),
            Self::ExecutableNotFound => f.write_str(
                "external editor executable was not found; check [editor].program or $EDITOR",
            ),
            Self::SpawnFailed => f.write_str("failed to launch external editor"),
        }
    }
}

impl std::error::Error for ExternalEditorError {}

/// Resolved structured editor executable and template arguments.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct ResolvedEditor {
    pub(crate) program: String,
    pub(crate) args: Vec<String>,
}

/// Removes `harbor-out-*.txt` files older than `FILE_TTL` without failing on missing directories.
pub(crate) fn cleanup_expired_snapshots(dir: &Path, now: SystemTime) {
    let _ = cleanup_expired_snapshots_with(dir, now, FILE_TTL);
}

fn cleanup_expired_snapshots_with(dir: &Path, now: SystemTime, ttl: Duration) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut removed = 0usize;
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_managed_snapshot_name(&path) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_reparse_or_symlink(&meta) || !meta.is_file() {
            continue;
        }
        let Ok(modified) = meta.modified() else {
            continue;
        };
        if now.duration_since(modified).is_ok_and(|age| age > ttl) && fs::remove_file(&path).is_ok()
        {
            removed += 1;
        }
    }
    removed
}

/// Resolves the external editor, checks batch-shim safety, writes a bounded snapshot,
/// and spawns the editor directly without shell string interpolation.
pub(crate) fn open_text_in_external_editor(
    snapshots_dir: &Path,
    configured: Option<&EditorSettings>,
    text: &str,
) -> Result<(), ExternalEditorError> {
    let visual = std::env::var("VISUAL").ok();
    let editor = std::env::var("EDITOR").ok();
    let resolved = resolve_editor_with(configured, visual.as_deref(), editor.as_deref(), |p| {
        p.is_file()
    })?;
    let path_env = std::env::var_os("PATH");
    validate_not_batch_shim_with(&resolved.program, path_env.as_deref(), |p| p.is_file())?;

    let snapshot_path = save_snapshot_text(snapshots_dir, text, SystemTime::now())?;
    let argv = build_editor_args(&resolved.args, &snapshot_path);
    match Command::new(&resolved.program)
        .args(&argv)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        Ok(_child) => Ok(()),
        Err(err) => {
            let _ = fs::remove_file(&snapshot_path);
            if err.kind() == ErrorKind::NotFound {
                Err(ExternalEditorError::ExecutableNotFound)
            } else {
                Err(ExternalEditorError::SpawnFailed)
            }
        }
    }
}

/// Validates bounds, evicts expired/oldest entries, and writes plain UTF-8 snapshot text.
pub(crate) fn save_snapshot_text(
    dir: &Path,
    text: &str,
    now: SystemTime,
) -> Result<PathBuf, ExternalEditorError> {
    save_snapshot_text_with_limits(dir, text, now, StoreLimits::default())
}

fn save_snapshot_text_with_limits(
    dir: &Path,
    text: &str,
    now: SystemTime,
    limits: StoreLimits,
) -> Result<PathBuf, ExternalEditorError> {
    if text.len() > limits.max_snapshot_bytes {
        return Err(ExternalEditorError::SnapshotTooLarge);
    }

    ensure_owner_only_dir(dir).map_err(|err| match err {
        ClipboardImageError::InsecureDirectory => ExternalEditorError::InsecureDirectory,
        _ => ExternalEditorError::IoFailed,
    })?;
    let _ = cleanup_expired_snapshots_with(dir, now, limits.file_ttl);
    evict_for_quota(
        dir,
        text.len() as u64,
        limits.max_files,
        limits.max_dir_bytes,
    );

    let unix_ms = now
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    for _ in 0..MAX_WRITE_ATTEMPTS {
        let rand = next_random_suffix();
        let path = dir.join(format!("{FILE_PREFIX}{unix_ms}-{rand:016x}{FILE_SUFFIX}"));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                if file.write_all(text.as_bytes()).is_err() || file.sync_all().is_err() {
                    let _ = fs::remove_file(&path);
                    return Err(ExternalEditorError::IoFailed);
                }
                return Ok(to_long_path(path));
            }
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(_) => return Err(ExternalEditorError::IoFailed),
        }
    }
    Err(ExternalEditorError::IoFailed)
}

/// Resolves editor command precedence: `[editor]` -> `$VISUAL` -> `$EDITOR` -> `notepad.exe`.
pub(crate) fn resolve_editor_with<F>(
    configured: Option<&EditorSettings>,
    visual: Option<&str>,
    editor: Option<&str>,
    is_existing_file: F,
) -> Result<ResolvedEditor, ExternalEditorError>
where
    F: Fn(&Path) -> bool,
{
    if let Some(cfg) = configured {
        if cfg.program.trim().is_empty()
            || cfg.program.contains(['\0', '\r', '\n'])
            || cfg.args.iter().any(|a| a.contains('\0'))
        {
            return Err(ExternalEditorError::InvalidEditorCommand);
        }
        return Ok(ResolvedEditor {
            program: cfg.program.clone(),
            args: cfg.args.clone(),
        });
    }
    if let Some(raw) = visual.map(str::trim).filter(|s| !s.is_empty()) {
        return parse_env_editor_command(raw, &is_existing_file);
    }
    if let Some(raw) = editor.map(str::trim).filter(|s| !s.is_empty()) {
        return parse_env_editor_command(raw, &is_existing_file);
    }
    Ok(ResolvedEditor {
        program: DEFAULT_WINDOWS_EDITOR.to_owned(),
        args: Vec::new(),
    })
}

fn parse_env_editor_command<F>(
    raw: &str,
    is_existing_file: &F,
) -> Result<ResolvedEditor, ExternalEditorError>
where
    F: Fn(&Path) -> bool,
{
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.contains(['\0', '\r', '\n']) {
        return Err(ExternalEditorError::InvalidEditorCommand);
    }

    // Prefer exact-path match before splitting so unquoted paths with spaces work verbatim.
    let unquoted_candidate = if trimmed.len() >= 2
        && trimmed.starts_with('"')
        && trimmed.ends_with('"')
        && !trimmed[1..trimmed.len() - 1].contains('"')
    {
        &trimmed[1..trimmed.len() - 1]
    } else {
        trimmed
    };
    if is_existing_file(Path::new(unquoted_candidate)) {
        return Ok(ResolvedEditor {
            program: unquoted_candidate.to_owned(),
            args: Vec::new(),
        });
    }

    let mut argv = split_argv_no_shell(trimmed)?;
    if argv.is_empty() || argv[0].is_empty() {
        return Err(ExternalEditorError::InvalidEditorCommand);
    }
    let program = argv.remove(0);
    Ok(ResolvedEditor {
        program,
        args: argv,
    })
}

fn split_argv_no_shell(input: &str) -> Result<Vec<String>, ExternalEditorError> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        match quote {
            Some('"') => {
                if ch == '\\' {
                    match chars.peek().copied() {
                        Some('"') => {
                            current.push('"');
                            let _ = chars.next();
                        }
                        Some('\\') => {
                            // Collapse doubled backslashes only when escaping a following quote.
                            let mut clone = chars.clone();
                            let _ = clone.next();
                            if clone.peek() == Some(&'"') {
                                current.push('\\');
                                let _ = chars.next();
                            } else {
                                current.push('\\');
                            }
                        }
                        _ => current.push('\\'),
                    }
                } else if ch == '"' {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            Some(_) => unreachable!("only single and double quotes are tracked"),
            None => match ch {
                '"' | '\'' => {
                    in_token = true;
                    quote = Some(ch);
                }
                c if c.is_ascii_whitespace() => {
                    if in_token {
                        args.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                }
                _ => {
                    in_token = true;
                    current.push(ch);
                }
            },
        }
    }

    if quote.is_some() {
        return Err(ExternalEditorError::InvalidEditorCommand);
    }
    if in_token {
        args.push(current);
    }
    Ok(args)
}

fn is_batch_shim_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("cmd") || ext.eq_ignore_ascii_case("bat"))
}

pub(crate) fn validate_not_batch_shim_with<F>(
    program: &str,
    path_env: Option<&OsStr>,
    is_file: F,
) -> Result<(), ExternalEditorError>
where
    F: Fn(&Path) -> bool,
{
    let prog_path = Path::new(program);
    if is_batch_shim_path(prog_path) {
        return Err(ExternalEditorError::BatchShimRejected);
    }
    if prog_path.extension().is_some() || program.contains(['\\', '/', ':']) {
        return Ok(());
    }
    let Some(path_env) = path_env else {
        return Ok(());
    };
    for dir in std::env::split_paths(path_env) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        for ext in ["exe", "com"] {
            if is_file(&dir.join(format!("{program}.{ext}"))) {
                return Ok(());
            }
        }
        for ext in ["cmd", "bat"] {
            if is_file(&dir.join(format!("{program}.{ext}"))) {
                return Err(ExternalEditorError::BatchShimRejected);
            }
        }
    }
    Ok(())
}

/// Replaces literal `{path}` tokens in `template_args`, or appends `snapshot_path` at the end.
pub(crate) fn build_editor_args(template_args: &[String], snapshot_path: &Path) -> Vec<OsString> {
    if template_args
        .iter()
        .any(|arg| arg.contains(PATH_PLACEHOLDER))
    {
        let path_lossy = snapshot_path.to_string_lossy();
        template_args
            .iter()
            .map(|arg| {
                if arg == PATH_PLACEHOLDER {
                    snapshot_path.as_os_str().to_os_string()
                } else if arg.contains(PATH_PLACEHOLDER) {
                    OsString::from(arg.replace(PATH_PLACEHOLDER, &path_lossy))
                } else {
                    OsString::from(arg)
                }
            })
            .collect()
    } else {
        let mut argv: Vec<OsString> = template_args.iter().map(OsString::from).collect();
        argv.push(snapshot_path.as_os_str().to_os_string());
        argv
    }
}

fn is_managed_snapshot_name(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| name.starts_with(FILE_PREFIX) && name.ends_with(FILE_SUFFIX))
}

fn is_reparse_or_symlink(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}

fn evict_for_quota(dir: &Path, incoming_bytes: u64, max_files: usize, max_dir_bytes: u64) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(SystemTime, String, PathBuf, u64)> = Vec::new();
    let mut total_bytes = 0u64;
    for entry in entries.flatten() {
        let path = entry.path();
        if !is_managed_snapshot_name(&path) {
            continue;
        }
        let Ok(meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if is_reparse_or_symlink(&meta) || !meta.is_file() {
            continue;
        }
        let size = meta.len();
        let modified = meta.modified().unwrap_or(UNIX_EPOCH);
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default()
            .to_owned();
        total_bytes = total_bytes.saturating_add(size);
        files.push((modified, name, path, size));
    }

    files.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut remaining_count = files.len();
    for (_, _, path, size) in files {
        let count_ok = max_files > 0 && remaining_count < max_files;
        let bytes_ok = total_bytes.saturating_add(incoming_bytes) <= max_dir_bytes;
        if count_ok && bytes_ok {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            remaining_count = remaining_count.saturating_sub(1);
            total_bytes = total_bytes.saturating_sub(size);
        }
    }
}

fn next_random_suffix() -> u64 {
    let mut hasher = RandomState::new().build_hasher();
    hasher.write_u32(std::process::id());
    hasher.write_u64(NAME_COUNTER.fetch_add(1, Ordering::Relaxed));
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    hasher.write_u128(nanos);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolve_editor_precedence_and_blank_env_fallthrough() {
        let cfg = EditorSettings {
            program: r"C:\Tools\MyEditor.exe".to_owned(),
            args: vec!["--new".to_owned()],
        };
        assert_eq!(
            resolve_editor_with(Some(&cfg), Some("visual.exe"), Some("editor.exe"), |_| {
                false
            })
            .unwrap(),
            ResolvedEditor {
                program: r"C:\Tools\MyEditor.exe".to_owned(),
                args: vec!["--new".to_owned()],
            }
        );
        assert_eq!(
            resolve_editor_with(None, Some("visual.exe --wait"), Some("editor.exe"), |_| {
                false
            })
            .unwrap(),
            ResolvedEditor {
                program: "visual.exe".to_owned(),
                args: vec!["--wait".to_owned()],
            }
        );
        assert_eq!(
            resolve_editor_with(None, Some("   "), Some("editor.exe -n"), |_| false).unwrap(),
            ResolvedEditor {
                program: "editor.exe".to_owned(),
                args: vec!["-n".to_owned()],
            }
        );
        assert_eq!(
            resolve_editor_with(None, None, Some(""), |_| false).unwrap(),
            ResolvedEditor {
                program: "notepad.exe".to_owned(),
                args: Vec::new(),
            }
        );
    }

    #[test]
    fn env_parser_handles_spaces_quotes_metacharacters_and_rejects_bad_input() {
        let unquoted = r"C:\Program Files\My Editor\ed.exe";
        assert_eq!(
            resolve_editor_with(None, Some(unquoted), None, |p| p == Path::new(unquoted)).unwrap(),
            ResolvedEditor {
                program: unquoted.to_owned(),
                args: Vec::new(),
            }
        );
        assert_eq!(
            resolve_editor_with(
                None,
                Some(r#""C:\Program Files\Code\Code.exe" --reuse-window '&|;%TEMP%;$(echo hi)'"#),
                None,
                |_| false
            )
            .unwrap(),
            ResolvedEditor {
                program: r"C:\Program Files\Code\Code.exe".to_owned(),
                args: vec![
                    "--reuse-window".to_owned(),
                    "&|;%TEMP%;$(echo hi)".to_owned()
                ],
            }
        );
        for bad in [
            r#""C:\unclosed.exe"#,
            "editor.exe\nevil",
            "editor.exe\revil",
            "editor.exe\0evil",
        ] {
            assert_eq!(
                resolve_editor_with(None, Some(bad), None, |_| false),
                Err(ExternalEditorError::InvalidEditorCommand),
                "{bad:?}"
            );
        }
    }

    #[test]
    fn build_editor_args_replaces_placeholder_or_appends_path() {
        let snap = Path::new(r"C:\tmp\dir with spaces\harbor-out-1.txt");
        assert_eq!(
            build_editor_args(&["--wait".to_owned()], snap),
            vec![
                OsString::from("--wait"),
                OsString::from(r"C:\tmp\dir with spaces\harbor-out-1.txt"),
            ]
        );
        assert_eq!(
            build_editor_args(
                &[
                    "--file={path}".to_owned(),
                    "{path}".to_owned(),
                    "--end".to_owned()
                ],
                snap
            ),
            vec![
                OsString::from(r"--file=C:\tmp\dir with spaces\harbor-out-1.txt"),
                OsString::from(r"C:\tmp\dir with spaces\harbor-out-1.txt"),
                OsString::from("--end"),
            ]
        );
    }

    #[test]
    fn batch_shim_validation_rejects_cmd_bat_and_allows_exe() {
        assert_eq!(
            validate_not_batch_shim_with(r"C:\bin\code.cmd", None, |_| true),
            Err(ExternalEditorError::BatchShimRejected)
        );
        assert_eq!(
            validate_not_batch_shim_with("editor.BAT", None, |_| true),
            Err(ExternalEditorError::BatchShimRejected)
        );
        let path_env = OsString::from(r"C:\shims;C:\bins");
        assert_eq!(
            validate_not_batch_shim_with("code", Some(&path_env), |p| {
                p == Path::new(r"C:\shims\code.cmd")
            }),
            Err(ExternalEditorError::BatchShimRejected)
        );
        assert_eq!(
            validate_not_batch_shim_with("code", Some(&path_env), |p| {
                p == Path::new(r"C:\shims\code.exe") || p == Path::new(r"C:\shims\code.cmd")
            }),
            Ok(())
        );
    }

    #[test]
    fn snapshot_store_enforces_size_limit_fifo_quota_and_ttl_without_leaking_text() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("editor-snapshots");
        let base = SystemTime::now() - Duration::from_secs(100);
        let limits = StoreLimits {
            max_snapshot_bytes: 16,
            max_files: 2,
            max_dir_bytes: 20,
            file_ttl: Duration::from_secs(60),
        };

        assert_eq!(
            save_snapshot_text_with_limits(&dir, "0123456789abcdefX", base, limits),
            Err(ExternalEditorError::SnapshotTooLarge)
        );

        let p1 = save_snapshot_text_with_limits(&dir, "first-111", base, limits).unwrap();
        fs::File::options()
            .write(true)
            .open(&p1)
            .unwrap()
            .set_modified(base)
            .unwrap();
        let p2 = save_snapshot_text_with_limits(
            &dir,
            "second-22",
            base + Duration::from_secs(10),
            limits,
        )
        .unwrap();
        fs::File::options()
            .write(true)
            .open(&p2)
            .unwrap()
            .set_modified(base + Duration::from_secs(10))
            .unwrap();
        let unmanaged = dir.join("keep.txt");
        fs::write(&unmanaged, "stay").unwrap();

        // Writing a third file evicts the oldest managed file while keeping unmanaged files.
        let p3 = save_snapshot_text_with_limits(
            &dir,
            "third-333",
            base + Duration::from_secs(20),
            limits,
        )
        .unwrap();
        fs::File::options()
            .write(true)
            .open(&p3)
            .unwrap()
            .set_modified(base + Duration::from_secs(20))
            .unwrap();
        assert!(!p1.exists());
        assert!(p2.exists());
        assert!(p3.exists());
        assert!(unmanaged.exists());
        assert_eq!(fs::read_to_string(&p3).unwrap(), "third-333");

        // Expired managed files are removed by TTL cleanup; unmanaged file stays.
        let removed = cleanup_expired_snapshots_with(
            &dir,
            base + Duration::from_secs(120),
            Duration::from_secs(60),
        );
        assert_eq!(removed, 2);
        assert!(!p2.exists());
        assert!(!p3.exists());
        assert!(unmanaged.exists());

        // Error Display never leaks snapshot contents or paths.
        for err in [
            ExternalEditorError::SnapshotTooLarge,
            ExternalEditorError::InsecureDirectory,
            ExternalEditorError::IoFailed,
            ExternalEditorError::InvalidEditorCommand,
            ExternalEditorError::BatchShimRejected,
            ExternalEditorError::ExecutableNotFound,
            ExternalEditorError::SpawnFailed,
        ] {
            let msg = err.to_string();
            assert!(!msg.contains("harbor-out-"));
            assert!(!msg.contains("third-333"));
        }
    }

    #[test]
    fn open_text_missing_executable_cleans_up_snapshot_and_reports_not_found() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("editor-snapshots");
        let cfg = EditorSettings {
            program: temp
                .path()
                .join("definitely-missing-editor.exe")
                .to_string_lossy()
                .into_owned(),
            args: Vec::new(),
        };
        assert_eq!(
            open_text_in_external_editor(&dir, Some(&cfg), "secret output"),
            Err(ExternalEditorError::ExecutableNotFound)
        );
        let remaining: Vec<_> = fs::read_dir(&dir).unwrap().flatten().collect();
        assert!(remaining.is_empty());
    }

    #[test]
    fn spawn_delivers_structured_argv_and_snapshot_verbatim_without_shell() {
        const RECORD_ENV: &str = "HARBOR_TEST_EDITOR_RECORD";
        if let Ok(record_path) = std::env::var(RECORD_ENV) {
            let args: Vec<String> = std::env::args().skip(1).collect();
            let snapshot_body = args
                .last()
                .and_then(|p| fs::read_to_string(p).ok())
                .unwrap_or_default();
            let payload = format!("{}\n---BODY---\n{}", args.join("\n"), snapshot_body);
            fs::write(record_path, payload).unwrap();
            return;
        }

        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("dir with spaces").join("editor-snapshots");
        let record_path = temp.path().join("argv-record.txt");
        let exe = std::env::current_exe().unwrap();
        let cfg = EditorSettings {
            program: exe.to_string_lossy().into_owned(),
            args: vec![
                "--exact".to_owned(),
                "external_editor::tests::spawn_delivers_structured_argv_and_snapshot_verbatim_without_shell".to_owned(),
                "&|;%TEMP%;$(echo hi)".to_owned(),
            ],
        };
        let snapshot_path =
            save_snapshot_text(&dir, "plain output\nline 2", SystemTime::now()).unwrap();
        let argv = build_editor_args(&cfg.args, &snapshot_path);
        let status = Command::new(&cfg.program)
            .args(&argv)
            .env(RECORD_ENV, &record_path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());

        let recorded = fs::read_to_string(&record_path).unwrap();
        assert!(recorded.contains("&|;%TEMP%;$(echo hi)"));
        assert!(recorded.contains("---BODY---\nplain output\nline 2"));
    }
}
