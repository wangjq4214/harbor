//! Redacted diagnostic bundle collector shared between headless CLI and Command Palette.

use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::SystemTime;

use super::{
    CRASH_FILE_PREFIX, CRASH_FILE_SUFFIX, LOG_FILE_NAME, format_utc_compact, format_utc_iso,
    resolve_log_dir,
};

const SERVER_LOG_FILE_NAME: &str = "harbor-server.log";
pub(crate) const DEFAULT_BUNDLE_TAIL_BYTES: usize = 256 * 1024;
static BUNDLE_SEQUENCE: AtomicU64 = AtomicU64::new(0);

/// Optional CLI endpoint overrides passed to `harbor.exe` (`--instance` / `--pipe`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CliEndpointArgs {
    pub(crate) instance: Option<String>,
    pub(crate) pipe: Option<String>,
}

/// Parsed CLI intent for Harbor's main entry point.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CliAction {
    RunApp {
        endpoint: CliEndpointArgs,
    },
    ExportDiagnostics {
        output: Option<PathBuf>,
        endpoint: CliEndpointArgs,
    },
    QuitServer {
        endpoint: CliEndpointArgs,
    },
}

fn parse_non_empty_cli_value(flag: &str, value: Option<OsString>) -> Result<String, String> {
    let value = value.ok_or_else(|| format!("{flag} requires a value"))?;
    let text = value.to_string_lossy();
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Err(format!("{flag} requires a non-empty value"));
    }
    Ok(trimmed.to_owned())
}

/// Parses command-line arguments prior to creating a GUI window, GPU, or PTY.
pub(crate) fn parse_cli_args<I>(args: I) -> Result<CliAction, String>
where
    I: IntoIterator<Item = OsString>,
{
    let mut diagnostics = false;
    let mut quit_server = false;
    let mut output: Option<PathBuf> = None;
    let mut endpoint = CliEndpointArgs::default();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy();
        match text.as_ref() {
            "--diagnostics" => diagnostics = true,
            "--quit-server" => quit_server = true,
            "--output" => {
                let value = iter
                    .next()
                    .ok_or_else(|| "--output requires a directory path".to_owned())?;
                if value.is_empty() {
                    return Err("--output requires a non-empty directory path".to_owned());
                }
                output = Some(PathBuf::from(value));
            }
            "--instance" => {
                endpoint.instance = Some(parse_non_empty_cli_value("--instance", iter.next())?);
            }
            "--pipe" => {
                endpoint.pipe = Some(parse_non_empty_cli_value("--pipe", iter.next())?);
            }
            other if other.starts_with("--output=") => {
                let value = &other["--output=".len()..];
                if value.is_empty() {
                    return Err("--output requires a non-empty directory path".to_owned());
                }
                output = Some(PathBuf::from(value));
            }
            other if other.starts_with("--instance=") => {
                let value = &other["--instance=".len()..];
                endpoint.instance = Some(parse_non_empty_cli_value(
                    "--instance",
                    Some(OsString::from(value)),
                )?);
            }
            other if other.starts_with("--pipe=") => {
                let value = &other["--pipe=".len()..];
                endpoint.pipe = Some(parse_non_empty_cli_value(
                    "--pipe",
                    Some(OsString::from(value)),
                )?);
            }
            other => {
                return Err(format!("unknown argument: {other}"));
            }
        }
    }
    if output.is_some() && !diagnostics {
        return Err("--output can only be used together with --diagnostics".to_owned());
    }
    if diagnostics && quit_server {
        return Err("--diagnostics cannot be combined with --quit-server".to_owned());
    }
    if quit_server {
        Ok(CliAction::QuitServer { endpoint })
    } else if diagnostics {
        Ok(CliAction::ExportDiagnostics { output, endpoint })
    } else {
        Ok(CliAction::RunApp { endpoint })
    }
}

/// Sanitized GPU adapter/backend summary included in `summary.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DiagnosticGpuSummary {
    pub(crate) initialized: bool,
    pub(crate) adapter_name: Option<String>,
    pub(crate) backend: Option<String>,
    pub(crate) device_type: Option<String>,
}

