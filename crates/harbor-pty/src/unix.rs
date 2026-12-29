use std::{io, sync::Arc, thread::JoinHandle};

use anyhow::bail;

use crate::{EndpointShutdown, PtySize, ShellCommand};

pub(crate) struct ReaderWake;

impl ReaderWake {
    pub(crate) fn signal(&self) -> anyhow::Result<()> {
        bail!("PTY reader interruption is not implemented on unix")
    }
}

pub struct Pty;

pub struct PtyReader;

pub struct PtyWriter;

impl Pty {
    pub(crate) fn observe_exit(
        &self,
        _notify: impl FnOnce() + Send + 'static,
    ) -> anyhow::Result<()> {
        bail!("pty is not implemented on unix")
    }
    pub(crate) fn process_exited(&self) -> bool {
        false // Unix PTY creation is not implemented.
    }
    pub(crate) fn process_exit_code(&self) -> Option<u32> {
        None // Unix PTY creation is not implemented.
    }
    pub(crate) fn shutdown_receipt(&self) -> crate::ShutdownReceipt {
        unreachable!("Unix PTY creation is not implemented")
    }
    pub(crate) fn launch_provenance(&self) -> &crate::LaunchProvenance {
        unreachable!("Unix PTY creation is not implemented")
    }
    pub(crate) fn osc7577_token(&self) -> Option<&crate::Osc7577Token> {
        None
    }
    pub(crate) fn inspect_job_process(&self, _pid: u32) -> Option<crate::ProcessSnapshot> {
        None
    }
    pub(crate) fn live_job_process_names(&self) -> Vec<String> {
        Vec::new()
    }
    pub fn spawn_shell(
        _size: PtySize,
        _command: &ShellCommand,
    ) -> anyhow::Result<(Self, PtyReader, String)> {
        bail!("pty is not implemented on unix")
    }

    pub fn resize(&mut self, _size: PtySize) -> anyhow::Result<()> {
        Ok(())
    }

    pub(crate) fn into_endpoints(self, reader: PtyReader) -> (PtyReader, PtyWriter, Self) {
        (reader, PtyWriter, self)
    }

    /// Writes keyboard input — no-op on unix (PTY not yet implemented).
    pub fn write(&mut self, _data: &[u8]) -> anyhow::Result<usize> {
        Ok(0)
    }

    pub(crate) fn interrupt_reader(&self, _reader: &JoinHandle<()>) -> anyhow::Result<()> {
        anyhow::bail!("PTY reader interruption is not implemented on unix")
    }

    pub(crate) fn reader_wake(&self) -> Arc<ReaderWake> {
        Arc::new(ReaderWake)
    }

    pub(crate) fn shutdown(
        _pty: Self,
        reader: JoinHandle<()>,
        reader_shutdown: EndpointShutdown,
        writer: Option<JoinHandle<()>>,
        writer_shutdown: EndpointShutdown,
    ) {
        reader_shutdown.request_stop();
        writer_shutdown.request_stop();
        let _ = reader.join();
        if let Some(writer) = writer {
            let _ = writer.join();
        }
    }
}

pub(crate) fn reader_io_error(error: anyhow::Error) -> io::Error {
    io::Error::other(error)
}

impl PtyWriter {
    pub(crate) fn write(&mut self, _data: &[u8]) -> anyhow::Result<usize> {
        Ok(0)
    }
}

impl PtyReader {
    pub fn read(&mut self, _buffer: &mut [u8]) -> anyhow::Result<usize> {
        Ok(0)
    }
}
