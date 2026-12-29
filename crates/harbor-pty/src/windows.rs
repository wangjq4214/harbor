mod conpty;

use conpty::ConptyApi;
use std::{
    ffi::{OsStr, OsString},
    io,
    mem::size_of,
    os::windows::{ffi::OsStrExt, io::AsRawHandle},
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

use ::windows::{
    Win32::{
        Foundation::{
            CloseHandle, ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_MORE_DATA, ERROR_NOT_FOUND,
            ERROR_OPERATION_ABORTED, ERROR_PIPE_NOT_CONNECTED, HANDLE, INVALID_HANDLE_VALUE,
            WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT,
        },
        Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_FIRST_PIPE_INSTANCE,
            FILE_FLAG_OVERLAPPED, FILE_GENERIC_WRITE, FILE_SHARE_NONE, OPEN_EXISTING,
            PIPE_ACCESS_INBOUND, ReadFile, WriteFile,
        },
        System::{
            Console::{COORD, HPCON},
            IO::{CancelIoEx, CancelSynchronousIo, GetOverlappedResult, OVERLAPPED},
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicProcessIdList,
                JobObjectExtendedLimitInformation, QueryInformationJobObject,
                SetInformationJobObject, TerminateJobObject,
            },
            Pipes::{CreateNamedPipeW, CreatePipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT},
            Threading::{
                CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateEventW, CreateProcessW,
                DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess,
                INFINITE, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, PROCESS_INFORMATION, PROCESS_NAME_WIN32,
                QueryFullProcessImageNameW, ResetEvent, ResumeThread, STARTF_USESTDHANDLES,
                STARTUPINFOEXW, SetEvent, TerminateProcess, UpdateProcThreadAttribute,
                WaitForMultipleObjects, WaitForSingleObject,
            },
        },
    },
    core::{HRESULT, PCWSTR, PWSTR},
};
use anyhow::{Context as _, ensure};

use crate::{EndpointShutdown, PtySize, ShellCommand};

/// Buffer size for ConPTY anonymous pipes (64 KiB instead of Windows' ~4 KiB default)
/// so transient input/output bursts do not immediately saturate the kernel pipe buffer.
pub(crate) const CONPTY_PIPE_BUFFER_SIZE: u32 = 64 * 1024;

/// Auto-reset Win32 event used to interrupt overlapped `PtyReader` waits without `CancelSynchronousIo`.
pub(crate) struct ReaderWake(OwnedHandle);

// Win32 Event handles are thread-safe for SetEvent, WaitForMultipleObjects, and CloseHandle.
unsafe impl Send for ReaderWake {}
unsafe impl Sync for ReaderWake {}

impl ReaderWake {
    fn new() -> anyhow::Result<Self> {
        let handle = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
            .context("failed to create pty reader wake event")?;
        Ok(Self(OwnedHandle::new(handle)))
    }

    pub(crate) fn signal(&self) -> anyhow::Result<()> {
        unsafe { SetEvent(self.0.handle()) }.context("failed to signal pty reader wake event")
    }

    fn handle(&self) -> HANDLE {
        self.0.handle()
    }
}

/// Windows ConPTY session and the handles that must outlive the shell process.
pub struct Pty {
    launch_provenance: crate::LaunchProvenance,
    osc7577_token: Option<crate::Osc7577Token>,
    /// Input write end retained so ConPTY keeps stdin open for the child.
    _input_write: Option<OwnedHandle>,
    /// ConPTY handle; must outlive the process attached through the attribute list.
    _pseudo_console: Option<PseudoConsole>,
    /// Shell process handle retained for lifetime ownership.
    _process: Option<OwnedHandle>,
    /// Primary thread handle returned with the process handle.
    _thread: Option<OwnedHandle>,
    /// Windows Job Object used to ensure pwsh and cmd processes exit atomically together.
    _job: Option<OwnedHandle>,
    /// Root shell PID used as a seed for verified descendant traversal when MSIX shells break children out of the Job Object.
    root_pid: u32,
    /// Whether an explicit job termination request has already been issued.
    terminated: bool,
    reader_wake: Arc<ReaderWake>,
    shutdown_receipt: crate::ShutdownReceipt,
}

struct PendingOverlappedRead {
    overlapped: OVERLAPPED,
    buf: Box<[u8]>,
}

// SAFETY: `PendingOverlappedRead` is only constructed on the spawning thread before
// any overlapped I/O is started and is thereafter owned solely by the reader thread.
unsafe impl Send for PendingOverlappedRead {}

impl PendingOverlappedRead {
    fn new(capacity: usize) -> Self {
        Self {
            overlapped: OVERLAPPED::default(),
            buf: vec![0_u8; capacity].into_boxed_slice(),
        }
    }
}

/// Read side of the ConPTY output pipe consumed by the background pump.
pub struct PtyReader {
    /// Overlapped output read end consumed by `PtyReader::read`.
    output_read: OwnedHandle,
    /// Manual-reset Win32 event associated with `pending_io`.
    io_event: OwnedHandle,
    /// Auto-reset wake event signaled by `PtyControl` / `PtyReaderWake` to interrupt reads.
    reader_wake: Arc<ReaderWake>,
    pending_io: Option<Pin<Box<PendingOverlappedRead>>>,
    spare_io: Option<Pin<Box<PendingOverlappedRead>>>,
    leftover: Vec<u8>,
    leftover_offset: usize,
}

/// Write-only input endpoint transferred to the terminal UI thread.
pub struct PtyWriter {
    input_write: OwnedHandle,
}

impl Pty {
    /// Wait on the exact shell process, independently of ConPTY output/EOF.
    /// The waiter owns only a duplicated process handle, never the PTY or reader.
    pub(crate) fn observe_exit(
        &self,
        notify: impl FnOnce() + Send + 'static,
    ) -> anyhow::Result<()> {
        use std::os::windows::io::BorrowedHandle;
        let process = self
            ._process
            .as_ref()
            .context("shell process unavailable")?;
        // SAFETY: the borrowed handle remains owned by self throughout duplication.
        let process = unsafe { BorrowedHandle::borrow_raw(process.handle().0) }
            .try_clone_to_owned()
            .context("duplicate shell wait handle")?;
        std::thread::Builder::new()
            .name("harbor-shell-exit".into())
            .spawn(move || {
                // The process owner terminates its job on explicit close. Even when
                // ConPTY keeps stdout open, process termination releases this wait.
                let result =
                    unsafe { WaitForSingleObject(HANDLE(process.as_raw_handle()), u32::MAX) };
                if result == WAIT_OBJECT_0 {
                    notify();
                } else {
                    tracing::error!(?result, "shell exit wait failed");
                }
            })
            .context("spawn shell exit observer")?;
        Ok(())
    }

    pub(crate) fn process_exited(&self) -> bool {
        self._process.as_ref().is_some_and(|process| unsafe {
            WaitForSingleObject(process.handle(), 0) == WAIT_OBJECT_0
        })
    }

