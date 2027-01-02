//! Event dispatch handlers for `ServerState`.

use std::sync::mpsc;
use std::thread;
use std::time::Instant;

use harbor_ipc::codec::read_message;
use harbor_ipc::protocol::{
    ClientMessage, ConnectMode, ControlRequest, ControlResponse, HandshakeOutcome, HostEffectDto,
    ServerMessage, ServerStatusDto, SessionIdDto,
};
use harbor_ipc::transport::{PipeStream, server_send_hello};

use super::{AttachedClient, ServerControl, ServerState, spawn_sibling_frontend};
use crate::updater::coordinator::UpdateWorkerEvent;

impl ServerState {
    pub(super) fn handle_incoming_client(
        &mut self,
        mut stream: PipeStream,
        mode: ConnectMode,
        client_pid: u32,
        reply: mpsc::Sender<HandshakeOutcome>,
    ) {
        match mode {
            ConnectMode::ProbeStatus => {
                let status = ServerStatusDto {
                    server_pid: std::process::id(),
                    tab_count: self.workspace.tab_count(),
                    attached: self.attached.is_some(),
                    portable: self.endpoint.is_portable(),
                };
                let _ = server_send_hello(&mut stream, HandshakeOutcome::Status(status));
                let _ = reply.send(HandshakeOutcome::Status(status));
            }
            ConnectMode::RequestQuit => {
                let _ = server_send_hello(&mut stream, HandshakeOutcome::Quitting);
                let _ = reply.send(HandshakeOutcome::Quitting);
                let _ = self.control_tx.send(ServerControl::TrayQuit);
            }
            ConnectMode::Control => {
                unreachable!("control connections are handled directly by the accept thread");
            }
            ConnectMode::FocusOnly => {
                if self.send(&ServerMessage::FocusWindow) {
                    let _ = server_send_hello(&mut stream, HandshakeOutcome::FocusedExisting);
                    let _ = reply.send(HandshakeOutcome::FocusedExisting);
                } else {
                    let _ = server_send_hello(&mut stream, HandshakeOutcome::Accepted);
                    let _ = reply.send(HandshakeOutcome::Accepted);
                }
            }
            ConnectMode::Attach => {
                if self.send(&ServerMessage::FocusWindow) {
                    let _ = server_send_hello(&mut stream, HandshakeOutcome::FocusedExisting);
                    let _ = reply.send(HandshakeOutcome::FocusedExisting);
                    return;
                }
                if let Some(dead) = self.attached.take() {
                    dead.close();
                }

                if let Err(err) = self.workspace.ensure_default_tab(&self.control_tx) {
                    tracing::error!(%err, "failed to create default tab on attach");
                    let _ = server_send_hello(&mut stream, HandshakeOutcome::Quitting);
                    let _ = reply.send(HandshakeOutcome::Quitting);
                    return;
                }

                if server_send_hello(&mut stream, HandshakeOutcome::Accepted).is_err() {
                    let _ = reply.send(HandshakeOutcome::AlreadyAttached);
                    return;
                }
                let _ = reply.send(HandshakeOutcome::Accepted);

                let (mut reader, writer) = match stream.try_split() {
                    Ok(parts) => parts,
                    Err(err) => {
                        tracing::warn!(%err, "failed to split client pipe stream");
                        return;
                    }
                };
                let client_id = self.next_client_id;
                self.next_client_id += 1;
                let reader_tx = self.control_tx.clone();
                let reader_thread = thread::Builder::new()
                    .name(format!("harbor-server-client-{client_id}"))
                    .spawn(move || {
                        loop {
                            match read_message::<_, ClientMessage>(&mut reader) {
                                Ok(message) => {
                                    let is_detach = matches!(message, ClientMessage::Detach);
                                    if reader_tx
                                        .send(ServerControl::ClientMessage {
                                            client_id,
                                            message: Box::new(message),
                                        })
                                        .is_err()
                                    {
                                        break;
                                    }
                                    if is_detach {
                                        break;
                                    }
                                }
                                Err(_) => {
                                    let _ = reader_tx
                                        .send(ServerControl::ClientDisconnected { client_id });
                                    break;
                                }
                            }
                        }
                    })
                    .ok();

                let mut client = AttachedClient {
                    id: client_id,
                    client_pid,
                    writer,
                    reader_thread,
                    write_broken: false,
                };
                self.workspace.reset_client_image_sync();
                self.workspace.cancel_quick_save();
                let snapshot = self.workspace.build_workspace_snapshot(Instant::now());
                if client.send(&snapshot) {
                    self.attached = Some(client);
                    self.client_window_focused = true;
                    self.send_initial_attach_state();
                } else {
                    client.close();
                }
            }
        }
    }

