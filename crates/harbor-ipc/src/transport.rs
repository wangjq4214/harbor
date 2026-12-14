//! Windows Named Pipe listener, overlapped full-duplex stream, and versioned handshake.

use std::io::{self, Read, Write};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_BROKEN_PIPE, ERROR_FILE_NOT_FOUND, ERROR_IO_PENDING, ERROR_NO_DATA,
    ERROR_OPERATION_ABORTED, ERROR_PIPE_BUSY, ERROR_PIPE_CONNECTED, ERROR_PIPE_NOT_CONNECTED,
    GENERIC_READ, GENERIC_WRITE, HANDLE, INVALID_HANDLE_VALUE, WAIT_OBJECT_0,
};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAG_FIRST_PIPE_INSTANCE, FILE_FLAG_OVERLAPPED, FILE_SHARE_NONE,
    OPEN_EXISTING, PIPE_ACCESS_DUPLEX, ReadFile, WriteFile,
};
use windows::Win32::System::IO::{CancelIoEx, GetOverlappedResult, OVERLAPPED};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS,
    PIPE_TYPE_BYTE, PIPE_UNLIMITED_INSTANCES, PIPE_WAIT, WaitNamedPipeW,
};
use windows::Win32::System::Threading::{
    CreateEventW, INFINITE, ResetEvent, SetEvent, WaitForMultipleObjects,
};
use windows::core::PCWSTR;

use crate::codec::{read_message, write_message};
use crate::protocol::{ClientHello, ConnectMode, HandshakeOutcome, ServerHello};
use crate::{IpcError, PROTOCOL_VERSION};

const PIPE_BUFFER_SIZE: u32 = 64 * 1024;
const PIPE_DEFAULT_TIMEOUT_MS: u32 = 5_000;

