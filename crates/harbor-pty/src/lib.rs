//! PTY (pseudo-terminal) abstraction for Harbor.
//!
//! Manages the shell child process and provides transferable endpoints
//! (`PtyEndpoints`) for the terminal engine.

pub mod local_directory;
#[cfg(unix)]
mod unix;
#[cfg(windows)]
mod windows;

pub use local_directory::{
    LocalDirectory, inspect_local_directory, is_local_host, local_directory, native_local_path,
    normalize_windows_drive_path,
};

use std::{
    io::{self, Read, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::JoinHandle,
};
#[cfg(unix)]
use unix::{Pty as RawPty, PtyReader, PtyWriter as RawPtyWriter, ReaderWake, reader_io_error};
#[cfg(windows)]
use windows::{Pty as RawPty, PtyReader, PtyWriter as RawPtyWriter, ReaderWake, reader_io_error};

use anyhow::ensure;

/// Only ordinary shell launches may try platform substitutes.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum ExecutablePolicy {
    #[default]
    LegacyFallback,
    Strict,
}

/// Per-session CSPRNG authentication token for OSC 7577.
///
/// Intentionally redacts its value in [`std::fmt::Debug`] and does not implement `Display`.
#[derive(Clone, Eq, PartialEq)]
pub struct Osc7577Token(String);

impl Osc7577Token {
    /// Minimum accepted token length defined by OSC 7577 v0.6.
    pub const MIN_LEN: usize = 22;
    /// Maximum accepted token length defined by OSC 7577 v0.6.
    pub const MAX_LEN: usize = 64;

    /// Validates an existing token against the OSC 7577 alphabet (`[A-Za-z0-9_-]{22,64}`).
    pub fn new(token: String) -> Option<Self> {
        let len = token.len();
        ((Self::MIN_LEN..=Self::MAX_LEN).contains(&len)
            && token
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-'))
        .then_some(Self(token))
    }

    /// Returns the raw token string for MAC verification or child PTY environment injection.
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// Generates a fresh 256-bit CSPRNG token encoded as 43-character unpadded base64url.
    pub fn generate() -> anyhow::Result<Self> {
        let mut entropy = [0_u8; 32];
        fill_csprng(&mut entropy)?;
        let encoded = encode_base64url_no_pad(&entropy);
        debug_assert_eq!(encoded.len(), 43);
        Self::new(encoded).ok_or_else(|| anyhow::anyhow!("generated OSC 7577 token was invalid"))
    }
}

impl std::fmt::Debug for Osc7577Token {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("<redacted>")
    }
}

fn fill_csprng(buf: &mut [u8]) -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        #[link(name = "bcrypt")]
        unsafe extern "system" {
            fn BCryptGenRandom(
                h_algorithm: *mut core::ffi::c_void,
                pb_buffer: *mut u8,
                cb_buffer: u32,
                dw_flags: u32,
            ) -> i32;
        }
        const BCRYPT_USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
        let len =
            u32::try_from(buf.len()).map_err(|_| anyhow::anyhow!("CSPRNG buffer too large"))?;
        // SAFETY: `buf` is valid for writes of `len` bytes and system-preferred RNG needs no handle.
        let status = unsafe {
            BCryptGenRandom(
                std::ptr::null_mut(),
                buf.as_mut_ptr(),
                len,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        ensure!(
            status >= 0,
            "BCryptGenRandom failed with NTSTATUS 0x{status:08x}"
        );
        Ok(())
    }
    #[cfg(unix)]
    {
        let mut file = std::fs::File::open("/dev/urandom")?;
        file.read_exact(buf)?;
        Ok(())
    }
    #[cfg(not(any(windows, unix)))]
    {
        let _ = buf;
        anyhow::bail!("CSPRNG is not implemented on this platform")
    }
}

