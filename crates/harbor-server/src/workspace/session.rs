//! Server session lifecycle, projection capture, image sync, and PTY draining.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Instant;

use anyhow::Result;
use harbor_config::{Osc52WritePolicy, ProfileId};
use harbor_ipc::protocol::{
    GroupIdDto, HostEffectDto, PaneIdDto, RgbaImagePayload, ServerMessage, SessionIdDto,
    SessionSnapshotDto, SplitAxisDto, TerminalProjectionDto,
};
use harbor_pty::{PtyEndpoints, ShellCommand};
use harbor_terminal::events::{
    CommandStatus, ProgramStatusKind, ProgressState, TerminalOutputEvent,
};
use harbor_terminal::{Terminal, TerminalAppearance, TerminalSize, TerminalUpdate, UpdateDamage};

use super::{
    DEFAULT_COLS, DEFAULT_ROWS, DrainOutcome, MAX_PENDING_UPDATES, ServerSession, ServerWorkspace,
    TrayNotification,
};
use crate::runtime::ServerControl;

impl ServerSession {
    pub(super) fn committed_size(&self) -> TerminalSize {
        TerminalSize {
            rows: self.terminal.screen().rows(),
            cols: self.terminal.screen().cols(),
        }
    }

    pub(super) fn retire(&mut self) {
        self.pending_updates.clear();
        self.synced_images.clear();
        self.pending_resize_retry = None;
        self.resize_retry_attempts = 0;
        self.terminal.retire_session();
    }

    pub(super) fn schedule_resize_retry(&mut self, target: TerminalSize, now: Instant) -> bool {
        if self.terminal.is_session_closed() || self.terminal.shell_process_exited() {
            self.pending_resize_retry = None;
            self.resize_retry_attempts = 0;
            return false;
        }
        if target == self.committed_size() {
            self.pending_resize_retry = None;
            self.resize_retry_attempts = 0;
            return false;
        }
        let attempt = self.resize_retry_attempts as usize;
        let Some(&backoff) = super::RESIZE_RETRY_BACKOFFS.get(attempt) else {
            self.pending_resize_retry = None;
            return false;
        };
        self.resize_retry_attempts += 1;
        self.pending_resize_retry = Some((target, now + backoff));
        true
    }

    pub(super) fn collect_image_sync_messages(&mut self) -> Vec<ServerMessage> {
        let current = self.terminal.image_revisions();
        let current_ids: std::collections::HashSet<u32> =
            current.iter().map(|&(id, _)| id).collect();
        let mut evicted_ids: Vec<u32> = self
            .synced_images
            .keys()
            .copied()
            .filter(|id| !current_ids.contains(id))
            .collect();
        evicted_ids.sort_unstable();
        for &id in &evicted_ids {
            self.synced_images.remove(&id);
        }

        let mut msgs = Vec::new();
        if !evicted_ids.is_empty() {
            msgs.push(ServerMessage::TerminalImageEvict {
                session_id: self.id,
                image_ids: evicted_ids,
            });
        }

        for (image_id, rev) in current {
            if self.synced_images.get(&image_id) == Some(&rev) {
                continue;
            }
            if let Some(decoded) = self.terminal.image_data(image_id) {
                self.synced_images.insert(image_id, rev);
                msgs.push(ServerMessage::TerminalImageData {
                    session_id: self.id,
                    image_id,
                    image_revision: rev,
                    image: RgbaImagePayload {
                        width: decoded.width,
                        height: decoded.height,
                        rgba: decoded.rgba.clone(),
                    },
                });
            }
        }
        msgs
    }

    fn record_update(&mut self, update: TerminalUpdate) -> u64 {
        let id = self.next_update_id;
        self.next_update_id = self.next_update_id.wrapping_add(1).max(1);
        self.pending_updates.insert(id, update);
        while self.pending_updates.len() > MAX_PENDING_UPDATES {
            if let Some(oldest) = self.pending_updates.keys().next().copied() {
                self.pending_updates.remove(&oldest);
            } else {
                break;
            }
        }
        id
    }

    pub(super) fn capture_update_msg(
        &mut self,
        update: TerminalUpdate,
        now: Instant,
    ) -> ServerMessage {
        let blink = self.terminal.blink_visible_at(now);
        let dto = TerminalProjectionDto::from_projection(update.projection(), blink, now);
        let update_id = self.record_update(update);
        ServerMessage::TerminalUpdate {
            session_id: self.id,
            update_id,
            projection: dto,
        }
    }

