//! IPC connection slot, handshake unpacking, and disconnect/reattach lifecycle.

use std::sync::{Arc, Mutex};

use anyhow::Result;
use harbor_ipc::endpoint::PipeEndpoint;
use harbor_ipc::protocol::{
    ClientMessage, ConfigUpdateDto, ServerMessage, SessionSnapshotDto, WorkspaceTopologyDto,
};
use winit::event_loop::EventLoopProxy;

use crate::event::AppEvent;
use crate::ipc_client::{
    ConnectOutcome, IpcClient, ManagedIpcClient, PendingIpcConnection, connect_or_start_server,
};

pub(super) struct InitialSnapshotPayload {
    pub(super) topology: WorkspaceTopologyDto,
    pub(super) sessions: Vec<SessionSnapshotDto>,
    pub(super) config: ConfigUpdateDto,
}

/// Owns the active `ManagedIpcClient`, shared writer handle, and detach/reattach state.
pub(super) struct IpcSessionSlot {
    managed: Option<ManagedIpcClient>,
    writer: Arc<Mutex<Option<IpcClient>>>,
    endpoint: PipeEndpoint,
    detaching: bool,
    event_proxy: EventLoopProxy<AppEvent>,
}

impl IpcSessionSlot {
    pub(super) fn from_initial_connection(
        pending: PendingIpcConnection,
        endpoint: PipeEndpoint,
        event_proxy: EventLoopProxy<AppEvent>,
    ) -> Result<(Self, InitialSnapshotPayload)> {
        let mut slot = Self {
            managed: None,
            writer: Arc::new(Mutex::new(None)),
            endpoint,
            detaching: false,
            event_proxy,
        };
        let payload = slot.attach_pending(pending)?;
        Ok((slot, payload))
    }

    pub(super) fn restart_and_reattach(&mut self) -> Result<InitialSnapshotPayload> {
        match connect_or_start_server(&self.endpoint)? {
            ConnectOutcome::Connected(pending) => self.attach_pending(*pending),
            ConnectOutcome::FocusedExisting => {
                anyhow::bail!("unexpected FocusedExisting while restarting server");
            }
        }
    }

    fn attach_pending(&mut self, pending: PendingIpcConnection) -> Result<InitialSnapshotPayload> {
        let ServerMessage::WorkspaceSnapshot {
            topology,
            sessions,
            config,
        } = pending.initial_snapshot.clone()
        else {
            anyhow::bail!("server did not send WorkspaceSnapshot");
        };

        let msg_proxy = self.event_proxy.clone();
        let disc_proxy = self.event_proxy.clone();
        let managed = pending.into_managed_client(
            move |msg| {
                let _ = msg_proxy.send_event(AppEvent::ServerMessage(Box::new(msg)));
            },
            move |reason| {
                let _ = disc_proxy.send_event(AppEvent::ServerDisconnected(reason));
            },
        );
        if let Ok(mut guard) = self.writer.lock() {
            *guard = Some(managed.client.clone());
        }
        self.managed = Some(managed);
        self.detaching = false;

        Ok(InitialSnapshotPayload {
            topology,
            sessions,
            config,
        })
    }

    pub(super) fn writer_handle(&self) -> Arc<Mutex<Option<IpcClient>>> {
        Arc::clone(&self.writer)
    }

    pub(super) fn event_proxy(&self) -> &EventLoopProxy<AppEvent> {
        &self.event_proxy
    }

    pub(super) fn send(&self, msg: &ClientMessage) {
        send_via_slot(&self.writer, msg);
    }

    pub(super) fn detach_and_close(&mut self) {
        self.detaching = true;
        if let Ok(mut guard) = self.writer.lock()
            && let Some(client) = guard.take()
        {
            client.detach_and_close();
        }
        self.managed = None;
    }

    pub(super) fn close_from_server(&mut self) {
        self.detaching = true;
        if let Ok(mut guard) = self.writer.lock()
            && let Some(client) = guard.take()
        {
            client.close();
        }
        self.managed = None;
    }

    /// Clears connection handles on unexpected disconnect; returns `false` if already detaching.
    pub(super) fn handle_disconnect(&mut self) -> bool {
        if self.detaching {
            return false;
        }
        if let Ok(mut guard) = self.writer.lock() {
            *guard = None;
        }
        self.managed = None;
        true
    }
}

pub(super) fn send_via_slot(slot: &Mutex<Option<IpcClient>>, msg: &ClientMessage) {
    if let Ok(guard) = slot.lock()
        && let Some(client) = guard.as_ref()
    {
        let _ = client.send(msg);
    }
}