fn encode_base64url_no_pad(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((bytes.len() * 4).div_ceil(3));
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as usize;
        let b1 = chunk.get(1).copied().unwrap_or(0) as usize;
        let b2 = chunk.get(2).copied().unwrap_or(0) as usize;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[(n >> 18) & 0x3f] as char);
        out.push(TABLE[(n >> 12) & 0x3f] as char);
        if chunk.len() > 1 {
            out.push(TABLE[(n >> 6) & 0x3f] as char);
        }
        if chunk.len() > 2 {
            out.push(TABLE[n & 0x3f] as char);
        }
    }
    out
}

/// Best-effort OS snapshot of a process verified to belong to a PTY's job.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProcessSnapshot {
    pub pid: u32,
    pub parent_pid: Option<u32>,
    pub start_time_100ns: u64,
    pub cwd: Option<std::path::PathBuf>,
}

/// Returns true iff `pid` is currently alive and its OS creation timestamp matches.
pub fn is_process_alive_with_start_time(pid: u32, expected_start_time_100ns: u64) -> bool {
    #[cfg(windows)]
    {
        windows::is_process_alive_with_start_time(pid, expected_start_time_100ns)
    }
    #[cfg(not(windows))]
    {
        let _ = (pid, expected_start_time_100ns);
        false
    }
}

/// Returns true when the current process runs elevated (fail-closed on query error).
pub fn is_current_process_elevated() -> bool {
    #[cfg(windows)]
    {
        windows::is_current_process_elevated()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Returns the current process owner SID in canonical `S-1-...` string form.
pub fn current_user_sid_string() -> anyhow::Result<String> {
    #[cfg(windows)]
    {
        windows::current_user_sid_string()
    }
    #[cfg(not(windows))]
    {
        anyhow::bail!("current_user_sid_string is only implemented on windows")
    }
}

/// Immutable facts about the successful child launch, not an executable title.
#[derive(Clone, Eq, PartialEq)]
pub struct LaunchProvenance {
    pub program: std::ffi::OsString,
    pub args: Vec<String>,
    pub initial_directory: std::path::PathBuf,
    /// Only configured overrides passed to this child; never inherited runtime values.
    pub configured_environment: std::collections::BTreeMap<String, String>,
}

impl std::fmt::Debug for LaunchProvenance {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LaunchProvenance")
            .field("program", &self.program)
            .field("argument_count", &self.args.len())
            .field("initial_directory", &self.initial_directory)
            .finish_non_exhaustive()
    }
}
/// Per-child launch policy. Environment values are never included in Debug output.
#[derive(Clone, Default, Eq, PartialEq)]
pub struct ShellCommand {
    pub executable_policy: ExecutablePolicy,
    pub program: Option<String>,
    pub args: Vec<String>,
    pub environment: std::collections::BTreeMap<String, String>,
    pub directory: Option<std::path::PathBuf>,
    pub inject_osc7577_token: bool,
    /// Server-assigned regular pane identifier injected as `HARBOR_PANE_ID`.
    pub pane_id: Option<u64>,
    /// Materialized built-in shell integration script directory when enabled for this launch.
    pub shell_integration_dir: Option<std::path::PathBuf>,
}

impl ShellCommand {
    pub fn new(program: Option<String>, args: Vec<String>) -> Self {
        Self {
            program,
            args,
            ..Self::default()
        }
    }
}

impl std::fmt::Debug for ShellCommand {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellCommand")
            .field("executable_policy", &self.executable_policy)
            .field("program", &self.program)
            .field("argument_count", &self.args.len())
            .field("environment", &"<redacted>")
            .field("directory", &self.directory)
            .field("inject_osc7577_token", &self.inject_osc7577_token)
            .field("pane_id", &self.pane_id)
            .field("shell_integration", &self.shell_integration_dir.is_some())
            .finish()
    }
}

// ── PtySize ──────────────────────────────────────────────────────────────────

/// Terminal dimensions accepted by the PTY API.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TerminalSize {
    pub rows: usize,
    pub cols: usize,
}

impl TerminalSize {
    /// Clamps dimensions to the minimum supported terminal grid (`>= 1` row, `>= 2` cols).
    pub const fn normalized(self) -> Self {
        Self {
            rows: if self.rows == 0 { 1 } else { self.rows },
            cols: if self.cols < 2 { 2 } else { self.cols },
        }
    }
}