    fn send_initial_attach_state(&mut self) {
        let images = self.workspace.collect_all_image_sync_messages();
        if !self.send_all(&images) {
            return;
        }
        let notices = self.workspace.take_pending_startup_notices();
        if !notices.is_empty() {
            self.send_effects(notices);
        }
        let pending = self.workspace.pending_resume_dtos();
        if !pending.is_empty()
            && self.workspace.resume_policy() != harbor_config::ResumePolicy::Deny
        {
            self.send(&ServerMessage::PendingResumes {
                records: pending,
                open_overlay: true,
            });
        }
        self.send_update_status();
        if let Some(confirm) = self.updater.pending_confirmation_dto() {
            self.send(&ServerMessage::UpdateConfirmationRequested(confirm));
        }
    }

    fn finish_topology_result(&mut self, label: &str, result: anyhow::Result<(bool, bool)>) {
        match result {
            Ok((changed, last_closed)) => self.broadcast_topology_or_close(changed, last_closed),
            Err(err) => self.send_error_notice(format!("{label} failed: {err:#}")),
        }
    }

    pub(super) fn handle_client_message(
        &mut self,
        client_id: u64,
        message: ClientMessage,
        now: Instant,
    ) {
        if self.attached.as_ref().is_none_or(|c| c.id != client_id) {
            return;
        }
        match message {
            ClientMessage::Detach => self.detach_client(),
            ClientMessage::QuitServer => {
                let _ = self.control_tx.send(ServerControl::TrayQuit);
            }
            ClientMessage::TerminalInput { session_id, event } => {
                if let Some(pane_id) = self.workspace.restart_pane_for_input(session_id, &event) {
                    self.handle_restart_pane(pane_id, now);
                    return;
                }
                match self.workspace.handle_terminal_input(session_id, event, now) {
                    Ok((updates, effects)) => {
                        if self.send_all(&updates) {
                            self.send_effects(effects);
                        }
                    }
                    Err(err) => {
                        tracing::warn!(%err, "terminal input error");
                    }
                }
            }
            ClientMessage::PasteText { session_id, text } => {
                if let Err(err) = self.workspace.handle_paste(session_id, &text) {
                    self.send_error_notice(format!("Paste failed: {err}"));
                }
            }
            ClientMessage::DropPaths { pane_id, paths } => {
                match self.workspace.handle_drop_paths(pane_id, &paths) {
                    Ok(changed) => {
                        self.broadcast_topology_or_close(changed, false);
                    }
                    Err(err) => {
                        self.send_error_notice(format!("Drop failed: {err}"));
                    }
                }
            }
            ClientMessage::PasteImagePath { session_id, path } => {
                if let Err(err) = self.workspace.handle_paste_image_path(session_id, &path) {
                    self.send_error_notice(format!("Clipboard image paste failed: {err}"));
                }
            }
            ClientMessage::ResizePanes(resizes) => {
                self.workspace.resize_panes(resizes);
            }
            ClientMessage::AcknowledgeUpdate {
                session_id,
                update_id,
            } => {
                self.workspace.acknowledge_update(session_id, update_id);
            }
            ClientMessage::RequestFullSync { session_id } => {
                self.sync_session_to_client(session_id, now);
            }
            ClientMessage::TabAction(action) => {
                let res = self.workspace.execute_tab_action(action, &self.control_tx);
                self.finish_topology_result("Tab action", res);
            }
            ClientMessage::PaneAction(action) => match action {
                harbor_ipc::protocol::PaneActionDto::Restart => {
                    let res = self.workspace.restart_focused_pane(&self.control_tx);
                    self.handle_restart_result(res, now);
                }
                harbor_ipc::protocol::PaneActionDto::RestartPane(pane_id) => {
                    self.handle_restart_pane(pane_id, now);
                }
                other => {
                    let res = self.workspace.execute_pane_action(other, &self.control_tx);
                    self.finish_topology_result("Pane action", res);
                }
            },
            ClientMessage::ScratchpadAction(action) => {
                match self
                    .workspace
                    .execute_scratchpad_action(action, &self.control_tx)
                {
                    Ok((changed, spawned_session)) => {
                        self.broadcast_topology_or_close(changed, false);
                        if let Some(sid) = spawned_session {
                            self.sync_session_to_client(sid, now);
                        }
                    }
                    Err(err) => {
                        self.send_error_notice(format!("Scratchpad action failed: {err:#}"));
                    }
                }
            }
            ClientMessage::LaunchProfile {
                profile_id,
                in_new_tab,
                source_session,
                target_group,
            } => {
                if let Err(err) = self.workspace.launch_profile(
                    &profile_id,
                    in_new_tab,
                    source_session,
                    target_group,
                    &self.control_tx,
                ) {
                    self.send_error_notice(format!("Profile launch failed: {err:#}"));
                } else {
                    self.broadcast_topology_or_close(true, false);
                }
            }
            ClientMessage::SessionAction { session_id, action } => {
                let outcome = self
                    .workspace
                    .execute_session_action(session_id, action, now);
                if let Some(clear_sid) = outcome.clear_search_session
                    && !self.send(&crate::workspace::empty_search_matches(
                        clear_sid,
                        harbor_ipc::protocol::SearchStatusDto::Idle,
                    ))
                {
                    return;
                }
                if !self.send_all(&outcome.image_messages) {
                    return;
                }
                if let Some(m) = outcome.update
                    && !self.send(&m)
                {
                    return;
                }
                if !self.send_effects(outcome.effects) {
                    return;
                }
                self.broadcast_topology_or_close(outcome.topology_changed, false);
            }
            ClientMessage::SearchQuery {
                session_id,
                query,
                options,
                scope,
                step,
            } => {
                let outcome = self.workspace.search_query(
                    session_id,
                    query.as_deref(),
                    options,
                    scope,
                    step,
                    now,
                );
                self.send_all(&outcome.messages);
                self.broadcast_topology_or_close(outcome.topology_changed, false);
            }
            ClientMessage::ReloadConfiguration => self.handle_config_reload(now, false),
            ClientMessage::SetBackdropAvailable(available) => {
                let msgs = self.workspace.set_backdrop_available(available, now);
                self.send_all(&msgs);
            }
            ClientMessage::Ping { seq } => {
                self.send(&ServerMessage::Pong { seq });
            }
            ClientMessage::SetPaneGeometry(geometries) => {
                self.workspace.set_pane_geometries(geometries);
            }
            ClientMessage::RequestImageData {
                session_id,
                image_id,
                image_revision,
            } => {
                if let Some(msg) =
                    self.workspace
                        .handle_request_image_data(session_id, image_id, image_revision)
                {
                    self.send(&msg);
                }
            }
            ClientMessage::CaptureQuickSave { session_id } => {
                let result = self.workspace.capture_quick_save(session_id);
                self.send(&ServerMessage::QuickSaveCaptured { result });
            }
            ClientMessage::RefreshQuickSaveBaseline => {
                self.workspace.refresh_quick_save_baseline();
            }
            ClientMessage::CommitQuickSave {
                generation,
                profile,
            } => match self.workspace.commit_quick_save(&profile, now) {
                Ok((cfg, updates)) => {
                    self.broadcast_config_reload(cfg, updates);
                    self.send(&ServerMessage::QuickSaveFinished {
                        generation,
                        result: Ok(()),
                    });
                }
                Err(err) => {
                    self.send(&ServerMessage::QuickSaveFinished {
                        generation,
                        result: Err(err),
                    });
                }
            },
            ClientMessage::CancelQuickSave => {
                self.workspace.cancel_quick_save();
            }
            ClientMessage::GroupAction(action) => {
                let res = self
                    .workspace
                    .execute_group_action(action)
                    .map(|changed| (changed, false));
                self.finish_topology_result("Group action", res);
            }
            ClientMessage::SetWindowFocused(focused) => {
                self.client_window_focused = focused;
                if focused {
                    let mut changed = self.workspace.clear_active_pane_attention();
                    changed |= self.workspace.clear_active_tab_pending_status();
                    if changed {
                        self.broadcast_topology_or_close(true, false);
                    }
                }
            }
            ClientMessage::NextAttentionPane => {
                if self.workspace.next_attention_pane() {
                    self.broadcast_topology_or_close(true, false);
                }
            }
            ClientMessage::RequestPendingResumes => {
                let records = self.workspace.pending_resume_dtos();
                if records.is_empty() {
                    self.send(&ServerMessage::HostEffect(HostEffectDto::Notice {
                        is_error: false,
                        message: "No interrupted sessions available to resume.".to_owned(),
                    }));
                } else {
                    self.send(&ServerMessage::PendingResumes {
                        records,
                        open_overlay: true,
                    });
                }
            }
            ClientMessage::ResumeRecord { record_id } => {
                match self
                    .workspace
                    .launch_resume_record(record_id, &self.control_tx)
                {
                    Ok(Some(_)) => {
                        self.broadcast_topology_or_close(true, false);
                    }
                    Ok(None) => {}
                    Err(err) => {
                        self.send_error_notice(format!("Resume failed: {err:#}"));
                    }
                }
                self.send_pending_resumes();
            }
            ClientMessage::ResumeAllRecords => {
                let (any_launched, errors) =
                    self.workspace.launch_all_resume_records(&self.control_tx);
                if any_launched {
                    self.broadcast_topology_or_close(true, false);
                }
                if !errors.is_empty() {
                    self.send_error_notice(format!(
                        "Some sessions failed to resume: {}",
                        errors.join("; ")
                    ));
                }
                self.send_pending_resumes();
            }
            ClientMessage::DiscardResumeRecord { record_id } => {
                self.workspace.discard_resume_record(record_id);
                self.send_pending_resumes();
            }
            ClientMessage::DiscardAllResumeRecords => {
                self.workspace.discard_all_resume_records();
                self.send(&ServerMessage::PendingResumes {
                    records: Vec::new(),
                    open_overlay: false,
                });
            }
            ClientMessage::CheckForUpdates => self.start_update_check(),
            ClientMessage::SwitchUpdateChannel { channel } => {
                self.start_update_channel_switch(channel);
            }
            ClientMessage::RequestInstallUpdate => {
                match self.updater.request_install_available(
                    self.workspace.active_session_count(),
                    self.workspace.restore_session_enabled(),
                ) {
                    Ok(dto) => {
                        self.send(&ServerMessage::UpdateConfirmationRequested(dto));
                    }
                    Err(err) => {
                        self.send_update_notice(true, err);
                    }
                }
            }
            ClientMessage::RespondUpdateConfirmation {
                generation,
                confirmed,
            } => {
                let client_pid = self.attached.as_ref().map(|c| c.client_pid);
                if let Some((is_error, msg)) = self.updater.respond_confirmation(
                    generation,
                    confirmed,
                    client_pid,
                    &self.endpoint,
                    &self.control_tx,
                ) {
                    self.send_update_notice(is_error, msg);
                    self.send_update_status();
                }
            }
        }
    }

