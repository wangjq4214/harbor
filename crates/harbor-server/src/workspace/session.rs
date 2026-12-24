//! Server session lifecycle, projection capture, image sync, and PTY draining.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::mpsc;
use std::time::Instant;

use anyhow::{Result, anyhow};
use harbor_config::{Osc52WritePolicy, ProfileId};
use harbor_ipc::protocol::{
    GroupIdDto, HostEffectDto, PaneIdDto, RgbaImagePayload, ServerMessage, SessionIdDto,
    SessionSnapshotDto, SplitAxisDto, TerminalProjectionDto,
};
use harbor_pty::{ExecutablePolicy, LocalDirectory, PtyEndpoints, ShellCommand};
use harbor_terminal::{
    ProgramStatusKind, ProgressState, Terminal, TerminalAppearance, TerminalOutputEvent,
    TerminalSize, TerminalUpdate, UpdateDamage,
};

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
        self.terminal.retire_session();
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
        let mut command = command.clone();
        command.inject_osc7577_token = self.should_inject_osc7577_token(command.program.as_deref());
        command.pane_id = pane_id.map(|id| id.0);
        let endpoints = PtyEndpoints::spawn_shell(
            harbor_pty::TerminalSize {
                rows: size.rows,
                cols: size.cols,
            },
            &command,
        )?;
        let shell_name = endpoints.shell_name().to_owned();
        let exit_tx = wake_tx.clone();
        endpoints.observe_exit(move || {
            let _ = exit_tx.send(ServerControl::PtyExited(session_id));
        })?;

        let mut terminal = Terminal::new_headless_with_history(
            size.rows,
            size.cols,
            TerminalAppearance::from_palette(self.settings.colors),
            self.settings.history,
        );
        terminal.set_backdrop_available(self.backdrop_available);
        terminal.set_clipboard_delivery(self.clipboard_delivery());

        let output_tx = wake_tx.clone();
        let terminal = terminal.start_session_from_endpoints(endpoints, move || {
            output_tx.send(ServerControl::PtyOutput(session_id)).is_ok()
        })?;

        self.sessions.insert(
            session_id,
            ServerSession {
                id: session_id,
                profile_id,
                is_resumed_session: false,
                terminal,
                title: shell_name.clone(),
                shell_fallback: shell_name,
                working_directory: None,
                command_status: None,
                progress: ProgressState::Hidden,
                program_status: None,
                needs_attention: false,
                unread: false,
                size,
                next_update_id: 1,
                pending_updates: BTreeMap::new(),
                synced_images: HashMap::new(),
            },
        );
        Ok(session_id)
    }

    fn resolve_target_group(
        &self,
        source_session: Option<SessionIdDto>,
        target_group: Option<GroupIdDto>,
    ) -> Option<GroupIdDto> {
        target_group
            .or_else(|| {
                source_session.and_then(|sid| {
                    self.tabs
                        .iter()
                        .find(|t| t.panes.iter().any(|p| p.session_id == sid))
                        .and_then(|t| t.group_id)
                })
            })
            .or_else(|| {
                self.active_tab
                    .and_then(|tid| self.tabs.iter().find(|t| t.id == tid))
                    .and_then(|t| t.group_id)
            })
    }

    #[cfg(test)]
    pub(super) fn resolve_profile_launch(
        &self,
        profile_id: &str,
        source_session: Option<SessionIdDto>,
        target_group: Option<GroupIdDto>,
        explicit_directory: Option<&Path>,
    ) -> Result<(ShellCommand, Option<LocalDirectory>)> {
        let effective_group = self.resolve_target_group(source_session, target_group);
        self.resolve_profile_launch_in_group(
            profile_id,
            source_session,
            effective_group,
            explicit_directory,
        )
    }

    pub(super) fn resolve_profile_launch_in_group(
        &self,
        profile_id: &str,
        source_session: Option<SessionIdDto>,
        effective_group: Option<GroupIdDto>,
        explicit_directory: Option<&Path>,
    ) -> Result<(ShellCommand, Option<LocalDirectory>)> {
        let profile = self
            .settings
            .profiles
            .get(profile_id)
            .ok_or_else(|| anyhow!("unknown profile '{profile_id}'"))?;
        if let Some(gid) = effective_group
            && !self.groups.iter().any(|g| g.id == gid)
        {
            return Err(anyhow!("tab group {} does not exist", gid.0));
        }
        if let Some(recipe) = &profile.project {
            anyhow::ensure!(
                explicit_directory.is_none(),
                "project presets use their reviewed project directory"
            );
            return Ok((super::project_launch::resolve(profile, recipe)?, None));
        }
        let mut command = ShellCommand {
            executable_policy: ExecutablePolicy::Strict,
            program: profile.launch.program.clone(),
            args: profile.launch.args.clone(),
            environment: profile.launch.environment.clone(),
            directory: None,
            inject_osc7577_token: false,
            pane_id: None,
        };
        let mut pinned = None;
        let directory =
            if let Some(dir) = explicit_directory.or(profile.launch.directory.as_deref()) {
                anyhow::ensure!(dir.is_absolute(), "launch directory must be absolute");
                anyhow::ensure!(
                    !dir.as_os_str().to_string_lossy().contains('\0'),
                    "launch directory contains NUL"
                );
                anyhow::ensure!(
                    dir.is_dir(),
                    "selected launch directory is unavailable or not a directory"
                );
                dir.to_path_buf()
            } else if let Some(raw_group_dir) = effective_group
                .and_then(|gid| self.groups.iter().find(|g| g.id == gid))
                .and_then(|g| g.default_directory.as_deref())
            {
                self.resolve_group_directory(raw_group_dir)?
            } else if let Some(meta) = source_session
                .or_else(|| self.active_session_id())
                .and_then(|sid| self.sessions.get(&sid))
                .and_then(|s| s.working_directory.as_ref())
                && let Some(local) = harbor_pty::local_directory(meta.host(), meta.path())
            {
                let path = local.path().to_path_buf();
                pinned = Some(local);
                path
            } else {
                harbor_config::default_launch_directory()?
            };
        command.directory = Some(directory);
        Ok((command, pinned))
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
        if in_new_tab || self.tabs.is_empty() {
            let _ = self.create_tab_in_group_with_profile(
                effective_group,
                Some(&command),
                profile_key,
                wake_tx,
            )?;
        } else if let Some(active_id) = self.active_tab {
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
            self.mark_workspace_state_dirty(Instant::now());
        }
        Ok(())
    }

    pub(super) fn resolve_split_command(
        &self,
        source_session_id: SessionIdDto,
    ) -> Result<(ShellCommand, Option<LocalDirectory>, Option<ProfileId>)> {
        let session = self.sessions.get(&source_session_id);
        let source_profile_id = session.and_then(|s| s.profile_id.as_ref());
        let source_profile =
            source_profile_id.and_then(|id| self.settings.profiles.get(id.as_str()));
        let is_resumed = session.is_some_and(|s| s.is_resumed_session);
        let provenance = session.and_then(|s| s.terminal.launch_provenance());
        let meta = session.and_then(|s| s.working_directory.as_ref());
        let (mut cmd, split_profile_id) = super::shell_inherit::base_split_command(
            source_profile_id,
            source_profile,
            is_resumed,
            self.default_shell_command(),
        );
        cmd.inject_osc7577_token = self.should_inject_osc7577_token(cmd.program.as_deref());

        if super::shell_inherit::is_wsl_program(cmd.program.as_deref()) {
            if let Some(meta) = meta
                && super::shell_inherit::apply_wsl_working_directory(&mut cmd.args, meta)
            {
                return Ok((cmd, None, split_profile_id));
            }
            if let Some(local) = self.validated_session_local_directory(source_session_id) {
                super::shell_inherit::strip_wsl_cd_args(&mut cmd.args);
                cmd.directory = Some(local.path().to_path_buf());
                return Ok((cmd, Some(local), split_profile_id));
            }
        } else if let Some(local) = self.validated_session_local_directory_for_program(
            source_session_id,
            cmd.program.as_deref(),
        ) {
            cmd.directory = Some(local.path().to_path_buf());
            return Ok((cmd, Some(local), split_profile_id));
        }

        // Owning group.default_directory takes precedence over source initial_directory
        // (and fails visibly when explicitly configured but invalid per ADR 0123 / 0128).
        let group_id = self.session_group_id(source_session_id);
        if let Some(gid) = group_id {
            let group = self
                .groups
                .iter()
                .find(|g| g.id == gid)
                .ok_or_else(|| anyhow!("tab group {} does not exist", gid.0))?;
            if let Some(raw) = group.default_directory.as_deref() {
                let directory = self.resolve_group_directory(raw)?;
                cmd.directory = Some(directory);
                return Ok((cmd, None, split_profile_id));
            }
        }

        if let Some(prov) = provenance
            && let Some(local) = harbor_pty::inspect_local_directory(prov.initial_directory.clone())
        {
            cmd.directory = Some(local.path().to_path_buf());
            return Ok((cmd, Some(local), split_profile_id));
        }

        let fallback = self.default_shell_command();
        cmd.directory = fallback.directory;
        Ok((cmd, None, split_profile_id))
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
        let is_scratchpad = self.scratchpad_session == Some(session_id);
        let is_active_tab = !is_scratchpad
            && self
                .active_tab
                .and_then(|active| self.tabs.iter().find(|t| t.id == active))
                .is_some_and(|tab| tab.panes.iter().any(|p| p.session_id == session_id));
        let is_focused_pane = !is_scratchpad && self.active_session_id() == Some(session_id);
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
        let mut prev_local_cwd = session
            .working_directory
            .as_ref()
            .and_then(|meta| harbor_pty::local_directory(meta.host(), meta.path()))
            .map(|local| local.logical_path().to_path_buf());
        for event in session.terminal.drain_output_events() {
            match event {
                TerminalOutputEvent::TitleChanged(title) => {
                    let normalized = normalize_shell_title(title, &session.shell_fallback);
                    if session.title != normalized {
                        session.title = normalized;
                        topology_changed = true;
                        if is_focused_pane {
                            host_effects
                                .push(HostEffectDto::SetWindowTitle(session.window_title()));
                        }
                    }
                }
                TerminalOutputEvent::TitleReset => {
                    if session.title != session.shell_fallback {
                        session.title.clone_from(&session.shell_fallback);
                        topology_changed = true;
                        if is_focused_pane {
                            host_effects
                                .push(HostEffectDto::SetWindowTitle(session.window_title()));
                        }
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
                }
                TerminalOutputEvent::ProgramResume(resume_event) => match resume_event {
                    harbor_terminal::Osc7577Event::Report {
                        pid,
                        time,
                        argv,
                        cwd,
                    } => {
                        if let Some(snapshot) = session.terminal.inspect_job_process(pid) {
                            let os_cwd = snapshot
                                .cwd
                                .and_then(|path| path.to_str().map(str::to_owned));
                            self.resume_store.record_report(
                                session_id.0,
                                pid,
                                snapshot.parent_pid,
                                snapshot.start_time_100ns,
                                time,
                                argv,
                                cwd,
                                os_cwd,
                            );
                        } else {
                            tracing::debug!(
                                session_id = session_id.0,
                                pid,
                                "ignoring OSC 7577 report for PID outside session job"
                            );
                        }
                    }
                    harbor_terminal::Osc7577Event::Clear { pid, .. }
                    | harbor_terminal::Osc7577Event::Rejected { pid, .. } => {
                        self.resume_store.remove_pid(session_id.0, pid);
                    }
                },
                TerminalOutputEvent::ShellIntegration(_)
                | TerminalOutputEvent::ShellIntegrationReset
                | TerminalOutputEvent::Project(_) => {}
            }
        }

        let next_command_status = session.terminal.latest_command_status();
        if session.command_status != next_command_status {
            session.command_status = next_command_status;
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

        let terminal_update = if client_attached {
            let update = session.terminal.read_update(now);
            let has_damage = match &update.damage {
                UpdateDamage::FullUpload => true,
                UpdateDamage::Ranges(ranges) => !ranges.is_empty(),
            };
            (parsed_any || has_damage || update.frame_demand.redraw_now)
                .then(|| session.capture_update_msg(update, now))
        } else {
            None
        };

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
