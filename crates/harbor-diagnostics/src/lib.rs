//! Shared rolling JSON logging, bounded crash persistence, and UTC helpers for Harbor binaries.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

pub use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::filter::{EnvFilter, LevelFilter};

pub const DEFAULT_MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;
pub const DEFAULT_MAX_ROTATED_LOGS: usize = 3;
pub const DEFAULT_MAX_CRASH_FILES: usize = 10;

pub const CRASH_FILE_SUFFIX: &str = ".log";
pub const MAX_CRASH_DETAILS_BYTES: usize = 64 * 1024;

/// Binary-specific naming and report header configuration.
#[derive(Clone, Copy)]
pub struct DiagnosticsProfile {
    pub log_file_name: &'static str,
    pub crash_file_prefix: &'static str,
    pub report_header: &'static str,
    pub service_name: &'static str,
    pub version: &'static str,
}

/// Process-scoped diagnostics state binding a [`DiagnosticsProfile`] to its
/// active log directory slot and crash-file sequence counter.
pub struct DiagnosticsContext {
    profile: DiagnosticsProfile,
    active_log_dir: OnceLock<Option<PathBuf>>,
    crash_sequence: AtomicU64,
}

impl DiagnosticsContext {
    pub const fn new(profile: DiagnosticsProfile) -> Self {
        Self {
            profile,
            active_log_dir: OnceLock::new(),
            crash_sequence: AtomicU64::new(0),
        }
    }

    pub const fn profile(&self) -> &DiagnosticsProfile {
        &self.profile
    }

    pub fn active_log_dir(&self) -> Option<PathBuf> {
        active_log_dir(&self.active_log_dir)
    }

    pub fn init_tracing(&self) -> WorkerGuard {
        init_tracing(&self.profile, &self.active_log_dir)
    }

    pub fn init_tracing_with_dir(
        &self,
        dir_result: Result<PathBuf, String>,
    ) -> (WorkerGuard, Option<PathBuf>, Option<String>) {
        init_tracing_with_dir(&self.profile, dir_result)
    }

    pub fn persist_crash_record_in_dir(
        &self,
        dir: &Path,
        category: &str,
        summary: &str,
        details: &str,
        max_files: usize,
    ) -> Option<PathBuf> {
        persist_crash_record_in_dir(
            &self.profile,
            &self.crash_sequence,
            dir,
            category,
            summary,
            details,
            max_files,
        )
    }
}

/// Resolves Harbor's log directory (`cwd` in debug builds, `~/.harbor/` in release builds).
///
/// Never panics if the home directory or working directory cannot be determined.
pub fn resolve_log_dir() -> Result<PathBuf, String> {
    if cfg!(debug_assertions) {
        std::env::current_dir().map_err(|error| format!("resolve working directory: {error}"))
    } else {
        let home = dirs::home_dir().ok_or_else(|| "user home directory not found".to_owned())?;
        Ok(home.join(".harbor"))
    }
}

/// Returns the active log directory recorded during tracing initialization, if writable.
pub fn active_log_dir(slot: &OnceLock<Option<PathBuf>>) -> Option<PathBuf> {
    slot.get()
        .cloned()
        .unwrap_or_else(|| resolve_log_dir().ok())
}

/// Initializes size-bounded rolling JSON logging and records the active log directory.
///
/// Falls back to a no-op sink if directory creation or file opening fails so startup
/// never panics on unwritable log paths.
pub fn init_tracing(profile: &DiagnosticsProfile, slot: &OnceLock<Option<PathBuf>>) -> WorkerGuard {
    let (guard, log_dir, init_error) = init_tracing_with_dir(profile, resolve_log_dir());
    let _ = slot.set(log_dir.clone());
    if let Some(dir) = log_dir {
        tracing::info!(
            service = profile.service_name,
            log_dir = %dir.display(),
            "tracing initialized"
        );
    } else if let Some(error) = init_error {
        tracing::warn!(
            service = profile.service_name,
            %error,
            "log directory unavailable; file logging disabled"
        );
    }
    guard
}