    pub(super) fn handle_pty_output(&mut self, session_id: SessionIdDto, now: Instant) {
        let outcome = self.workspace.drain_session_output(
            session_id,
            self.has_writable_client(),
            self.client_window_focused,
            now,
        );
        if outcome.more_pending {
            let _ = self.control_tx.send(ServerControl::PtyOutput(session_id));
        }
        let topology_changed = outcome.topology_changed;
        let send_ok = self.flush_drain_outcome(outcome);
        if send_ok && topology_changed {
            self.send(&ServerMessage::WorkspaceTopologyChanged(
                self.workspace.topology(),
            ));
        }
        if self.workspace.is_session_closed(session_id)
            && !self.workspace.is_session_exited(session_id)
        {
            let _ = self.control_tx.send(ServerControl::PtyExited(session_id));
        }
    }

    fn handle_restart_pane(&mut self, pane_id: harbor_ipc::protocol::PaneIdDto, now: Instant) {
        let res = self.workspace.restart_pane(pane_id, &self.control_tx);
        self.handle_restart_result(res, now);
    }

    fn handle_restart_result(&mut self, res: anyhow::Result<Option<SessionIdDto>>, now: Instant) {
        match res {
            Ok(Some(new_session_id)) => {
                self.broadcast_topology_or_close(true, false);
                self.sync_session_to_client(new_session_id, now);
            }
            Ok(None) => {}
            Err(err) => self.send_error_notice(format!("Restart pane failed: {err:#}")),
        }
    }