/// Sanitized background daemon status summary included in `summary.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct DiagnosticServerSummary {
    pub(crate) reachable: bool,
    pub(crate) pid: Option<u32>,
    pub(crate) tab_count: Option<usize>,
    pub(crate) attached: Option<bool>,
    pub(crate) portable: bool,
}

/// Non-blocking status probe of the running `harbor-server` instance (never auto-starts one).
fn probe_server_status_at(
    endpoint: &harbor_ipc::endpoint::PipeEndpoint,
) -> DiagnosticServerSummary {
    let is_portable = endpoint.is_portable();
    let Ok(mut stream) = harbor_ipc::transport::PipeStream::connect(
        &endpoint.pipe_name,
        std::time::Duration::from_millis(200),
    ) else {
        return DiagnosticServerSummary {
            portable: is_portable,
            ..DiagnosticServerSummary::default()
        };
    };
    match harbor_ipc::transport::client_handshake(
        &mut stream,
        harbor_ipc::protocol::ConnectMode::ProbeStatus,
    ) {
        Ok(hello) => match hello.outcome {
            harbor_ipc::protocol::HandshakeOutcome::Status(status) => DiagnosticServerSummary {
                reachable: true,
                pid: Some(status.server_pid),
                tab_count: Some(status.tab_count),
                attached: Some(status.attached),
                portable: status.portable,
            },
            _ => DiagnosticServerSummary {
                reachable: true,
                pid: Some(hello.server_pid),
                tab_count: None,
                attached: None,
                portable: is_portable,
            },
        },
        Err(_) => DiagnosticServerSummary {
            portable: is_portable,
            ..DiagnosticServerSummary::default()
        },
    }
}

/// Sanitized configuration validation diagnostic included in `summary.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DiagnosticConfigNotice {
    pub(crate) level: &'static str,
    pub(crate) message: String,
}

impl DiagnosticConfigNotice {
    pub(crate) fn from_config(diagnostic: &harbor_config::Diagnostic) -> Self {
        let level = match diagnostic.level {
            harbor_config::DiagnosticLevel::Warning => "warning",
            harbor_config::DiagnosticLevel::Error => "error",
        };
        Self {
            level,
            message: diagnostic.message.clone(),
        }
    }
}

/// Host metadata snapshot used by both CLI and Command Palette bundle exports.
#[derive(Clone, Debug)]
pub(crate) struct DiagnosticBundleInput {
    pub(crate) log_dir: Option<PathBuf>,
    pub(crate) output_parent: Option<PathBuf>,
    pub(crate) config_path: Option<PathBuf>,
    pub(crate) portable: bool,
    pub(crate) config_diagnostics: Vec<DiagnosticConfigNotice>,
    pub(crate) gpu: DiagnosticGpuSummary,
    pub(crate) server: DiagnosticServerSummary,
    pub(crate) windows_build: Option<u32>,
    pub(crate) conpty_dir: Option<PathBuf>,
    pub(crate) tail_cap_bytes: usize,
}

impl DiagnosticBundleInput {
    /// Collects headless-safe host metadata for a specific IPC endpoint without creating a window, GPU device, or PTY.
    pub(crate) fn headless_for_endpoint(
        output_parent: Option<PathBuf>,
        endpoint: &harbor_ipc::endpoint::PipeEndpoint,
    ) -> Self {
        let log_dir = resolve_log_dir().ok();
        let (config_path, loaded) = harbor_config::load_with_path();
        let config_diagnostics = loaded
            .diagnostics
            .iter()
            .map(DiagnosticConfigNotice::from_config)
            .collect();
        let conpty_dir = std::env::current_exe()
            .ok()
            .and_then(|exe| exe.parent().map(|dir| dir.join("conpty")));
        Self {
            log_dir,
            output_parent,
            config_path,
            portable: endpoint.is_portable(),
            config_diagnostics,
            gpu: DiagnosticGpuSummary::default(),
            server: probe_server_status_at(endpoint),
            windows_build: {
                let build = crate::backdrop::os_build();
                (build > 0).then_some(build)
            },
            conpty_dir,
            tail_cap_bytes: DEFAULT_BUNDLE_TAIL_BYTES,
        }
    }
}