    pub(super) fn capture_terminal_update(
        &mut self,
        now: Instant,
        invalidate: bool,
    ) -> ServerMessage {
        if invalidate {
            self.terminal.invalidate_update();
        }
        let update = self.terminal.read_update(now);
        self.capture_update_msg(update, now)
    }

    pub(super) fn capture_update_if_dirty(
        &mut self,
        force_redraw: bool,
        now: Instant,
    ) -> Option<ServerMessage> {
        let update = self.terminal.read_update(now);
        let has_damage = match &update.damage {
            UpdateDamage::FullUpload => true,
            UpdateDamage::Ranges(r) => !r.is_empty(),
        };
        (force_redraw || has_damage || update.frame_demand.redraw_now)
            .then(|| self.capture_update_msg(update, now))
    }

    pub(super) fn write_paste(&mut self, text: &str) -> Result<()> {
        let modes = self.terminal.snapshot().input_modes;
        let bytes = modes.paste(text.as_bytes());
        self.terminal.write_pty(&bytes)?;
        Ok(())
    }

    pub(super) fn local_cwd_path(&self) -> Option<PathBuf> {
        self.working_directory
            .as_ref()
            .and_then(|meta| harbor_pty::local_directory(meta.host(), meta.path()))
            .map(|local| local.logical_path().to_path_buf())
    }

    pub(super) fn effective_command_status(&self) -> Option<CommandStatus> {
        self.terminal
            .latest_command_status()
            .or(self.command_status)
    }

    pub(super) fn effective_command_duration_ms(&self) -> Option<u64> {
        if self.terminal.latest_command_status().is_some() {
            self.terminal.latest_command_duration_ms()
        } else {
            self.command_duration_ms
        }
    }

    fn capture_snapshot_dto(&mut self, now: Instant) -> SessionSnapshotDto {
        self.terminal.invalidate_update();
        let update = self.terminal.read_update(now);
        let blink = self.terminal.blink_visible_at(now);
        let dto = TerminalProjectionDto::from_projection(update.projection(), blink, now);
        let update_id = self.record_update(update);
        SessionSnapshotDto {
            session_id: self.id,
            update_id,
            projection: dto,
        }
    }
}

