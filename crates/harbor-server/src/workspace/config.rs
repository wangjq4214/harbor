//! Server workspace configuration reload, backdrop state, and quick-save transactions.

use std::time::Instant;

use anyhow::{Result, anyhow};
use harbor_config::{SessionProfile, SettingsLoad};
use harbor_ipc::protocol::{ConfigUpdateDto, QuickSaveDraftDto, ServerMessage, SessionIdDto};

use super::ServerWorkspace;

impl ServerWorkspace {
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
        self.config_diagnostics = loaded.diagnostics;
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
}
