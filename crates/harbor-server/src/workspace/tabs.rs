//! Server workspace tab lifecycle, focus/attention routing, and topology snapshots.

use std::sync::mpsc;
use std::time::Instant;

use anyhow::Result;
use harbor_config::ProfileId;
use harbor_ipc::protocol::{
    GroupIdDto, PaneIdDto, ScratchpadSummaryDto, SessionIdDto, TabActionDto, TabIdDto,
    TabSummaryDto, WorkspaceTopologyDto,
};
use harbor_pty::ShellCommand;
use harbor_terminal::TerminalSize;
use harbor_terminal::events::{ProgramStatusKind, ProgressState};

use super::{
    DEFAULT_COLS, DEFAULT_ROWS, ServerSession, ServerTab, ServerTabGroup, ServerWorkspace,
};
use crate::runtime::ServerControl;

const MAX_TAB_TITLE_CHARS: usize = 120;

/// Normalizes a manual tab title by stripping control characters, trimming whitespace,
/// mapping empty results to `None`, and capping length at 120 Unicode scalar values.
pub(crate) fn normalize_tab_title(raw: &str) -> Option<String> {
    let cleaned: String = raw.chars().filter(|c| !c.is_control()).collect();
    let trimmed = cleaned.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.chars().take(MAX_TAB_TITLE_CHARS).collect())
    }
}

pub(super) struct TabStatusSummary {
    pub(super) title: String,
    pub(super) unread: bool,
    pub(super) needs_attention: bool,
    pub(super) command_status: Option<harbor_terminal::events::CommandStatus>,
    pub(super) command_duration_ms: Option<u64>,
    pub(super) progress: ProgressState,
    pub(super) program_status: Option<ProgramStatusKind>,
    pub(super) pending_command_status: Option<harbor_terminal::events::CommandStatus>,
    pub(super) pending_program_status: Option<ProgramStatusKind>,
}