pub fn init_tracing_with_dir(
    profile: &DiagnosticsProfile,
    dir_result: Result<PathBuf, String>,
) -> (WorkerGuard, Option<PathBuf>, Option<String>) {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(log_level().to_string()));

    let (writer, active_dir, init_error) = match dir_result {
        Ok(dir) => match RollingFileWriter::open(
            dir.clone(),
            profile.log_file_name,
            DEFAULT_MAX_LOG_BYTES,
            DEFAULT_MAX_ROTATED_LOGS,
        ) {
            Ok(writer) => (BoxMakeWriter::Rolling(writer), Some(dir), None),
            Err(error) => (BoxMakeWriter::Sink, None, Some(error)),
        },
        Err(error) => (BoxMakeWriter::Sink, None, Some(error)),
    };

    let (non_blocking, guard) = tracing_appender::non_blocking(writer);
    let _ = tracing_subscriber::fmt()
        .json()
        .with_env_filter(filter)
        .with_writer(non_blocking)
        .try_init();

    (guard, active_dir, init_error)
}

enum BoxMakeWriter {
    Rolling(RollingFileWriter),
    Sink,
}

impl Write for BoxMakeWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Rolling(writer) => writer.write(buf),
            Self::Sink => Ok(buf.len()),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Rolling(writer) => writer.flush(),
            Self::Sink => Ok(()),
        }
    }
}

/// Size-bounded rolling log writer rotating `<base>.1` .. `<base>.<max_rotated>`.
pub struct RollingFileWriter {
    state: Mutex<RollingState>,
}

struct RollingState {
    dir: PathBuf,
    base_name: String,
    max_bytes: u64,
    max_rotated: usize,
    file: Option<File>,
    current_bytes: u64,
}

impl RollingFileWriter {
    pub fn open(
        dir: PathBuf,
        base_name: impl Into<String>,
        max_bytes: u64,
        max_rotated: usize,
    ) -> Result<Self, String> {
        fs::create_dir_all(&dir)
            .map_err(|error| format!("create log directory {}: {error}", dir.display()))?;
        let base_name = base_name.into();
        let active_path = dir.join(&base_name);
        let file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&active_path)
            .map_err(|error| format!("open log file {}: {error}", active_path.display()))?;
        let current_bytes = file.metadata().map(|meta| meta.len()).unwrap_or(0);
        Ok(Self {
            state: Mutex::new(RollingState {
                dir,
                base_name,
                max_bytes: max_bytes.max(1),
                max_rotated,
                file: Some(file),
                current_bytes,
            }),
        })
    }
}

impl RollingState {
    fn active_path(&self) -> PathBuf {
        self.dir.join(&self.base_name)
    }

    fn rotated_path(&self, index: usize) -> PathBuf {
        self.dir.join(format!("{}.{index}", self.base_name))
    }

    fn rotate(&mut self) {
        // Close the active file before renaming on Windows.
        self.file.take();
        self.current_bytes = 0;

        if self.max_rotated == 0 {
            let _ = fs::remove_file(self.active_path());
        } else {
            let oldest = self.rotated_path(self.max_rotated);
            if oldest.exists() {
                let _ = fs::remove_file(&oldest);
            }
            for index in (1..self.max_rotated).rev() {
                let src = self.rotated_path(index);
                if src.exists() {
                    let dst = self.rotated_path(index + 1);
                    let _ = fs::remove_file(&dst);
                    let _ = fs::rename(&src, &dst);
                }
            }
            let active = self.active_path();
            if active.exists() {
                let first_backup = self.rotated_path(1);
                let _ = fs::remove_file(&first_backup);
                if fs::rename(&active, &first_backup).is_err() {
                    // Fallback: truncate in place if rename is blocked.
                    if let Ok(file) = OpenOptions::new()
                        .create(true)
                        .write(true)
                        .truncate(true)
                        .open(&active)
                    {
                        self.file = Some(file);
                        return;
                    }
                }
            }
        }

        if let Ok(file) = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.active_path())
        {
            self.current_bytes = file.metadata().map(|meta| meta.len()).unwrap_or(0);
            self.file = Some(file);
        }
    }

    fn write_bytes(&mut self, buf: &[u8]) {
        if self.file.is_none()
            && let Ok(file) = OpenOptions::new()
                .create(true)
                .append(true)
                .open(self.active_path())
        {
            self.current_bytes = file.metadata().map(|meta| meta.len()).unwrap_or(0);
            self.file = Some(file);
        }

        let incoming = buf.len() as u64;
        if self.current_bytes > 0 && self.current_bytes.saturating_add(incoming) > self.max_bytes {
            self.rotate();
        }

        if let Some(file) = self.file.as_mut() {
            if file.write_all(buf).is_ok() {
                self.current_bytes = self.current_bytes.saturating_add(incoming);
            } else {
                // Degrade gracefully without panicking if disk fills or handle breaks.
                self.file.take();
            }
        }
    }
}

