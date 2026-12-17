//! Server workspace tab and pane layout tree operations.

use std::sync::mpsc;

use anyhow::{Result, anyhow};
use harbor_ipc::protocol::{
    CommandStatusDto, PaneActionDto, PaneIdDto, PaneNodeDto, SessionIdDto, SplitAxisDto,
    TabActionDto, TabIdDto, TabSummaryDto, WorkspaceTopologyDto,
};
use harbor_pty::ShellCommand;
use harbor_terminal::TerminalSize;

use super::{DEFAULT_COLS, DEFAULT_ROWS, ServerPane, ServerTab, ServerWorkspace};
use crate::runtime::ServerControl;

impl ServerWorkspace {
    /// Creates a new tab running the configured default shell (or `override_command`).
    pub fn create_tab(
        &mut self,
        override_command: Option<&ShellCommand>,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<(TabIdDto, SessionIdDto)> {
        let size = self.active_tab_session_size().unwrap_or(TerminalSize {
            rows: DEFAULT_ROWS,
            cols: DEFAULT_COLS,
        });
        let cmd = override_command
            .cloned()
            .unwrap_or_else(|| self.default_shell_command());
        let session_id = self.spawn_session(size, &cmd, wake_tx)?;
        let tab_id = self.alloc_tab_id();
        let pane_id = self.alloc_pane_id();

        self.tabs.push(ServerTab {
            id: tab_id,
            focused_pane: pane_id,
            maximized_pane: None,
            tree: PaneNodeDto::Leaf {
                pane_id,
                session_id,
            },
            panes: vec![ServerPane {
                id: pane_id,
                session_id,
            }],
        });
        self.active_tab = Some(tab_id);
        Ok((tab_id, session_id))
    }

    pub(super) fn active_tab_session_size(&self) -> Option<TerminalSize> {
        let sid = self.active_session_id()?;
        self.sessions.get(&sid).map(|s| s.size)
    }

    pub(super) fn active_session_id(&self) -> Option<SessionIdDto> {
        let tab_id = self.active_tab?;
        let tab = self.tabs.iter().find(|t| t.id == tab_id)?;
        let pane = tab.panes.iter().find(|p| p.id == tab.focused_pane)?;
        Some(pane.session_id)
    }

    /// Ensures at least one tab exists; used when attaching to a 0-session server.
    pub fn ensure_default_tab(&mut self, wake_tx: &mpsc::Sender<ServerControl>) -> Result<()> {
        if self.tabs.is_empty() {
            let _ = self.create_tab(None, wake_tx)?;
        }
        Ok(())
    }

    /// Closes `tab_id` and retires all of its sessions. Returns `true` if 0 tabs remain.
    pub fn close_tab(&mut self, tab_id: TabIdDto) -> bool {
        let Some(idx) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return self.tabs.is_empty();
        };
        let tab = self.tabs.remove(idx);
        for pane in tab.panes {
            if let Some(mut session) = self.sessions.remove(&pane.session_id) {
                session.retire();
            }
        }
        if self.active_tab == Some(tab_id) {
            self.active_tab = if self.tabs.is_empty() {
                None
            } else {
                let next_idx = idx.min(self.tabs.len() - 1);
                let next_id = self.tabs[next_idx].id;
                self.clear_tab_unread(next_id);
                Some(next_id)
            };
        }
        self.tabs.is_empty()
    }

    pub fn close_active_tab(&mut self) -> bool {
        if let Some(active) = self.active_tab {
            self.close_tab(active)
        } else {
            self.tabs.is_empty()
        }
    }

    pub fn activate_tab(&mut self, tab_id: TabIdDto) -> bool {
        if self.tabs.iter().any(|t| t.id == tab_id) && self.active_tab != Some(tab_id) {
            self.active_tab = Some(tab_id);
            self.clear_tab_unread(tab_id);
            true
        } else {
            false
        }
    }

    fn clear_tab_unread(&mut self, tab_id: TabIdDto) {
        if let Some(tab) = self.tabs.iter().find(|t| t.id == tab_id) {
            for pane in &tab.panes {
                if let Some(session) = self.sessions.get_mut(&pane.session_id) {
                    session.unread = false;
                }
            }
        }
    }