/// ConPTY-compatible terminal size; Windows APIs require signed 16-bit cells.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PtySize {
    /// Rows in the pseudo terminal viewport.
    pub rows: i16,
    /// Columns in the pseudo terminal viewport.
    pub cols: i16,
}

// ── EndpointShutdown ─────────────────────────────────────────────────────────
pub(crate) struct EndpointShutdown {
    stopping: Arc<AtomicBool>,
    completed: mpsc::Receiver<()>,
}

struct EndpointCompletion {
    completed: Option<mpsc::Sender<()>>,
}

impl EndpointShutdown {
    fn new() -> (Self, EndpointCompletion) {
        let (completed_tx, completed) = mpsc::channel();
        (
            Self {
                stopping: Arc::new(AtomicBool::new(false)),
                completed,
            },
            EndpointCompletion {
                completed: Some(completed_tx),
            },
        )
    }

    #[cfg(test)]
    pub(crate) fn stopping(&self) -> Arc<AtomicBool> {
        self.stopping.clone()
    }

    pub(crate) fn request_stop(&self) {
        self.stopping.store(true, Ordering::Release);
    }

    pub(crate) fn wait_for_completion(&self, timeout: std::time::Duration) -> bool {
        matches!(
            self.completed.recv_timeout(timeout),
            Ok(()) | Err(mpsc::RecvTimeoutError::Disconnected)
        )
    }
}

impl Drop for EndpointCompletion {
    fn drop(&mut self) {
        if let Some(completed) = self.completed.take() {
            let _ = completed.send(());
        }
    }
}

// ── PtySize ──────────────────────────────────────────────────────────────────
impl PtySize {
    fn from_terminal(size: TerminalSize) -> anyhow::Result<Self> {
        ensure!(
            size.rows <= i16::MAX as usize && size.cols <= i16::MAX as usize,
            "terminal size exceeds pty limits"
        );
        Ok(Self {
            rows: size.rows as i16,
            cols: size.cols as i16,
        })
    }
}

/// The read, write, and lifecycle capabilities of one live PTY.
///
/// [`PtyEndpoints::into_parts`] is deliberately the only way to transfer its
/// capabilities. The opaque [`PtyControl`] keeps ConPTY resources inside this
/// crate and requires the terminal reader thread for safe shutdown.
pub struct PtyEndpoints {
    reader: Option<PtyReaderEndpoint>,
    writer: Option<PtyWriter>,
    control: Option<PtyControl>,
    shell_name: String,
    launch_provenance: LaunchProvenance,
    osc7577_token: Option<Osc7577Token>,
}

type OutputObserver = Box<dyn FnMut(&[u8]) + Send>;

/// Nonblocking proof that a PTY's shutdown owner has released its native resources.
/// A failed/leaked shutdown deliberately never reports completion.
#[derive(Clone)]
pub struct ShutdownReceipt(Arc<AtomicBool>);