    pub(crate) fn process_exit_code(&self) -> Option<u32> {
        let process = self._process.as_ref()?;
        unsafe {
            if WaitForSingleObject(process.handle(), 0) != WAIT_OBJECT_0 {
                return None;
            }
            let mut code = 0_u32;
            GetExitCodeProcess(process.handle(), &mut code).ok()?;
            Some(code)
        }
    }
    pub(crate) fn shutdown_receipt(&self) -> crate::ShutdownReceipt {
        self.shutdown_receipt.clone()
    }
    pub(crate) fn launch_provenance(&self) -> &crate::LaunchProvenance {
        &self.launch_provenance
    }
    pub(crate) fn osc7577_token(&self) -> Option<&crate::Osc7577Token> {
        self.osc7577_token.as_ref()
    }
    pub(crate) fn inspect_job_process(&self, pid: u32) -> Option<crate::ProcessSnapshot> {
        let job = self._job.as_ref()?;
        inspect_job_process_in(job.handle(), pid)
    }
    pub(crate) fn live_job_process_names(&self) -> Vec<String> {
        let Some(job) = self._job.as_ref() else {
            return Vec::new();
        };
        live_job_process_names_in(job.handle(), self.root_pid)
    }
    pub fn spawn_shell(
        size: PtySize,
        command: &ShellCommand,
    ) -> anyhow::Result<(Self, PtyReader, String)> {
        ensure!(size.rows > 0 && size.cols > 0, "pty size must be positive");
        tracing::info!(rows = size.rows, cols = size.cols, "creating windows pty");

        // 1. Create and configure Job Object
        let job = unsafe { CreateJobObjectW(None, PCWSTR::null()) }
            .context("failed to create job object")?;
        let job = OwnedHandle::new(job);

        let mut limit_info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
        limit_info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        let set_job = unsafe {
            SetInformationJobObject(
                job.handle(),
                JobObjectExtendedLimitInformation,
                &limit_info as *const _ as *const _,
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            )
        };
        if let Err(err) = set_job {
            return Err(anyhow::anyhow!(
                "failed to set job object information: {:?}",
                err
            ));
        }

        let (input_read, input_write) =
            OwnedHandle::pipe().context("failed to create pty input pipe")?;
        let (output_read, output_write) =
            OwnedHandle::overlapped_read_pipe().context("failed to create pty output pipe")?;
        let reader_wake = Arc::new(ReaderWake::new()?);
        let io_event = OwnedHandle::new(
            unsafe { CreateEventW(None, true, false, PCWSTR::null()) }
                .context("failed to create pty io event")?,
        );
        tracing::info!("created pty pipes");

        let pseudo_console =
            PseudoConsole::create(size, input_read.handle(), output_write.handle())?;
        tracing::info!("created pseudo console");
        let attribute_list = AttributeList::with_pseudo_console(pseudo_console.handle())?;
        let (process_info, shell_name, launch_provenance, osc7577_token) =
            create_shell_process(&attribute_list, command)?;
        tracing::info!("created shell process");

        // The suspended process cannot create children before Job assignment succeeds.
        let assign = unsafe { AssignProcessToJobObject(job.handle(), process_info.hProcess) };
        if let Err(err) = assign {
            terminate_process(&process_info);
            return Err(anyhow::anyhow!(
                "failed to assign process to job object: {:?}",
                err
            ));
        }

        // Assignment is complete, so the shell and every subsequently-created child belong to
        // the Job before shell startup code executes.
        if unsafe { ResumeThread(process_info.hThread) } == u32::MAX {
            let err = ::windows::core::Error::from_thread();
            terminate_process(&process_info);
            return Err(anyhow::anyhow!("failed to resume shell process: {err:?}"));
        }

        // The pseudo console owns the child-side pipe handles after process creation.
        // Dropping our duplicates makes EOF observable when the shell exits.
        drop(input_read);
        drop(output_write);

        Ok((
            Self {
                launch_provenance,
                osc7577_token,
                _input_write: Some(input_write),
                _pseudo_console: Some(pseudo_console),
                _process: Some(OwnedHandle::new(process_info.hProcess)),
                _thread: Some(OwnedHandle::new(process_info.hThread)),
                _job: Some(job),
                root_pid: process_info.dwProcessId,
                terminated: false,
                reader_wake: Arc::clone(&reader_wake),
                shutdown_receipt: crate::ShutdownReceipt::pending(),
            },
            PtyReader {
                output_read,
                io_event,
                reader_wake,
                pending_io: None,
                spare_io: None,
                leftover: Vec::new(),
                leftover_offset: 0,
            },
            shell_name,
        ))
    }

    /// Separates the input pipe from the resources that must remain alive until
    /// the terminal reader has stopped. This keeps ConPTY ownership inside the
    /// PTY crate while allowing the terminal to own its reader thread.
    pub(crate) fn into_endpoints(mut self, reader: PtyReader) -> (PtyReader, PtyWriter, Self) {
        let input_write = self
            ._input_write
            .take()
            .expect("live pty must retain its input write handle");
        (reader, PtyWriter { input_write }, self)
    }

    pub fn resize(&mut self, size: PtySize) -> anyhow::Result<()> {
        ensure!(size.rows > 0 && size.cols > 0, "pty size must be positive");
        tracing::info!(rows = size.rows, cols = size.cols, "resizing windows pty");
        self._pseudo_console.as_mut().unwrap().resize(size)?;
        Ok(())
    }

    /// Starts termination of the shell process tree without blocking the caller.
    fn terminate(&mut self) {
        if self.terminated {
            return;
        }
        self.terminated = true;

        if let Some(job) = &self._job
            && let Err(err) = unsafe { TerminateJobObject(job.handle(), 0xcfffffff) }
        {
            tracing::error!(error = ?err, "failed to terminate job object");
        }
    }

    /// Waits for the terminated Job only from the shutdown worker.
    fn wait_for_exit(&self) {
        if !self.terminated {
            return;
        }

        if let Some(job) = &self._job {
            unsafe {
                match WaitForSingleObject(job.handle(), 5000) {
                    WAIT_TIMEOUT => {
                        tracing::warn!("WaitForSingleObject on Job timed out after 5000ms");
                    }
                    WAIT_FAILED => {
                        tracing::error!(
                            error = ?::windows::core::Error::from_thread(),
                            "WaitForSingleObject on Job failed"
                        );
                    }
                    _ => {}
                }
            }
        }
    }

    /// Transfers the complete shutdown ownership graph to one worker. The worker owns the
    /// reader, optional writer thread, and ConPTY until the endpoints acknowledge that they
    /// have released `output_read` and `input_write`.
    pub(crate) fn shutdown(
        pty: Self,
        reader: JoinHandle<()>,
        reader_shutdown: EndpointShutdown,
        writer: Option<JoinHandle<()>>,
        writer_shutdown: EndpointShutdown,
    ) {
        let shutdown_work = Arc::new(Mutex::new(Some((
            pty,
            reader,
            reader_shutdown,
            writer,
            writer_shutdown,
        ))));
        let worker_work = Arc::clone(&shutdown_work);
        let worker = std::thread::Builder::new()
            .name("harbor-pty-shutdown".into())
            .spawn(move || {
                let (mut pty, reader, reader_shutdown, writer, writer_shutdown) = worker_work
                    .lock()
                    .expect("pty shutdown work lock poisoned")
                    .take()
                    .expect("pty shutdown worker started without work");
                pty.terminate();
                reader_shutdown.request_stop();
                if writer.is_some() {
                    writer_shutdown.request_stop();
                }

                let (reader_done, writer_done) = Self::wait_for_endpoints(
                    &pty.reader_wake,
                    &reader_shutdown,
                    writer.as_ref(),
                    &writer_shutdown,
                    Instant::now() + Duration::from_secs(2),
                );
                if reader_done && writer_done {
                    Self::finish_shutdown(pty, reader, writer);
                } else {
                    tracing::error!(
                        reader_done,
                        writer_done,
                        "pty endpoints did not acknowledge shutdown within 2s; deferring to reaper"
                    );
                    Self::defer_to_reaper(
                        pty,
                        reader,
                        reader_shutdown,
                        writer,
                        writer_shutdown,
                        reader_done,
                        writer_done,
                    );
                }
            });

        if let Err(error) = worker {
            // Closing ConPTY while its reader/writer may still use pipe handles is unsafe.
            // Preserve the ownership graph for process teardown rather than blocking the UI thread.
            tracing::error!(
                ?error,
                "failed to spawn pty shutdown worker; leaking session"
            );
            let work = shutdown_work
                .lock()
                .expect("pty shutdown work lock poisoned")
                .take()
                .expect("pty shutdown work lost before worker startup");
            std::mem::forget(work);
        }
    }

    fn wait_for_endpoints(
        reader_wake: &ReaderWake,
        reader_shutdown: &EndpointShutdown,
        writer: Option<&JoinHandle<()>>,
        writer_shutdown: &EndpointShutdown,
        deadline: Instant,
    ) -> (bool, bool) {
        let mut reader_done = false;
        let mut writer_done = writer.is_none();
        loop {
            if !reader_done && let Err(error) = reader_wake.signal() {
                tracing::error!(
                    ?error,
                    "failed to interrupt terminal reader during shutdown"
                );
            }
            if !writer_done
                && let Some(writer) = writer
                && let Err(error) = Self::cancel_thread_io(writer.as_raw_handle(), "writer")
            {
                tracing::error!(
                    ?error,
                    "failed to interrupt terminal writer during shutdown"
                );
            }
            if !reader_done {
                let remaining = deadline.saturating_duration_since(Instant::now());
                reader_done =
                    reader_shutdown.wait_for_completion(remaining.min(Duration::from_millis(10)));
            }
            if !writer_done {
                let wait = if reader_done {
                    deadline
                        .saturating_duration_since(Instant::now())
                        .min(Duration::from_millis(10))
                } else {
                    Duration::ZERO
                };
                writer_done = writer_shutdown.wait_for_completion(wait);
            }
            if reader_done && writer_done {
                return (true, true);
            }
            if Instant::now() >= deadline {
                return (reader_done, writer_done);
            }
        }
    }

    /// Runs only after the reader and optional writer completion acknowledgements were observed.
    fn finish_shutdown(pty: Self, reader: JoinHandle<()>, writer: Option<JoinHandle<()>>) {
        // Acknowledgements are emitted only after `PtyReader`/`PtyWriter` are dropped, so joins
        // cannot block on another ReadFile/WriteFile and remain off the event-loop thread.
        let _ = reader.join();
        if let Some(writer) = writer {
            let _ = writer.join();
        }
        pty.wait_for_exit();
        drop(pty);
    }