    pub(super) fn handle_pty_exited(&mut self, session_id: SessionIdDto, now: Instant) {
        // Drain any remaining buffered output before deciding whether to hold or close.
        let outcome = self.workspace.drain_session_output(
            session_id,
            self.has_writable_client(),
            self.client_window_focused,
            now,
        );
        let _ = self.flush_drain_outcome(outcome);
        if self.workspace.is_session_closed(session_id) {
            match self.workspace.handle_session_exit(session_id) {
                crate::workspace::SessionExitDisposition::AlreadyHandled => {}
                crate::workspace::SessionExitDisposition::Held => {
                    self.broadcast_topology_or_close(true, false);
                }
                crate::workspace::SessionExitDisposition::Removed { last_closed } => {
                    self.broadcast_topology_or_close(true, last_closed);
                }
            }
        }
    }

    pub(super) fn handle_control_request(
        &mut self,
        request: ControlRequest,
        now: Instant,
    ) -> ControlResponse {
        match request {
            ControlRequest::Ls => ControlResponse::Ls(self.workspace.control_ls()),
            ControlRequest::New {
                group_id,
                profile_id,
                directory,
            } => {
                let result = self.workspace.control_new(
                    group_id,
                    profile_id.as_deref(),
                    directory.as_deref(),
                    &self.control_tx,
                );
                self.handle_control_spawn(result, now, ControlResponse::New)
            }
            ControlRequest::Split {
                target_pane,
                direction,
                profile_id,
                directory,
            } => {
                let result = self.workspace.control_split(
                    target_pane,
                    direction,
                    profile_id.as_deref(),
                    directory.as_deref(),
                    &self.control_tx,
                );
                self.handle_control_spawn(result, now, ControlResponse::Split)
            }
            ControlRequest::Send {
                target_pane,
                payload,
            } => match self.workspace.control_send(target_pane, payload, now) {
                Ok((pane_id, session_id, updates)) => {
                    if self.has_writable_client() && !updates.is_empty() {
                        self.send_all(&updates);
                    }
                    ControlResponse::Sent {
                        pane_id,
                        session_id,
                    }
                }
                Err(err) => ControlResponse::Error {
                    message: format!("{err:#}"),
                },
            },
            ControlRequest::Capture { target_pane, mode } => {
                match self.workspace.control_capture(target_pane, mode) {
                    Ok(payload) => ControlResponse::Capture(payload),
                    Err(err) => ControlResponse::Error {
                        message: format!("{err:#}"),
                    },
                }
            }
            ControlRequest::Focus { target } => match self.workspace.control_focus(target) {
                Ok((result, changed)) => {
                    if self.has_writable_client() {
                        if changed {
                            self.send_topology();
                        }
                        self.send(&ServerMessage::FocusWindow);
                    }
                    ControlResponse::Focused(result)
                }
                Err(err) => ControlResponse::Error {
                    message: format!("{err:#}"),
                },
            },
            ControlRequest::Tab {
                target,
                title,
                color_tag,
                pinned,
            } => match self.workspace.control_tab(target, title, color_tag, pinned) {
                Ok((result, changed)) => {
                    if changed && self.has_writable_client() {
                        self.send_topology();
                    }
                    ControlResponse::Tab(result)
                }
                Err(err) => ControlResponse::Error {
                    message: format!("{err:#}"),
                },
            },
        }
    }

