//! Named Pipe accept loop and bounded `ConnectMode::Control` worker pool.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use anyhow::{Context as _, Result};
use harbor_ipc::PROTOCOL_VERSION;
use harbor_ipc::codec::{read_message, write_message};
use harbor_ipc::protocol::{ConnectMode, ControlRequest, ControlResponse, HandshakeOutcome};
use harbor_ipc::transport::{PipeListener, server_read_hello, server_send_hello};

use super::ServerControl;

const MAX_CONCURRENT_CONTROL_WORKERS: usize = 16;

#[derive(Clone)]
pub(super) struct ControlWorkerPool {
    active: Arc<AtomicUsize>,
    max_workers: usize,
}

impl ControlWorkerPool {
    pub(super) fn new(max_workers: usize) -> Self {
        Self {
            active: Arc::new(AtomicUsize::new(0)),
            max_workers,
        }
    }

    pub(super) fn try_acquire(&self) -> Option<ControlWorkerPermit> {
        self.active
            .try_update(Ordering::AcqRel, Ordering::Acquire, |current| {
                (current < self.max_workers).then_some(current + 1)
            })
            .ok()?;
        Some(ControlWorkerPermit {
            active: Arc::clone(&self.active),
        })
    }

    #[cfg(test)]
    pub(super) fn active_count(&self) -> usize {
        self.active.load(Ordering::Acquire)
    }
}

pub(super) struct ControlWorkerPermit {
    active: Arc<AtomicUsize>,
}

impl Drop for ControlWorkerPermit {
    fn drop(&mut self) {
        self.active.fetch_sub(1, Ordering::AcqRel);
    }
}

pub(super) fn spawn_accept_thread(
    listener: Arc<PipeListener>,
    control_tx: mpsc::Sender<ServerControl>,
    quitting: Arc<AtomicBool>,
) -> Result<JoinHandle<()>> {
    let control_workers = ControlWorkerPool::new(MAX_CONCURRENT_CONTROL_WORKERS);
    thread::Builder::new()
        .name("harbor-server-accept".into())
        .spawn(move || {
            loop {
                let mut stream = match listener.accept() {
                    Ok(stream) => stream,
                    Err(harbor_ipc::IpcError::PipeClosed) => break,
                    Err(err) => {
                        tracing::warn!(%err, "pipe accept error");
                        if quitting.load(Ordering::Acquire) {
                            break;
                        }
                        continue;
                    }
                };
                if quitting.load(Ordering::Acquire) {
                    break;
                }
                let hello = match server_read_hello(&mut stream) {
                    Ok(h) => h,
                    Err(err) => {
                        tracing::debug!(%err, "client closed before hello");
                        continue;
                    }
                };
                if hello.protocol_version != PROTOCOL_VERSION {
                    let _ = server_send_hello(
                        &mut stream,
                        HandshakeOutcome::VersionMismatch {
                            server_version: PROTOCOL_VERSION,
                        },
                    );
                    continue;
                }
                if hello.mode == ConnectMode::Control {
                    if server_send_hello(&mut stream, HandshakeOutcome::Accepted).is_err() {
                        continue;
                    }
                    let Some(permit) = control_workers.try_acquire() else {
                        let _ = write_message(
                            &mut stream,
                            &ControlResponse::Error {
                                message: "server busy: too many concurrent control requests"
                                    .to_owned(),
                            },
                        );
                        continue;
                    };
                    let ctrl_tx = control_tx.clone();
                    if let Err(err) = thread::Builder::new()
                        .name("harbor-server-ctl".into())
                        .spawn(move || {
                            let _permit = permit;
                            let request: ControlRequest = match read_message(&mut stream) {
                                Ok(req) => req,
                                Err(err) => {
                                    tracing::debug!(%err, "control client closed before request");
                                    return;
                                }
                            };
                            let (reply_tx, reply_rx) = mpsc::channel();
                            if ctrl_tx
                                .send(ServerControl::ControlRequest {
                                    request,
                                    reply: reply_tx,
                                })
                                .is_err()
                            {
                                return;
                            }
                            let response = reply_rx
                                .recv_timeout(Duration::from_secs(15))
                                .unwrap_or_else(|_| ControlResponse::Error {
                                    message: "server control request timed out".to_owned(),
                                });
                            let _ = write_message(&mut stream, &response);
                        })
                    {
                        tracing::warn!(%err, "failed to spawn control worker thread");
                    }
                    continue;
                }
                let (reply_tx, reply_rx) = mpsc::channel();
                if control_tx
                    .send(ServerControl::IncomingClient {
                        stream,
                        mode: hello.mode,
                        client_pid: hello.client_pid,
                        reply: reply_tx,
                    })
                    .is_err()
                {
                    break;
                }
                let _ = reply_rx.recv_timeout(Duration::from_secs(5));
            }
        })
        .context("spawn pipe accept thread")
}
