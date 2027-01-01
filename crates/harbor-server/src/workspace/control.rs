//! Server-side handlers for one-shot `harbor ctl` requests over `ConnectMode::Control`.

use std::sync::mpsc;
use std::time::Instant;

use anyhow::{Context as _, Result, anyhow};
use harbor_config::ProfileId;
use harbor_ipc::protocol::{
    ControlCaptureMode, ControlCapturePayload, ControlFocusResult, ControlFocusTarget, ControlKey,
    ControlLsPayload, ControlPaneDto, ControlSendPayload, ControlSpawnResult,
    ControlTabColorUpdate, ControlTabDto, ControlTabResult, ControlTabTitleUpdate, GroupIdDto,
    PaneIdDto, ServerMessage, SessionIdDto, SplitAxisDto, TabIdDto,
};
use harbor_terminal::TerminalSize;
use harbor_terminal::input::{
    TerminalEvent, TerminalKey, TerminalKeyboardEvent, TerminalModifiers,
};

use super::launch::validate_explicit_directory;
use super::{DEFAULT_COLS, DEFAULT_ROWS, ServerWorkspace};
use crate::runtime::ServerControl;

fn map_control_key(key: ControlKey) -> (TerminalKey, TerminalModifiers) {
    let default = TerminalModifiers::default();
    match key {
        ControlKey::Enter => (TerminalKey::Enter, default),
        ControlKey::Tab => (TerminalKey::Tab, default),
        ControlKey::Escape => (TerminalKey::Escape, default),
        ControlKey::Backspace => (TerminalKey::Backspace, default),
        ControlKey::Up => (TerminalKey::ArrowUp, default),
        ControlKey::Down => (TerminalKey::ArrowDown, default),
        ControlKey::Left => (TerminalKey::ArrowLeft, default),
        ControlKey::Right => (TerminalKey::ArrowRight, default),
        ControlKey::Home => (TerminalKey::Home, default),
        ControlKey::End => (TerminalKey::End, default),
        ControlKey::PageUp => (TerminalKey::PageUp, default),
        ControlKey::PageDown => (TerminalKey::PageDown, default),
        ControlKey::Ctrl(ch) => (
            TerminalKey::Character(ch.to_ascii_lowercase()),
            TerminalModifiers {
                ctrl: true,
                ..default
            },
        ),
    }
}

impl ServerWorkspace {
    /// Resolves a regular workspace pane (never `scratchpad_session`).
    fn resolve_regular_pane(
        &self,
        target_pane: Option<PaneIdDto>,
    ) -> Result<(TabIdDto, PaneIdDto, SessionIdDto)> {
        if let Some(pane_id) = target_pane {
            let Some((tab_id, session_id)) = self.topology.find_pane(pane_id) else {
                return Err(anyhow!("pane {} does not exist", pane_id.0));
            };
            return Ok((tab_id, pane_id, session_id));
        }

        let Some(active_tab_id) = self.topology.active_tab else {
            return Err(anyhow!("no active pane"));
        };
        let Some(tab) = self.topology.tabs.iter().find(|t| t.id == active_tab_id) else {
            return Err(anyhow!("no active pane"));
        };
        let session_id = tab
            .focused_session_id()
            .ok_or_else(|| anyhow!("no active pane"))?;
        Ok((tab.id, tab.focused_pane, session_id))
    }