struct CopiedFileEntry {
    name: String,
    original_bytes: u64,
    copied_bytes: u64,
    truncated: bool,
}

struct ConptyStatus {
    present: bool,
    dll_present: bool,
    version: Option<String>,
}

/// Generates a timestamped, redacted diagnostic directory containing `summary.json`
/// and bounded tail copies of recent `harbor.log*` and `crash-*.log` files.
pub(crate) fn export_diagnostic_bundle(input: &DiagnosticBundleInput) -> Result<PathBuf, String> {
    let output_parent = match &input.output_parent {
        Some(dir) => dir.clone(),
        None => {
            let log_dir = input
                .log_dir
                .clone()
                .or_else(|| resolve_log_dir().ok())
                .ok_or_else(|| {
                    "cannot determine default diagnostics output directory".to_owned()
                })?;
            log_dir.join("diagnostics")
        }
    };
    fs::create_dir_all(&output_parent).map_err(|error| {
        format!(
            "create diagnostics directory {}: {error}",
            output_parent.display()
        )
    })?;

    let now = SystemTime::now();
    let bundle_dir = allocate_bundle_dir(&output_parent, now)?;
    let copied_files =
        copy_log_and_crash_tails(input.log_dir.as_deref(), &bundle_dir, input.tail_cap_bytes)?;

    let conpty = inspect_conpty_status(input.conpty_dir.as_deref());
    let summary = render_summary_json(now, input, &conpty, &copied_files);
    let summary_path = bundle_dir.join("summary.json");
    fs::write(&summary_path, summary.as_bytes()).map_err(|error| {
        format!(
            "write diagnostic summary {}: {error}",
            summary_path.display()
        )
    })?;

    Ok(bundle_dir)
}

fn allocate_bundle_dir(parent: &Path, now: SystemTime) -> Result<PathBuf, String> {
    let ts = format_utc_compact(now);
    let base = parent.join(format!("harbor-diagnostics-{ts}"));
    if !base.exists() && fs::create_dir(&base).is_ok() {
        return Ok(base);
    }
    for _ in 0..10_000 {
        let seq = BUNDLE_SEQUENCE.fetch_add(1, Ordering::Relaxed) % 10_000;
        let candidate = parent.join(format!("harbor-diagnostics-{ts}-{seq:04}"));
        match fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(err) => {
                return Err(format!(
                    "create diagnostic bundle directory {}: {err}",
                    candidate.display()
                ));
            }
        }
    }
    Err(format!(
        "failed to allocate unique diagnostic bundle directory under {}",
        parent.display()
    ))
}

fn copy_log_and_crash_tails(
    log_dir: Option<&Path>,
    bundle_dir: &Path,
    tail_cap: usize,
) -> Result<Vec<CopiedFileEntry>, String> {
    let Some(dir) = log_dir else {
        return Ok(Vec::new());
    };
    let Ok(entries) = fs::read_dir(dir) else {
        return Ok(Vec::new());
    };

    let mut log_candidates = Vec::new();
    let mut crash_candidates = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if name == LOG_FILE_NAME
            || name.starts_with(&format!("{LOG_FILE_NAME}."))
            || name == SERVER_LOG_FILE_NAME
            || name.starts_with(&format!("{SERVER_LOG_FILE_NAME}."))
        {
            log_candidates.push((name, path));
        } else if name.starts_with(CRASH_FILE_PREFIX) && name.ends_with(CRASH_FILE_SUFFIX) {
            crash_candidates.push((name, path));
        }
    }

    log_candidates.sort_by(|a, b| a.0.cmp(&b.0));
    crash_candidates.sort_by(|a, b| b.0.cmp(&a.0));

    let mut copied = Vec::new();
    for (name, src) in log_candidates.into_iter().chain(crash_candidates) {
        let dst = bundle_dir.join(&name);
        if let Some(entry) = copy_tail_file(&name, &src, &dst, tail_cap)? {
            copied.push(entry);
        }
    }
    Ok(copied)
}

