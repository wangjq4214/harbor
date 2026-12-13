//! Headless daemon diagnostics: bounded rolling logs, crash retention, and panic hook.

use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use tracing_appender::non_blocking::WorkerGuard;
use tracing_subscriber::filter::{EnvFilter, LevelFilter};

pub const DEFAULT_MAX_LOG_BYTES: u64 = 5 * 1024 * 1024;
pub const DEFAULT_MAX_ROTATED_LOGS: usize = 3;
pub const DEFAULT_MAX_CRASH_FILES: usize = 10;

const LOG_FILE_NAME: &str = "harbor-server.log";
const CRASH_FILE_PREFIX: &str = "crash-server-";
const CRASH_FILE_SUFFIX: &str = ".log";
const MAX_CRASH_DETAILS_BYTES: usize = 64 * 1024;

static ACTIVE_LOG_DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
static CRASH_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Resolves Harbor server's log directory (`cwd` in debug builds, `~/.harbor/` in release builds).
pub fn resolve_log_dir() -> Result<PathBuf, String> {
    #[cfg(debug_assertions)]
    {
        std::env::current_dir().map_err(|error| format!("resolve working directory: {error}"))
    }
    #[cfg(not(debug_assertions))]
    {
        let home = dirs::home_dir().ok_or_else(|| "user home directory not found".to_owned())?;
        Ok(home.join(".harbor"))
    }
}

/// Returns the active log directory recorded during tracing initialization, if writable.
pub fn active_log_dir() -> Option<PathBuf> {
    ACTIVE_LOG_DIR
        .get()
        .cloned()
        .unwrap_or_else(|| resolve_log_dir().ok())
}

/// Initializes size-bounded rolling JSON logging to `harbor-server.log` and records the log dir.
pub fn init_tracing() -> WorkerGuard {
    let (guard, log_dir, init_error) = init_tracing_with_dir(resolve_log_dir());
    let _ = ACTIVE_LOG_DIR.set(log_dir.clone());
    if let Some(dir) = log_dir {
        tracing::info!(log_dir = %dir.display(), "harbor-server tracing initialized");
    } else if let Some(error) = init_error {
        tracing::warn!(%error, "harbor-server log directory unavailable; file logging disabled");
    }
    guard
}

fn init_tracing_with_dir(
    dir_result: Result<PathBuf, String>,
) -> (WorkerGuard, Option<PathBuf>, Option<String>) {
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(log_level().to_string()));

    let (writer, active_dir, init_error) = match dir_result {
        Ok(dir) => match RollingFileWriter::open(
            dir.clone(),
            LOG_FILE_NAME,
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
                if fs::rename(&active, &first_backup).is_err()
                    && let Ok(file) = OpenOptions::new()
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

/// Installs a headless panic hook that persists a redacted `crash-server-*.log` record.
///
/// Never displays a blocking modal dialog so daemon panics exit cleanly and surface
/// disconnect state to attached frontends.
pub fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = panic_payload_text(info);
        let location = info
            .location()
            .map(|loc| format!("{}:{}:{}", loc.file(), loc.line(), loc.column()))
            .unwrap_or_else(|| "unknown location".to_owned());
        let summary = format!("Unhandled server panic at {location}");
        let details = format!("location: {location}\nmessage: {payload}");
        tracing::error!(%location, panic = %payload, "unhandled harbor-server panic");
        if let Some(dir) = active_log_dir() {
            let _ = persist_crash_record_in_dir(
                &dir,
                "panic",
                &summary,
                &details,
                DEFAULT_MAX_CRASH_FILES,
            );
        }
        previous(info);
    }));
}

fn panic_payload_text(info: &std::panic::PanicHookInfo<'_>) -> String {
    if let Some(text) = info.payload().downcast_ref::<&str>() {
        (*text).to_owned()
    } else if let Some(text) = info.payload().downcast_ref::<String>() {
        text.clone()
    } else {
        "non-string panic payload".to_owned()
    }
}

/// Persists a bounded, redacted crash record in `dir` and prunes older `crash-server-*.log` files.
pub fn persist_crash_record_in_dir(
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
    let seq = CRASH_SEQUENCE.fetch_add(1, Ordering::Relaxed) % 10_000;
    let file_name = format!("{CRASH_FILE_PREFIX}{compact_ts}-{seq:04}{CRASH_FILE_SUFFIX}");
    let path = dir.join(file_name);

    let payload = format_crash_record(&iso_ts, category, summary, details);
    fs::write(&path, payload.as_bytes()).ok()?;
    prune_crash_files(dir, max_files);
    Some(path)
}

pub fn format_crash_record(utc_iso: &str, category: &str, summary: &str, details: &str) -> String {
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let bounded_details = truncate_utf8(details, MAX_CRASH_DETAILS_BYTES);
    format!(
        "Harbor Server Crash Report\n\
         timestamp_utc: {utc_iso}\n\
         harbor_version: {}\n\
         build_profile: {profile}\n\
         os: {}\n\
         arch: {}\n\
         category: {category}\n\
         redaction: terminal screen/scrollback, clipboard contents, and environment variable values are excluded by default.\n\
         summary: {summary}\n\
         details:\n\
         {bounded_details}\n",
        env!("CARGO_PKG_VERSION"),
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

fn prune_crash_files(dir: &Path, max_files: usize) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut crash_files = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let name = entry.file_name();
            let name_str = name.to_str()?;
            if name_str.starts_with(CRASH_FILE_PREFIX) && name_str.ends_with(CRASH_FILE_SUFFIX) {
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

fn format_utc_compact(time: SystemTime) -> String {
    let (year, month, day, hour, minute, second) = utc_components(time);
    format!("{year:04}{month:02}{day:02}-{hour:02}{minute:02}{second:02}Z")
}

fn format_utc_iso(time: SystemTime) -> String {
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
fn log_level() -> LevelFilter {
    LevelFilter::INFO
}

#[cfg(not(debug_assertions))]
fn log_level() -> LevelFilter {
    LevelFilter::WARN
}

#[cfg(test)]
mod tests;
