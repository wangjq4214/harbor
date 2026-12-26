//! Server workspace input, resize, search, configuration, and timer commands.

use std::collections::HashSet;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result, anyhow};
use harbor_config::{SessionProfile, SettingsLoad};
use harbor_ipc::protocol::{
    ConfigUpdateDto, HostEffectDto, PaneGeometryDto, PaneResizeDto, QuickSaveDraftDto,
    ScrollActionDto, ServerMessage, SessionIdDto,
};
use harbor_terminal::TerminalSize;
use harbor_terminal::host::ResizeOutcome;
use harbor_terminal::input::TerminalEvent;
use harbor_terminal::render::{RenderTarget, TextMetrics};

use super::ServerWorkspace;

const READY_RESIZE_WAKE_INTERVAL: Duration = Duration::from_millis(1);

fn effective_session_flavor(session: &super::ServerSession) -> super::path_escape::ShellPathFlavor {
    let live = session.terminal.live_job_process_names();
    let launch_program = session
        .terminal
        .launch_provenance()
        .and_then(|p| p.program.to_str());
    let project = session.project_recognition.snapshot();
    super::path_escape::classify_effective_shell_flavor(
        &live,
        launch_program,
        project.as_ref().map(|r| &r.environment),
        session.working_directory.as_ref(),
    )
}

impl ServerWorkspace {
    fn broadcast_target_sessions(&self, session_id: SessionIdDto) -> Vec<SessionIdDto> {
        if let Some(tab) = self
            .topology
            .tabs
            .iter()
            .find(|t| t.panes.iter().any(|p| p.session_id == session_id))
            && tab.broadcast_input
            && tab.panes.len() > 1
            && tab.maximized_pane.is_none()
        {
            return tab.panes.iter().map(|p| p.session_id).collect();
        }
        vec![session_id]
    }

    pub fn handle_terminal_input(
        &mut self,
        session_id: SessionIdDto,
        event: TerminalEvent,
        now: Instant,
    ) -> Result<(Vec<ServerMessage>, Vec<HostEffectDto>)> {
        let targets = if matches!(event, TerminalEvent::Keyboard(_)) {
            self.broadcast_target_sessions(session_id)
        } else {
            vec![session_id]
        };

        let mut updates = Vec::new();
        let mut effects = Vec::new();
        for target_id in targets {
            let Some(session) = self.sessions.get_mut(&target_id) else {
                continue;
            };
            let outcome = session
                .terminal
                .handle_event_with_outcome(event.clone())
                .context("terminal handle_event")?;
            if let Some(text) = outcome.clipboard_text {
                effects.push(HostEffectDto::SetClipboard(text));
            }
            if let Some(uri) = outcome.hyperlink_activation {
                effects.push(HostEffectDto::OpenHyperlink(uri));
            }
            if let Some(msg) = session.capture_update_if_dirty(outcome.redraw, now) {
                updates.push(msg);
            }
        }
        Ok((updates, effects))
    }

    pub fn handle_paste(&mut self, session_id: SessionIdDto, text: &str) -> Result<()> {
        for target_id in self.broadcast_target_sessions(session_id) {
            let Some(session) = self.sessions.get_mut(&target_id) else {
                continue;
            };
            session.write_paste(text)?;
        }
        Ok(())
    }

    /// Formats dropped local paths for the targeted pane's shell, switches focus to
    /// that pane if needed, and injects strictly into that pane (bypassing broadcast).
    pub fn handle_drop_paths(
        &mut self,
        pane_id: harbor_ipc::protocol::PaneIdDto,
        paths: &[String],
    ) -> Result<bool> {
        let Some(session_id) = self.topology.tabs.iter().find_map(|tab| {
            tab.panes
                .iter()
                .find(|p| p.id == pane_id)
                .map(|p| p.session_id)
        }) else {
            return Ok(false);
        };
        let flavor = {
            let Some(session) = self.sessions.get(&session_id) else {
                return Ok(false);
            };
            effective_session_flavor(session)
        };
        let formatted = super::path_escape::format_paths_for_shell(flavor, paths)
            .map_err(|err| anyhow!("{err}"))?;

        let topology_changed = self.focus_session(session_id);
        if let Some(session) = self.sessions.get_mut(&session_id) {
            session.write_paste(&formatted)?;
        }
        Ok(topology_changed)
    }