fn copy_tail_file(
    name: &str,
    src: &Path,
    dst: &Path,
    tail_cap: usize,
) -> Result<Option<CopiedFileEntry>, String> {
    let Ok(mut file) = File::open(src) else {
        return Ok(None);
    };
    let original_bytes = file.metadata().map(|m| m.len()).unwrap_or(0);
    let cap = tail_cap as u64;
    let truncated = original_bytes > cap;
    let start = original_bytes.saturating_sub(cap);
    if start > 0 {
        file.seek(SeekFrom::Start(start))
            .map_err(|error| format!("seek {}: {error}", src.display()))?;
    }
    let mut buffer = Vec::new();
    file.take(cap)
        .read_to_end(&mut buffer)
        .map_err(|error| format!("read {}: {error}", src.display()))?;
    let copied_bytes = buffer.len() as u64;
    fs::write(dst, &buffer).map_err(|error| format!("write {}: {error}", dst.display()))?;
    Ok(Some(CopiedFileEntry {
        name: name.to_owned(),
        original_bytes,
        copied_bytes,
        truncated,
    }))
}

fn inspect_conpty_status(conpty_dir: Option<&Path>) -> ConptyStatus {
    let Some(dir) = conpty_dir else {
        return ConptyStatus {
            present: false,
            dll_present: false,
            version: None,
        };
    };
    let present = dir.is_dir();
    let dll_present = dir.join("conpty.dll").is_file();
    let version = fs::read_to_string(dir.join("VERSION"))
        .ok()
        .map(|text| text.trim().to_owned())
        .filter(|text| !text.is_empty());
    ConptyStatus {
        present,
        dll_present,
        version,
    }
}