impl ShutdownReceipt {
    #[cfg(windows)]
    fn pending() -> Self {
        Self(Arc::new(AtomicBool::new(false)))
    }
    pub fn is_complete(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
    #[cfg(windows)]
    pub(crate) fn complete(&self) {
        self.0.store(true, Ordering::Release);
    }
}
/// Read endpoint that acknowledges shutdown only after its blocking read has
/// returned and the reader thread releases it.
pub struct PtyReaderEndpoint {
    reader: PtyReader,
    _completion: EndpointCompletion,
    observer: Option<OutputObserver>,
}

/// Write-only PTY input endpoint that acknowledges shutdown after its writer
/// thread stops and drops it.
pub struct PtyWriter {
    writer: RawPtyWriter,
    _completion: EndpointCompletion,
}

/// Opaque owner for PTY resize and shutdown resources.
///
/// It can only be created by [`PtyEndpoints`]. Its public operations are
/// capability-oriented so platform handles never cross the crate boundary.
pub struct PtyControl {
    pty: Option<RawPty>,
    reader_shutdown: Option<EndpointShutdown>,
    writer_shutdown: Option<EndpointShutdown>,
}

impl PtyEndpoints {
    /// Spawns a shell and returns its independent terminal-owned endpoints.
    pub fn spawn_shell(size: TerminalSize, command: &ShellCommand) -> anyhow::Result<Self> {
        let (pty, reader, shell_name) =
            RawPty::spawn_shell(PtySize::from_terminal(size)?, command)?;
        let launch_provenance = pty.launch_provenance().clone();
        let osc7577_token = pty.osc7577_token().cloned();
        let (reader_shutdown, reader_completion) = EndpointShutdown::new();
        let (writer_shutdown, writer_completion) = EndpointShutdown::new();
        let (reader, writer, pty) = pty.into_endpoints(reader);
        Ok(Self {
            shell_name,
            launch_provenance,
            osc7577_token,
            reader: Some(PtyReaderEndpoint {
                reader,
                _completion: reader_completion,
                observer: None,
            }),
            writer: Some(PtyWriter {
                writer,
                _completion: writer_completion,
            }),
            control: Some(PtyControl {
                pty: Some(pty),
                reader_shutdown: Some(reader_shutdown),
                writer_shutdown: Some(writer_shutdown),
            }),
        })
    }

    /// Notify once when the exact session shell exits, not when a foreground job finishes.
    /// The callback must be nonblocking and must not re-enter the session. Dropping
    /// the session terminates its process tree and releases the platform waiter.
    pub fn observe_exit(&self, notify: impl FnOnce() + Send + 'static) -> anyhow::Result<()> {
        self.control
            .as_ref()
            .expect("intact endpoints")
            .pty
            .as_ref()
            .expect("live shell")
            .observe_exit(notify)
    }

    /// Observe raw output on the reader thread, before normal bounded ingestion.
    /// Empty output denotes EOF. The observer must not block or re-enter the terminal.
    pub fn observe_output(&mut self, observer: impl FnMut(&[u8]) + Send + 'static) {
        self.reader.as_mut().expect("intact endpoints").observer = Some(Box::new(observer));
    }

    pub fn shutdown_receipt(&self) -> ShutdownReceipt {
        self.control
            .as_ref()
            .expect("intact endpoints")
            .pty
            .as_ref()
            .expect("live PTY")
            .shutdown_receipt()
    }
    /// Display name of the executable that actually started after platform fallback.
    pub fn shell_name(&self) -> &str {
        &self.shell_name
    }

    pub fn launch_provenance(&self) -> &LaunchProvenance {
        &self.launch_provenance
    }

    pub fn osc7577_token(&self) -> Option<&Osc7577Token> {
        self.osc7577_token.as_ref()
    }
    /// Transfers the I/O endpoints and their shutdown owner to a terminal.
    pub fn into_parts(mut self) -> (PtyReaderEndpoint, PtyWriter, PtyControl) {
        (
            self.reader
                .take()
                .expect("pty endpoints can only be split once"),
            self.writer
                .take()
                .expect("pty endpoints can only be split once"),
            self.control
                .take()
                .expect("pty endpoints can only be split once"),
        )
    }
}

impl Drop for PtyEndpoints {
    fn drop(&mut self) {
        // No reader thread exists until the endpoints are transferred to Terminal,
        // so ordinary platform teardown is safe on this unstarted path.
        if let Some(control) = self.control.take() {
            // SAFETY: This bundle still owns its reader; it was never transferred
            // to a terminal or spawned onto a reader thread.
            unsafe { control.shutdown_unstarted() };
        }
    }
}

impl Read for PtyReaderEndpoint {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.reader.read(buffer).map_err(reader_io_error)?;
        if let Some(observer) = &mut self.observer {
            observer(&buffer[..count]);
        }
        Ok(count)
    }
}

impl Write for PtyWriter {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.writer.write(buffer).map_err(reader_io_error)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl PtyControl {
    /// Nonblocking observation of the session shell/launcher, not its foreground jobs.
    /// ConPTY output EOF alone need not accompany shell-process exit.
    pub fn process_exited(&self) -> bool {
        self.pty.as_ref().is_some_and(RawPty::process_exited)
    }