    /// Formats a clipboard-image temporary path for each non-SSH target session
    /// (respecting `broadcast_input` across local panes while refusing SSH originators).
    pub fn handle_paste_image_path(&mut self, session_id: SessionIdDto, path: &str) -> Result<()> {
        let origin_flavor = {
            let Some(session) = self.sessions.get(&session_id) else {
                return Ok(());
            };
            effective_session_flavor(session)
        };
        if origin_flavor == super::path_escape::ShellPathFlavor::RemoteSsh {
            return Err(anyhow!(
                "{}",
                super::path_escape::PathEscapeError::RemoteSshUnsupported
            ));
        }

        let paths = [path.to_owned()];
        for target_id in self.broadcast_target_sessions(session_id) {
            let Some(session) = self.sessions.get_mut(&target_id) else {
                continue;
            };
            let flavor = effective_session_flavor(session);
            if flavor == super::path_escape::ShellPathFlavor::RemoteSsh {
                continue;
            }
            let formatted = super::path_escape::format_paths_for_shell(flavor, &paths)
                .map_err(|err| anyhow!("{err}"))?;
            session.write_paste(&formatted)?;
        }
        Ok(())
    }

    pub fn set_pane_geometries(&mut self, geometries: Vec<PaneGeometryDto>) {
        for geom in geometries {
            if let Some(session) = self.sessions.get_mut(&geom.session_id) {
                let target = RenderTarget::new_with_scale(
                    geom.allocation_origin,
                    geom.allocation_size,
                    geom.surface_size,
                    geom.scale_factor,
                );
                let metrics = TextMetrics {
                    cell_width: geom.cell_width,
                    line_height: geom.line_height,
                    ascent: geom.ascent,
                    underline_position: geom.underline_position,
                    underline_thickness: geom.underline_thickness,
                    strikethrough_position: geom.strikethrough_position,
                    strikethrough_thickness: geom.strikethrough_thickness,
                };
                session.terminal.set_input_geometry(target, &metrics);
            }
        }
    }

    pub fn resize_panes(
        &mut self,
        resizes: Vec<PaneResizeDto>,
        _now: Instant,
    ) -> Vec<ServerMessage> {
        for resize in resizes {
            if let Some(session) = self.sessions.get_mut(&resize.session_id) {
                let target = TerminalSize {
                    rows: resize.rows,
                    cols: resize.cols,
                }
                .normalized();
                if let Err(err) = session.terminal.request_resize(target) {
                    tracing::warn!(
                        session_id = resize.session_id.0,
                        rows = target.rows,
                        cols = target.cols,
                        error = %format_args!("{err:#}"),
                        "failed to request terminal resize"
                    );
                }
            }
        }
        Vec::new()
    }

    pub fn copy_selection(
        &mut self,
        session_id: SessionIdDto,
        now: Instant,
    ) -> (Option<ServerMessage>, Vec<HostEffectDto>) {
        let Some(session) = self.sessions.get_mut(&session_id) else {
            return (None, Vec::new());
        };
        let outcome = session.terminal.command_copy_selection();
        let mut effects = Vec::new();
        if let Some(text) = outcome.clipboard_text {
            effects.push(HostEffectDto::SetClipboard(text));
        }
        let msg = outcome
            .redraw
            .then(|| session.capture_terminal_update(now, false));
        (msg, effects)
    }

    pub fn scroll_action(
        &mut self,
        session_id: SessionIdDto,
        action: ScrollActionDto,
        now: Instant,
    ) -> Option<ServerMessage> {
        let session = self.sessions.get_mut(&session_id)?;
        let outcome = match action {
            ScrollActionDto::PageUp => session.terminal.command_page_up(),
            ScrollActionDto::PageDown => session.terminal.command_page_down(),
            ScrollActionDto::Top => session.terminal.command_scroll_to_top(),
            ScrollActionDto::Bottom => session.terminal.command_scroll_to_bottom(),
        };
        outcome
            .redraw
            .then(|| session.capture_terminal_update(now, false))
    }