    /// Returns regular workspace groups, rail order, tabs, and pre-order panes (excluding scratchpad).
    pub fn control_ls(&self) -> ControlLsPayload {
        let groups = self
            .topology
            .groups
            .iter()
            .map(super::ServerTabGroup::to_dto)
            .collect();
        let rail_order = self.topology.effective_rail_order();
        let tabs = self
            .topology
            .tabs
            .iter()
            .map(|tab| {
                let is_active_tab = self.topology.active_tab == Some(tab.id);
                let summary = self.tab_status_summary(tab);
                let panes: Vec<ControlPaneDto> = tab
                    .panes
                    .iter()
                    .filter_map(|pane| {
                        let pane_id = pane.id;
                        let session_id = pane.session_id;
                        let session = self.sessions.get(&session_id)?;
                        let focused = pane_id == tab.focused_pane;
                        let size = session.committed_size();
                        Some(ControlPaneDto {
                            pane_id,
                            session_id,
                            tab_id: tab.id,
                            focused,
                            active: is_active_tab && focused,
                            title: session.title.clone(),
                            profile_id: session
                                .profile_id
                                .as_ref()
                                .map(|id| id.as_str().to_owned()),
                            cwd: session
                                .working_directory
                                .as_ref()
                                .map(|meta| meta.path().to_owned()),
                            rows: size.rows,
                            cols: size.cols,
                            is_alt_screen: session.terminal.is_alt_screen(),
                            unread: session.unread,
                            needs_attention: session.needs_attention,
                            command_status: session.effective_command_status(),
                            progress: session.progress,
                            program_status: session.program_status,
                        })
                    })
                    .collect();
                ControlTabDto {
                    id: tab.id,
                    group_id: tab.group_id,
                    title: summary.title,
                    custom_title: tab.custom_title.clone(),
                    color_tag: tab.color_tag,
                    pinned: tab.pinned,
                    active: is_active_tab,
                    focused_pane: tab.focused_pane,
                    maximized_pane: tab.maximized_pane,
                    broadcast_input: tab.broadcast_input,
                    unread: summary.unread,
                    needs_attention: summary.needs_attention,
                    panes,
                }
            })
            .collect();
        ControlLsPayload {
            groups,
            rail_order,
            active_tab: self.topology.active_tab,
            tabs,
        }
    }