    pub fn execute_tab_action(
        &mut self,
        action: TabActionDto,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<(bool, bool)> {
        // Returns (topology_changed, last_tab_closed)
        match action {
            TabActionDto::New => {
                let _ = self.create_tab(None, wake_tx)?;
                Ok((true, false))
            }
            TabActionDto::Close(id) => {
                let before = self.tabs.len();
                let empty = self.close_tab(id);
                Ok((self.tabs.len() != before, empty))
            }
            TabActionDto::CloseActive => {
                let before = self.tabs.len();
                let empty = self.close_active_tab();
                Ok((self.tabs.len() != before, empty))
            }
            TabActionDto::Activate(id) => Ok((self.activate_tab(id), false)),
            TabActionDto::Next => {
                if self.tabs.len() <= 1 {
                    return Ok((false, false));
                }
                let idx = self
                    .active_tab
                    .and_then(|id| self.tabs.iter().position(|t| t.id == id))
                    .unwrap_or(0);
                let next_id = self.tabs[(idx + 1) % self.tabs.len()].id;
                Ok((self.activate_tab(next_id), false))
            }
            TabActionDto::Previous => {
                if self.tabs.len() <= 1 {
                    return Ok((false, false));
                }
                let idx = self
                    .active_tab
                    .and_then(|id| self.tabs.iter().position(|t| t.id == id))
                    .unwrap_or(0);
                let prev_idx = if idx == 0 {
                    self.tabs.len() - 1
                } else {
                    idx - 1
                };
                let prev_id = self.tabs[prev_idx].id;
                Ok((self.activate_tab(prev_id), false))
            }
            TabActionDto::Numeric(index) => {
                if index == 0 {
                    return Ok((false, false));
                }
                let zero_based = usize::from(index - 1);
                if let Some(tab) = self.tabs.get(zero_based) {
                    let id = tab.id;
                    Ok((self.activate_tab(id), false))
                } else {
                    Ok((false, false))
                }
            }
        }
    }

    pub fn execute_pane_action(
        &mut self,
        action: PaneActionDto,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<(bool, bool)> {
        let Some(active_id) = self.active_tab else {
            return Ok((false, false));
        };
        match action {
            PaneActionDto::SplitHorizontal | PaneActionDto::SplitVertical => {
                let axis = match action {
                    PaneActionDto::SplitHorizontal => SplitAxisDto::Horizontal,
                    PaneActionDto::SplitVertical => SplitAxisDto::Vertical,
                    _ => unreachable!(),
                };
                let (source_pane, source_session_id, size) = {
                    let tab = self
                        .tabs
                        .iter()
                        .find(|t| t.id == active_id)
                        .ok_or_else(|| anyhow!("active tab missing"))?;
                    let pane = tab
                        .panes
                        .iter()
                        .find(|p| p.id == tab.focused_pane)
                        .ok_or_else(|| anyhow!("focused pane missing"))?;
                    let size = self
                        .sessions
                        .get(&pane.session_id)
                        .map(|s| s.size)
                        .unwrap_or(TerminalSize {
                            rows: DEFAULT_ROWS,
                            cols: DEFAULT_COLS,
                        });
                    (tab.focused_pane, pane.session_id, size)
                };
                let (cmd, _pinned_dir) = self.resolve_split_command(source_session_id);
                let new_session = self.spawn_session(size, &cmd, wake_tx)?;
                let new_pane = self.alloc_pane_id();
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == active_id) {
                    if !split_tree(&mut tab.tree, source_pane, new_pane, new_session, axis) {
                        if let Some(mut session) = self.sessions.remove(&new_session) {
                            session.retire();
                        }
                        return Err(anyhow!("failed to split focused pane"));
                    }
                    tab.panes.push(ServerPane {
                        id: new_pane,
                        session_id: new_session,
                    });
                    tab.focused_pane = new_pane;
                    tab.maximized_pane = None;
                }
                Ok((true, false))
            }
            PaneActionDto::Close => {
                let Some(tab_idx) = self.tabs.iter().position(|t| t.id == active_id) else {
                    return Ok((false, false));
                };
                let focused = self.tabs[tab_idx].focused_pane;
                let session_id = self.tabs[tab_idx]
                    .panes
                    .iter()
                    .find(|p| p.id == focused)
                    .map(|p| p.session_id);
                let Some(session_id) = session_id else {
                    return Ok((false, false));
                };
                let (removed, last_closed) = self.remove_session_pane(session_id);
                Ok((removed, last_closed))
            }
            PaneActionDto::Next | PaneActionDto::Previous => {
                let Some(tab) = self.tabs.iter_mut().find(|t| t.id == active_id) else {
                    return Ok((false, false));
                };
                if tab.panes.len() <= 1 {
                    return Ok((false, false));
                }
                let cur = tab
                    .panes
                    .iter()
                    .position(|p| p.id == tab.focused_pane)
                    .unwrap_or(0);
                let next = if matches!(action, PaneActionDto::Next) {
                    (cur + 1) % tab.panes.len()
                } else if cur == 0 {
                    tab.panes.len() - 1
                } else {
                    cur - 1
                };
                tab.focused_pane = tab.panes[next].id;
                Ok((true, false))
            }
            PaneActionDto::Maximize => {
                let Some(tab) = self.tabs.iter_mut().find(|t| t.id == active_id) else {
                    return Ok((false, false));
                };
                if tab.panes.len() <= 1 {
                    return Ok((false, false));
                }
                tab.maximized_pane = if tab.maximized_pane.is_some() {
                    None
                } else {
                    Some(tab.focused_pane)
                };
                Ok((true, false))
            }
        }
    }

    pub fn remove_session_pane(&mut self, session_id: SessionIdDto) -> (bool, bool) {
        let Some(tab_idx) = self
            .tabs
            .iter()
            .position(|t| t.panes.iter().any(|p| p.session_id == session_id))
        else {
            return (false, self.tabs.is_empty());
        };
        if let Some(mut session) = self.sessions.remove(&session_id) {
            session.retire();
        }
        let tab = &mut self.tabs[tab_idx];
        let Some(pane_idx) = tab.panes.iter().position(|p| p.session_id == session_id) else {
            return (false, self.tabs.is_empty());
        };
        let removed_pane = tab.panes.remove(pane_idx);
        if tab.panes.is_empty() {
            let tab_id = tab.id;
            let last_closed = self.close_tab(tab_id);
            return (true, last_closed);
        }
        if let Some(new_tree) = remove_from_tree(tab.tree.clone(), removed_pane.id) {
            tab.tree = new_tree;
        }
        if tab.focused_pane == removed_pane.id {
            tab.focused_pane = tab.panes[pane_idx.min(tab.panes.len() - 1)].id;
        }
        if tab.maximized_pane == Some(removed_pane.id) {
            tab.maximized_pane = None;
        }
        (true, false)
    }

    pub fn topology(&self) -> WorkspaceTopologyDto {
        let tabs = self
            .tabs
            .iter()
            .map(|tab| {
                let focused_session = tab
                    .panes
                    .iter()
                    .find(|p| p.id == tab.focused_pane)
                    .and_then(|p| self.sessions.get(&p.session_id));
                let title = focused_session
                    .map(|s| s.title.clone())
                    .unwrap_or_else(|| "Harbor".to_owned());
                let working_directory = focused_session
                    .and_then(|s| s.working_directory.as_ref().map(|m| m.path().to_owned()));
                let command_status = focused_session.and_then(|s| {
                    s.terminal
                        .latest_command_status()
                        .map(CommandStatusDto::from)
                        .or(s.command_status)
                });
                let unread = tab
                    .panes
                    .iter()
                    .any(|p| self.sessions.get(&p.session_id).is_some_and(|s| s.unread));
                TabSummaryDto {
                    id: tab.id,
                    title,
                    focused_pane: tab.focused_pane,
                    maximized_pane: tab.maximized_pane,
                    unread,
                    working_directory,
                    command_status,
                    tree: tab.tree.clone(),
                }
            })
            .collect();
        WorkspaceTopologyDto {
            tabs,
            active_tab: self.active_tab,
        }
    }

    pub fn active_window_title(&self) -> String {
        let topology = self.topology();
        if let Some(active) = topology.active_tab
            && let Some(tab) = topology.tabs.iter().find(|t| t.id == active)
        {
            return format!("{} — Harbor", tab.title);
        }
        "Harbor".to_owned()
    }
}

pub(super) fn split_tree(
    node: &mut PaneNodeDto,
    source: PaneIdDto,
    target: PaneIdDto,
    target_session: SessionIdDto,
    axis: SplitAxisDto,
) -> bool {
    match node {
        PaneNodeDto::Leaf { pane_id, .. } if *pane_id == source => {
            let first = Box::new(node.clone());
            let second = Box::new(PaneNodeDto::Leaf {
                pane_id: target,
                session_id: target_session,
            });
            *node = PaneNodeDto::Split {
                axis,
                ratio: 0.5,
                first,
                second,
            };
            true
        }
        PaneNodeDto::Leaf { .. } => false,
        PaneNodeDto::Split { first, second, .. } => {
            split_tree(first, source, target, target_session, axis)
                || split_tree(second, source, target, target_session, axis)
        }
    }
}

fn remove_from_tree(node: PaneNodeDto, target: PaneIdDto) -> Option<PaneNodeDto> {
    match node {
        PaneNodeDto::Leaf { pane_id, .. } => (pane_id != target).then_some(node),
        PaneNodeDto::Split {
            axis,
            ratio,
            first,
            second,
        } => match (
            remove_from_tree(*first, target),
            remove_from_tree(*second, target),
        ) {
            (Some(first), Some(second)) => Some(PaneNodeDto::Split {
                axis,
                ratio,
                first: Box::new(first),
                second: Box::new(second),
            }),
            (first, second) => first.or(second),
        },
    }
}