fn render_summary_json(
    now: SystemTime,
    input: &DiagnosticBundleInput,
    conpty: &ConptyStatus,
    files: &[CopiedFileEntry],
) -> String {
    let profile = if cfg!(debug_assertions) {
        "debug"
    } else {
        "release"
    };
    let generated_at = format_utc_iso(now);

    let mut out = String::new();
    out.push_str("{\n");
    out.push_str(&format!(
        "  \"generated_at_utc\": {},\n",
        json_str(&generated_at)
    ));
    out.push_str(&format!(
        "  \"harbor_version\": {},\n",
        json_str(env!("CARGO_PKG_VERSION"))
    ));
    out.push_str(&format!("  \"build_profile\": {},\n", json_str(profile)));
    out.push_str(&format!("  \"os\": {},\n", json_str(std::env::consts::OS)));
    out.push_str(&format!(
        "  \"arch\": {},\n",
        json_str(std::env::consts::ARCH)
    ));
    out.push_str(&format!(
        "  \"windows_build\": {},\n",
        match input.windows_build {
            Some(build) => build.to_string(),
            None => "null".to_owned(),
        }
    ));
    out.push_str(&format!(
        "  \"portable\": {},\n",
        if input.portable { "true" } else { "false" }
    ));
    out.push_str(&format!(
        "  \"log_directory\": {},\n",
        json_opt_path(input.log_dir.as_deref())
    ));

    out.push_str("  \"conpty\": {\n");
    out.push_str(&format!(
        "    \"present\": {},\n",
        if conpty.present { "true" } else { "false" }
    ));
    out.push_str(&format!(
        "    \"dll_present\": {},\n",
        if conpty.dll_present { "true" } else { "false" }
    ));
    out.push_str(&format!(
        "    \"version\": {}\n",
        json_opt_str(conpty.version.as_deref())
    ));
    out.push_str("  },\n");

    out.push_str("  \"gpu\": {\n");
    out.push_str(&format!(
        "    \"initialized\": {},\n",
        if input.gpu.initialized {
            "true"
        } else {
            "false"
        }
    ));
    out.push_str(&format!(
        "    \"adapter_name\": {},\n",
        json_opt_str(input.gpu.adapter_name.as_deref())
    ));
    out.push_str(&format!(
        "    \"backend\": {},\n",
        json_opt_str(input.gpu.backend.as_deref())
    ));
    out.push_str(&format!(
        "    \"device_type\": {}\n",
        json_opt_str(input.gpu.device_type.as_deref())
    ));
    out.push_str("  },\n");

    out.push_str("  \"server\": {\n");
    out.push_str(&format!(
        "    \"reachable\": {},\n",
        if input.server.reachable {
            "true"
        } else {
            "false"
        }
    ));
    out.push_str(&format!(
        "    \"pid\": {},\n",
        input
            .server
            .pid
            .map_or_else(|| "null".to_owned(), |pid| pid.to_string())
    ));
    out.push_str(&format!(
        "    \"tab_count\": {},\n",
        input
            .server
            .tab_count
            .map_or_else(|| "null".to_owned(), |count| count.to_string())
    ));
    out.push_str(&format!(
        "    \"attached\": {},\n",
        input.server.attached.map_or_else(
            || "null".to_owned(),
            |b| if b { "true" } else { "false" }.to_owned()
        )
    ));
    out.push_str(&format!(
        "    \"portable\": {}\n",
        if input.server.portable {
            "true"
        } else {
            "false"
        }
    ));
    out.push_str("  },\n");

    out.push_str("  \"config\": {\n");
    out.push_str(&format!(
        "    \"path\": {},\n",
        json_opt_path(input.config_path.as_deref())
    ));
    out.push_str("    \"diagnostics\": [");
    if input.config_diagnostics.is_empty() {
        out.push_str("]\n");
    } else {
        out.push('\n');
        for (index, diag) in input.config_diagnostics.iter().enumerate() {
            let comma = if index + 1 < input.config_diagnostics.len() {
                ","
            } else {
                ""
            };
            out.push_str("      {\n");
            out.push_str(&format!("        \"level\": {},\n", json_str(diag.level)));
            out.push_str(&format!(
                "        \"message\": {}\n",
                json_str(&diag.message)
            ));
            out.push_str(&format!("      }}{comma}\n"));
        }
        out.push_str("    ]\n");
    }
    out.push_str("  },\n");

    out.push_str("  \"redaction\": {\n");
    out.push_str("    \"terminal_contents_excluded\": true,\n");
    out.push_str("    \"clipboard_excluded\": true,\n");
    out.push_str("    \"environment_values_excluded\": true,\n");
    out.push_str("    \"raw_config_excluded\": true,\n");
    out.push_str("    \"custom_shell_args_excluded\": true\n");
    out.push_str("  },\n");

    out.push_str("  \"files\": [");
    if files.is_empty() {
        out.push_str("]\n");
    } else {
        out.push('\n');
        for (index, file) in files.iter().enumerate() {
            let comma = if index + 1 < files.len() { "," } else { "" };
            out.push_str("    {\n");
            out.push_str(&format!("      \"name\": {},\n", json_str(&file.name)));
            out.push_str(&format!(
                "      \"original_bytes\": {},\n",
                file.original_bytes
            ));
            out.push_str(&format!("      \"copied_bytes\": {},\n", file.copied_bytes));
            out.push_str(&format!(
                "      \"truncated\": {}\n",
                if file.truncated { "true" } else { "false" }
            ));
            out.push_str(&format!("    }}{comma}\n"));
        }
        out.push_str("  ]\n");
    }
    out.push_str("}\n");
    out
}

fn json_opt_path(path: Option<&Path>) -> String {
    path.map(|p| p.display().to_string())
        .as_deref()
        .map_or_else(|| "null".to_owned(), json_str)
}

fn json_opt_str(value: Option<&str>) -> String {
    value.map_or_else(|| "null".to_owned(), json_str)
}

fn json_str(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
