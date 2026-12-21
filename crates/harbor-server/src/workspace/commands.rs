//! Server workspace input, resize, search, configuration, and timer commands.

use std::time::Instant;

use anyhow::{Context as _, Result, anyhow};
use harbor_config::{SessionProfile, SettingsLoad};
use harbor_ipc::protocol::{
    ConfigUpdateDto, HostEffectDto, PaneGeometryDto, PaneResizeDto, QuickSaveDraftDto,
    ScrollActionDto, SearchStepDto, ServerMessage, SessionIdDto,
};
use harbor_terminal::{
    RenderTarget, TerminalEvent, TerminalSize, TextMetrics, UpdateDamage,
    literal_search::SearchStatus,
    read_model::{ReadBudget, ReadScope},
};

use super::ServerWorkspace;

impl ServerWorkspace {
    fn broadcast_target_sessions(&self, session_id: SessionIdDto) -> Vec<SessionIdDto> {
        if let Some(tab) = self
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
            let update = session.terminal.read_update(now);
            let has_damage = match &update.damage {
                UpdateDamage::FullUpload => true,
                UpdateDamage::Ranges(r) => !r.is_empty(),
            };
            if outcome.redraw || has_damage || update.frame_demand.redraw_now {
                updates.push(session.capture_update_msg(update, now));
            }
        }
        Ok((updates, effects))
    }

    pub fn handle_paste(&mut self, session_id: SessionIdDto, text: &str) -> Result<()> {
        for target_id in self.broadcast_target_sessions(session_id) {
            let Some(session) = self.sessions.get_mut(&target_id) else {
                continue;
            };
            let modes = session.terminal.snapshot().input_modes;
            let bytes = modes.paste(text.as_bytes());
            session.terminal.write_pty(&bytes)?;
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
        now: Instant,
    ) -> Vec<ServerMessage> {
        let mut updates = Vec::new();
        for resize in resizes {
            if let Some(session) = self.sessions.get_mut(&resize.session_id) {
                let target = TerminalSize {
                    rows: resize.rows,
                    cols: resize.cols,
                }
                .normalized();
                if session.terminal.resize_if_changed(target) {
                    session.size = session.committed_size();
                    updates.push(session.capture_terminal_update(now, false));
                }
            }
        }
        updates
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
    ) -> (
        Option<ServerMessage>,
        Vec<ServerMessage>,
        bool,
        Vec<HostEffectDto>,
    ) {
        let is_focused_pane = self.active_session_id() == Some(session_id);
        let Some(session) = self.sessions.get_mut(&session_id) else {
            return (None, Vec::new(), false, Vec::new());
        };
        session.terminal.hard_reset();
        self.search_gate.cancel();

        let mut topology_changed = false;
        let mut host_effects = Vec::new();
        if session.title != session.shell_fallback {
            session.title.clone_from(&session.shell_fallback);
            topology_changed = true;
            if is_focused_pane {
                host_effects.push(HostEffectDto::SetWindowTitle(format!(
                    "{} — Harbor",
                    session.title
                )));
            }
        }
        if session.command_status.take().is_some() {
            topology_changed = true;
        }
        if session.progress != harbor_ipc::protocol::ProgressStateDto::Hidden {
            session.progress = harbor_ipc::protocol::ProgressStateDto::Hidden;
            topology_changed = true;
        }
        if session.program_status.take().is_some() {
            topology_changed = true;
        }
        if session.needs_attention {
            session.needs_attention = false;
            topology_changed = true;
        }
        if session.unread {
            session.unread = false;
            topology_changed = true;
        }

        let image_messages = session.collect_image_sync_messages();
        let update = session.capture_terminal_update(now, true);
        (Some(update), image_messages, topology_changed, host_effects)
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

    pub fn search_query(
        &mut self,
        session_id: SessionIdDto,
        query: Option<&str>,
        _step: Option<SearchStepDto>,
    ) -> ServerMessage {
        let Some(session) = self.sessions.get(&session_id) else {
            return ServerMessage::SearchMatches {
                session_id,
                active_index: None,
                total: 0,
                spans: Vec::new(),
            };
        };
        let Some(query) = query.filter(|q| !q.is_empty()) else {
            self.search_gate.cancel();
            return ServerMessage::SearchMatches {
                session_id,
                active_index: None,
                total: 0,
                spans: Vec::new(),
            };
        };
        self.search_gate.cancel();
        let Ok(mut job) = self.search_gate.start(
            &session.terminal,
            query,
            ReadScope::Retained {
                start_row: 0,
                row_count: usize::MAX,
            },
            ReadBudget::default(),
        ) else {
            return ServerMessage::SearchMatches {
                session_id,
                active_index: None,
                total: 0,
                spans: Vec::new(),
            };
        };
        while job.step(&session.terminal) == SearchStatus::Running {}
        if let Ok(accepted) = self
            .search_gate
            .accept(&session.terminal, job.into_results())
        {
            let total = accepted.ranges().len();
            let spans = session
                .terminal
                .project_content_ranges(accepted.ranges())
                .into_iter()
                .map(|span| (span.row as u64, span.start_col, span.end_col))
                .collect();
            ServerMessage::SearchMatches {
                session_id,
                active_index: (total > 0).then_some(0),
                total,
                spans,
            }
        } else {
            ServerMessage::SearchMatches {
                session_id,
                active_index: None,
                total: 0,
                spans: Vec::new(),
            }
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
        self.settings = loaded.settings;
        self.config_diagnostics = loaded
            .diagnostics
            .iter()
            .map(|d| {
                (
                    d.level == harbor_config::DiagnosticLevel::Error,
                    d.message.clone(),
                )
            })
            .collect();
        let dto = self.config_dto();

        let mut updates = Vec::new();
        let delivery = self.clipboard_delivery();
        for session in self.sessions.values_mut() {
            session.terminal.set_clipboard_delivery(delivery);
            let size = session.committed_size();
            if let Ok(tx) = session
                .terminal
                .prepare_configuration_with_history(size, self.settings.history)
            {
                tx.commit(self.settings.colors, None, 1.0);
            }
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

    pub fn earliest_deadline(&self) -> Option<Instant> {
        let mut earliest: Option<Instant> = None;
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
        let project = session.terminal.project_snapshot();
        let draft = crate::profile_save::capture_recipe(session_id, &provenance, project)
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

    pub fn poll_pending_resizes(
        &mut self,
        client_attached: bool,
        now: Instant,
    ) -> Vec<ServerMessage> {
        let mut updates = Vec::new();
        for session in self.sessions.values_mut() {
            if session.terminal.resize_pending() {
                let before = session.committed_size();
                let parsed = session.terminal.drain_pty();
                let after = session.committed_size();
                let resized = after != before;
                if resized {
                    session.size = after;
                }
                if (parsed || resized) && client_attached {
                    updates.push(session.capture_terminal_update(now, false));
                }
            }
        }
        updates
    }

    pub fn retire_all(&mut self) {
        self.groups.clear();
        self.rail_order.clear();
        self.tabs.clear();
        self.active_tab = None;
        for (_, mut session) in self.sessions.drain() {
            session.retire();
        }
    }
}