    fn defer_to_reaper(
        pty: Self,
        reader: JoinHandle<()>,
        reader_shutdown: EndpointShutdown,
        writer: Option<JoinHandle<()>>,
        writer_shutdown: EndpointShutdown,
        mut reader_done: bool,
        mut writer_done: bool,
    ) {
        let reaper_work = Arc::new(Mutex::new(Some((
            pty,
            reader,
            reader_shutdown,
            writer,
            writer_shutdown,
        ))));
        let worker_work = Arc::clone(&reaper_work);
        let reaper = std::thread::Builder::new()
            .name("harbor-pty-reaper".into())
            .spawn(move || {
                let (pty, reader, reader_shutdown, writer, writer_shutdown) = worker_work
                    .lock()
                    .expect("pty reaper work lock poisoned")
                    .take()
                    .expect("pty reaper started without work");

                // The reaper retains the complete graph until all acknowledgements are
                // observed, then performs the JoinHandle::join calls.
                while !(reader_done && writer_done) {
                    if !reader_done {
                        if let Err(error) = pty.reader_wake.signal() {
                            tracing::error!(
                                ?error,
                                "failed to interrupt terminal reader in reaper"
                            );
                        }
                        reader_done =
                            reader_shutdown.wait_for_completion(Duration::from_millis(10));
                    }
                    if !writer_done {
                        if let Some(writer) = writer.as_ref()
                            && let Err(error) =
                                Self::cancel_thread_io(writer.as_raw_handle(), "writer")
                        {
                            tracing::error!(
                                ?error,
                                "failed to interrupt terminal writer in reaper"
                            );
                        }
                        let wait = if reader_done {
                            Duration::from_millis(10)
                        } else {
                            Duration::ZERO
                        };
                        writer_done = writer_shutdown.wait_for_completion(wait);
                    }
                }
                Self::finish_shutdown(pty, reader, writer);
            });

        if let Err(error) = reaper {
            tracing::error!(?error, "failed to spawn pty reaper; leaking session");
            let work = reaper_work
                .lock()
                .expect("pty reaper work lock poisoned")
                .take()
                .expect("pty reaper work lost before startup");
            std::mem::forget(work);
        }
    }

    /// Signals the reader's wake event to interrupt any blocked read without
    /// calling `CancelSynchronousIo`.
    pub(crate) fn interrupt_reader(&self, _reader: &JoinHandle<()>) -> anyhow::Result<()> {
        self.reader_wake.signal()
    }

    pub(crate) fn reader_wake(&self) -> Arc<ReaderWake> {
        Arc::clone(&self.reader_wake)
    }