fn to_wide_null(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn create_manual_event() -> io::Result<OwnedHandle> {
    // SAFETY: Creates an unnamed manual-reset unsignaled Win32 event owned by `OwnedHandle`.
    let handle = unsafe { CreateEventW(None, true, false, None) }.map_err(io::Error::from)?;
    // SAFETY: `CreateEventW` returned a valid unique handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle.0) })
}

fn win32_err_code(err: &windows::core::Error) -> u32 {
    (err.code().0 as u32) & 0xFFFF
}

fn is_pipe_closed_code(code: u32) -> bool {
    matches!(
        code,
        x if x == ERROR_BROKEN_PIPE.0
            || x == ERROR_PIPE_NOT_CONNECTED.0
            || x == ERROR_NO_DATA.0
            || x == ERROR_OPERATION_ABORTED.0
    )
}

#[derive(Debug)]
struct SharedPipeHandle {
    handle: OwnedHandle,
    close_event: OwnedHandle,
    closed: AtomicBool,
}

impl SharedPipeHandle {
    fn new(handle: OwnedHandle) -> io::Result<Self> {
        Ok(Self {
            handle,
            close_event: create_manual_event()?,
            closed: AtomicBool::new(false),
        })
    }

    fn raw(&self) -> HANDLE {
        HANDLE(self.handle.as_raw_handle())
    }

    fn close_event_raw(&self) -> HANDLE {
        HANDLE(self.close_event.as_raw_handle())
    }

    fn close(&self) {
        if !self.closed.swap(true, Ordering::AcqRel) {
            // SAFETY: `self.close_event` and `self.handle` remain valid until all `Arc<SharedPipeHandle>` clones drop.
            unsafe {
                let _ = SetEvent(self.close_event_raw());
                let _ = CancelIoEx(self.raw(), None);
            }
        }
    }
}

fn create_pipe_instance(pipe_name: &str, first_instance: bool) -> Result<OwnedHandle, IpcError> {
    let wide = to_wide_null(pipe_name);
    let mut open_mode = PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED;
    if first_instance {
        open_mode |= FILE_FLAG_FIRST_PIPE_INSTANCE;
    }
    let pipe_mode = PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS;
    // SAFETY: `wide` is null-terminated UTF-16 and all flags are valid Win32 Named Pipe constants.
    let handle = unsafe {
        CreateNamedPipeW(
            PCWSTR(wide.as_ptr()),
            open_mode,
            pipe_mode,
            PIPE_UNLIMITED_INSTANCES,
            PIPE_BUFFER_SIZE,
            PIPE_BUFFER_SIZE,
            PIPE_DEFAULT_TIMEOUT_MS,
            None,
        )
    };
    if handle == INVALID_HANDLE_VALUE {
        let err = io::Error::last_os_error();
        if first_instance && err.raw_os_error() == Some(ERROR_ACCESS_DENIED.0 as i32) {
            return Err(IpcError::ServerAlreadyRunning(pipe_name.to_owned()));
        }
        return Err(IpcError::Io(err));
    }
    // SAFETY: `CreateNamedPipeW` returned a valid unique handle.
    Ok(unsafe { OwnedHandle::from_raw_handle(handle.0) })
}

/// Single-instance Windows Named Pipe server listener.
pub struct PipeListener {
    pipe_name: String,
    current_pipe: Mutex<Option<OwnedHandle>>,
    shutdown_event: OwnedHandle,
    shutting_down: AtomicBool,
}

impl PipeListener {
    /// Binds the primary pipe instance, failing with `ServerAlreadyRunning` if another
    /// `harbor-server` instance already owns this pipe name.
    pub fn bind(pipe_name: &str) -> Result<Self, IpcError> {
        let pipe = create_pipe_instance(pipe_name, true)?;
        let shutdown_event = create_manual_event()?;
        Ok(Self {
            pipe_name: pipe_name.to_owned(),
            current_pipe: Mutex::new(Some(pipe)),
            shutdown_event,
            shutting_down: AtomicBool::new(false),
        })
    }

    pub fn pipe_name(&self) -> &str {
        &self.pipe_name
    }

    /// Signals any blocked `accept()` call to wake up and return `IpcError::PipeClosed`.
    pub fn shutdown(&self) {
        if !self.shutting_down.swap(true, Ordering::AcqRel) {
            // SAFETY: `shutdown_event` is valid for the lifetime of `self`.
            unsafe {
                let _ = SetEvent(HANDLE(self.shutdown_event.as_raw_handle()));
            }
            if let Ok(guard) = self.current_pipe.lock()
                && let Some(pipe) = guard.as_ref()
            {
                // SAFETY: `pipe` is valid while held by the mutex.
                unsafe {
                    let _ = CancelIoEx(HANDLE(pipe.as_raw_handle()), None);
                }
            }
        }
    }

    /// Waits for the next client connection or listener shutdown.
    pub fn accept(&self) -> Result<PipeStream, IpcError> {
        loop {
            if self.shutting_down.load(Ordering::Acquire) {
                return Err(IpcError::PipeClosed);
            }

            let pipe = {
                let mut guard = self.current_pipe.lock().expect("pipe listener lock");
                guard.take().ok_or(IpcError::PipeClosed)?
            };
            let raw_pipe = HANDLE(pipe.as_raw_handle());

            let connect_event = create_manual_event()?;
            let mut overlapped = OVERLAPPED {
                hEvent: HANDLE(connect_event.as_raw_handle()),
                ..Default::default()
            };

            // SAFETY: `raw_pipe` is an overlapped Named Pipe handle and `overlapped` remains pinned on stack.
            let connect_res = unsafe { ConnectNamedPipe(raw_pipe, Some(&mut overlapped)) };
            let connected = match connect_res {
                Ok(()) => true,
                Err(err) => {
                    let code = win32_err_code(&err);
                    if code == ERROR_PIPE_CONNECTED.0 {
                        true
                    } else if code == ERROR_IO_PENDING.0 {
                        let events = [
                            HANDLE(connect_event.as_raw_handle()),
                            HANDLE(self.shutdown_event.as_raw_handle()),
                        ];
                        // SAFETY: Both event handles are valid manual-reset events.
                        let wait = unsafe { WaitForMultipleObjects(&events, false, INFINITE) };
                        if wait.0 == WAIT_OBJECT_0.0 + 1
                            || self.shutting_down.load(Ordering::Acquire)
                        {
                            // SAFETY: Cancel pending `ConnectNamedPipe` before `pipe` drops.
                            unsafe {
                                let _ = CancelIoEx(raw_pipe, Some(&overlapped));
                                let mut ignored = 0u32;
                                let _ =
                                    GetOverlappedResult(raw_pipe, &overlapped, &mut ignored, true);
                            }
                            return Err(IpcError::PipeClosed);
                        }
                        let mut transferred = 0u32;
                        // SAFETY: Wait completed on `connect_event`.
                        unsafe {
                            GetOverlappedResult(raw_pipe, &overlapped, &mut transferred, true)
                                .is_ok()
                        }
                    } else if code == ERROR_NO_DATA.0 {
                        // Client connected and immediately closed before `ConnectNamedPipe` finished.
                        false
                    } else {
                        // Restore instance before returning unexpected error.
                        *self.current_pipe.lock().expect("pipe listener lock") = Some(pipe);
                        return Err(IpcError::Io(io::Error::from_raw_os_error(code as i32)));
                    }
                }
            };

            // Replenish the listening pipe instance immediately before handing off the connected stream.
            if !self.shutting_down.load(Ordering::Acquire) {
                let next = create_pipe_instance(&self.pipe_name, false)?;
                *self.current_pipe.lock().expect("pipe listener lock") = Some(next);
            }

            if connected {
                return PipeStream::from_owned(pipe);
            }
        }
    }
}

impl Drop for PipeListener {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// Overlapped full-duplex Windows Named Pipe stream.
pub struct PipeStream {
    shared: Arc<SharedPipeHandle>,
    read_event: OwnedHandle,
    write_event: OwnedHandle,
}

/// Read half of a split `PipeStream`.
pub struct PipeReader {
    shared: Arc<SharedPipeHandle>,
    event: OwnedHandle,
}

/// Write half of a split `PipeStream`.
pub struct PipeWriter {
    shared: Arc<SharedPipeHandle>,
    event: OwnedHandle,
}

impl PipeStream {
    fn from_owned(handle: OwnedHandle) -> Result<Self, IpcError> {
        Ok(Self {
            shared: Arc::new(SharedPipeHandle::new(handle)?),
            read_event: create_manual_event()?,
            write_event: create_manual_event()?,
        })
    }

    /// Connects to a listening Named Pipe server, retrying briefly while `ERROR_PIPE_BUSY`.
    pub fn connect(pipe_name: &str, timeout: Duration) -> Result<Self, IpcError> {
        let wide = to_wide_null(pipe_name);
        let deadline = Instant::now() + timeout;

        loop {
            // SAFETY: `wide` is null-terminated UTF-16 and parameters match Win32 Named Pipe client docs.
            let handle = unsafe {
                CreateFileW(
                    PCWSTR(wide.as_ptr()),
                    GENERIC_READ.0 | GENERIC_WRITE.0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    FILE_FLAG_OVERLAPPED,
                    None,
                )
            };

            match handle {
                Ok(h) if h != INVALID_HANDLE_VALUE => {
                    // SAFETY: `CreateFileW` returned a valid unique handle.
                    let owned = unsafe { OwnedHandle::from_raw_handle(h.0) };
                    return Self::from_owned(owned);
                }
                Ok(_) => return Err(IpcError::ServerUnavailable(pipe_name.to_owned())),
                Err(err) => {
                    let code = win32_err_code(&err);
                    if code == ERROR_PIPE_BUSY.0 {
                        let remaining = deadline.saturating_duration_since(Instant::now());
                        if remaining.is_zero() {
                            return Err(IpcError::ServerUnavailable(pipe_name.to_owned()));
                        }
                        let wait_ms = remaining.as_millis().clamp(1, 250) as u32;
                        // SAFETY: `wide` is valid null-terminated UTF-16.
                        let _ = unsafe { WaitNamedPipeW(PCWSTR(wide.as_ptr()), wait_ms) };
                        continue;
                    }
                    if code == ERROR_FILE_NOT_FOUND.0 {
                        if Instant::now() < deadline {
                            std::thread::sleep(Duration::from_millis(15));
                            continue;
                        }
                        return Err(IpcError::ServerUnavailable(pipe_name.to_owned()));
                    }
                    return Err(IpcError::Io(io::Error::from_raw_os_error(code as i32)));
                }
            }
        }
    }

    /// Splits into independent reader and writer halves capable of simultaneous full-duplex I/O.
    pub fn try_split(self) -> Result<(PipeReader, PipeWriter), IpcError> {
        Ok((
            PipeReader {
                shared: Arc::clone(&self.shared),
                event: self.read_event,
            },
            PipeWriter {
                shared: self.shared,
                event: self.write_event,
            },
        ))
    }

    pub fn close(&self) {
        self.shared.close();
    }

    pub fn raw_handle(&self) -> RawHandle {
        self.shared.handle.as_raw_handle()
    }
}

impl PipeReader {
    pub fn close(&self) {
        self.shared.close();
    }
}

impl PipeWriter {
    pub fn close(&self) {
        self.shared.close();
    }
}

fn overlapped_read(
    shared: &SharedPipeHandle,
    event: &OwnedHandle,
    buf: &mut [u8],
) -> io::Result<usize> {
    if buf.is_empty() {
        return Ok(0);
    }
    if shared.closed.load(Ordering::Acquire) {
        return Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe closed"));
    }
    let ev = HANDLE(event.as_raw_handle());
    // SAFETY: `ev` is a valid manual-reset event.
    unsafe { ResetEvent(ev) }.map_err(io::Error::from)?;

    let mut overlapped = OVERLAPPED {
        hEvent: ev,
        ..Default::default()
    };
    let len = buf.len().min(u32::MAX as usize);
    // SAFETY: `shared.raw()` is valid and `buf[..len]` + `overlapped` remain live until `GetOverlappedResult`.
    let res = unsafe {
        ReadFile(
            shared.raw(),
            Some(&mut buf[..len]),
            None,
            Some(&mut overlapped),
        )
    };
    let mut pending = false;
    if let Err(err) = res {
        let code = win32_err_code(&err);
        if code != ERROR_IO_PENDING.0 {
            if is_pipe_closed_code(code) {
                return Ok(0);
            }
            return Err(io::Error::from_raw_os_error(code as i32));
        }
        pending = true;
    }

    if pending {
        let events = [ev, shared.close_event_raw()];
        // SAFETY: Both event handles remain valid while `self`/`shared` is borrowed.
        let wait = unsafe { WaitForMultipleObjects(&events, false, INFINITE) };
        if wait.0 == WAIT_OBJECT_0.0 + 1 || shared.closed.load(Ordering::Acquire) {
            // SAFETY: Cancel and drain the pending overlapped I/O before `overlapped`/`buf` leave scope.
            unsafe {
                let _ = CancelIoEx(shared.raw(), Some(&overlapped));
                let mut transferred = 0u32;
                let _ = GetOverlappedResult(shared.raw(), &overlapped, &mut transferred, true);
            }
            return Ok(0);
        }
    }

    let mut transferred = 0u32;
    // SAFETY: Waits until the overlapped read completes or is cancelled via `CancelIoEx`.
    match unsafe { GetOverlappedResult(shared.raw(), &overlapped, &mut transferred, true) } {
        Ok(()) => Ok(transferred as usize),
        Err(err) => {
            let code = win32_err_code(&err);
            if is_pipe_closed_code(code) {
                Ok(0)
            } else {
                Err(io::Error::from_raw_os_error(code as i32))
            }
        }
    }
}

fn overlapped_write(
    shared: &SharedPipeHandle,
    event: &OwnedHandle,
    buf: &[u8],
) -> io::Result<usize> {
    if buf.is_empty() {
        return Ok(0);
    }
    if shared.closed.load(Ordering::Acquire) {
        return Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe closed"));
    }
    let ev = HANDLE(event.as_raw_handle());
    // SAFETY: `ev` is a valid manual-reset event.
    unsafe { ResetEvent(ev) }.map_err(io::Error::from)?;

    let mut overlapped = OVERLAPPED {
        hEvent: ev,
        ..Default::default()
    };
    let len = buf.len().min(u32::MAX as usize);
    // SAFETY: `shared.raw()` is valid and `buf[..len]` + `overlapped` remain live until `GetOverlappedResult`.
    let res = unsafe { WriteFile(shared.raw(), Some(&buf[..len]), None, Some(&mut overlapped)) };
    let mut pending = false;
    if let Err(err) = res {
        let code = win32_err_code(&err);
        if code != ERROR_IO_PENDING.0 {
            if is_pipe_closed_code(code) {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe broken"));
            }
            return Err(io::Error::from_raw_os_error(code as i32));
        }
        pending = true;
    }

    if pending {
        let events = [ev, shared.close_event_raw()];
        // SAFETY: Both event handles remain valid while `self`/`shared` is borrowed.
        let wait = unsafe { WaitForMultipleObjects(&events, false, INFINITE) };
        if wait.0 == WAIT_OBJECT_0.0 + 1 || shared.closed.load(Ordering::Acquire) {
            // SAFETY: Cancel and drain the pending overlapped I/O before `overlapped`/`buf` leave scope.
            unsafe {
                let _ = CancelIoEx(shared.raw(), Some(&overlapped));
                let mut transferred = 0u32;
                let _ = GetOverlappedResult(shared.raw(), &overlapped, &mut transferred, true);
            }
            return Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe closed"));
        }
    }

    let mut transferred = 0u32;
    // SAFETY: Waits until the overlapped write completes or is cancelled.
    match unsafe { GetOverlappedResult(shared.raw(), &overlapped, &mut transferred, true) } {
        Ok(()) => Ok(transferred as usize),
        Err(err) => {
            let code = win32_err_code(&err);
            if is_pipe_closed_code(code) {
                Err(io::Error::new(io::ErrorKind::BrokenPipe, "pipe broken"))
            } else {
                Err(io::Error::from_raw_os_error(code as i32))
            }
        }
    }
}

impl Read for PipeStream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        overlapped_read(&self.shared, &self.read_event, buf)
    }
}