impl ServerWorkspace {
    pub(super) fn spawn_session_with_profile(
        &mut self,
        size: TerminalSize,
        command: &ShellCommand,
        profile_id: Option<ProfileId>,
        pane_id: Option<PaneIdDto>,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<SessionIdDto> {
        let session_id = self.alloc_session_id();
        let size = size.normalized();
        let launch_command = command.clone();
        let mut command = command.clone();
        command.inject_osc7577_token = self.should_inject_osc7577_token(command.program.as_deref());
        command.pane_id = pane_id.map(|id| id.0);
        let integration_enabled = match profile_id
            .as_ref()
            .and_then(|id| self.settings.profiles.get(id.as_str()))
        {
            Some(profile) if profile.project.is_some() => false,
            Some(profile) => profile
                .integration
                .unwrap_or(self.settings.shell.integration),
            None => self.settings.shell.integration,
        };
        command.shell_integration_dir = self.resolve_shell_integration_dir(integration_enabled);
        let endpoints = PtyEndpoints::spawn_shell(size, &command)?;
        let shell_name = endpoints.shell_name().to_owned();
        let exit_tx = wake_tx.clone();
        endpoints.observe_exit(move || {
            let _ = exit_tx.send(ServerControl::PtyExited(session_id));
        })?;

        let terminal = Terminal::builder(TerminalSize {
            rows: size.rows,
            cols: size.cols,
        })
        .appearance(TerminalAppearance::from_palette(self.settings.colors))
        .history(self.settings.history)
        .cursor_shape(self.settings.cursor.shape)
        .cursor_blink(self.settings.cursor.blink)
        .backdrop_available(self.backdrop_available)
        .clipboard_delivery(self.clipboard_delivery())
        .build();

        let output_tx = wake_tx.clone();
        let mut terminal = terminal.start_session_from_endpoints(endpoints, move || {
            output_tx.send(ServerControl::PtyOutput(session_id)).is_ok()
        })?;
        terminal.use_host_resize_scheduling();

        self.sessions.insert(
            session_id,
            ServerSession {
                id: session_id,
                profile_id,
                is_resumed_session: false,
                launch_command,
                exit_state: None,
                terminal,
                title: shell_name.clone(),
                shell_fallback: shell_name,
                working_directory: None,
                command_status: None,
                command_duration_ms: None,
                progress: ProgressState::Hidden,
                program_status: None,
                pending_command_status: None,
                pending_program_status: None,
                needs_attention: false,
                unread: false,
                size,
                next_update_id: 1,
                pending_updates: BTreeMap::new(),
                synced_images: HashMap::new(),
                project_recognition: Default::default(),
                pending_resize_retry: None,
                resize_retry_attempts: 0,
            },
        );
        Ok(session_id)
    }

    pub fn launch_profile(
        &mut self,
        profile_id: &str,
        in_new_tab: bool,
        source_session: Option<SessionIdDto>,
        target_group: Option<GroupIdDto>,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<()> {
        let effective_group = self.resolve_target_group(source_session, target_group);
        let (command, _pinned) = self.resolve_profile_launch_in_group(
            profile_id,
            source_session,
            effective_group,
            None,
        )?;
        let profile_key = ProfileId::new(profile_id);
        if in_new_tab || self.topology.is_empty() {
            let _ = self.create_tab_in_group_with_profile_ids(
                effective_group,
                Some(&command),
                profile_key,
                wake_tx,
            )?;
        } else if let Some(active_id) = self.topology.active_tab {
            let size = self.active_tab_session_size().unwrap_or(TerminalSize {
                rows: DEFAULT_ROWS,
                cols: DEFAULT_COLS,
            });
            self.split_active_pane_with_profile(
                active_id,
                SplitAxisDto::Vertical,
                &command,
                profile_key,
                size,
                wake_tx,
            )?;
        }
        Ok(())
    }

    pub fn build_workspace_snapshot(&mut self, now: Instant) -> ServerMessage {
        let topology = self.topology();
        let config = self.config_dto();
        let sessions = self
            .sessions
            .values_mut()
            .map(|session| session.capture_snapshot_dto(now))
            .collect();
        ServerMessage::WorkspaceSnapshot {
            topology,
            sessions,
            config,
        }
    }

    pub fn request_full_sync(
        &mut self,
        session_id: SessionIdDto,
        now: Instant,
    ) -> Option<ServerMessage> {
        let session = self.sessions.get_mut(&session_id)?;
        Some(session.capture_terminal_update(now, true))
    }

    pub fn reset_client_image_sync(&mut self) {
        for session in self.sessions.values_mut() {
            session.synced_images.clear();
        }
    }

    pub fn collect_all_image_sync_messages(&mut self) -> Vec<ServerMessage> {
        let mut msgs = Vec::new();
        for session in self.sessions.values_mut() {
            msgs.extend(session.collect_image_sync_messages());
        }
        msgs
    }

    pub fn collect_session_image_sync_messages(
        &mut self,
        session_id: SessionIdDto,
    ) -> Vec<ServerMessage> {
        let Some(session) = self.sessions.get_mut(&session_id) else {
            return Vec::new();
        };
        session.collect_image_sync_messages()
    }

    pub fn handle_request_image_data(
        &mut self,
        session_id: SessionIdDto,
        image_id: u32,
        _requested_revision: u64,
    ) -> Option<ServerMessage> {
        let session = self.sessions.get_mut(&session_id)?;
        if session.terminal.is_session_closed() {
            return None;
        }
        let rev = session
            .terminal
            .image_revisions()
            .into_iter()
            .find_map(|(id, rev)| (id == image_id).then_some(rev))?;
        let decoded = session.terminal.image_data(image_id)?;
        session.synced_images.insert(image_id, rev);
        Some(ServerMessage::TerminalImageData {
            session_id,
            image_id,
            image_revision: rev,
            image: RgbaImagePayload {
                width: decoded.width,
                height: decoded.height,
                rgba: decoded.rgba.clone(),
            },
        })
    }

    pub fn drain_session_output(
        &mut self,
        session_id: SessionIdDto,
        client_attached: bool,
        client_window_focused: bool,
        now: Instant,
    ) -> DrainOutcome {
        let is_scratchpad = self.topology.scratchpad_session == Some(session_id);
        let is_active_tab = !is_scratchpad
            && self
                .topology
                .active_tab
                .and_then(|active| self.topology.tabs.iter().find(|t| t.id == active))
                .is_some_and(|tab| tab.panes.iter().any(|p| p.session_id == session_id));
        let is_focused_pane =
            !is_scratchpad && self.topology.active_session_id() == Some(session_id);
        let tab_actively_viewed = client_attached && client_window_focused && is_active_tab;
        let pane_actively_viewed = client_attached && client_window_focused && is_focused_pane;
        let osc52_policy = self.settings.clipboard.osc52_write;

        let Some(session) = self.sessions.get_mut(&session_id) else {
            return DrainOutcome {
                terminal_update: None,
                image_messages: Vec::new(),
                host_effects: Vec::new(),
                tray_notifications: Vec::new(),
                topology_changed: false,
                more_pending: false,
            };
        };

        let mut parsed_any = false;
        let mut more_pending = false;
        for step in 0..8 {
            if session.terminal.drain_pty() {
                parsed_any = true;
                if step == 7 {
                    more_pending = true;
                }
            } else {
                break;
            }
        }
        session.size = session.committed_size();

        let mut topology_changed = false;
        let mut local_cwd_changed = false;
        let mut host_effects = Vec::new();
        let mut tray_notifications = Vec::new();
        let mut prev_local_cwd = session.local_cwd_path();
        for event in session.terminal.drain_output_events() {
            match event {
                TerminalOutputEvent::TitleChanged(title) => {
                    let normalized = normalize_shell_title(title, &session.shell_fallback);
                    if session.title != normalized {
                        session.title = normalized;
                        topology_changed = true;
                    }
                }
                TerminalOutputEvent::TitleReset => {
                    if session.title != session.shell_fallback {
                        session.title.clone_from(&session.shell_fallback);
                        topology_changed = true;
                    }
                }
                TerminalOutputEvent::WorkingDirectoryChanged(meta) => {
                    let next = Some(meta);
                    if session.working_directory != next {
                        let next_local_cwd = next
                            .as_ref()
                            .and_then(|m| harbor_pty::local_directory(m.host(), m.path()))
                            .map(|local| local.logical_path().to_path_buf());
                        if next_local_cwd != prev_local_cwd {
                            prev_local_cwd = next_local_cwd;
                            local_cwd_changed = true;
                        }
                        session.working_directory = next;
                    }
                }
                TerminalOutputEvent::WorkingDirectoryReset => {
                    if session.working_directory.take().is_some() && prev_local_cwd.take().is_some()
                    {
                        local_cwd_changed = true;
                    }
                }
                TerminalOutputEvent::ClipboardWrite(write) => {
                    if osc52_policy == Osc52WritePolicy::Allow {
                        host_effects.push(HostEffectDto::SetClipboard(write.into_text()));
                    }
                }
                TerminalOutputEvent::ProgressChanged(state) => {
                    if session.progress != state {
                        session.progress = state;
                        topology_changed = true;
                    }
                    if !pane_actively_viewed
                        && matches!(state, ProgressState::Error(_) | ProgressState::Paused(_))
                        && !session.needs_attention
                    {
                        session.needs_attention = true;
                        topology_changed = true;
                    }
                }
                TerminalOutputEvent::Notification(notif) => {
                    mark_attention_if_background(
                        session,
                        pane_actively_viewed,
                        &mut topology_changed,
                    );
                    if self.notification_limiter.allow(session_id, now) {
                        route_notification(
                            session_id,
                            pane_actively_viewed,
                            notif.title,
                            &session.title,
                            notif.body,
                            &mut host_effects,
                            &mut tray_notifications,
                        );
                    }
                }
                TerminalOutputEvent::ProgramStatusChanged(status) => {
                    let next = match status.kind {
                        ProgramStatusKind::Idle => None,
                        other => Some(other),
                    };
                    if session.program_status != next {
                        session.program_status = next;
                        topology_changed = true;
                    }
                    let next_pending = match status.kind {
                        ProgramStatusKind::WaitingInput | ProgramStatusKind::Error
                            if !tab_actively_viewed =>
                        {
                            Some(status.kind)
                        }
                        _ => None,
                    };
                    if session.pending_program_status != next_pending {
                        session.pending_program_status = next_pending;
                        topology_changed = true;
                    }
                    if matches!(
                        status.kind,
                        ProgramStatusKind::WaitingInput | ProgramStatusKind::Error
                    ) {
                        mark_attention_if_background(
                            session,
                            pane_actively_viewed,
                            &mut topology_changed,
                        );
                    }
                    if let Some(message) = status.message
                        && self.notification_limiter.allow(session_id, now)
                    {
                        route_notification(
                            session_id,
                            pane_actively_viewed,
                            Some(session.title.clone()),
                            &session.title,
                            message,
                            &mut host_effects,
                            &mut tray_notifications,
                        );
                    }
                }
                TerminalOutputEvent::ProgramStatusReset => {
                    if session.program_status.take().is_some() {
                        topology_changed = true;
                    }
                    if session.pending_program_status.take().is_some() {
                        topology_changed = true;
                    }
                }
                TerminalOutputEvent::ProgramResume(resume_event) => match resume_event {
                    harbor_terminal::events::Osc7577Event::Report {
                        pid,
                        time,
                        argv,
                        cwd,
                    } => {
                        if let Some(snapshot) = session.terminal.inspect_job_process(pid) {
                            let os_cwd = snapshot
                                .cwd
                                .and_then(|path| path.to_str().map(str::to_owned));
                            self.resume
                                .record_report(crate::resume_state::ResumeReport {
                                    session_id: session_id.0,
                                    pid,
                                    parent_pid: snapshot.parent_pid,
                                    process_start_time_100ns: snapshot.start_time_100ns,
                                    report_time: time,
                                    argv,
                                    report_cwd: cwd,
                                    os_cwd,
                                });
                        } else {
                            tracing::debug!(
                                session_id = session_id.0,
                                pid,
                                "ignoring OSC 7577 report for PID outside session job"
                            );
                        }
                    }
                    harbor_terminal::events::Osc7577Event::Clear { pid, .. }
                    | harbor_terminal::events::Osc7577Event::Rejected { pid, .. } => {
                        self.resume.remove_pid(session_id, pid);
                    }
                },
                TerminalOutputEvent::ShellIntegration(marker) => {
                    if !session.terminal.is_alt_screen() {
                        match marker {
                            harbor_terminal::events::ShellIntegrationMarker::CommandFinished(
                                code,
                            ) => {
                                let next_pending =
                                    (!tab_actively_viewed).then_some(CommandStatus::Finished(code));
                                if session.pending_command_status != next_pending {
                                    session.pending_command_status = next_pending;
                                    topology_changed = true;
                                }
                            }
                            harbor_terminal::events::ShellIntegrationMarker::CommandExecuted => {
                                if session.pending_command_status.take().is_some() {
                                    topology_changed = true;
                                }
                            }
                            harbor_terminal::events::ShellIntegrationMarker::PromptStart
                            | harbor_terminal::events::ShellIntegrationMarker::PromptEnd => {}
                        }
                    }
                }
                TerminalOutputEvent::ShellIntegrationReset => {
                    session.project_recognition = Default::default();
                    if session.pending_command_status.take().is_some() {
                        topology_changed = true;
                    }
                }
                TerminalOutputEvent::Osc777Extension(payload) => {
                    if payload.starts_with(b"harbor;") {
                        session
                            .project_recognition
                            .apply(crate::project_recognition::ProjectEvent::parse(&payload));
                    }
                }
            }
        }

        let next_command_status = session.terminal.latest_command_status();
        let next_command_duration_ms = session.terminal.latest_command_duration_ms();
        if session.command_status != next_command_status
            || session.command_duration_ms != next_command_duration_ms
        {
            session.command_status = next_command_status;
            session.command_duration_ms = next_command_duration_ms;
            topology_changed = true;
        }

        if parsed_any && !is_active_tab && !session.unread {
            session.unread = true;
            topology_changed = true;
        }

        let image_messages = if client_attached {
            session.collect_image_sync_messages()
        } else {
            Vec::new()
        };

        let terminal_update = client_attached
            .then(|| session.capture_update_if_dirty(parsed_any, now))
            .flatten();

        if local_cwd_changed && !is_scratchpad {
            self.mark_workspace_state_dirty(now);
        }

        DrainOutcome {
            terminal_update,
            image_messages,
            host_effects,
            tray_notifications,
            topology_changed,
            more_pending,
        }
    }

    pub fn is_session_closed(&self, session_id: SessionIdDto) -> bool {
        self.sessions
            .get(&session_id)
            .is_some_and(|s| s.terminal.is_session_closed() || s.terminal.shell_process_exited())
    }

    pub fn is_session_exited(&self, session_id: SessionIdDto) -> bool {
        self.sessions
            .get(&session_id)
            .is_some_and(ServerSession::is_exited)
    }

    pub(super) fn effective_exit_behavior(
        &self,
        session: &ServerSession,
    ) -> harbor_config::ExitBehavior {
        session
            .profile_id
            .as_ref()
            .and_then(|id| self.settings.profiles.get(id.as_str()))
            .and_then(|profile| profile.exit_behavior)
            .unwrap_or(self.settings.shell.exit_behavior)
    }

    /// Evaluates a closed session against its effective `ExitBehavior` policy.
    ///
    /// Already-held sessions and scratchpad sessions follow dedicated rules:
    /// held sessions are idempotent no-ops, and scratchpad always closes in v1.
    pub fn handle_session_exit(
        &mut self,
        session_id: SessionIdDto,
    ) -> super::SessionExitDisposition {
        use harbor_config::ExitBehavior;
        if self.topology.scratchpad_session == Some(session_id) {
            let (removed, last_closed) = self.remove_session_pane(session_id);
            return if removed {
                super::SessionExitDisposition::Removed { last_closed }
            } else {
                super::SessionExitDisposition::AlreadyHandled
            };
        }
        let Some((exit_behavior, already_exited, exit_code)) =
            self.sessions.get(&session_id).map(|session| {
                (
                    self.effective_exit_behavior(session),
                    session.is_exited(),
                    session.terminal.shell_exit_code(),
                )
            })
        else {
            return super::SessionExitDisposition::AlreadyHandled;
        };
        if already_exited {
            return super::SessionExitDisposition::AlreadyHandled;
        }
        let should_hold = match exit_behavior {
            ExitBehavior::Close => false,
            ExitBehavior::Hold => true,
            ExitBehavior::HoldOnError => exit_code != Some(0),
        };
        if should_hold {
            if let Some(session) = self.sessions.get_mut(&session_id) {
                session.mark_exited(exit_code);
            }
            super::SessionExitDisposition::Held
        } else {
            let (removed, last_closed) = self.remove_session_pane(session_id);
            if removed {
                super::SessionExitDisposition::Removed { last_closed }
            } else {
                super::SessionExitDisposition::AlreadyHandled
            }
        }
    }

    pub fn acknowledge_update(&mut self, session_id: SessionIdDto, update_id: u64) {
        let Some(session) = self.sessions.get_mut(&session_id) else {
            return;
        };
        if let Some(update) = session.pending_updates.remove(&update_id) {
            session.terminal.acknowledge_update(&update);
        }
        session.pending_updates.retain(|&id, _| id > update_id);
    }
}

fn mark_attention_if_background(
    session: &mut ServerSession,
    pane_actively_viewed: bool,
    topology_changed: &mut bool,
) {
    if !pane_actively_viewed && !session.needs_attention {
        session.needs_attention = true;
        *topology_changed = true;
    }
}

fn route_notification(
    session_id: SessionIdDto,
    pane_actively_viewed: bool,
    title: Option<String>,
    fallback_title: &str,
    body: String,
    host_effects: &mut Vec<HostEffectDto>,
    tray_notifications: &mut Vec<TrayNotification>,
) {
    if pane_actively_viewed {
        host_effects.push(HostEffectDto::TerminalNotification { title, body });
    } else {
        tray_notifications.push(TrayNotification {
            session_id,
            title: title.unwrap_or_else(|| fallback_title.to_owned()),
            body,
        });
    }
}

fn normalize_shell_title(title: String, shell_fallback: &str) -> String {
    let basename = title
        .rsplit(['\\', '/'])
        .find(|component| !component.is_empty())
        .unwrap_or(&title);
    let suffix_start = basename.len().saturating_sub(4);
    let shell_name = basename
        .get(..suffix_start)
        .filter(|_| {
            basename
                .get(suffix_start..)
                .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".exe"))
        })
        .unwrap_or(basename);

    if shell_name.eq_ignore_ascii_case(shell_fallback) {
        shell_fallback.to_owned()
    } else {
        title
    }
}