    fn cancel_thread_io(
        thread_handle: std::os::windows::io::RawHandle,
        role: &str,
    ) -> anyhow::Result<()> {
        unsafe {
            if let Err(error) = CancelSynchronousIo(HANDLE(thread_handle as *mut _)) {
                if error.code() == HRESULT::from_win32(ERROR_NOT_FOUND.0) {
                    tracing::debug!(role, "pty thread had no synchronous I/O to cancel");
                } else {
                    return Err(error)
                        .with_context(|| format!("failed to cancel terminal {role} I/O"));
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn reader_io_error(error: anyhow::Error) -> io::Error {
    if error
        .downcast_ref::<::windows::core::Error>()
        .is_some_and(|error| error.code() == HRESULT::from_win32(ERROR_OPERATION_ABORTED.0))
    {
        io::Error::from(io::ErrorKind::Interrupted)
    } else {
        io::Error::other(error)
    }
}

impl Drop for Pty {
    fn drop(&mut self) {
        self.terminate();

        // Re-order field dropping explicitly to ensure all handle references (especially process/thread/job)
        // are closed before ClosePseudoConsole is invoked.
        if self._job.is_some() {
            drop(self._job.take());
        }
        if self._process.is_some() {
            drop(self._process.take());
        }
        if self._thread.is_some() {
            drop(self._thread.take());
        }
        if self._input_write.is_some() {
            drop(self._input_write.take());
        }
        if self._pseudo_console.is_some() {
            drop(self._pseudo_console.take());
        }
        self.shutdown_receipt.complete();
    }
}

fn create_shell_process(
    attribute_list: &AttributeList,
    command: &ShellCommand,
) -> anyhow::Result<(
    PROCESS_INFORMATION,
    String,
    crate::LaunchProvenance,
    Option<crate::Osc7577Token>,
)> {
    let mut startup_info = STARTUPINFOEXW::default();
    startup_info.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup_info.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    startup_info.lpAttributeList = attribute_list.as_ptr();

    let osc7577_token = if command.inject_osc7577_token {
        Some(crate::Osc7577Token::generate()?)
    } else {
        None
    };
    let environment_block = build_environment_block(
        &command.environment,
        osc7577_token.as_ref(),
        command.pane_id,
    )?;
    let initial_directory = command
        .directory
        .clone()
        .map_or_else(std::env::current_dir, Ok)?;
    let directory = initial_directory
        .as_os_str()
        .encode_wide()
        .chain(Some(0))
        .collect::<Vec<_>>();
    {
        let path = &initial_directory;
        ensure!(
            path.is_absolute(),
            "shell.directory must be absolute at child creation"
        );
        ensure!(
            !path.as_os_str().encode_wide().any(|c| c == 0),
            "shell.directory contains NUL"
        );
        ensure!(
            path.is_dir(),
            "shell.directory is unavailable or not a directory at child creation"
        );
    }
    let ((process, program, args), name) =
        create_shell_process_with(command, std::env::var_os("COMSPEC"), |program, args| {
            ensure!(
                !program.encode_wide().any(|c| c == 0),
                "launch program contains NUL"
            );
            ensure!(
                !args.iter().any(|arg| arg.contains('\0')),
                "launch arguments contain NUL"
            );
            let mut command_line = shell_command_line(program, args);
            let process = try_create_shell_process(
                &startup_info,
                &mut command_line,
                &environment_block,
                Some(&directory),
            )
            .map_err(anyhow::Error::from)?;
            Ok((process, program.to_os_string(), args.to_vec()))
        })?;
    Ok((
        process,
        name,
        crate::LaunchProvenance {
            program,
            args,
            initial_directory,
            configured_environment: command.environment.clone(),
        },
        osc7577_token,
    ))
}

/// Try actual process creation rather than inferring availability from PATH.
/// The returned title comes from the executable that successfully started.
fn create_shell_process_with<T>(
    command: &ShellCommand,
    comspec: Option<OsString>,
    mut create: impl FnMut(&OsStr, &[String]) -> anyhow::Result<T>,
) -> anyhow::Result<(T, String)> {
    let configured_program = command
        .program
        .as_deref()
        .filter(|program| !program.trim().is_empty());
    if command.executable_policy == crate::ExecutablePolicy::Strict {
        let program = configured_program
            .ok_or_else(|| anyhow::anyhow!("named profile requires an executable"))?;
        let process = create(OsStr::new(program), &command.args)
            .context("named profile executable failed (no fallback)")?;
        return Ok((process, shell_display_name(OsStr::new(program))));
    }
    let mut failures = Vec::new();
    if let Some(program) = configured_program {
        match create(OsStr::new(program), &command.args) {
            Ok(process) => return Ok((process, shell_display_name(OsStr::new(program)))),
            Err(error) => {
                tracing::warn!(program, %error, "configured shell failed; trying Windows defaults");
                failures.push(format!("{program}: {error:#}"));
            }
        }
    }

    // Configured arguments must not leak into a different fallback shell.
    // An args-only configuration still applies to the selected default shell.
    let args = if configured_program.is_some() {
        &[][..]
    } else {
        command.args.as_slice()
    };
    let comspec = comspec.filter(|program| !program.to_string_lossy().trim().is_empty());
    let programs = [
        Some(OsString::from("pwsh.exe")),
        Some(OsString::from("powershell.exe")),
        comspec,
        Some(OsString::from("cmd.exe")),
    ];
    for program in programs.into_iter().flatten() {
        match create(&program, args) {
            Ok(process) => return Ok((process, shell_display_name(&program))),
            Err(error) => {
                tracing::warn!(?program, %error, "default shell failed; trying next candidate");
                failures.push(format!("{}: {error:#}", program.to_string_lossy()));
            }
        }
    }
    anyhow::bail!("failed to create shell process: {}", failures.join("; "))
}

fn try_create_shell_process(
    startup_info: &STARTUPINFOEXW,
    command_line: &mut [u16],
    environment_block: &[u16],
    directory: Option<&[u16]>,
) -> windows::core::Result<PROCESS_INFORMATION> {
    let mut process_info = PROCESS_INFORMATION::default();
    unsafe {
        CreateProcessW(
            PCWSTR::null(),
            Some(PWSTR::from_raw(command_line.as_mut_ptr())),
            None,
            None,
            false,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT,
            Some(environment_block.as_ptr().cast()),
            directory.map_or(PCWSTR::null(), |path| PCWSTR(path.as_ptr())),
            startup_info as *const STARTUPINFOEXW as *const _,
            &mut process_info,
        )
    }?;
    Ok(process_info)
}
fn terminate_process(process_info: &PROCESS_INFORMATION) {
    unsafe {
        let _ = TerminateProcess(process_info.hProcess, 0xcfffffff);
        let _ = CloseHandle(process_info.hProcess);
        let _ = CloseHandle(process_info.hThread);
    }
}

fn shell_command_line(program: &OsStr, args: &[String]) -> Vec<u16> {
    tracing::info!(
        ?program,
        argument_count = args.len(),
        "selected shell command"
    );

    let mut encoded = Vec::new();
    append_windows_argument(&mut encoded, &program.encode_wide().collect::<Vec<_>>());
    for argument in args {
        encoded.push(b' ' as u16);
        append_windows_argument(&mut encoded, &argument.encode_utf16().collect::<Vec<_>>());
    }
    encoded.push(0);
    encoded
}

fn shell_display_name(program: &OsStr) -> String {
    let program = program.to_string_lossy();
    let basename = program
        .rsplit(['\\', '/'])
        .find(|component| !component.is_empty())
        .unwrap_or(&program);
    let suffix_start = basename.len().saturating_sub(4);
    basename
        .get(..suffix_start)
        .filter(|_| {
            basename
                .get(suffix_start..)
                .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".exe"))
        })
        .unwrap_or(basename)
        .to_owned()
}

/// Quotes one argv element according to the Windows CommandLineToArgvW rules.
fn append_windows_argument(output: &mut Vec<u16>, argument: &[u16]) {
    // WSL parses its own command line and treats even quoted options as commands.
    // Leave simple argv elements bare; retain CRT escaping when quoting is needed.
    if !argument.is_empty()
        && !argument
            .iter()
            .any(|&unit| matches!(unit, 9 | 10 | 13 | 32 | 34))
    {
        output.extend_from_slice(argument);
        return;
    }
    output.push(b'"' as u16);
    let mut backslashes = 0;
    for &unit in argument {
        if unit == b'\\' as u16 {
            backslashes += 1;
        } else if unit == b'"' as u16 {
            output.extend(std::iter::repeat_n(b'\\' as u16, backslashes * 2 + 1));
            output.push(unit);
            backslashes = 0;
        } else {
            output.extend(std::iter::repeat_n(b'\\' as u16, backslashes));
            output.push(unit);
            backslashes = 0;
        }
    }
    output.extend(std::iter::repeat_n(b'\\' as u16, backslashes * 2));
    output.push(b'"' as u16);
}

/// Windows environment-name ordering, including non-ASCII case pairs and
/// inherited hidden drive entries. Compare ordinally, not with a user locale.
fn compare_environment_names(a: &OsStr, b: &OsStr) -> std::cmp::Ordering {
    use windows::Win32::Globalization::{CSTR_EQUAL, CSTR_LESS_THAN, CompareStringOrdinal};
    let a: Vec<_> = a.encode_wide().collect();
    let b: Vec<_> = b.encode_wide().collect();
    match unsafe { CompareStringOrdinal(&a, &b, true) } {
        CSTR_LESS_THAN => std::cmp::Ordering::Less,
        CSTR_EQUAL => std::cmp::Ordering::Equal,
        _ => std::cmp::Ordering::Greater,
    }
}

/// Validate even callers which bypass TOML, before attempting any shell fallback.
fn build_environment_block(
    overrides: &std::collections::BTreeMap<String, String>,
    osc7577_token: Option<&crate::Osc7577Token>,
    pane_id: Option<u64>,
) -> anyhow::Result<Vec<u16>> {
    build_environment_block_from(std::env::vars_os(), overrides, osc7577_token, pane_id)
}

fn build_environment_block_from(
    inherited: impl IntoIterator<Item = (OsString, OsString)>,
    overrides: &std::collections::BTreeMap<String, String>,
    osc7577_token: Option<&crate::Osc7577Token>,
    pane_id: Option<u64>,
) -> anyhow::Result<Vec<u16>> {
    use std::cmp::Ordering::Equal;
    let mut configured: Vec<&OsStr> = Vec::new();
    for (name, value) in overrides {
        ensure!(
            !name.is_empty() && !name.contains(['=', '\0']) && !value.contains('\0'),
            "shell.environment contains an invalid name or NUL value"
        );
        let key = OsStr::new(name);
        ensure!(
            !configured
                .iter()
                .any(|other| compare_environment_names(key, other) == Equal),
            "shell.environment contains conflicting case-insensitive names"
        );
        ensure!(
            compare_environment_names(key, OsStr::new("TERM")) != Equal
                || value == "xterm-256color",
            "shell.environment: TERM must remain xterm-256color"
        );
        ensure!(
            compare_environment_names(key, OsStr::new("OSC7577_TOKEN")) != Equal,
            "shell.environment: OSC7577_TOKEN is reserved and cannot be configured"
        );
        configured.push(key);
    }
    let mut entries: Vec<(OsString, OsString)> = Vec::new();
    for (name, value) in inherited
        .into_iter()
        .filter(|(name, _)| {
            compare_environment_names(name, OsStr::new("OSC7577_TOKEN")) != Equal
                && compare_environment_names(name, OsStr::new("HARBOR_PANE_ID")) != Equal
        })
        .chain([
            (OsString::from("TERM_PROGRAM"), OsString::from("Harbor")),
            (
                OsString::from("TERM_PROGRAM_VERSION"),
                OsString::from(env!("CARGO_PKG_VERSION")),
            ),
        ])
        .chain(
            overrides
                .iter()
                .map(|(name, value)| (OsString::from(name), OsString::from(value))),
        )
        .chain(Some((
            OsString::from("TERM"),
            OsString::from("xterm-256color"),
        )))
        .chain(osc7577_token.map(|token| {
            (
                OsString::from("OSC7577_TOKEN"),
                OsString::from(token.as_str()),
            )
        }))
        .chain(pane_id.map(|id| {
            (
                OsString::from("HARBOR_PANE_ID"),
                OsString::from(id.to_string()),
            )
        }))
    {
        // Do not split at '=': Windows also inherits special '=C:' drive entries.
        ensure!(
            !name
                .encode_wide()
                .chain(value.encode_wide())
                .any(|c| c == 0),
            "shell.environment contains an inherited NUL"
        );
        if let Some(entry) = entries
            .iter_mut()
            .find(|(key, _)| compare_environment_names(key, &name) == Equal)
        {
            *entry = (name, value);
        } else {
            entries.push((name, value));
        }
    }
    entries.sort_by(|(a, _), (b, _)| compare_environment_names(a, b));
    let mut block = Vec::new();
    for (name, value) in entries {
        block.extend(name.encode_wide());
        block.push('=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    block.push(0);
    Ok(block)
}

impl PtyWriter {
    pub(crate) fn write(&mut self, data: &[u8]) -> anyhow::Result<usize> {
        self.input_write.write(data)
    }
}

impl PtyReader {
    fn copy_leftover(&mut self, buffer: &mut [u8]) -> usize {
        if self.leftover_offset >= self.leftover.len() {
            return 0;
        }
        let available = &self.leftover[self.leftover_offset..];
        let count = available.len().min(buffer.len());
        buffer[..count].copy_from_slice(&available[..count]);
        self.leftover_offset += count;
        if self.leftover_offset >= self.leftover.len() {
            self.leftover.clear();
            self.leftover_offset = 0;
        }
        count
    }

    fn finish_completed_read(
        &mut self,
        mut pending: Pin<Box<PendingOverlappedRead>>,
        bytes_read: usize,
        buffer: &mut [u8],
    ) -> usize {
        let count = bytes_read.min(buffer.len());
        buffer[..count].copy_from_slice(&pending.buf[..count]);
        if bytes_read > count {
            self.leftover.clear();
            self.leftover
                .extend_from_slice(&pending.buf[count..bytes_read]);
            self.leftover_offset = 0;
        }
        pending.overlapped = OVERLAPPED::default();
        self.spare_io = Some(pending);
        count
    }

    pub fn read(&mut self, buffer: &mut [u8]) -> anyhow::Result<usize> {
        ensure!(!buffer.is_empty(), "pty read buffer must be non-empty");

        let copied = self.copy_leftover(buffer);
        if copied > 0 {
            return Ok(copied);
        }

        if self.pending_io.is_none() {
            let mut pending = self
                .spare_io
                .take()
                .unwrap_or_else(|| Box::pin(PendingOverlappedRead::new(4096)));
            unsafe { ResetEvent(self.io_event.handle()) }
                .context("failed to reset pty io event")?;
            pending.overlapped = OVERLAPPED {
                hEvent: self.io_event.handle(),
                ..Default::default()
            };

            let read_len = buffer.len().min(pending.buf.len());
            let read_res = unsafe {
                let pending_ref = pending.as_mut().get_unchecked_mut();
                ReadFile(
                    self.output_read.handle(),
                    Some(&mut pending_ref.buf[..read_len]),
                    None,
                    Some(&mut pending_ref.overlapped as *mut OVERLAPPED),
                )
            };
            match read_res {
                Ok(()) => {
                    let mut transferred = 0_u32;
                    let res = unsafe {
                        GetOverlappedResult(
                            self.output_read.handle(),
                            &pending.overlapped,
                            &mut transferred,
                            false,
                        )
                    };
                    match res {
                        Ok(()) => {
                            return Ok(self.finish_completed_read(
                                pending,
                                transferred as usize,
                                buffer,
                            ));
                        }
                        Err(err)
                            if err.code() == HRESULT::from_win32(ERROR_BROKEN_PIPE.0)
                                || err.code()
                                    == HRESULT::from_win32(ERROR_PIPE_NOT_CONNECTED.0) =>
                        {
                            self.spare_io = Some(pending);
                            return Ok(0);
                        }
                        Err(err) => {
                            self.spare_io = Some(pending);
                            return Err(err).context("failed to get overlapped pty read result");
                        }
                    }
                }
                Err(err) if err.code() == HRESULT::from_win32(ERROR_IO_PENDING.0) => {
                    self.pending_io = Some(pending);
                }
                Err(err)
                    if err.code() == HRESULT::from_win32(ERROR_BROKEN_PIPE.0)
                        || err.code() == HRESULT::from_win32(ERROR_PIPE_NOT_CONNECTED.0) =>
                {
                    self.spare_io = Some(pending);
                    return Ok(0);
                }
                Err(err) => {
                    self.spare_io = Some(pending);
                    return Err(err).context("failed to read pty output");
                }
            }
        }

        let handles = [self.io_event.handle(), self.reader_wake.handle()];
        let wait = unsafe { WaitForMultipleObjects(&handles, false, INFINITE) };
        if wait == WAIT_OBJECT_0 {
            let pending = self
                .pending_io
                .take()
                .expect("pending_io must exist when io_event signaled");
            let mut transferred = 0_u32;
            let res = unsafe {
                GetOverlappedResult(
                    self.output_read.handle(),
                    &pending.overlapped,
                    &mut transferred,
                    false,
                )
            };
            match res {
                Ok(()) => Ok(self.finish_completed_read(pending, transferred as usize, buffer)),
                Err(err)
                    if err.code() == HRESULT::from_win32(ERROR_BROKEN_PIPE.0)
                        || err.code() == HRESULT::from_win32(ERROR_PIPE_NOT_CONNECTED.0) =>
                {
                    self.spare_io = Some(pending);
                    Ok(0)
                }
                Err(err) => {
                    self.spare_io = Some(pending);
                    Err(err).context("failed to read pty output")
                }
            }
        } else if wait.0 == WAIT_OBJECT_0.0 + 1 {
            Err(anyhow::Error::new(::windows::core::Error::from(
                HRESULT::from_win32(ERROR_OPERATION_ABORTED.0),
            )))
        } else {
            Err(::windows::core::Error::from_thread()).context("failed waiting for pty output")
        }
    }
}

impl Drop for PtyReader {
    fn drop(&mut self) {
        if let Some(pending) = self.pending_io.take() {
            unsafe {
                let _ = CancelIoEx(self.output_read.handle(), Some(&pending.overlapped));
                let mut transferred = 0_u32;
                let _ = GetOverlappedResult(
                    self.output_read.handle(),
                    &pending.overlapped,
                    &mut transferred,
                    true,
                );
            }
        }
    }
}

/// RAII wrapper for Win32 handles returned by pipe and process APIs.
struct OwnedHandle(HANDLE);

// HANDLE values are kernel references, not Rust-owned memory. Moving them to the
// reader thread is safe because ownership is unique and Drop closes each handle once.
unsafe impl Send for OwnedHandle {}

impl OwnedHandle {
    fn new(handle: HANDLE) -> Self {
        Self(handle)
    }

    fn pipe() -> anyhow::Result<(Self, Self)> {
        let mut read = HANDLE::default();
        let mut write = HANDLE::default();
        unsafe { CreatePipe(&mut read, &mut write, None, CONPTY_PIPE_BUFFER_SIZE) }?;
        Ok((Self::new(read), Self::new(write)))
    }

    fn overlapped_read_pipe_name(pid: u32, seq: u64) -> Vec<u16> {
        format!(r"\\.\pipe\harbor-conpty-out-{pid}-{seq}")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect()
    }

    fn overlapped_read_pipe() -> anyhow::Result<(Self, Self)> {
        static PIPE_SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = PIPE_SEQ.fetch_add(1, Ordering::Relaxed);
        let name = Self::overlapped_read_pipe_name(std::process::id(), seq);
        let read = unsafe {
            CreateNamedPipeW(
                PCWSTR(name.as_ptr()),
                PIPE_ACCESS_INBOUND | FILE_FLAG_OVERLAPPED | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                1,
                CONPTY_PIPE_BUFFER_SIZE,
                CONPTY_PIPE_BUFFER_SIZE,
                0,
                None,
            )
        };
        if read == INVALID_HANDLE_VALUE || read.is_invalid() {
            return Err(::windows::core::Error::from_thread())
                .context("failed to create overlapped conpty pipe");
        }
        let read = Self::new(read);
        let write = unsafe {
            CreateFileW(
                PCWSTR(name.as_ptr()),
                FILE_GENERIC_WRITE.0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_ATTRIBUTE_NORMAL,
                None,
            )
        }
        .context("failed to open write end of overlapped conpty pipe")?;
        Ok((read, Self::new(write)))
    }

    fn handle(&self) -> HANDLE {
        self.0
    }

    /// Writes bytes to the Win32 pipe handle; returns the number written on success.
    pub fn write(&self, data: &[u8]) -> anyhow::Result<usize> {
        let mut written: u32 = 0;
        unsafe { WriteFile(self.0, Some(data), Some(&mut written as *mut u32), None) }?;
        Ok(written as usize)
    }
}

impl Drop for OwnedHandle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let result = CloseHandle(self.0);
                if let Err(err) = result {
                    tracing::error!("CloseHandle failed for handle {:?}: {:?}", self.0, err);
                }
            }
        }
    }
}

/// RAII wrapper for the ConPTY handle, which has a different close API than HANDLE.
struct PseudoConsole {
    handle: HPCON,
    api: &'static ConptyApi,
}

impl PseudoConsole {
    fn create(size: PtySize, input: HANDLE, output: HANDLE) -> anyhow::Result<Self> {
        let coord = COORD {
            X: size.cols,
            Y: size.rows,
        };
        let api = ConptyApi::get()?;
        let mut handle = HPCON::default();
        // SAFETY: The pipe handles and output pointer are valid for this call.
        unsafe { (api.create)(coord, input, output, 0, &mut handle) }
            .ok()
            .context("failed to create bundled pseudo console")?;
        tracing::info!(
            rows = size.rows,
            cols = size.cols,
            "bundled pseudo console ready"
        );

        Ok(Self { handle, api })
    }