    /// Returns the exited child process exit code once the shell process has terminated.
    pub fn process_exit_code(&self) -> Option<u32> {
        self.pty.as_ref().and_then(RawPty::process_exit_code)
    }

    /// Inspects `pid` if and only if it belongs to this PTY's process job.
    pub fn inspect_job_process(&self, pid: u32) -> Option<ProcessSnapshot> {
        self.pty
            .as_ref()
            .and_then(|pty| pty.inspect_job_process(pid))
    }

    /// Returns executable basenames of live processes in this PTY's job, ordered newest-first.
    pub fn live_job_process_names(&self) -> Vec<String> {
        self.pty
            .as_ref()
            .map_or_else(Vec::new, RawPty::live_job_process_names)
    }
    /// Interrupts the reader thread's current blocking read without terminating the PTY.
    ///
    /// The reader protocol decides whether the interruption is a resize barrier or shutdown.
    pub fn interrupt_reader(&self, reader: &JoinHandle<()>) -> anyhow::Result<()> {
        self.pty
            .as_ref()
            .expect("pty control is unavailable during shutdown")
            .interrupt_reader(reader)
    }

    /// Returns a lock-free wake handle that interrupts the reader's blocked read
    /// without borrowing `PtyControl` or calling `CancelSynchronousIo`.
    pub fn reader_wake(&self) -> PtyReaderWake {
        PtyReaderWake(
            self.pty
                .as_ref()
                .expect("pty control is unavailable during shutdown")
                .reader_wake(),
        )
    }

    /// Resizes the live pseudo terminal.
    pub fn resize(&mut self, size: TerminalSize) -> anyhow::Result<()> {
        self.pty
            .as_mut()
            .expect("pty control is unavailable during shutdown")
            .resize(PtySize::from_terminal(size)?)
    }

    /// Transfers the PTY, terminal reader, and optional terminal writer to the
    /// platform shutdown reaper.
    ///
    /// This never waits on the UI thread. On Windows the reaper cancels blocking
    /// reader/writer I/O and observes their completion before ConPTY is closed.
    pub fn shutdown(mut self, reader: JoinHandle<()>, writer: Option<JoinHandle<()>>) {
        let pty = self
            .pty
            .take()
            .expect("pty control must retain its platform pty until shutdown");
        let reader_shutdown = self
            .reader_shutdown
            .take()
            .expect("pty control must retain its reader shutdown protocol");
        let writer_shutdown = self
            .writer_shutdown
            .take()
            .expect("pty control must retain its writer shutdown protocol");
        RawPty::shutdown(pty, reader, reader_shutdown, writer, writer_shutdown);
    }
    /// Closes a PTY whose reader/writer threads were never started (e.g. thread spawn failed).
    ///
    /// # Safety
    /// The caller must guarantee that no thread has started reading or writing this PTY.
    /// After a reader starts, use `shutdown(reader, writer)` so the platform reaper
    /// observes completion before closing ConPTY.
    pub unsafe fn shutdown_unstarted(mut self) {
        drop(self.pty.take());
        drop(self.reader_shutdown.take());
        drop(self.writer_shutdown.take());
    }
}

impl Drop for PtyControl {
    fn drop(&mut self) {
        if let Some(pty) = self.pty.take() {
            // A control separated from its terminal has no reader JoinHandle to
            // cancel. Leaking is safer than closing ConPTY while ReadFile may
            // still own the output handle; normal endpoint and Terminal drops
            // take an explicit safe teardown path above.
            tracing::error!("pty control dropped without its terminal reader; leaking session");
            std::mem::forget(pty);
        }
    }
}

/// Cloneable wake handle for interrupting a live PTY reader's blocked read.
#[derive(Clone)]
pub struct PtyReaderWake(Arc<ReaderWake>);

impl PtyReaderWake {
    /// Signals the reader wake handle so any blocked `read` returns `ErrorKind::Interrupted`.
    pub fn interrupt(&self) -> anyhow::Result<()> {
        self.0.signal()
    }
}

// ── Tests ────────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests;