impl ServerWorkspace {
    /// Creates a new tab running the configured default shell (or `override_command`).
    pub fn create_tab(
        &mut self,
        override_command: Option<&ShellCommand>,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<(TabIdDto, SessionIdDto)> {
        self.create_tab_in_group(None, override_command, wake_tx)
    }

    /// Creates a new tab optionally belonging to `group_id`.
    pub fn create_tab_in_group(
        &mut self,
        group_id: Option<GroupIdDto>,
        override_command: Option<&ShellCommand>,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<(TabIdDto, SessionIdDto)> {
        let (tab_id, _pane_id, session_id) =
            self.create_tab_in_group_with_profile_ids(group_id, override_command, None, wake_tx)?;
        Ok((tab_id, session_id))
    }

    pub(super) fn create_tab_in_group_with_profile_ids(
        &mut self,
        group_id: Option<GroupIdDto>,
        override_command: Option<&ShellCommand>,
        profile_id: Option<ProfileId>,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<(TabIdDto, PaneIdDto, SessionIdDto)> {
        if let Some(gid) = group_id {
            let _ = self.topology.require_group(gid)?;
        }
        let size = self.active_tab_session_size().unwrap_or(TerminalSize {
            rows: DEFAULT_ROWS,
            cols: DEFAULT_COLS,
        });
        let (cmd, _pinned_dir) = match override_command {
            Some(cmd) => (cmd.clone(), None),
            None => self.shell_command_for_group(group_id)?,
        };
        let pane_id = self.topology.alloc_pane_id();
        let session_id =
            self.spawn_session_with_profile(size, &cmd, profile_id, Some(pane_id), wake_tx)?;
        let tab_id = self.topology.alloc_tab_id();

        let (_, expanded_persistent) = self.topology.expand_group_if_collapsed(group_id);
        let tab = ServerTab::single(tab_id, group_id, pane_id, session_id);
        self.topology.insert_tab_at(tab, group_id, None);
        if expanded_persistent {
            self.sync_persisted_groups();
        }
        self.topology.active_tab = Some(tab_id);
        self.mark_workspace_state_dirty(Instant::now());
        Ok((tab_id, pane_id, session_id))
    }

    pub(super) fn active_tab_session_size(&self) -> Option<TerminalSize> {
        let sid = self.topology.active_session_id()?;
        self.sessions.get(&sid).map(|s| s.size)
    }

    pub(super) fn tab_status_summary(&self, tab: &ServerTab) -> TabStatusSummary {
        let focused_session = tab
            .panes
            .iter()
            .find(|p| p.id == tab.focused_pane)
            .and_then(|p| self.sessions.get(&p.session_id));
        let title = tab.custom_title.clone().unwrap_or_else(|| {
            focused_session
                .map(|s| s.title.clone())
                .unwrap_or_else(|| "Harbor".to_owned())
        });
        let command_status = focused_session.and_then(ServerSession::effective_command_status);
        let command_duration_ms =
            focused_session.and_then(ServerSession::effective_command_duration_ms);
        let progress = focused_session
            .map(|s| s.progress)
            .unwrap_or(ProgressState::Hidden);
        let mut program_status = None;
        let mut pending_command_status = None;
        let mut pending_program_status = None;
        let mut needs_attention = false;
        let mut unread = false;
        for pane in &tab.panes {
            if let Some(session) = self.sessions.get(&pane.session_id) {
                program_status =
                    ProgramStatusKind::merge_active(program_status, session.program_status);
                pending_command_status = harbor_terminal::events::CommandStatus::merge_active(
                    pending_command_status,
                    session.pending_command_status,
                );
                pending_program_status = ProgramStatusKind::merge_active(
                    pending_program_status,
                    session.pending_program_status,
                );
                needs_attention |= session.needs_attention;
                unread |= session.unread;
            }
        }
        TabStatusSummary {
            title,
            unread,
            needs_attention,
            command_status,
            command_duration_ms,
            progress,
            program_status,
            pending_command_status,
            pending_program_status,
        }
    }

    pub(super) fn retire_session(&mut self, session_id: SessionIdDto, discard_resume: bool) {
        if discard_resume {
            self.discard_resume_session(session_id);
        }
        self.notification_limiter.remove_session(session_id);
        self.prune_search_session(session_id);
        if let Some(mut session) = self.sessions.remove(&session_id) {
            session.retire();
        }
    }

    /// Ensures at least one tab exists; used when attaching to a 0-session server.
    pub fn ensure_default_tab(&mut self, wake_tx: &mpsc::Sender<ServerControl>) -> Result<()> {
        if self.topology.tabs.is_empty() {
            let _ = self.create_tab(None, wake_tx)?;
        }
        Ok(())
    }

    /// Closes `tab_id` and retires all of its sessions. Returns `true` if 0 tabs remain.
    pub fn close_tab(&mut self, tab_id: TabIdDto) -> bool {
        let Some((idx, tab)) = self.topology.remove_tab(tab_id) else {
            return self.topology.tabs.is_empty();
        };
        for pane in tab.panes {
            self.retire_session(pane.session_id, true);
        }
        if self.topology.active_tab == Some(tab_id) {
            self.topology.active_tab = if self.topology.tabs.is_empty() {
                None
            } else {
                let next_idx = idx.min(self.topology.tabs.len() - 1);
                let next_id = self.topology.tabs[next_idx].id;
                self.clear_tab_unread(next_id);
                Some(next_id)
            };
        }
        if self.topology.tabs.is_empty() {
            self.flush_workspace_state_if_enabled();
            true
        } else {
            self.mark_workspace_state_dirty(Instant::now());
            false
        }
    }

    pub fn close_active_tab(&mut self) -> bool {
        if let Some(active) = self.topology.active_tab {
            self.close_tab(active)
        } else {
            self.topology.tabs.is_empty()
        }
    }

    pub fn activate_tab(&mut self, tab_id: TabIdDto) -> bool {
        if self.topology.tabs.iter().any(|t| t.id == tab_id)
            && self.topology.active_tab != Some(tab_id)
        {
            self.topology.active_tab = Some(tab_id);
            self.clear_tab_unread(tab_id);
            self.mark_workspace_state_dirty(Instant::now());
            true
        } else {
            false
        }
    }

    fn clear_tab_unread(&mut self, tab_id: TabIdDto) -> bool {
        let mut changed = false;
        if let Some(tab) = self.topology.tabs.iter().find(|t| t.id == tab_id) {
            let focused_pane = tab.focused_pane;
            for pane in &tab.panes {
                if let Some(session) = self.sessions.get_mut(&pane.session_id) {
                    if session.unread {
                        session.unread = false;
                        changed = true;
                    }
                    changed |= session.clear_pending_status();
                    if pane.id == focused_pane {
                        changed |= session.clear_attention();
                    }
                }
            }
        }
        changed
    }

    pub(super) fn clear_tab_pending_status(&mut self, tab_id: TabIdDto) -> bool {
        let mut changed = false;
        if let Some(tab) = self.topology.tabs.iter().find(|t| t.id == tab_id) {
            for pane in &tab.panes {
                if let Some(session) = self.sessions.get_mut(&pane.session_id) {
                    changed |= session.clear_pending_status();
                }
            }
        }
        changed
    }

    pub fn clear_active_tab_pending_status(&mut self) -> bool {
        let Some(active_tab) = self.topology.active_tab else {
            return false;
        };
        self.clear_tab_pending_status(active_tab)
    }

    pub fn clear_active_pane_attention(&mut self) -> bool {
        let Some(sid) = self.topology.active_session_id() else {
            return false;
        };
        self.sessions
            .get_mut(&sid)
            .is_some_and(ServerSession::clear_attention)
    }

    /// Focuses the pane owning `session_id`, expanding a collapsed group if needed,
    /// and clears its `unread` and `needs_attention` flags.
    pub fn focus_session(&mut self, session_id: SessionIdDto) -> bool {
        let Some(tab_idx) = self.topology.find_tab_index_by_session(session_id) else {
            return false;
        };
        let (tab_id, group_id, tab_changed) = {
            let tab = &mut self.topology.tabs[tab_idx];
            let Some(pane) = tab.panes.iter().find(|p| p.session_id == session_id) else {
                return false;
            };
            let mut changed =
                self.topology.active_tab != Some(tab.id) || tab.focused_pane != pane.id;
            if let Some(max_pane) = tab.maximized_pane
                && max_pane != pane.id
            {
                tab.maximized_pane = None;
                changed = true;
            }
            tab.focused_pane = pane.id;
            (tab.id, tab.group_id, changed)
        };
        let (expanded_group, expanded_persistent) =
            self.topology.expand_group_if_collapsed(group_id);
        let mut topology_changed = tab_changed || expanded_group;
        self.topology.active_tab = Some(tab_id);
        topology_changed |= self.clear_tab_unread(tab_id);
        if expanded_persistent {
            self.sync_persisted_groups();
        }
        if tab_changed || expanded_group {
            self.mark_workspace_state_dirty(Instant::now());
        }
        topology_changed
    }

    /// Cycles focus to the next pending-attention pane in tab-rail + pre-order pane order,
    /// auto-expanding collapsed groups and clearing that pane's attention flag.
    pub fn next_attention_pane(&mut self) -> bool {
        let mut ordered = Vec::new();
        for tab in &self.topology.tabs {
            for pane in &tab.panes {
                ordered.push((tab.id, pane.id, pane.session_id));
            }
        }
        if ordered.is_empty() {
            return false;
        }

        let current_idx = self.topology.active_tab.and_then(|active_tab| {
            let focused_pane = self
                .topology
                .tabs
                .iter()
                .find(|t| t.id == active_tab)
                .map(|t| t.focused_pane)?;
            ordered
                .iter()
                .position(|&(tid, pid, _)| tid == active_tab && pid == focused_pane)
        });
        let start = current_idx.map_or(0, |idx| (idx + 1) % ordered.len());
        let target = (0..ordered.len())
            .map(|offset| ordered[(start + offset) % ordered.len()])
            .find(|&(_, _, sid)| self.sessions.get(&sid).is_some_and(|s| s.needs_attention));
        let Some((_, _, target_session)) = target else {
            return false;
        };
        self.focus_session(target_session)
    }

    pub fn execute_tab_action(
        &mut self,
        action: TabActionDto,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<(bool, bool)> {
        // Returns (topology_changed, last_tab_closed)
        match action {
            TabActionDto::New => {
                let active_group = self.topology.active_tab_group();
                let _ = self.create_tab_in_group(active_group, None, wake_tx)?;
                Ok((true, false))
            }
            TabActionDto::NewInGroup(group_id) => {
                let _ = self.create_tab_in_group(Some(group_id), None, wake_tx)?;
                Ok((true, false))
            }
            TabActionDto::Close(id) => {
                if self.topology.tabs.iter().any(|t| t.id == id && t.pinned) {
                    return Ok((false, false));
                }
                let before = self.topology.tabs.len();
                let empty = self.close_tab(id);
                Ok((self.topology.tabs.len() != before, empty))
            }
            TabActionDto::ForceClose(id) => {
                let before = self.topology.tabs.len();
                let empty = self.close_tab(id);
                Ok((self.topology.tabs.len() != before, empty))
            }
            TabActionDto::CloseActive => {
                if self.topology.active_tab.is_some_and(|active_id| {
                    self.topology
                        .tabs
                        .iter()
                        .any(|t| t.id == active_id && t.pinned)
                }) {
                    return Ok((false, false));
                }
                let before = self.topology.tabs.len();
                let empty = self.close_active_tab();
                Ok((self.topology.tabs.len() != before, empty))
            }
            TabActionDto::SetTitle { tab_id, title } => {
                let normalized = title.as_deref().and_then(normalize_tab_title);
                let Some(tab) = self.topology.tabs.iter_mut().find(|t| t.id == tab_id) else {
                    return Ok((false, false));
                };
                if tab.custom_title == normalized {
                    return Ok((false, false));
                }
                tab.custom_title = normalized;
                self.mark_workspace_state_dirty(Instant::now());
                Ok((true, false))
            }
            TabActionDto::SetColorTag { tab_id, color_tag } => {
                let Some(tab) = self.topology.tabs.iter_mut().find(|t| t.id == tab_id) else {
                    return Ok((false, false));
                };
                if tab.group_id.is_some() || tab.color_tag == color_tag {
                    return Ok((false, false));
                }
                tab.color_tag = color_tag;
                self.mark_workspace_state_dirty(Instant::now());
                Ok((true, false))
            }
            TabActionDto::SetPinned { tab_id, pinned } => {
                let changed = self.topology.set_tab_pinned(tab_id, pinned);
                if changed {
                    self.mark_workspace_state_dirty(Instant::now());
                }
                Ok((changed, false))
            }
            TabActionDto::Activate(id) => Ok((self.activate_tab(id), false)),
            TabActionDto::Next => {
                if self.topology.tabs.len() <= 1 {
                    return Ok((false, false));
                }
                let idx = self
                    .topology
                    .active_tab
                    .and_then(|id| self.topology.tabs.iter().position(|t| t.id == id))
                    .unwrap_or(0);
                let next_id = self.topology.tabs[(idx + 1) % self.topology.tabs.len()].id;
                Ok((self.activate_tab(next_id), false))
            }
            TabActionDto::Previous => {
                if self.topology.tabs.len() <= 1 {
                    return Ok((false, false));
                }
                let idx = self
                    .topology
                    .active_tab
                    .and_then(|id| self.topology.tabs.iter().position(|t| t.id == id))
                    .unwrap_or(0);
                let prev_idx = if idx == 0 {
                    self.topology.tabs.len() - 1
                } else {
                    idx - 1
                };
                let prev_id = self.topology.tabs[prev_idx].id;
                Ok((self.activate_tab(prev_id), false))
            }
            TabActionDto::Numeric(index) => {
                if index == 0 {
                    return Ok((false, false));
                }
                let zero_based = usize::from(index - 1);
                if let Some(tab) = self.topology.tabs.get(zero_based) {
                    let id = tab.id;
                    Ok((self.activate_tab(id), false))
                } else {
                    Ok((false, false))
                }
            }
        }
    }

    pub fn topology(&self) -> WorkspaceTopologyDto {
        let groups = self
            .topology
            .groups
            .iter()
            .map(ServerTabGroup::to_dto)
            .collect();
        let rail_order = self.topology.effective_rail_order();
        let tabs = self
            .topology
            .tabs
            .iter()
            .map(|tab| {
                let summary = self.tab_status_summary(tab);
                TabSummaryDto {
                    id: tab.id,
                    group_id: tab.group_id,
                    title: summary.title,
                    custom_title: tab.custom_title.clone(),
                    color_tag: tab.color_tag,
                    pinned: tab.pinned,
                    focused_pane: tab.focused_pane,
                    maximized_pane: tab.maximized_pane,
                    unread: summary.unread,
                    command_status: summary.command_status,
                    command_duration_ms: summary.command_duration_ms,
                    progress: summary.progress,
                    program_status: summary.program_status,
                    pending_command_status: summary.pending_command_status,
                    pending_program_status: summary.pending_program_status,
                    needs_attention: summary.needs_attention,
                    broadcast_input: tab.broadcast_input,
                    tree: tab.tree.to_dto(
                        &|session_id| {
                            self.sessions.get(&session_id).is_some_and(|session| {
                                super::path_escape::is_ssh_program(
                                    session
                                        .terminal
                                        .launch_provenance()
                                        .and_then(|p| p.program.to_str()),
                                )
                            })
                        },
                        &|session_id| {
                            self.sessions
                                .get(&session_id)
                                .and_then(|session| session.exit_state)
                        },
                    ),
                }
            })
            .collect();
        let scratchpad = self
            .topology
            .scratchpad_session
            .and_then(|sid| self.sessions.get(&sid))
            .map(|session| ScratchpadSummaryDto {
                session_id: session.id,
                title: session.title.clone(),
                unread: session.unread,
                command_status: session.effective_command_status(),
                command_duration_ms: session.effective_command_duration_ms(),
                progress: session.progress,
                program_status: session.program_status,
                needs_attention: session.needs_attention,
            });
        WorkspaceTopologyDto {
            groups,
            rail_order,
            tabs,
            active_tab: self.topology.active_tab,
            scratchpad,
        }
    }
}