    fn handle(&self) -> HPCON {
        self.handle
    }

    fn resize(&mut self, size: PtySize) -> anyhow::Result<()> {
        tracing::trace!(
            rows = size.rows,
            cols = size.cols,
            "resizing pseudo console"
        );
        unsafe {
            (self.api.resize)(
                self.handle,
                COORD {
                    X: size.cols,
                    Y: size.rows,
                },
            )
        }
        .ok()
        .context("failed to resize pseudo console")
    }
}

impl Drop for PseudoConsole {
    fn drop(&mut self) {
        if !self.handle.is_invalid() {
            let (tx, rx) = mpsc::channel();
            let hpcon_val = self.handle.0;
            let api = self.api;

            let _ = std::thread::spawn(move || {
                unsafe {
                    // The library is process-owned and outlives this worker.
                    (api.close)(HPCON(hpcon_val));
                }
                let _ = tx.send(());
            });

            // Synchronously wait for up to 500 milliseconds for ClosePseudoConsole to return.
            match rx.recv_timeout(Duration::from_millis(500)) {
                Ok(()) => {}
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    tracing::warn!(
                        "ClosePseudoConsole TIMEOUT after 500ms (abandoned, OS will reclaim resource on process exit)"
                    );
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    tracing::error!("ClosePseudoConsole channel disconnected unexpectedly");
                }
            }
        }
    }
}

/// Backing storage for the extended startup attribute list passed to CreateProcessW.
struct AttributeList {
    list: LPPROC_THREAD_ATTRIBUTE_LIST,
    _storage: Vec<usize>,
}