    pub fn previous_prompt(
        &mut self,
        session_id: SessionIdDto,
        now: Instant,
    ) -> Option<ServerMessage> {
        let session = self.sessions.get_mut(&session_id)?;
        session
            .terminal
            .previous_prompt()
            .then(|| session.capture_terminal_update(now, false))
    }

    pub fn next_prompt(&mut self, session_id: SessionIdDto, now: Instant) -> Option<ServerMessage> {
        let session = self.sessions.get_mut(&session_id)?;
        session
            .terminal
            .next_prompt()
            .then(|| session.capture_terminal_update(now, false))
    }

    pub fn previous_failed_command(
        &mut self,
        session_id: SessionIdDto,
        now: Instant,
    ) -> Option<ServerMessage> {
        let session = self.sessions.get_mut(&session_id)?;
        session
            .terminal
            .previous_failed_command()
            .then(|| session.capture_terminal_update(now, false))
    }

    pub fn next_failed_command(
        &mut self,
        session_id: SessionIdDto,
        now: Instant,
    ) -> Option<ServerMessage> {
        let session = self.sessions.get_mut(&session_id)?;
        session
            .terminal
            .next_failed_command()
            .then(|| session.capture_terminal_update(now, false))
    }

    pub fn clear_scrollback(
        &mut self,
        session_id: SessionIdDto,
        now: Instant,
    ) -> Option<ServerMessage> {
        let session = self.sessions.get_mut(&session_id)?;
        session
            .terminal
            .clear_scrollback()
            .then(|| session.capture_terminal_update(now, true))
    }

    pub fn reset_terminal(
        &mut self,
        session_id: SessionIdDto,
        now: Instant,
    ) -> (Option<ServerMessage>, Vec<ServerMessage>, bool) {
        let Some(session) = self.sessions.get_mut(&session_id) else {
            return (None, Vec::new(), false);
        };
        session.terminal.hard_reset();
        self.search.cancel();

        let topology_changed = session.reset_metadata();

        let image_messages = session.collect_image_sync_messages();
        let update = session.capture_terminal_update(now, true);
        (Some(update), image_messages, topology_changed)
    }

    pub fn copy_command_output(
        &mut self,
        session_id: SessionIdDto,
        now: Instant,
    ) -> (Option<ServerMessage>, Vec<HostEffectDto>) {
        let Some(session) = self.sessions.get_mut(&session_id) else {
            return (None, Vec::new());
        };
        let Some(text) = session.terminal.select_and_extract_command_output() else {
            return (None, Vec::new());
        };
        let update = session.capture_terminal_update(now, false);
        (Some(update), vec![HostEffectDto::SetClipboard(text)])
    }

    pub fn open_output_in_editor(&self, session_id: SessionIdDto) -> Vec<HostEffectDto> {
        let Some(session) = self.sessions.get(&session_id) else {
            return Vec::new();
        };
        match session.terminal.capture_command_output_or_screen() {
            Some(text) => vec![HostEffectDto::OpenInExternalEditor { text }],
            None => vec![HostEffectDto::Notice {
                is_error: false,
                message: "No command output or screen text available to open in editor.".to_owned(),
            }],
        }
    }

    pub fn set_backdrop_available(&mut self, available: bool, now: Instant) -> Vec<ServerMessage> {
        if self.backdrop_available == available {
            return Vec::new();
        }
        self.backdrop_available = available;
        let mut updates = Vec::new();
        for session in self.sessions.values_mut() {
            session.terminal.set_backdrop_available(available);
            updates.push(session.capture_terminal_update(now, false));
        }
        updates
    }

    pub fn apply_settings(
        &mut self,
        loaded: SettingsLoad,
        now: Instant,
    ) -> (ConfigUpdateDto, Vec<ServerMessage>) {
        let prev_restore = self.settings.workspace.restore_session;
        self.settings = loaded.settings;
        let next_restore = self.settings.workspace.restore_session;
        if !prev_restore && next_restore && !self.topology.is_empty() {
            self.mark_workspace_state_dirty(now);
        } else if prev_restore && !next_restore {
            self.persistence.clear_deadline();
        }
        self.config_diagnostics = super::map_config_diagnostics(&loaded.diagnostics);
        let dto = self.config_dto();

        let mut updates = Vec::new();
        let delivery = self.clipboard_delivery();
        for session in self.sessions.values_mut() {
            session.terminal.set_clipboard_delivery(delivery);
            let _ = session
                .terminal
                .apply_configuration(self.settings.colors, self.settings.history);
            session
                .terminal
                .set_default_cursor_style(self.settings.cursor.shape, self.settings.cursor.blink);
            updates.push(session.capture_terminal_update(now, true));
        }

        (dto, updates)
    }