impl Write for RollingFileWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let Ok(mut state) = self.state.lock() else {
            return Ok(buf.len());
        };
        state.write_bytes(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        if let Ok(mut state) = self.state.lock()
            && let Some(file) = state.file.as_mut()
        {
            let _ = file.flush();
        }
        Ok(())
    }
}

/// Extracts `(location, payload)` strings from a standard panic hook payload.
pub fn format_panic_info(info: &std::panic::PanicHookInfo<'_>) -> (String, String) {
    let payload = if let Some(text) = info.payload().downcast_ref::<&str>() {
        (*text).to_owned()
    } else if let Some(text) = info.payload().downcast_ref::<String>() {
        text.clone()
    } else {
        "non-string panic payload".to_owned()
    };
    let location = info
        .location()
        .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
        .unwrap_or_else(|| "unknown location".to_owned());
    (location, payload)
}

/// Persists a bounded, redacted crash record in `dir` and prunes older matching files.
pub fn persist_crash_record_in_dir(
    profile: &DiagnosticsProfile,
    sequence: &AtomicU64,
    dir: &Path,
    category: &str,
    summary: &str,
    details: &str,
    max_files: usize,
) -> Option<PathBuf> {
    if max_files == 0 {
        return None;
    }
    fs::create_dir_all(dir).ok()?;
    let now = SystemTime::now();
    let compact_ts = format_utc_compact(now);
    let iso_ts = format_utc_iso(now);
    let seq = sequence.fetch_add(1, Ordering::Relaxed) % 10_000;
    let file_name = format!(
        "{}{compact_ts}-{seq:04}{CRASH_FILE_SUFFIX}",
        profile.crash_file_prefix
    );
    let path = dir.join(file_name);

    let payload = format_crash_record(profile, &iso_ts, category, summary, details);
    fs::write(&path, payload.as_bytes()).ok()?;
    prune_crash_files(profile.crash_file_prefix, dir, max_files);
    Some(path)
}

pub fn format_crash_record(
    profile: &DiagnosticsProfile,
    utc_iso: &str,
    category: &str,
    summary: &str,
    details: &str,
) -> String {
    let build_profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let bounded_details = truncate_utf8(details, MAX_CRASH_DETAILS_BYTES);
    format!(
        "{}\n\
         timestamp_utc: {utc_iso}\n\
         harbor_version: {}\n\
         build_profile: {build_profile}\n\
         os: {}\n\
         arch: {}\n\
         category: {category}\n\
         redaction: terminal screen/scrollback, clipboard contents, and environment variable values are excluded by default.\n\
         summary: {summary}\n\
         details:\n\
         {bounded_details}\n",
        profile.report_header,
        profile.version,
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

fn truncate_utf8(input: &str, max_bytes: usize) -> &str {
    if input.len() <= max_bytes {
        return input;
    }
    let mut end = max_bytes;
    while end > 0 && !input.is_char_boundary(end) {
        end -= 1;
    }
    &input[..end]
}

fn prune_crash_files(prefix: &str, dir: &Path, max_files: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut crash_files = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let name_str = name.to_str()?;
            if name_str.starts_with(prefix) && name_str.ends_with(CRASH_FILE_SUFFIX) {
                Some((name_str.to_owned(), entry.path()))
            } else {
                None
            }
        })
        .collect::<Vec<_>>();

    crash_files.sort_by(|a, b| a.0.cmp(&b.0));
    if crash_files.len() > max_files {
        let remove_count = crash_files.len() - max_files;
        for (_, path) in crash_files.into_iter().take(remove_count) {
            let _ = fs::remove_file(path);
        }
    }
}

