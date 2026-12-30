//! Server workspace pane splitting, layout manipulation, and pane removal actions.

use std::sync::mpsc;
use std::time::Instant;

use anyhow::{Result, anyhow};
use harbor_config::ProfileId;
use harbor_ipc::protocol::{PaneActionDto, PaneIdDto, SessionIdDto, SplitAxisDto, TabIdDto};
use harbor_pty::ShellCommand;
use harbor_terminal::TerminalSize;

use super::pane_tree::{
    apply_layout_preset, dock_pane, preset_supports_pane_count, resize_split_direction,
    select_directional_pane, set_split_ratio,
};
use super::{DEFAULT_COLS, DEFAULT_ROWS, ServerTab, ServerWorkspace};
use crate::runtime::ServerControl;

pub(super) struct SplitSpec<'a> {
    pub(super) tab_id: TabIdDto,
    pub(super) target_pane: PaneIdDto,
    pub(super) axis: SplitAxisDto,
    pub(super) cmd: &'a ShellCommand,
    pub(super) profile_id: Option<ProfileId>,
    pub(super) size: TerminalSize,
}

impl ServerWorkspace {
    pub(super) fn split_active_pane_with_profile(
        &mut self,
        active_id: TabIdDto,
        axis: SplitAxisDto,
        cmd: &ShellCommand,
        profile_id: Option<ProfileId>,
        size: TerminalSize,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<()> {
        let target_pane = self
            .topology
            .tabs
            .iter()
            .find(|t| t.id == active_id)
            .map(|t| t.focused_pane)
            .ok_or_else(|| anyhow!("active tab missing"))?;
        let _ = self.split_pane_with_profile(
            SplitSpec {
                tab_id: active_id,
                target_pane,
                axis,
                cmd,
                profile_id,
                size,
            },
            wake_tx,
        )?;
        Ok(())
    }

    pub(super) fn split_pane_with_profile(
        &mut self,
        spec: SplitSpec<'_>,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<(PaneIdDto, SessionIdDto)> {
        let SplitSpec {
            tab_id,
            target_pane,
            axis,
            cmd,
            profile_id,
            size,
        } = spec;
        if !self
            .topology
            .tabs
            .iter()
            .any(|t| t.id == tab_id && t.panes.iter().any(|p| p.id == target_pane))
        {
            return Err(anyhow!("pane {} does not exist", target_pane.0));
        }
        let new_pane = self.topology.alloc_pane_id();
        let new_session =
            self.spawn_session_with_profile(size, cmd, profile_id, Some(new_pane), wake_tx)?;
        let Some(tab) = self.topology.tabs.iter_mut().find(|t| t.id == tab_id) else {
            self.retire_session(new_session, true);
            return Err(anyhow!("tab {} missing", tab_id.0));
        };
        if !tab.split_pane(target_pane, new_pane, new_session, axis) {
            self.retire_session(new_session, true);
            return Err(anyhow!("failed to split pane {}", target_pane.0));
        }
        self.mark_workspace_state_dirty(Instant::now());
        Ok((new_pane, new_session))
    }

    pub fn execute_pane_action(
        &mut self,
        action: PaneActionDto,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<(bool, bool)> {
        let is_broadcast_toggle = matches!(action, PaneActionDto::ToggleBroadcastInput);
        let is_close = matches!(action, PaneActionDto::Close | PaneActionDto::ClosePane(_));
        let is_split = matches!(
            action,
            PaneActionDto::SplitHorizontal | PaneActionDto::SplitVertical
        );
        let (changed, last_closed) = self.execute_pane_action_inner(action, wake_tx)?;
        if changed && !is_broadcast_toggle && !is_close && !is_split {
            self.mark_workspace_state_dirty(Instant::now());
        }
        Ok((changed, last_closed))
    }

    fn execute_pane_action_inner(
        &mut self,
        action: PaneActionDto,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<(bool, bool)> {
        let Some(active_id) = self.topology.active_tab else {
            return Ok((false, false));
        };
        match action {
            PaneActionDto::SplitHorizontal | PaneActionDto::SplitVertical => {
                let axis = match action {
                    PaneActionDto::SplitHorizontal => SplitAxisDto::Horizontal,
                    PaneActionDto::SplitVertical => SplitAxisDto::Vertical,
                    _ => unreachable!(),
                };
                let (source_session_id, size) = {
                    let tab = self
                        .topology
                        .tabs
                        .iter()
                        .find(|t| t.id == active_id)
                        .ok_or_else(|| anyhow!("active tab missing"))?;
                    let source_session_id = tab
                        .focused_session_id()
                        .ok_or_else(|| anyhow!("focused pane missing"))?;
                    let size = self
                        .sessions
                        .get(&source_session_id)
                        .map(|s| s.size)
                        .unwrap_or(TerminalSize {
                            rows: DEFAULT_ROWS,
                            cols: DEFAULT_COLS,
                        });
                    (source_session_id, size)
                };
                let (cmd, _pinned_dir, profile_id) =
                    self.resolve_split_command(source_session_id)?;
                self.split_active_pane_with_profile(
                    active_id, axis, &cmd, profile_id, size, wake_tx,
                )?;
                Ok((true, false))
            }
            PaneActionDto::Close => {
                let Some(session_id) = self
                    .topology
                    .tabs
                    .iter()
                    .find(|t| t.id == active_id)
                    .and_then(ServerTab::focused_session_id)
                else {
                    return Ok((false, false));
                };
                let (removed, last_closed) = self.remove_session_pane(session_id);
                Ok((removed, last_closed))
            }
            PaneActionDto::Next | PaneActionDto::Previous => {
                let Some((tab, _was_maximized)) =
                    self.topology.active_multi_pane_restoring_mut(active_id)
                else {
                    return Ok((false, false));
                };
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
                let sid = tab.panes[next].session_id;
                if let Some(session) = self.sessions.get_mut(&sid) {
                    session.clear_attention();
                }
                Ok((true, false))
            }
            PaneActionDto::Maximize => {
                let Some(tab) = self.topology.tabs.iter_mut().find(|t| t.id == active_id) else {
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
                tab.clear_broadcast_if_single_or_maximized();
                Ok((true, false))
            }
            PaneActionDto::MaximizePane(pane_id) => {
                let Some(tab) = self.topology.tabs.iter_mut().find(|t| t.id == active_id) else {
                    return Ok((false, false));
                };
                if tab.panes.len() <= 1 || !tab.panes.iter().any(|p| p.id == pane_id) {
                    return Ok((false, false));
                }
                if tab.maximized_pane == Some(pane_id) {
                    tab.maximized_pane = None;
                } else {
                    tab.focused_pane = pane_id;
                    tab.maximized_pane = Some(pane_id);
                    if let Some(sid) = tab.focused_session_id()
                        && let Some(session) = self.sessions.get_mut(&sid)
                    {
                        session.clear_attention();
                    }
                }
                tab.clear_broadcast_if_single_or_maximized();
                Ok((true, false))
            }
            PaneActionDto::ClosePane(pane_id) => {
                let Some(session_id) = self
                    .topology
                    .tabs
                    .iter()
                    .find(|t| t.id == active_id)
                    .and_then(|t| t.panes.iter().find(|p| p.id == pane_id))
                    .map(|p| p.session_id)
                else {
                    return Ok((false, false));
                };
                let (removed, last_closed) = self.remove_session_pane(session_id);
                Ok((removed, last_closed))
            }
            PaneActionDto::FocusDirection(dir) => {
                let Some((tab, was_maximized)) =
                    self.topology.active_multi_pane_restoring_mut(active_id)
                else {
                    return Ok((false, false));
                };
                let Some(next_pane) = select_directional_pane(&tab.tree, tab.focused_pane, dir)
                else {
                    return Ok((was_maximized, false));
                };
                if next_pane == tab.focused_pane {
                    return Ok((was_maximized, false));
                }
                tab.focused_pane = next_pane;
                if let Some(sid) = tab.focused_session_id()
                    && let Some(session) = self.sessions.get_mut(&sid)
                {
                    session.clear_attention();
                }
                Ok((true, false))
            }
            PaneActionDto::ResizeDirection {
                direction,
                viewport_size,
            } => {
                let Some((tab, was_maximized)) =
                    self.topology.active_multi_pane_restoring_mut(active_id)
                else {
                    return Ok((false, false));
                };
                let changed = resize_split_direction(
                    &mut tab.tree,
                    tab.focused_pane,
                    direction,
                    viewport_size,
                );
                Ok((changed || was_maximized, false))
            }
            PaneActionDto::SetSplitRatio { path, ratio } => {
                let Some(tab) = self.topology.active_multi_pane_unmaximized_mut(active_id) else {
                    return Ok((false, false));
                };
                let changed = set_split_ratio(&mut tab.tree, &path, ratio);
                Ok((changed, false))
            }
            PaneActionDto::ToggleBroadcastInput => {
                let Some(tab) = self.topology.active_multi_pane_unmaximized_mut(active_id) else {
                    return Ok((false, false));
                };
                tab.broadcast_input = !tab.broadcast_input;
                Ok((true, false))
            }
            PaneActionDto::Focus(pane_id) => {
                let Some(tab) = self.topology.tabs.iter_mut().find(|t| t.id == active_id) else {
                    return Ok((false, false));
                };
                if tab.focused_pane == pane_id || !tab.panes.iter().any(|p| p.id == pane_id) {
                    return Ok((false, false));
                }
                if let Some(maximized) = tab.maximized_pane
                    && maximized != pane_id
                {
                    return Ok((false, false));
                }
                tab.focused_pane = pane_id;
                if let Some(sid) = tab.focused_session_id()
                    && let Some(session) = self.sessions.get_mut(&sid)
                {
                    session.clear_attention();
                }
                Ok((true, false))
            }
            PaneActionDto::SwapPanes { source, target } => {
                if source == target {
                    return Ok((false, false));
                }
                let Some(tab) = self.topology.active_multi_pane_unmaximized_mut(active_id) else {
                    return Ok((false, false));
                };
                if !tab.panes.iter().any(|p| p.id == source)
                    || !tab.panes.iter().any(|p| p.id == target)
                {
                    return Ok((false, false));
                }
                let changed = tab.swap_panes(source, target);
                Ok((changed, false))
            }
            PaneActionDto::DockPane {
                source,
                target,
                side,
            } => {
                if source == target {
                    return Ok((false, false));
                }
                let Some(tab) = self.topology.active_multi_pane_unmaximized_mut(active_id) else {
                    return Ok((false, false));
                };
                let Some(source_session) = tab
                    .panes
                    .iter()
                    .find(|p| p.id == source)
                    .map(|p| p.session_id)
                else {
                    return Ok((false, false));
                };
                if !tab.panes.iter().any(|p| p.id == target) {
                    return Ok((false, false));
                }
                let Some(next_tree) =
                    dock_pane(tab.tree.clone(), source, source_session, target, side)
                else {
                    return Ok((false, false));
                };
                tab.replace_tree(next_tree);
                Ok((true, false))
            }
            PaneActionDto::ApplyLayoutPreset {
                preset,
                anchor_pane,
            } => {
                let Some(tab) = self.topology.tabs.iter_mut().find(|t| t.id == active_id) else {
                    return Ok((false, false));
                };
                if !preset_supports_pane_count(preset, tab.panes.len()) {
                    return Ok((false, false));
                }
                let Some(next_tree) =
                    apply_layout_preset(&tab.tree, preset, tab.focused_pane, anchor_pane)
                else {
                    return Ok((false, false));
                };
                let was_maximized = tab.maximized_pane.take().is_some();
                let tree_changed = next_tree != tab.tree;
                if tree_changed {
                    tab.replace_tree(next_tree);
                }
                Ok((tree_changed || was_maximized, false))
            }
            PaneActionDto::DetachPaneToNewTab {
                pane,
                group_id,
                index,
            } => {
                if let Some(gid) = group_id
                    && !self.topology.groups.iter().any(|g| g.id == gid)
                {
                    return Ok((false, false));
                }
                let Some(source_idx) = self.topology.tabs.iter().position(|t| t.id == active_id)
                else {
                    return Ok((false, false));
                };
                if self.topology.tabs[source_idx].panes.len() <= 1
                    || self.topology.tabs[source_idx].maximized_pane.is_some()
                {
                    return Ok((false, false));
                }
                let Some(moved_pane) = self.topology.tabs[source_idx].remove_pane(pane) else {
                    return Ok((false, false));
                };
                let moved_session_id = moved_pane.session_id;

                let new_tab_id = self.topology.alloc_tab_id();
                let (_, expanded_persistent) = self.topology.expand_group_if_collapsed(group_id);
                let new_tab =
                    ServerTab::single(new_tab_id, group_id, moved_pane.id, moved_session_id);
                self.topology.insert_tab_at(new_tab, group_id, index);
                if expanded_persistent {
                    self.sync_persisted_groups();
                }
                self.topology.active_tab = Some(new_tab_id);
                if let Some(session) = self.sessions.get_mut(&moved_session_id) {
                    session.clear_attention();
                }
                Ok((true, false))
            }
            PaneActionDto::MergePaneIntoTab { pane, target_tab } => {
                if target_tab == active_id {
                    return Ok((false, false));
                }
                let Some(source_idx) = self.topology.tabs.iter().position(|t| t.id == active_id)
                else {
                    return Ok((false, false));
                };
                let Some(target_idx) = self.topology.tabs.iter().position(|t| t.id == target_tab)
                else {
                    return Ok((false, false));
                };
                if self.topology.tabs[source_idx].panes.len() <= 1
                    || self.topology.tabs[source_idx].maximized_pane.is_some()
                {
                    return Ok((false, false));
                }
                let Some(moved_pane) = self.topology.tabs[source_idx].remove_pane(pane) else {
                    return Ok((false, false));
                };

                let target_group = self.topology.tabs[target_idx].group_id;
                let (_, expanded_persistent) =
                    self.topology.expand_group_if_collapsed(target_group);
                let target = &mut self.topology.tabs[target_idx];
                // Auto-restore target tab if maximized before splitting horizontally beside its focused pane.
                let anchor = target.focused_pane;
                target.split_pane(
                    anchor,
                    moved_pane.id,
                    moved_pane.session_id,
                    SplitAxisDto::Horizontal,
                );

                if expanded_persistent {
                    self.sync_persisted_groups();
                }
                self.topology.active_tab = Some(target_tab);
                if let Some(session) = self.sessions.get_mut(&moved_pane.session_id) {
                    session.clear_attention();
                }
                Ok((true, false))
            }
        }
    }

    pub fn remove_session_pane(&mut self, session_id: SessionIdDto) -> (bool, bool) {
        if self.topology.scratchpad_session == Some(session_id) {
            self.topology.scratchpad_session = None;
            self.retire_session(session_id, true);
            return (true, false);
        }
        let Some(tab_idx) = self
            .topology
            .tabs
            .iter()
            .position(|t| t.panes.iter().any(|p| p.session_id == session_id))
        else {
            return (false, self.topology.tabs.is_empty());
        };
        self.retire_session(session_id, true);
        let tab = &mut self.topology.tabs[tab_idx];
        let Some(pane_id) = tab
            .panes()
            .iter()
            .find(|p| p.session_id == session_id)
            .map(|p| p.id)
        else {
            return (false, self.topology.tabs.is_empty());
        };
        let Some(_removed_pane) = tab.remove_pane(pane_id) else {
            return (false, self.topology.tabs.is_empty());
        };
        if tab.panes().is_empty() {
            let tab_id = tab.id;
            let last_closed = self.close_tab(tab_id);
            return (true, last_closed);
        }
        self.mark_workspace_state_dirty(Instant::now());
        (true, false)
    }
}