impl AttributeList {
    fn with_pseudo_console(pseudo_console: HPCON) -> anyhow::Result<Self> {
        let mut bytes_required = 0_usize;
        let _ = unsafe { InitializeProcThreadAttributeList(None, 1, None, &mut bytes_required) };
        ensure!(
            bytes_required > 0,
            "failed to size process thread attribute list"
        );

        // Windows reports the required byte count; store it in usize words so the
        // pointer is naturally aligned for PROC_THREAD_ATTRIBUTE_LIST.
        let words_required = bytes_required.div_ceil(size_of::<usize>());
        let mut storage = vec![0_usize; words_required];
        let list = LPPROC_THREAD_ATTRIBUTE_LIST(storage.as_mut_ptr().cast());

        unsafe { InitializeProcThreadAttributeList(Some(list), 1, None, &mut bytes_required) }
            .context("failed to initialize process thread attribute list")?;

        let attribute_list = Self {
            list,
            _storage: storage,
        };
        attribute_list.update_pseudo_console(pseudo_console)?;
        Ok(attribute_list)
    }

    fn update_pseudo_console(&self, pseudo_console: HPCON) -> anyhow::Result<()> {
        let value = pseudo_console.0 as usize as *const core::ffi::c_void;
        unsafe {
            UpdateProcThreadAttribute(
                self.list,
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE as usize,
                Some(value),
                size_of::<HPCON>(),
                None,
                None,
            )
        }
        .context("failed to update pseudo console process attribute")
    }

    fn as_ptr(&self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.list
    }
}

impl Drop for AttributeList {
    fn drop(&mut self) {
        if !self.list.is_invalid() {
            unsafe {
                DeleteProcThreadAttributeList(self.list);
            }
        }
    }
}

#[cfg(test)]
mod tests;

// ── Windows process ownership & inspection helpers ───────────────────────────

const PROCESS_QUERY_INFORMATION: u32 = 0x0400;
const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
const PROCESS_VM_READ: u32 = 0x0010;
const TOKEN_QUERY: u32 = 0x0008;
const TOKEN_USER_CLASS: u32 = 1;
const TOKEN_ELEVATION_CLASS: u32 = 20;
const PROCESS_BASIC_INFORMATION_CLASS: u32 = 0;

#[repr(C)]
#[derive(Default)]
struct FileTime {
    low_date_time: u32,
    high_date_time: u32,
}

impl FileTime {
    fn as_u64(&self) -> u64 {
        ((self.high_date_time as u64) << 32) | (self.low_date_time as u64)
    }
}

#[repr(C)]
#[allow(dead_code)]
struct ProcessBasicInformation {
    exit_status: i32,
    peb_base_address: usize,
    affinity_mask: usize,
    base_priority: i32,
    unique_process_id: usize,
    inherited_from_unique_process_id: usize,
}

#[repr(C)]
struct TokenElevation {
    token_is_elevated: u32,
}

#[repr(C)]
#[allow(dead_code)]
struct SidAndAttributes {
    sid: *mut core::ffi::c_void,
    attributes: u32,
}

#[repr(C)]
struct TokenUser {
    user: SidAndAttributes,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> *mut core::ffi::c_void;
    fn OpenProcess(
        desired_access: u32,
        inherit_handle: i32,
        process_id: u32,
    ) -> *mut core::ffi::c_void;
    fn IsProcessInJob(
        process_handle: *mut core::ffi::c_void,
        job_handle: *mut core::ffi::c_void,
        result: *mut i32,
    ) -> i32;
    fn GetProcessTimes(
        process_handle: *mut core::ffi::c_void,
        creation_time: *mut FileTime,
        exit_time: *mut FileTime,
        kernel_time: *mut FileTime,
        user_time: *mut FileTime,
    ) -> i32;
    fn ReadProcessMemory(
        process_handle: *mut core::ffi::c_void,
        base_address: *const core::ffi::c_void,
        buffer: *mut core::ffi::c_void,
        size: usize,
        bytes_read: *mut usize,
    ) -> i32;
    fn IsWow64Process(process_handle: *mut core::ffi::c_void, wow64_process: *mut i32) -> i32;
    fn CreateToolhelp32Snapshot(dw_flags: u32, th32_process_id: u32) -> *mut core::ffi::c_void;
    fn Process32FirstW(h_snapshot: *mut core::ffi::c_void, lppe: *mut ProcessEntry32W) -> i32;
    fn Process32NextW(h_snapshot: *mut core::ffi::c_void, lppe: *mut ProcessEntry32W) -> i32;
}

const TH32CS_SNAPPROCESS: u32 = 0x0000_0002;
const INVALID_SNAPSHOT_HANDLE: isize = -1;

#[repr(C)]
struct ProcessEntry32W {
    dw_size: u32,
    cnt_usage: u32,
    th32_process_id: u32,
    th32_default_heap_id: usize,
    th32_module_id: u32,
    cnt_threads: u32,
    th32_parent_process_id: u32,
    pc_pri_class_base: i32,
    dw_flags: u32,
    sz_exe_file: [u16; 260],
}

impl Default for ProcessEntry32W {
    fn default() -> Self {
        Self {
            dw_size: size_of::<Self>() as u32,
            cnt_usage: 0,
            th32_process_id: 0,
            th32_default_heap_id: 0,
            th32_module_id: 0,
            cnt_threads: 0,
            th32_parent_process_id: 0,
            pc_pri_class_base: 0,
            dw_flags: 0,
            sz_exe_file: [0; 260],
        }
    }
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn OpenProcessToken(
        process_handle: *mut core::ffi::c_void,
        desired_access: u32,
        token_handle: *mut *mut core::ffi::c_void,
    ) -> i32;
    fn GetTokenInformation(
        token_handle: *mut core::ffi::c_void,
        token_information_class: u32,
        token_information: *mut core::ffi::c_void,
        token_information_length: u32,
        return_length: *mut u32,
    ) -> i32;
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtQueryInformationProcess(
        process_handle: *mut core::ffi::c_void,
        process_information_class: u32,
        process_information: *mut core::ffi::c_void,
        process_information_length: u32,
        return_length: *mut u32,
    ) -> i32;
}

fn open_process_for_inspection(pid: u32) -> Option<(OwnedHandle, bool)> {
    if pid == 0 {
        return None;
    }
    // SAFETY: `OpenProcess` takes plain integer arguments and returns null on failure.
    let full = unsafe { OpenProcess(PROCESS_QUERY_INFORMATION | PROCESS_VM_READ, 0, pid) };
    if !full.is_null() {
        return Some((OwnedHandle::new(HANDLE(full)), true));
    }
    open_process_limited(pid).map(|handle| (handle, false))
}

fn open_process_limited(pid: u32) -> Option<OwnedHandle> {
    if pid == 0 {
        return None;
    }
    // SAFETY: `OpenProcess` takes plain integer arguments and returns null on failure.
    let limited = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    (!limited.is_null()).then(|| OwnedHandle::new(HANDLE(limited)))
}

const MAX_JOB_ANCESTOR_HOPS: usize = 32;

struct AncestorProbe {
    in_job: bool,
    start_time_100ns: u64,
    parent_pid: Option<u32>,
}

/// Walks a bounded parent chain with monotonic creation-time checks to guard against PID reuse.
fn is_verified_descendant_of_job_with(
    start_pid: u32,
    first_parent_pid: Option<u32>,
    start_time_100ns: u64,
    mut probe: impl FnMut(u32) -> Option<AncestorProbe>,
) -> bool {
    let mut visited = Vec::with_capacity(8);
    visited.push(start_pid);
    let mut child_start = start_time_100ns;
    let mut current = first_parent_pid;

    for _ in 0..MAX_JOB_ANCESTOR_HOPS {
        let Some(ancestor_pid) = current else {
            return false;
        };
        if ancestor_pid == 0 || visited.contains(&ancestor_pid) {
            return false;
        }
        visited.push(ancestor_pid);

        let Some(info) = probe(ancestor_pid) else {
            return false;
        };
        // Reject reused PIDs: an ancestor cannot have been created after its child.
        if info.start_time_100ns > child_start {
            return false;
        }
        if info.in_job {
            return true;
        }
        child_start = info.start_time_100ns;
        current = info.parent_pid;
    }
    false
}

/// MSIX/Store shells (such as `WindowsApps\pwsh.exe`) break non-packaged children out of nested
/// Job Objects via Desktop App Breakaway. Walking the parent chain with monotonic creation times
/// verifies ownership without weakening PID-reuse or cross-session isolation.
fn is_verified_descendant_of_job(
    job: HANDLE,
    start_pid: u32,
    first_parent_pid: Option<u32>,
    start_time_100ns: u64,
) -> bool {
    is_verified_descendant_of_job_with(
        start_pid,
        first_parent_pid,
        start_time_100ns,
        |ancestor_pid| {
            let handle = open_process_limited(ancestor_pid)?;
            let ancestor_start = process_start_time_100ns(handle.handle())?;
            let in_job = is_process_in_job(handle.handle(), job);
            let parent_pid = query_process_basic_info(handle.handle())
                .and_then(|info| u32::try_from(info.inherited_from_unique_process_id).ok())
                .filter(|&ppid| ppid != 0);
            Some(AncestorProbe {
                in_job,
                start_time_100ns: ancestor_start,
                parent_pid,
            })
        },
    )
}

