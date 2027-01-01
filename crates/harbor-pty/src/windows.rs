mod conpty;
mod handle;
mod io;
mod process_inspect;
mod security;
mod shell_integration;
mod spawn;

use std::{
    mem::size_of,
    os::windows::io::AsRawHandle,
    sync::{Arc, Mutex},
    thread::JoinHandle,
    time::{Duration, Instant},
};

use ::windows::{
    Win32::{
        Foundation::{ERROR_NOT_FOUND, HANDLE, WAIT_FAILED, WAIT_OBJECT_0, WAIT_TIMEOUT},
        System::{
            IO::CancelSynchronousIo,
            JobObjects::{
                AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
                JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
                SetInformationJobObject, TerminateJobObject,
            },
            Threading::{CreateEventW, GetExitCodeProcess, ResumeThread, WaitForSingleObject},
        },
    },
    core::{HRESULT, PCWSTR},
};
use anyhow::{Context as _, ensure};

use crate::{EndpointShutdown, PtySize, ShellCommand};
pub(crate) use handle::ReaderWake;
use handle::{AttributeList, OwnedHandle, PseudoConsole};
pub(crate) use io::reader_io_error;
pub use io::{PtyReader, PtyWriter};
pub(crate) use process_inspect::is_process_alive_with_start_time;
#[cfg(test)]
use process_inspect::{
    AncestorProbe, MAX_JOB_ANCESTOR_HOPS, collect_verified_descendant_names,
    is_verified_descendant_of_job_with, open_process_for_inspection, process_start_time_100ns,
    query_process_basic_info, read_process_cwd, snapshot_process_tree,
};
use process_inspect::{inspect_job_process_in, live_job_process_names_in};
#[cfg(test)]
use security::format_windows_sid;
pub(crate) use security::{current_user_sid_string, is_current_process_elevated};
#[cfg(test)]
use spawn::{
    append_windows_argument, build_environment_block_from, create_shell_process_with,
    shell_command_line, shell_display_name,
};
use spawn::{create_shell_process, terminate_process};

#[cfg(test)]
use ::windows::Win32::Foundation::ERROR_OPERATION_ABORTED;
#[cfg(test)]
use std::{
    ffi::{OsStr, OsString},
    sync::mpsc,
};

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

#[cfg(test)]
mod tests;