impl Write for PipeStream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        overlapped_write(&self.shared, &self.write_event, buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for PipeReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        overlapped_read(&self.shared, &self.event, buf)
    }
}

impl Write for PipeWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        overlapped_write(&self.shared, &self.event, buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Sends `ClientHello` and reads `ServerHello`, returning `ProtocolMismatch` if rejected.
pub fn client_handshake(
    stream: &mut PipeStream,
    mode: ConnectMode,
) -> Result<ServerHello, IpcError> {
    let hello = ClientHello {
        protocol_version: PROTOCOL_VERSION,
        client_pid: std::process::id(),
        mode,
    };
    write_message(stream, &hello)?;
    let reply: ServerHello = read_message(stream)?;
    if let HandshakeOutcome::VersionMismatch { server_version } = reply.outcome {
        return Err(IpcError::ProtocolMismatch {
            client: PROTOCOL_VERSION,
            server: server_version,
        });
    }
    if reply.protocol_version != PROTOCOL_VERSION {
        return Err(IpcError::ProtocolMismatch {
            client: PROTOCOL_VERSION,
            server: reply.protocol_version,
        });
    }
    Ok(reply)
}

/// Reads `ClientHello` from an accepted client stream.
pub fn server_read_hello(stream: &mut PipeStream) -> Result<ClientHello, IpcError> {
    read_message(stream)
}

/// Sends `ServerHello` back to the connecting client.
pub fn server_send_hello(
    stream: &mut PipeStream,
    outcome: HandshakeOutcome,
) -> Result<(), IpcError> {
    let reply = ServerHello {
        protocol_version: PROTOCOL_VERSION,
        server_pid: std::process::id(),
        outcome,
    };
    write_message(stream, &reply)
}
