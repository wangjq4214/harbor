//! Host diagnostics: bounded rolling logs, crash retention, panic hook, and fatal feedback.

#[cfg(test)]
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
#[cfg(test)]
use std::time::UNIX_EPOCH;

mod bundle;

pub(crate) use bundle::{
    CliAction, DiagnosticBundleInput, DiagnosticConfigNotice, DiagnosticGpuSummary,
    export_diagnostic_bundle, parse_cli_args,
};
#[cfg(test)]
pub(crate) use bundle::{CliEndpointArgs, DEFAULT_BUNDLE_TAIL_BYTES, DiagnosticServerSummary};
#[cfg(not(test))]
use harbor_diagnostics::DEFAULT_MAX_CRASH_FILES;
use harbor_diagnostics::DiagnosticsProfile;
pub(crate) use harbor_diagnostics::{CRASH_FILE_SUFFIX, format_utc_compact, format_utc_iso};
#[cfg(test)]
pub(crate) use harbor_diagnostics::{
    DEFAULT_MAX_CRASH_FILES, MAX_CRASH_DETAILS_BYTES, RollingFileWriter,
};
use tracing_appender::non_blocking::WorkerGuard;

pub(crate) const SUPPRESS_FATAL_DIALOG_ENV: &str = "HARBOR_SUPPRESS_FATAL_DIALOG";
pub(crate) const LOG_FILE_NAME: &str = CLIENT_PROFILE.log_file_name;
pub(crate) const CRASH_FILE_PREFIX: &str = CLIENT_PROFILE.crash_file_prefix;

const MAX_DIALOG_SUMMARY_CHARS: usize = 400;

const CLIENT_PROFILE: DiagnosticsProfile = DiagnosticsProfile {
    log_file_name: "harbor.log",
    crash_file_prefix: "crash-",
    report_header: "Harbor Crash Report",
    service_name: "harbor",
    version: env!("CARGO_PKG_VERSION"),
};

static ACTIVE_LOG_DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
static CRASH_SEQUENCE: AtomicU64 = AtomicU64::new(0);
static FATAL_DIALOG_SHOWN: AtomicBool = AtomicBool::new(false);

/// Resolves Harbor's log directory (`cwd` in debug builds, `~/.harbor/` in release builds).
///
/// Never panics if the home directory or working directory cannot be determined.
pub(crate) fn resolve_log_dir() -> Result<PathBuf, String> {
    harbor_diagnostics::resolve_log_dir()
}

/// Returns the active log directory recorded during tracing initialization, if writable.
pub(crate) fn active_log_dir() -> Option<PathBuf> {
    harbor_diagnostics::active_log_dir(&ACTIVE_LOG_DIR)
}

/// Initializes size-bounded rolling JSON logging and records the active log directory.
///
/// Falls back to a no-op sink if directory creation or file opening fails so startup
/// never panics on unwritable log paths.
pub(crate) fn init_tracing() -> WorkerGuard {
    harbor_diagnostics::init_tracing(&CLIENT_PROFILE, &ACTIVE_LOG_DIR)
}

#[cfg(test)]
fn init_tracing_with_dir(
    dir_result: Result<PathBuf, String>,
) -> (WorkerGuard, Option<PathBuf>, Option<String>) {
    harbor_diagnostics::init_tracing_with_dir(&CLIENT_PROFILE, dir_result)
}

/// Installs a process-wide panic hook that writes a redacted crash record and
/// notifies interactive Windows users without leaking terminal or secret contents.
pub(crate) fn install_panic_hook() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let (location, payload) = harbor_diagnostics::format_panic_info(info);
        let summary = format!("Unhandled panic at {location}");
        let details = format!("location: {location}\nmessage: {payload}");
        tracing::error!(%location, panic = %payload, "unhandled application panic");
        report_fatal("panic", &summary, &details);
        previous(info);
    }));
}

/// Persists a redacted `crash-*.log` file and optionally presents a native Windows
/// fatal dialog when running interactively outside automated tests.
pub(crate) fn report_fatal(category: &str, summary: &str, details: &str) -> Option<PathBuf> {
    let log_dir = active_log_dir();
    let crash_path = log_dir.as_deref().and_then(|dir| {
        persist_crash_record_in_dir(dir, category, summary, details, DEFAULT_MAX_CRASH_FILES)
    });

    if should_show_fatal_dialog() && !FATAL_DIALOG_SHOWN.swap(true, Ordering::AcqRel) {
        let body = format_fatal_dialog_message(
            category,
            summary,
            crash_path.as_deref(),
            log_dir.as_deref(),
        );
        show_native_fatal_dialog("Harbor — Fatal Error", &body);
    }

    crash_path
}

/// Persists a bounded, redacted crash record in `dir` and prunes older `crash-*.log` files.
pub(crate) fn persist_crash_record_in_dir(
    dir: &Path,
    category: &str,
    summary: &str,
    details: &str,
    max_files: usize,
) -> Option<PathBuf> {
    harbor_diagnostics::persist_crash_record_in_dir(
        &CLIENT_PROFILE,
        &CRASH_SEQUENCE,
        dir,
        category,
        summary,
        details,
        max_files,
    )
}

pub(crate) fn format_fatal_dialog_message(
    category: &str,
    summary: &str,
    crash_path: Option<&Path>,
    log_dir: Option<&Path>,
) -> String {
    let short_summary: String = summary.chars().take(MAX_DIALOG_SUMMARY_CHARS).collect();
    let location_line = if let Some(path) = crash_path {
        format!("Crash report: {}", path.display())
    } else if let Some(dir) = log_dir {
        format!("Log directory: {}", dir.display())
    } else {
        "Log directory: unavailable (could not write crash report to disk)".to_owned()
    };

    format!(
        "Harbor encountered a fatal {category} error and must close.\n\n\
         {short_summary}\n\n\
         {location_line}\n\
         Terminal contents, clipboard data, and environment values are excluded by default."
    )
}

pub(crate) fn should_show_fatal_dialog() -> bool {
    if cfg!(test) {
        return false;
    }
    let env_val = std::env::var(SUPPRESS_FATAL_DIALOG_ENV).ok();
    should_show_fatal_dialog_with_env(env_val.as_deref())
}

pub(crate) fn should_show_fatal_dialog_with_env(env_value: Option<&str>) -> bool {
    if !cfg!(target_os = "windows") {
        return false;
    }
    !matches!(
        env_value.map(str::trim),
        Some(value)
            if value == "1"
                || value.eq_ignore_ascii_case("true")
                || value.eq_ignore_ascii_case("yes")
    )
}

#[cfg(windows)]
fn show_native_fatal_dialog(title: &str, message: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
    use windows::core::PCWSTR;

    let title_wide: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    let message_wide: Vec<u16> = message.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        let _ = MessageBoxW(
            None,
            PCWSTR(message_wide.as_ptr()),
            PCWSTR(title_wide.as_ptr()),
            MB_OK | MB_ICONERROR,
        );
    }
}

#[cfg(not(windows))]
fn show_native_fatal_dialog(_title: &str, _message: &str) {}

#[cfg(test)]
mod tests;