pub fn format_utc_compact(time: SystemTime) -> String {
    let (year, month, day, hour, minute, second) = utc_components(time);
    format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}Z")
}

pub fn format_utc_iso(time: SystemTime) -> String {
    let (year, month, day, hour, minute, second) = utc_components(time);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

fn utc_components(time: SystemTime) -> (i64, u32, u32, u32, u32, u32) {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let rem = (secs % 86_400) as u32;
    let hour = rem / 3_600;
    let minute = (rem % 3_600) / 60;
    let second = rem % 60;
    let (year, month, day) = civil_from_days(days);
    (year, month, day, hour, minute, second)
}

/// Converts days since Unix epoch (1970-01-01) to proleptic Gregorian `(year, month, day)`.
/// Algorithm from Howard Hinnant's `civil_from_days`.
fn civil_from_days(days_since_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_epoch + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + i64::from(m <= 2);
    (year, m as u32, d as u32)
}

#[cfg(debug_assertions)]
/// Debug builds keep dependency startup logs quiet; wgpu/naga DEBUG output makes launch visibly slow.
fn log_level() -> LevelFilter {
    LevelFilter::INFO
}

#[cfg(not(debug_assertions))]
/// Release builds keep only warnings and errors.
fn log_level() -> LevelFilter {
    LevelFilter::WARN
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rolling_file_writer_rotates_within_bounds() {
        let temp = tempfile::tempdir().unwrap();
        let mut writer =
            RollingFileWriter::open(temp.path().to_path_buf(), "test.log", 64, 2).unwrap();
        for i in 0..12 {
            let line = format!("entry-{i:02}-payload-0123456789\n");
            writer.write_all(line.as_bytes()).unwrap();
        }
        writer.flush().unwrap();

        assert!(temp.path().join("test.log").exists());
        assert!(temp.path().join("test.log.1").exists());
        assert!(temp.path().join("test.log.2").exists());
        assert!(!temp.path().join("test.log.3").exists());
    }

    #[test]
    fn utc_formatting_and_utf8_truncation_are_sound() {
        let t = UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        assert_eq!(format_utc_compact(t), "20231114-221320Z");
        assert_eq!(format_utc_iso(t), "2023-11-14T22:13:20Z");

        let s = "abc中def";
        assert_eq!(truncate_utf8(s, 4), "abc");
        assert_eq!(truncate_utf8(s, 6), "abc中");
    }

    #[test]
    fn diagnostics_context_prunes_crash_records_and_writes_redaction_header() {
        static CTX: DiagnosticsContext = DiagnosticsContext::new(DiagnosticsProfile {
            log_file_name: "unit.log",
            crash_file_prefix: "crash-unit-",
            report_header: "Unit Crash Report",
            service_name: "unit",
            version: "0.0.0",
        });
        let temp = tempfile::tempdir().unwrap();
        let mut paths = Vec::new();
        for i in 0..4 {
            let p = CTX
                .persist_crash_record_in_dir(
                    temp.path(),
                    "panic",
                    &format!("fault #{i}"),
                    "body",
                    2,
                )
                .unwrap();
            paths.push(p);
        }
        let retained: Vec<_> = fs::read_dir(temp.path())
            .unwrap()
            .filter_map(Result::ok)
            .collect();
        assert_eq!(retained.len(), 2);
        assert!(!paths[0].exists());
        assert!(!paths[1].exists());
        let body = fs::read_to_string(&paths[3]).unwrap();
        assert!(body.contains("Unit Crash Report"));
        assert!(body.contains("redaction:"));
    }
}
