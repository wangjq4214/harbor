//! Server workspace input routing, paste/drop handling, and single-session commands.

use std::time::Instant;

use anyhow::{Context as _, Result, anyhow};
use harbor_ipc::protocol::{
    CopyModeActionDto, HostEffectDto, PaneIdDto, ScrollActionDto, ServerMessage, SessionActionDto,
    SessionIdDto,
};
use harbor_terminal::input::{TerminalEvent, TerminalKey, TerminalKeyboardEvent};

use super::ServerWorkspace;

/// Result of executing a single-session terminal action on `ServerWorkspace`.
#[derive(Default)]
pub struct SessionActionOutcome {
    pub clear_search_session: Option<SessionIdDto>,
    pub image_messages: Vec<ServerMessage>,
    pub update: Option<ServerMessage>,
    pub effects: Vec<HostEffectDto>,
    pub topology_changed: bool,
}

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
        if let Some(tab) = self.topology.find_tab_by_session(session_id)
            && tab.broadcast_input
            && tab.panes.len() > 1
            && tab.maximized_pane.is_none()
        {
            return tab
                .panes
                .iter()
                .map(|p| p.session_id)
                .filter(|sid| !self.is_session_exited(*sid))
                .collect();
        }
        if self.is_session_exited(session_id) {
            return Vec::new();
        }
        vec![session_id]
    }

    /// Returns the pane ID to restart if `event` is an unmodified, non-repeat `Enter`
    /// key-down directed at a held-exited session outside Vi Copy Mode.
    pub fn restart_pane_for_input(
        &self,
        session_id: SessionIdDto,
        event: &TerminalEvent,
    ) -> Option<PaneIdDto> {
        let session = self.sessions.get(&session_id)?;
        if !session.is_exited() || session.terminal.is_copy_mode_active() {
            return None;
        }
        let is_plain_enter = matches!(
            event,
            TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
                key: TerminalKey::Enter | TerminalKey::NumpadEnter,
                modifiers,
                metadata,
            }) if !modifiers.shift
                && !modifiers.ctrl
                && !modifiers.alt
                && !modifiers.meta
                && !metadata.repeat
        );
        if !is_plain_enter {
            return None;
        }
        let tab = self.topology.find_tab_by_session(session_id)?;
        tab.panes
            .iter()
            .find(|p| p.session_id == session_id)
            .map(|p| p.id)
    }

    pub fn handle_terminal_input(
        &mut self,
        session_id: SessionIdDto,
        event: TerminalEvent,
        now: Instant,
    ) -> Result<(Vec<ServerMessage>, Vec<HostEffectDto>)> {
        let is_keyboard = matches!(event, TerminalEvent::Keyboard(_));
        let targets = if is_keyboard {
            if self.is_session_exited(session_id) {
                let allow_copy_mode = self
                    .sessions
                    .get(&session_id)
                    .is_some_and(|s| s.terminal.is_copy_mode_active());
                if allow_copy_mode {
                    vec![session_id]
                } else {
                    return Ok((Vec::new(), Vec::new()));
                }
            } else {
                self.broadcast_target_sessions(session_id)
            }
        } else {
            vec![session_id]
        };

        let is_broadcast = targets.len() > 1;
        let mut updates = Vec::new();
        let mut effects = Vec::new();
        for target_id in targets {
            let Some(session) = self.sessions.get_mut(&target_id) else {
                continue;
            };
            let outcome = match session.terminal.handle_event_with_outcome(event.clone()) {
                Ok(outcome) => outcome,
                Err(err) if is_broadcast => {
                    tracing::warn!(
                        session_id = target_id.0,
                        %err,
                        "broadcast terminal input failed for pane"
                    );
                    continue;
                }
                Err(err) => return Err(err).context("terminal handle_event"),
            };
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
        let targets = self.broadcast_target_sessions(session_id);
        self.broadcast_write(&targets, "broadcast paste failed for pane", |session| {
            session.write_paste(text)
        })
    }

    fn broadcast_write(
        &mut self,
        targets: &[SessionIdDto],
        warn_message: &'static str,
        mut write: impl FnMut(&mut super::ServerSession) -> Result<()>,
    ) -> Result<()> {
        let is_broadcast = targets.len() > 1;
        let mut first_err: Option<anyhow::Error> = None;
        for &target_id in targets {
            let Some(session) = self.sessions.get_mut(&target_id) else {
                continue;
            };
            if let Err(err) = write(session) {
                if is_broadcast {
                    tracing::warn!(session_id = target_id.0, %err, "{warn_message}");
                    if first_err.is_none() {
                        first_err = Some(err);
                    }
                } else {
                    return Err(err);
                }
            }
        }
        if let Some(err) = first_err {
            return Err(err);
        }
        Ok(())
    }

    /// Formats dropped local paths for each targeted pane's shell, switches focus to
    /// that pane if needed, and injects strictly into that pane (bypassing broadcast).
    pub fn handle_drop_paths(
        &mut self,
        pane_id: harbor_ipc::protocol::PaneIdDto,
        paths: &[String],
    ) -> Result<bool> {
        let Some((_, session_id)) = self.topology.find_pane(pane_id) else {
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
        if let Some(session) = self.sessions.get_mut(&session_id)
            && !session.is_exited()
        {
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
        let targets = self.broadcast_target_sessions(session_id);
        self.broadcast_write(
            &targets,
            "broadcast clipboard image paste failed for pane",
            |session| {
                let flavor = effective_session_flavor(session);
                if flavor == super::path_escape::ShellPathFlavor::RemoteSsh {
                    return Ok(());
                }
                let formatted = super::path_escape::format_paths_for_shell(flavor, &paths)
                    .map_err(|err| anyhow!("{err}"))?;
                session.write_paste(&formatted)
            },
        )
    }

    pub fn execute_session_action(
        &mut self,
        session_id: SessionIdDto,
        action: SessionActionDto,
        now: Instant,
    ) -> SessionActionOutcome {
        let mut out = SessionActionOutcome::default();
        let Some(session) = self.sessions.get_mut(&session_id) else {
            return out;
        };
        match action {
            SessionActionDto::CopySelection => {
                let outcome = session.terminal.command_copy_selection();
                if let Some(text) = outcome.clipboard_text {
                    out.effects.push(HostEffectDto::SetClipboard(text));
                }
                if outcome.redraw {
                    out.update = Some(session.capture_terminal_update(now, false));
                }
            }
            SessionActionDto::Scroll(scroll) => {
                let outcome = match scroll {
                    ScrollActionDto::PageUp => session.terminal.command_page_up(),
                    ScrollActionDto::PageDown => session.terminal.command_page_down(),
                    ScrollActionDto::Top => session.terminal.command_scroll_to_top(),
                    ScrollActionDto::Bottom => session.terminal.command_scroll_to_bottom(),
                };
                if outcome.redraw {
                    out.update = Some(session.capture_terminal_update(now, false));
                }
            }
            SessionActionDto::PreviousPrompt
            | SessionActionDto::NextPrompt
            | SessionActionDto::PreviousFailedCommand
            | SessionActionDto::NextFailedCommand => {
                let moved = match action {
                    SessionActionDto::PreviousPrompt => session.terminal.previous_prompt(),
                    SessionActionDto::NextPrompt => session.terminal.next_prompt(),
                    SessionActionDto::PreviousFailedCommand => {
                        session.terminal.previous_failed_command()
                    }
                    SessionActionDto::NextFailedCommand => session.terminal.next_failed_command(),
                    _ => unreachable!(),
                };
                if moved {
                    out.update = Some(session.capture_terminal_update(now, false));
                }
            }
            SessionActionDto::CopyCommandOutput => {
                if let Some(text) = session.terminal.select_and_extract_command_output() {
                    out.update = Some(session.capture_terminal_update(now, false));
                    out.effects.push(HostEffectDto::SetClipboard(text));
                }
            }
            SessionActionDto::OpenOutputInEditor => {
                let effect = match session.terminal.capture_command_output_or_screen() {
                    Some(text) => HostEffectDto::OpenInExternalEditor { text },
                    None => HostEffectDto::Notice {
                        is_error: false,
                        message: "No command output or screen text available to open in editor."
                            .to_owned(),
                    },
                };
                out.effects.push(effect);
            }
            SessionActionDto::ClearScrollback => {
                if session.terminal.clear_scrollback() {
                    out.update = Some(session.capture_terminal_update(now, true));
                }
            }
            SessionActionDto::ResetTerminal => {
                session.terminal.hard_reset();
                out.topology_changed = session.reset_metadata();
                out.image_messages = session.collect_image_sync_messages();
                out.update = Some(session.capture_terminal_update(now, true));
                out.clear_search_session = Some(session_id);
                self.cancel_search_for_session(session_id);
            }
            SessionActionDto::CopyMode(copy_action) => match copy_action {
                CopyModeActionDto::Enter => {
                    if session.terminal.enter_copy_mode() {
                        out.update = Some(session.capture_terminal_update(now, false));
                    }
                }
                CopyModeActionDto::Exit => {
                    if session.terminal.exit_copy_mode() {
                        out.update = Some(session.capture_terminal_update(now, false));
                    }
                }
                CopyModeActionDto::Key(key) => {
                    let outcome = session.terminal.handle_copy_mode_key(key);
                    if let Some(text) = outcome.clipboard_text {
                        out.effects.push(HostEffectDto::SetClipboard(text));
                    }
                    if outcome.redraw || outcome.exited {
                        out.update = Some(session.capture_terminal_update(now, false));
                    }
                }
            },
        }
        out
    }

    pub fn retire_all(&mut self) {
        self.persistence.clear_deadline();
        self.cancel_search();
        self.pending_quick_save = None;
        self.topology.clear();
        let session_ids: Vec<_> = self.sessions.keys().copied().collect();
        for sid in session_ids {
            self.retire_session(sid, false);
        }
    }
}