    pub(super) fn handle_tray_open_or_focus(&mut self) {
        if self.send(&ServerMessage::FocusWindow) {
            return;
        }
        if let Err(err) = self.workspace.ensure_default_tab(&self.control_tx) {
            tracing::warn!(%err, "tray open failed to create default tab");
        }
        spawn_sibling_frontend(&self.endpoint);
    }

    pub(super) fn handle_tray_focus_session(&mut self, session_id: SessionIdDto) {
        let changed = self.workspace.focus_session(session_id);
        let mut notified = true;
        if changed {
            notified &= self.send_topology();
        }
        notified &= self.send(&ServerMessage::FocusWindow);
        if !notified {
            spawn_sibling_frontend(&self.endpoint);
        }
    }

    pub(super) fn handle_tray_new_tab(&mut self) {
        if let Err(err) = self.workspace.create_tab(None, &self.control_tx) {
            tracing::warn!(%err, "tray new tab");
            return;
        }
        let notified = self.send_topology() && self.send(&ServerMessage::FocusWindow);
        if !notified {
            spawn_sibling_frontend(&self.endpoint);
        }
    }

    pub(super) fn handle_update_event(&mut self, event: UpdateWorkerEvent) -> bool {
        match event {
            UpdateWorkerEvent::CheckCompleted {
                interactive,
                open_confirm,
                requested_channel,
                config_pinned_channel,
                result,
            } => {
                let outcome = self.updater.handle_check_completed(
                    interactive,
                    open_confirm,
                    requested_channel,
                    config_pinned_channel,
                    result,
                    self.workspace.active_session_count(),
                    self.workspace.restore_session_enabled(),
                );
                self.send_update_status();
                if let Some((is_error, msg)) = outcome.notice {
                    if self.has_writable_client() {
                        self.send_update_notice(is_error, msg);
                    } else {
                        #[cfg(windows)]
                        if let Some(tray) = self.tray_handle.as_ref() {
                            tray.show_notification(crate::workspace::TrayNotification {
                                session_id: SessionIdDto(0),
                                title: "Harbor Update".to_owned(),
                                body: msg,
                            });
                        }
                    }
                }
                if let Some(dto) = outcome.confirmation {
                    let sent = self.send(&ServerMessage::UpdateConfirmationRequested(dto));
                    if sent {
                        let _ = self.send(&ServerMessage::FocusWindow);
                    } else if outcome.spawn_frontend {
                        spawn_sibling_frontend(&self.endpoint);
                    }
                }
                false
            }
            UpdateWorkerEvent::DownloadFinished { result } => {
                match self.updater.handle_download_finished(result) {
                    Ok(()) => {
                        self.begin_shutdown();
                        true
                    }
                    Err(err) => {
                        self.send_update_notice(true, format!("Update failed: {err}"));
                        self.send_update_status();
                        false
                    }
                }
            }
        }
    }
}