    /// Creates a new regular tab and returns its assigned identifiers.
    pub fn control_new(
        &mut self,
        group_id: Option<GroupIdDto>,
        profile_id: Option<&str>,
        directory: Option<&str>,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<ControlSpawnResult> {
        if let Some(gid) = group_id {
            let _ = self.topology.require_group(gid)?;
        }
        let explicit_dir = directory.map(validate_explicit_directory).transpose()?;
        let effective_group = group_id.or_else(|| self.topology.active_tab_group());

        let (cmd, profile_key) = if let Some(pid) = profile_id {
            let (cmd, _) = self.resolve_profile_launch_in_group(
                pid,
                self.topology.active_session_id(),
                effective_group,
                explicit_dir.as_deref(),
            )?;
            (cmd, ProfileId::new(pid))
        } else {
            let (mut cmd, _) = self.shell_command_for_group(effective_group)?;
            if let Some(dir) = explicit_dir {
                cmd.directory = Some(dir);
            }
            (cmd, None)
        };

        let (tab_id, pane_id, session_id) = self.create_tab_in_group_with_profile_ids(
            effective_group,
            Some(&cmd),
            profile_key,
            wake_tx,
        )?;
        Ok(ControlSpawnResult {
            tab_id,
            pane_id,
            session_id,
        })
    }

    /// Splits a regular pane along `direction` and returns the newly created identifiers.
    pub fn control_split(
        &mut self,
        target_pane: Option<PaneIdDto>,
        direction: SplitAxisDto,
        profile_id: Option<&str>,
        directory: Option<&str>,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<ControlSpawnResult> {
        let (tab_id, pane_id, source_session_id) = self.resolve_regular_pane(target_pane)?;
        let explicit_dir = directory.map(validate_explicit_directory).transpose()?;
        let tab_group_id = self
            .topology
            .tabs
            .iter()
            .find(|t| t.id == tab_id)
            .and_then(|t| t.group_id);
        let size = self
            .sessions
            .get(&source_session_id)
            .map(|s| s.size)
            .unwrap_or(TerminalSize {
                rows: DEFAULT_ROWS,
                cols: DEFAULT_COLS,
            });

        let (cmd, resolved_profile_id) = if let Some(pid) = profile_id {
            let (cmd, _) = self.resolve_profile_launch_in_group(
                pid,
                Some(source_session_id),
                tab_group_id,
                explicit_dir.as_deref(),
            )?;
            (cmd, ProfileId::new(pid))
        } else {
            let (mut cmd, _pinned, split_profile_id) =
                self.resolve_split_command(source_session_id)?;
            if let Some(dir) = explicit_dir {
                if super::shell_inherit::is_wsl_program(cmd.program.as_deref()) {
                    super::shell_inherit::strip_wsl_cd_args(&mut cmd.args);
                }
                cmd.directory = Some(dir);
            }
            (cmd, split_profile_id)
        };

        let (new_pane, new_session) = self.split_pane_with_profile(
            super::panes::SplitSpec {
                tab_id,
                target_pane: pane_id,
                axis: direction,
                cmd: &cmd,
                profile_id: resolved_profile_id,
                size,
            },
            wake_tx,
        )?;
        Ok(ControlSpawnResult {
            tab_id,
            pane_id: new_pane,
            session_id: new_session,
        })
    }

    /// Sends text or a named key strictly to one regular pane (ignoring `broadcast_input`
    /// and bypassing GUI multiline-paste confirmation).
    pub fn control_send(
        &mut self,
        target_pane: Option<PaneIdDto>,
        payload: ControlSendPayload,
        now: Instant,
    ) -> Result<(PaneIdDto, SessionIdDto, Vec<ServerMessage>)> {
        let (_, pane_id, session_id) = self.resolve_regular_pane(target_pane)?;
        let Some(session) = self.sessions.get_mut(&session_id) else {
            return Err(anyhow!("session {} does not exist", session_id.0));
        };
        if session.is_exited() {
            return Err(anyhow!("pane {} has exited", pane_id.0));
        }
        let mut updates = Vec::new();
        match payload {
            ControlSendPayload::Text {
                text,
                enter,
                no_paste,
            } => {
                if !text.is_empty() {
                    if no_paste {
                        session
                            .terminal
                            .write_pty(text.as_bytes())
                            .context("write control text to pty")?;
                    } else {
                        session
                            .write_paste(&text)
                            .context("write control paste payload to pty")?;
                    }
                }
                if enter {
                    session
                        .terminal
                        .write_pty(b"\r")
                        .context("write control enter to pty")?;
                }
            }
            ControlSendPayload::Key(key) => {
                let (tk, mods) = map_control_key(key);
                let outcome = session
                    .terminal
                    .handle_event_with_outcome(TerminalEvent::Keyboard(
                        TerminalKeyboardEvent::key_down(tk, mods),
                    ))
                    .context("send control key to terminal")?;
                if let Some(msg) = session.capture_update_if_dirty(outcome.redraw, now) {
                    updates.push(msg);
                }
            }
        }
        Ok((pane_id, session_id, updates))
    }

    /// Captures plain UTF-8 text from one regular pane without mutating selection or scrollback.
    pub fn control_capture(
        &self,
        target_pane: Option<PaneIdDto>,
        mode: ControlCaptureMode,
    ) -> Result<ControlCapturePayload> {
        let (_, pane_id, session_id) = self.resolve_regular_pane(target_pane)?;
        let Some(session) = self.sessions.get(&session_id) else {
            return Err(anyhow!("session {} does not exist", session_id.0));
        };
        let text = match mode {
            ControlCaptureMode::Visible => session.terminal.capture_visible_text(),
            ControlCaptureMode::Lines(n) => session.terminal.capture_tail_lines(n),
            ControlCaptureMode::LastCommand => session
                .terminal
                .capture_latest_command_output()
                .ok_or_else(|| {
                    anyhow!("no OSC 133 command output available for pane {}", pane_id.0)
                })?,
        };
        Ok(ControlCapturePayload {
            pane_id,
            session_id,
            mode,
            text,
        })
    }

    /// Focuses a regular pane or tab, expanding collapsed groups, unmaximizing when targeting
    /// another pane, and clearing `unread` / `needs_attention`.
    pub fn control_focus(
        &mut self,
        target: ControlFocusTarget,
    ) -> Result<(ControlFocusResult, bool)> {
        let (tab_id, pane_id, session_id) = match target {
            ControlFocusTarget::Pane(pid) => self.resolve_regular_pane(Some(pid))?,
            ControlFocusTarget::Tab(tid) => {
                let Some(tab) = self.topology.tabs.iter().find(|t| t.id == tid) else {
                    return Err(anyhow!("tab {} does not exist", tid.0));
                };
                let sid = tab
                    .focused_session_id()
                    .ok_or_else(|| anyhow!("tab {} has no focused pane", tid.0))?;
                (tab.id, tab.focused_pane, sid)
            }
        };
        let changed = self.focus_session(session_id);
        Ok((
            ControlFocusResult {
                tab_id,
                pane_id,
                session_id,
            },
            changed,
        ))
    }

    /// Updates manual title, preset color tag, and/or pin state on one regular tab.
    pub fn control_tab(
        &mut self,
        target: Option<ControlFocusTarget>,
        title: Option<ControlTabTitleUpdate>,
        color_tag: Option<ControlTabColorUpdate>,
        pinned: Option<bool>,
    ) -> Result<(ControlTabResult, bool)> {
        if title.is_none() && color_tag.is_none() && pinned.is_none() {
            return Err(anyhow!(
                "tab update requires at least one of title, color_tag, or pinned"
            ));
        }

        let tab_id = match target {
            Some(ControlFocusTarget::Tab(tid)) => {
                if !self.topology.tabs.iter().any(|t| t.id == tid) {
                    return Err(anyhow!("tab {} does not exist", tid.0));
                }
                tid
            }
            Some(ControlFocusTarget::Pane(pid)) => self.resolve_regular_pane(Some(pid))?.0,
            None => {
                let Some(active_tab_id) = self.topology.active_tab else {
                    return Err(anyhow!("no active tab"));
                };
                if !self.topology.tabs.iter().any(|t| t.id == active_tab_id) {
                    return Err(anyhow!("no active tab"));
                }
                active_tab_id
            }
        };

        if color_tag.is_some()
            && self
                .topology
                .tabs
                .iter()
                .any(|t| t.id == tab_id && t.group_id.is_some())
        {
            return Err(anyhow!(
                "color tags on grouped tabs are owned by their tab group; update the group color instead"
            ));
        }

        let mut changed = false;
        if let Some(tab) = self.topology.tabs.iter_mut().find(|t| t.id == tab_id) {
            if let Some(title_update) = title {
                let next_title = match title_update {
                    ControlTabTitleUpdate::Set(raw) => super::tabs::normalize_tab_title(&raw),
                    ControlTabTitleUpdate::Clear => None,
                };
                if tab.custom_title != next_title {
                    tab.custom_title = next_title;
                    changed = true;
                }
            }
            if let Some(color_update) = color_tag {
                let next_color = match color_update {
                    ControlTabColorUpdate::Set(tag) => Some(tag),
                    ControlTabColorUpdate::Clear => None,
                };
                if tab.color_tag != next_color {
                    tab.color_tag = next_color;
                    changed = true;
                }
            }
        }
        if let Some(pin) = pinned {
            changed |= self.topology.set_tab_pinned(tab_id, pin);
        }

        if changed {
            self.mark_workspace_state_dirty(Instant::now());
        }

        let tab = self
            .topology
            .tabs
            .iter()
            .find(|t| t.id == tab_id)
            .ok_or_else(|| anyhow!("tab {} does not exist", tab_id.0))?;
        let summary = self.tab_status_summary(tab);
        Ok((
            ControlTabResult {
                tab_id: tab.id,
                title: summary.title,
                custom_title: tab.custom_title.clone(),
                color_tag: tab.color_tag,
                pinned: tab.pinned,
            },
            changed,
        ))
    }
}
