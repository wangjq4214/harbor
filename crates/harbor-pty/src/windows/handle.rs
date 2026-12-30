use std::{
    mem::size_of,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};

use ::windows::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE},
        Storage::FileSystem::{
            CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_FIRST_PIPE_INSTANCE,
            FILE_FLAG_OVERLAPPED, FILE_GENERIC_WRITE, FILE_SHARE_NONE, OPEN_EXISTING,
            PIPE_ACCESS_INBOUND, WriteFile,
        },
        System::{
            Console::{COORD, HPCON},
            Pipes::{CreateNamedPipeW, CreatePipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE, PIPE_WAIT},
            Threading::{
                CreateEventW, DeleteProcThreadAttributeList, InitializeProcThreadAttributeList,
                LPPROC_THREAD_ATTRIBUTE_LIST, PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE, SetEvent,
                UpdateProcThreadAttribute,
            },
        },
    },
    core::PCWSTR,
};
use anyhow::{Context as _, ensure};

use super::conpty::ConptyApi;
use crate::PtySize;

/// Buffer size for ConPTY anonymous pipes (64 KiB instead of Windows' ~4 KiB default)
/// so transient input/output bursts do not immediately saturate the kernel pipe buffer.
pub(crate) const CONPTY_PIPE_BUFFER_SIZE: u32 = 64 * 1024;

/// Auto-reset Win32 event used to interrupt overlapped `PtyReader` waits without `CancelSynchronousIo`.
pub(crate) struct ReaderWake(OwnedHandle);

// Win32 Event handles are thread-safe for SetEvent, WaitForMultipleObjects, and CloseHandle.
unsafe impl Send for ReaderWake {}
unsafe impl Sync for ReaderWake {}

impl ReaderWake {
    pub(super) fn new() -> anyhow::Result<Self> {
        let handle = unsafe { CreateEventW(None, false, false, PCWSTR::null()) }
            .context("failed to create pty reader wake event")?;
        Ok(Self(OwnedHandle::new(handle)))
    }

    pub(crate) fn signal(&self) -> anyhow::Result<()> {
        unsafe { SetEvent(self.0.handle()) }.context("failed to signal pty reader wake event")
    }

    pub(super) fn handle(&self) -> HANDLE {
        self.0.handle()
    }
}

/// RAII wrapper for Win32 handles returned by pipe and process APIs.
pub(super) struct OwnedHandle(HANDLE);

// HANDLE values are kernel references, not Rust-owned memory. Moving them to the
// reader thread is safe because ownership is unique and Drop closes each handle once.
unsafe impl Send for OwnedHandle {}

impl OwnedHandle {
    pub(super) fn new(handle: HANDLE) -> Self {
        Self(handle)
    }

    pub(super) fn pipe() -> anyhow::Result<(Self, Self)> {
        let mut read = HANDLE::default();
        let mut write = HANDLE::default();
        unsafe { CreatePipe(&mut read, &mut write, None, CONPTY_PIPE_BUFFER_SIZE) }?;
        Ok((Self::new(read), Self::new(write)))
    }

    pub(super) fn overlapped_read_pipe_name(pid: u32, seq: u64) -> Vec<u16> {
        format!(r"\\.\pipe\harbor-conpty-out-{pid}-{seq}")
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect()
    }

    pub(super) fn overlapped_read_pipe() -> anyhow::Result<(Self, Self)> {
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

    pub(super) fn handle(&self) -> HANDLE {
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
pub(super) struct PseudoConsole {
    handle: HPCON,
    api: &'static ConptyApi,
}

impl PseudoConsole {
    pub(super) fn create(size: PtySize, input: HANDLE, output: HANDLE) -> anyhow::Result<Self> {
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

    pub(super) fn handle(&self) -> HPCON {
        self.handle
    }

    pub(super) fn resize(&mut self, size: PtySize) -> anyhow::Result<()> {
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
pub(super) struct AttributeList {
    list: LPPROC_THREAD_ATTRIBUTE_LIST,
    _storage: Vec<usize>,
}

impl AttributeList {
    pub(super) fn with_pseudo_console(pseudo_console: HPCON) -> anyhow::Result<Self> {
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

    pub(super) fn as_ptr(&self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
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
