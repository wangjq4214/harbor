use std::{io, pin::Pin, sync::Arc};

use ::windows::{
    Win32::{
        Foundation::{
            ERROR_BROKEN_PIPE, ERROR_IO_PENDING, ERROR_OPERATION_ABORTED, ERROR_PIPE_NOT_CONNECTED,
            WAIT_OBJECT_0,
        },
        Storage::FileSystem::ReadFile,
        System::{
            IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED},
            Threading::{INFINITE, ResetEvent, WaitForMultipleObjects},
        },
    },
    core::HRESULT,
};
use anyhow::{Context as _, ensure};

use super::handle::{OwnedHandle, ReaderWake};

pub(super) struct PendingOverlappedRead {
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
    pub(super) output_read: OwnedHandle,
    /// Manual-reset Win32 event associated with `pending_io`.
    pub(super) io_event: OwnedHandle,
    /// Auto-reset wake event signaled by `PtyControl` / `PtyReaderWake` to interrupt reads.
    pub(super) reader_wake: Arc<ReaderWake>,
    pub(super) pending_io: Option<Pin<Box<PendingOverlappedRead>>>,
    pub(super) spare_io: Option<Pin<Box<PendingOverlappedRead>>>,
    pub(super) leftover: Vec<u8>,
    pub(super) leftover_offset: usize,
}

/// Write-only input endpoint transferred to the terminal UI thread.
pub struct PtyWriter {
    pub(super) input_write: OwnedHandle,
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