    pub fn reload_config_from_disk(
        &mut self,
        now: Instant,
    ) -> Result<(ConfigUpdateDto, Vec<ServerMessage>)> {
        let loaded = if let Some(path) = &self.config_path {
            harbor_config::load_candidate_from_path(path).map_err(|err| {
                let msg = err
                    .diagnostics
                    .into_iter()
                    .map(|d| d.message)
                    .collect::<Vec<_>>()
                    .join("; ");
                anyhow!("{msg}")
            })?
        } else {
            let (path, loaded) = harbor_config::load_with_path();
            self.config_path = path;
            loaded
        };
        Ok(self.apply_settings(loaded, now))
    }

    pub fn has_ready_resize(&self) -> bool {
        self.sessions
            .values()
            .any(|session| session.terminal.resize_status().needs_advance())
    }

    pub fn earliest_deadline(&self) -> Option<Instant> {
        let mut earliest: Option<Instant> = self.persistence.deadline();
        if self.has_ready_resize() {
            let wake = Instant::now() + READY_RESIZE_WAKE_INTERVAL;
            earliest = Some(earliest.map_or(wake, |cur| cur.min(wake)));
        }
        for session in self.sessions.values() {
            if let Some(d) = session.terminal.resize_deadline() {
                earliest = Some(earliest.map_or(d, |cur| cur.min(d)));
            }
        }
        earliest
    }

    pub fn capture_quick_save(
        &mut self,
        session_id: SessionIdDto,
    ) -> Result<QuickSaveDraftDto, String> {
        let Some(session) = self.sessions.get(&session_id) else {
            return Err("No current session".to_owned());
        };
        if session.terminal.is_session_closed() || session.terminal.shell_process_exited() {
            return Err("The current session is not live".to_owned());
        }
        let provenance = session
            .terminal
            .launch_provenance()
            .ok_or_else(|| "Source launch unavailable".to_owned())?
            .clone();
        let project = session.project_recognition.snapshot();
        let resume_record = self.resume.record_for_session(session_id);
        let draft = crate::profile_save::capture_recipe_with_resume(
            session_id,
            &provenance,
            project,
            resume_record,
        )
        .map_err(str::to_owned)?;
        let config_path = self
            .config_path
            .clone()
            .or_else(|| {
                let (resolved, _) = harbor_config::load_with_path();
                if let Some(path) = &resolved {
                    self.config_path = Some(path.clone());
                }
                resolved
            })
            .ok_or_else(|| "Selected configuration path unavailable".to_owned())?;
        let tx = crate::profile_save::SaveTransaction::begin(config_path)?;
        self.pending_quick_save = Some(tx);
        Ok(draft)
    }

    pub fn refresh_quick_save_baseline(&mut self) {
        if let Some(tx) = self.pending_quick_save.as_mut() {
            let _ = tx.refresh();
        }
    }

    pub fn commit_quick_save(
        &mut self,
        profile: &SessionProfile,
        now: Instant,
    ) -> Result<(ConfigUpdateDto, Vec<ServerMessage>), String> {
        let loaded = {
            let tx = self
                .pending_quick_save
                .as_mut()
                .ok_or_else(|| "Quick Save session expired; reopen Quick Save".to_owned())?;
            tx.commit(profile)?
        };
        self.pending_quick_save = None;
        Ok(self.apply_settings(loaded, now))
    }

    pub fn cancel_quick_save(&mut self) {
        self.pending_quick_save = None;
    }