fn is_process_in_job(process: HANDLE, job: HANDLE) -> bool {
    let mut in_job = 0_i32;
    // SAFETY: Both handles are live for the duration of the call; `in_job` is valid for writes.
    unsafe { IsProcessInJob(process.0, job.0, &mut in_job) != 0 && in_job != 0 }
}

fn process_start_time_100ns(process: HANDLE) -> Option<u64> {
    let mut creation = FileTime::default();
    let mut exit = FileTime::default();
    let mut kernel = FileTime::default();
    let mut user = FileTime::default();
    // SAFETY: All output pointers refer to live stack `FileTime` values.
    let ok = unsafe {
        GetProcessTimes(process.0, &mut creation, &mut exit, &mut kernel, &mut user) != 0
    };
    ok.then_some(creation.as_u64())
}

fn query_process_basic_info(process: HANDLE) -> Option<ProcessBasicInformation> {
    let mut info = ProcessBasicInformation {
        exit_status: 0,
        peb_base_address: 0,
        affinity_mask: 0,
        base_priority: 0,
        unique_process_id: 0,
        inherited_from_unique_process_id: 0,
    };
    let mut return_length = 0_u32;
    // SAFETY: `info` has the exact Windows `PROCESS_BASIC_INFORMATION` layout for this arch.
    let status = unsafe {
        NtQueryInformationProcess(
            process.0,
            PROCESS_BASIC_INFORMATION_CLASS,
            (&raw mut info).cast(),
            size_of::<ProcessBasicInformation>() as u32,
            &mut return_length,
        )
    };
    (status >= 0).then_some(info)
}

fn inspect_job_process_in(job: HANDLE, pid: u32) -> Option<crate::ProcessSnapshot> {
    let (process, has_vm_read) = open_process_for_inspection(pid)?;
    let start_time_100ns = process_start_time_100ns(process.handle())?;
    let basic_info = query_process_basic_info(process.handle());
    let parent_pid = basic_info
        .as_ref()
        .and_then(|info| u32::try_from(info.inherited_from_unique_process_id).ok())
        .filter(|&ppid| ppid != 0);
    if !is_process_in_job(process.handle(), job)
        && !is_verified_descendant_of_job(job, pid, parent_pid, start_time_100ns)
    {
        return None;
    }
    let cwd = if has_vm_read {
        basic_info
            .as_ref()
            .and_then(|info| read_process_cwd(process.handle(), info.peb_base_address))
    } else {
        None
    };
    Some(crate::ProcessSnapshot {
        pid,
        parent_pid,
        start_time_100ns,
        cwd,
    })
}

fn snapshot_process_tree() -> Vec<(u32, u32, String)> {
    // SAFETY: Toolhelp snapshot returns INVALID_HANDLE_VALUE (-1) on failure; valid handle is owned and closed on drop.
    let raw = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
    if raw.is_null() || raw as isize == INVALID_SNAPSHOT_HANDLE {
        return Vec::new();
    }
    let _snapshot = OwnedHandle::new(HANDLE(raw));
    let mut entry = ProcessEntry32W::default();
    let mut out = Vec::new();
    // SAFETY: `entry.dw_size` is initialized to `size_of::<ProcessEntry32W>()`.
    let mut ok = unsafe { Process32FirstW(raw, &mut entry) };
    while ok != 0 {
        let len = entry
            .sz_exe_file
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(entry.sz_exe_file.len());
        let name = String::from_utf16_lossy(&entry.sz_exe_file[..len]);
        if entry.th32_process_id != 0 {
            out.push((entry.th32_process_id, entry.th32_parent_process_id, name));
        }
        ok = unsafe { Process32NextW(raw, &mut entry) };
    }
    out
}

/// Expands `seed_pids` (each `(pid, start_time_100ns, exe_name)`) with verified live descendants
/// from `snapshot`, rejecting PID reuse (`child_start < parent_start`) and cycles.
/// Returns executable basenames ordered newest-first by `(start_time_100ns, pid)` descending.
fn collect_verified_descendant_names(
    seeds: &[(u32, u64, String)],
    snapshot: &[(u32, u32, String)],
    mut probe_start_time: impl FnMut(u32) -> Option<u64>,
) -> Vec<String> {
    use std::collections::{HashMap, HashSet, VecDeque};

    const MAX_PROCESSES: usize = 256;
    let mut children_by_parent: HashMap<u32, Vec<(u32, &str)>> = HashMap::new();
    for (pid, ppid, name) in snapshot {
        if *pid != 0 && *ppid != 0 {
            children_by_parent
                .entry(*ppid)
                .or_default()
                .push((*pid, name.as_str()));
        }
    }

    let mut visited: HashSet<u32> = HashSet::new();
    let mut queue: VecDeque<(u32, u64)> = VecDeque::new();
    let mut results: Vec<(u64, u32, String)> = Vec::new();

    for (pid, start_time, name) in seeds {
        if *pid == 0 || !visited.insert(*pid) {
            continue;
        }
        results.push((*start_time, *pid, name.clone()));
        queue.push_back((*pid, *start_time));
    }

    while let Some((parent_pid, parent_start)) = queue.pop_front() {
        if results.len() >= MAX_PROCESSES {
            break;
        }
        let Some(children) = children_by_parent.get(&parent_pid) else {
            continue;
        };
        for &(child_pid, child_name) in children {
            if results.len() >= MAX_PROCESSES {
                break;
            }
            if !visited.insert(child_pid) {
                continue;
            }
            let Some(child_start) = probe_start_time(child_pid) else {
                continue;
            };
            // Reject reused PIDs whose process started before the claimed parent.
            if child_start < parent_start {
                continue;
            }
            results.push((child_start, child_pid, child_name.to_owned()));
            queue.push_back((child_pid, child_start));
        }
    }

    results.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    results.into_iter().map(|(_, _, name)| name).collect()
}

fn live_job_process_names_in(job: HANDLE, root_pid: u32) -> Vec<String> {
    use std::collections::HashSet;

    const MAX_PIDS: usize = 256;
    const HEADER_WORDS: usize = 1; // Two u32 fields packed into one 64-bit word (or 2 on 32-bit).
    let header_bytes = size_of::<u32>() * 2;
    let align_offset = header_bytes.next_multiple_of(size_of::<usize>());
    let header_usize_words = align_offset / size_of::<usize>();
    debug_assert!(header_usize_words >= HEADER_WORDS);

    let mut cap_pids = 32usize;
    let mut seed_pids = loop {
        let mut buf = vec![0usize; header_usize_words + cap_pids];
        let byte_len = (buf.len() * size_of::<usize>()) as u32;
        let res = unsafe {
            QueryInformationJobObject(
                Some(job),
                JobObjectBasicProcessIdList,
                buf.as_mut_ptr().cast(),
                byte_len,
                None,
            )
        };
        let header_ptr = buf.as_ptr().cast::<u32>();
        let assigned = unsafe { *header_ptr } as usize;
        let in_list = unsafe { *header_ptr.add(1) } as usize;
        if let Err(err) = res {
            if err.code() == ERROR_MORE_DATA.to_hresult() && cap_pids < MAX_PIDS {
                cap_pids = assigned.clamp(cap_pids * 2, MAX_PIDS);
                continue;
            }
            if in_list == 0 {
                break Vec::new();
            }
        }
        let count = in_list.min(cap_pids);
        break buf[header_usize_words..header_usize_words + count]
            .iter()
            .filter_map(|&raw| u32::try_from(raw).ok().filter(|&pid| pid != 0))
            .collect::<Vec<_>>();
    };

    if root_pid != 0 && !seed_pids.contains(&root_pid) {
        seed_pids.push(root_pid);
    }

    let snapshot = snapshot_process_tree();
    let mut seen = HashSet::new();
    let mut seeds: Vec<(u32, u64, String)> = Vec::with_capacity(seed_pids.len());
    for pid in seed_pids {
        if !seen.insert(pid) {
            continue;
        }
        let Some(handle) = open_process_limited(pid) else {
            continue;
        };
        let Some(start_time) = process_start_time_100ns(handle.handle()) else {
            continue;
        };
        let name = query_process_image_basename(handle.handle()).or_else(|| {
            snapshot
                .iter()
                .find(|(snap_pid, _, _)| *snap_pid == pid)
                .map(|(_, _, n)| n.clone())
        });
        let Some(name) = name else {
            continue;
        };
        seeds.push((pid, start_time, name));
    }

    collect_verified_descendant_names(&seeds, &snapshot, |pid| {
        let handle = open_process_limited(pid)?;
        process_start_time_100ns(handle.handle())
    })
}

fn query_process_image_basename(process: HANDLE) -> Option<String> {
    let mut buf = vec![0u16; 1024];
    let mut len = buf.len() as u32;
    let ok = unsafe {
        QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            ::windows::core::PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
    };
    if ok.is_err() || len == 0 {
        return None;
    }
    let full = String::from_utf16_lossy(&buf[..len as usize]);
    let base = full
        .rsplit(['\\', '/'])
        .find(|part| !part.is_empty())
        .unwrap_or(&full);
    Some(base.to_owned())
}

fn read_remote_bytes(process: HANDLE, address: usize, buf: &mut [u8]) -> bool {
    if address == 0 || buf.is_empty() {
        return false;
    }
    let mut read = 0_usize;
    // SAFETY: `buf` is valid for writes of `buf.len()` bytes.
    unsafe {
        ReadProcessMemory(
            process.0,
            address as *const core::ffi::c_void,
            buf.as_mut_ptr().cast(),
            buf.len(),
            &mut read,
        ) != 0
            && read == buf.len()
    }
}

fn read_process_cwd(process: HANDLE, peb_address: usize) -> Option<std::path::PathBuf> {
    if peb_address == 0 || !cfg!(target_pointer_width = "64") {
        return None;
    }
    let mut is_wow64 = 0_i32;
    // SAFETY: `process` is a valid process handle and `is_wow64` is a valid stack slot.
    if unsafe { IsWow64Process(process.0, &mut is_wow64) } == 0 || is_wow64 != 0 {
        return None;
    }

    // 64-bit Windows PEB.ProcessParameters is at offset 0x20.
    const PEB_PROCESS_PARAMETERS_OFFSET: usize = 0x20;
    // 64-bit RTL_USER_PROCESS_PARAMETERS.CurrentDirectory.DosPath (UNICODE_STRING) is at 0x38.
    const PARAMS_CURRENT_DIR_DOS_PATH_OFFSET: usize = 0x38;

    let mut params_ptr_bytes = [0_u8; 8];
    if !read_remote_bytes(
        process,
        peb_address.checked_add(PEB_PROCESS_PARAMETERS_OFFSET)?,
        &mut params_ptr_bytes,
    ) {
        return None;
    }
    let params_ptr = u64::from_ne_bytes(params_ptr_bytes) as usize;
    if params_ptr == 0 {
        return None;
    }

    // UNICODE_STRING (64-bit): Length (u16), MaximumLength (u16), 4-byte pad, Buffer (u64).
    let mut unicode_str_bytes = [0_u8; 16];
    if !read_remote_bytes(
        process,
        params_ptr.checked_add(PARAMS_CURRENT_DIR_DOS_PATH_OFFSET)?,
        &mut unicode_str_bytes,
    ) {
        return None;
    }
    let byte_len = u16::from_ne_bytes([unicode_str_bytes[0], unicode_str_bytes[1]]) as usize;
    let buffer_ptr = u64::from_ne_bytes(unicode_str_bytes[8..16].try_into().ok()?) as usize;
    if byte_len == 0 || !byte_len.is_multiple_of(2) || buffer_ptr == 0 {
        return None;
    }

    let mut raw_utf16 = vec![0_u8; byte_len];
    if !read_remote_bytes(process, buffer_ptr, &mut raw_utf16) {
        return None;
    }
    let units: Vec<u16> = raw_utf16
        .as_chunks::<2>()
        .0
        .iter()
        .map(|&chunk| u16::from_ne_bytes(chunk))
        .collect();
    let mut text = String::from_utf16(&units).ok()?;
    while text.ends_with('\0') {
        text.pop();
    }
    if text.is_empty() {
        return None;
    }
    // Strip non-root trailing backslash to match std::env::current_dir() formatting.
    let bytes = text.as_bytes();
    if bytes.len() > 3 && bytes[1] == b':' && bytes.ends_with(b"\\") {
        text.pop();
    }
    Some(std::path::PathBuf::from(text))
}

pub(crate) fn is_process_alive_with_start_time(pid: u32, expected_start_time_100ns: u64) -> bool {
    const SYNCHRONIZE: u32 = 0x0010_0000;
    if pid == 0 {
        return false;
    }
    // SAFETY: `OpenProcess` takes plain integer arguments and returns null on failure.
    let raw = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | SYNCHRONIZE, 0, pid) };
    if raw.is_null() {
        return false;
    }
    let process = OwnedHandle::new(HANDLE(raw));
    // SAFETY: Handle has `SYNCHRONIZE` and `PROCESS_QUERY_LIMITED_INFORMATION`.
    let alive = unsafe { WaitForSingleObject(process.handle(), 0) == WAIT_TIMEOUT };
    alive && process_start_time_100ns(process.handle()) == Some(expected_start_time_100ns)
}

fn open_current_process_token() -> anyhow::Result<OwnedHandle> {
    let mut token = std::ptr::null_mut();
    // SAFETY: `GetCurrentProcess()` returns a pseudo-handle valid for the calling process.
    let ok = unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) != 0 };
    if !ok || token.is_null() {
        return Err(::windows::core::Error::from_thread()).context("OpenProcessToken failed");
    }
    Ok(OwnedHandle::new(HANDLE(token)))
}

pub(crate) fn is_current_process_elevated() -> bool {
    let Ok(token) = open_current_process_token() else {
        return true;
    };
    let mut elevation = TokenElevation {
        token_is_elevated: 0,
    };
    let mut return_length = 0_u32;
    // SAFETY: `elevation` is a valid stack buffer matching `TOKEN_ELEVATION`.
    let ok = unsafe {
        GetTokenInformation(
            token.handle().0,
            TOKEN_ELEVATION_CLASS,
            (&raw mut elevation).cast(),
            size_of::<TokenElevation>() as u32,
            &mut return_length,
        ) != 0
    };
    if !ok {
        return true;
    }
    elevation.token_is_elevated != 0
}

pub(crate) fn current_user_sid_string() -> anyhow::Result<String> {
    let token = open_current_process_token()?;
    let mut required = 0_u32;
    // First call queries the required buffer size.
    unsafe {
        GetTokenInformation(
            token.handle().0,
            TOKEN_USER_CLASS,
            std::ptr::null_mut(),
            0,
            &mut required,
        );
    }
    ensure!(
        required as usize >= size_of::<TokenUser>(),
        "GetTokenInformation(TokenUser) returned invalid size {required}"
    );
    let words = (required as usize).div_ceil(size_of::<usize>());
    let mut buffer = vec![0_usize; words];
    let ok = unsafe {
        GetTokenInformation(
            token.handle().0,
            TOKEN_USER_CLASS,
            buffer.as_mut_ptr().cast(),
            required,
            &mut required,
        ) != 0
    };
    if !ok {
        return Err(::windows::core::Error::from_thread())
            .context("GetTokenInformation(TokenUser) failed");
    }
    // SAFETY: `buffer` is aligned to `usize` and holds at least `size_of::<TokenUser>()` bytes.
    let token_user = unsafe { &*(buffer.as_ptr().cast::<TokenUser>()) };
    ensure!(
        !token_user.user.sid.is_null(),
        "TokenUser SID pointer was null"
    );
    let buf_start = buffer.as_ptr() as usize;
    let buf_end = buf_start + words * size_of::<usize>();
    let sid_addr = token_user.user.sid as usize;
    ensure!(
        sid_addr >= buf_start && sid_addr + 8 <= buf_end,
        "TokenUser SID pointer outside buffer bounds"
    );
    let sid_bytes_len = buf_end - sid_addr;
    // SAFETY: Bounded within the owned `buffer` allocation returned by `GetTokenInformation`.
    let sid_bytes =
        unsafe { std::slice::from_raw_parts(token_user.user.sid.cast::<u8>(), sid_bytes_len) };
    format_windows_sid(sid_bytes)
}

fn format_windows_sid(sid: &[u8]) -> anyhow::Result<String> {
    ensure!(sid.len() >= 8, "SID shorter than 8-byte header");
    let revision = sid[0];
    let sub_count = sid[1] as usize;
    ensure!(
        sub_count <= 15,
        "SID sub-authority count {sub_count} out of range"
    );
    let expected_len = 8 + sub_count * 4;
    ensure!(sid.len() >= expected_len, "SID buffer truncated");

    let mut auth = 0_u64;
    for &byte in &sid[2..8] {
        auth = (auth << 8) | u64::from(byte);
    }
    let mut out = if auth <= u64::from(u32::MAX) {
        format!("S-{revision}-{auth}")
    } else {
        format!("S-{revision}-0x{auth:012x}")
    };
    for i in 0..sub_count {
        let start = 8 + i * 4;
        let sub = u32::from_le_bytes(sid[start..start + 4].try_into().unwrap());
        out.push('-');
        out.push_str(&sub.to_string());
    }
    Ok(out)
}