    fn prioritized_resize_candidates(&self) -> (Vec<(SessionIdDto, Option<usize>)>, usize) {
        let mut candidates = Vec::with_capacity(self.sessions.len());
        let mut seen = HashSet::with_capacity(self.sessions.len());
        let mut push = |sid: SessionIdDto, bg_idx: Option<usize>| {
            if self.sessions.contains_key(&sid) && seen.insert(sid) {
                candidates.push((sid, bg_idx));
            }
        };

        // Tier 1: scratchpad (when resized/expanded) and active focused pane.
        if let Some(scratchpad) = self.topology.scratchpad_session {
            push(scratchpad, None);
        }
        if let Some(focused) = self.topology.active_session_id() {
            push(focused, None);
        }

        // Tier 2: other visible panes in the active tab.
        if let Some(active_tab_id) = self.topology.active_tab
            && let Some(active_tab) = self.topology.tabs.iter().find(|t| t.id == active_tab_id)
        {
            for pane in &active_tab.panes {
                push(pane.session_id, None);
            }
        }

        // Tier 3: background tabs selected in fair round-robin order.
        let bg_tabs: Vec<_> = self
            .topology
            .tabs
            .iter()
            .filter(|t| Some(t.id) != self.topology.active_tab)
            .collect();
        let bg_tab_count = bg_tabs.len();
        if bg_tab_count > 0 {
            let start = self.background_resize_cursor % bg_tab_count;
            for offset in 0..bg_tab_count {
                let bg_idx = (start + offset) % bg_tab_count;
                let tab = bg_tabs[bg_idx];
                if let Some(focused) = tab.focused_session_id() {
                    push(focused, Some(bg_idx));
                }
                for pane in &tab.panes {
                    push(pane.session_id, Some(bg_idx));
                }
            }
        }

        // Any remaining sessions not represented in topology, in deterministic order.
        drop(push);
        let mut extras: Vec<SessionIdDto> = self
            .sessions
            .keys()
            .copied()
            .filter(|sid| !seen.contains(sid))
            .collect();
        extras.sort_by_key(|sid| sid.0);
        for sid in extras {
            if seen.insert(sid) {
                candidates.push((sid, None));
            }
        }

        (candidates, bg_tab_count)
    }

    pub fn poll_pending_resizes(
        &mut self,
        client_attached: bool,
        now: Instant,
    ) -> Vec<ServerMessage> {
        if !self.sessions.values().any(|session| {
            session.terminal.resize_pending() || session.terminal.resize_status().needs_advance()
        }) {
            return Vec::new();
        }
        let (candidates, bg_tab_count) = self.prioritized_resize_candidates();
        let mut updated_sessions = HashSet::new();

        for &(sid, _) in &candidates {
            if let Some(session) = self.sessions.get_mut(&sid)
                && session.terminal.resize_pending()
            {
                let before = session.committed_size();
                let parsed = session.terminal.drain_pty();
                let after = session.committed_size();
                let resized = after != before;
                if resized {
                    session.size = after;
                }
                if parsed || resized {
                    updated_sessions.insert(sid);
                }
            }
        }

        for &(sid, bg_idx) in &candidates {
            let needs_advance = self
                .sessions
                .get(&sid)
                .is_some_and(|session| session.terminal.resize_status().needs_advance());
            if !needs_advance {
                continue;
            }
            if let Some(bg_idx) = bg_idx
                && bg_tab_count > 0
            {
                self.background_resize_cursor = (bg_idx + 1) % bg_tab_count;
            }
            if let Some(session) = self.sessions.get_mut(&sid) {
                match session.terminal.advance_resize() {
                    Ok(ResizeOutcome::Committed(_)) => {
                        session.size = session.committed_size();
                        updated_sessions.insert(sid);
                    }
                    Ok(_) => {}
                    Err(err) => {
                        tracing::warn!(
                            session_id = sid.0,
                            error = %format_args!("{err:#}"),
                            "failed to advance terminal resize"
                        );
                    }
                }
            }
            // Bound to at most one ready resize admission per server loop turn.
            break;
        }

        if !client_attached {
            return Vec::new();
        }
        let mut updates = Vec::new();
        for &(sid, _) in &candidates {
            if updated_sessions.contains(&sid)
                && let Some(session) = self.sessions.get_mut(&sid)
            {
                updates.push(session.capture_terminal_update(now, false));
            }
        }
        updates
    }

    pub fn retire_all(&mut self) {
        self.persistence.clear_deadline();
        self.search.cancel();
        self.pending_quick_save = None;
        self.topology.clear();
        let session_ids: Vec<_> = self.sessions.keys().copied().collect();
        for sid in session_ids {
            self.retire_session(sid, false);
        }
    }
}
