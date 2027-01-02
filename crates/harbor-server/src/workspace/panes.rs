//! Server workspace pane splitting, layout manipulation, and pane removal actions.

use std::sync::mpsc;
use std::time::Instant;

use anyhow::{Result, anyhow};
use harbor_config::ProfileId;
use harbor_ipc::protocol::{PaneActionDto, PaneIdDto, SessionIdDto, SplitAxisDto, TabIdDto};
use harbor_pty::ShellCommand;
use harbor_terminal::TerminalSize;

use super::pane_tree::{
    apply_layout_preset, dock_pane, preset_supports_pane_count, select_directional_pane,
};
use super::{DEFAULT_COLS, DEFAULT_ROWS, ServerWorkspace};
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
        let Some(active_id) = self.topology.active_tab else {
            return Ok((false, false));
        };
        let (mutation, last_closed) = match action {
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
                // `split_active_pane_with_profile` already marks workspace state dirty.
                (
                    super::topology_state::TopologyMutation::changed_transient(),
                    false,
                )
            }
            PaneActionDto::Close => {
                let Some(tab) = self.topology.tabs.iter().find(|t| t.id == active_id) else {
                    return Ok((false, false));
                };
                if tab.pinned && tab.panes.len() <= 1 {
                    return Ok((false, false));
                }
                let Some(session_id) = tab.focused_session_id() else {
                    return Ok((false, false));
                };
                let (removed, last_closed) = self.remove_session_pane(session_id);
                return Ok((removed, last_closed));
            }
            PaneActionDto::ClosePane(pane_id) => {
                let Some(tab) = self.topology.tabs.iter().find(|t| t.id == active_id) else {
                    return Ok((false, false));
                };
                if tab.pinned && tab.panes.len() <= 1 {
                    return Ok((false, false));
                }
                let Some(session_id) = tab
                    .panes
                    .iter()
                    .find(|p| p.id == pane_id)
                    .map(|p| p.session_id)
                else {
                    return Ok((false, false));
                };
                let (removed, last_closed) = self.remove_session_pane(session_id);
                return Ok((removed, last_closed));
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
                (
                    super::topology_state::TopologyMutation {
                        changed: true,
                        dirty_workspace_state: true,
                        sync_persisted_groups: false,
                        newly_focused_session: Some(tab.panes[next].session_id),
                    },
                    false,
                )
            }
            PaneActionDto::Maximize => {
                let Some(tab) = self.topology.tabs.iter_mut().find(|t| t.id == active_id) else {
                    return Ok((false, false));
                };
                let changed = tab.toggle_maximize();
                (
                    super::topology_state::TopologyMutation::changed_if_dirty(changed),
                    false,
                )
            }
            PaneActionDto::MaximizePane(pane_id) => {
                let Some(tab) = self.topology.tabs.iter_mut().find(|t| t.id == active_id) else {
                    return Ok((false, false));
                };
                let (changed, newly_focused_session) = tab.maximize_pane(pane_id);
                (
                    super::topology_state::TopologyMutation {
                        changed,
                        dirty_workspace_state: changed,
                        sync_persisted_groups: false,
                        newly_focused_session,
                    },
                    false,
                )
            }
            PaneActionDto::FocusDirection(dir) => {
                let Some((tab, was_maximized)) =
                    self.topology.active_multi_pane_restoring_mut(active_id)
                else {
                    return Ok((false, false));
                };
                let Some(next_pane) = select_directional_pane(&tab.tree, tab.focused_pane, dir)
                else {
                    return Ok((
                        self.apply_topology_mutation(
                            super::topology_state::TopologyMutation::changed_if_dirty(
                                was_maximized,
                            ),
                        ),
                        false,
                    ));
                };
                if next_pane == tab.focused_pane {
                    return Ok((
                        self.apply_topology_mutation(
                            super::topology_state::TopologyMutation::changed_if_dirty(
                                was_maximized,
                            ),
                        ),
                        false,
                    ));
                }
                tab.focused_pane = next_pane;
                (
                    super::topology_state::TopologyMutation {
                        changed: true,
                        dirty_workspace_state: true,
                        sync_persisted_groups: false,
                        newly_focused_session: tab.focused_session_id(),
                    },
                    false,
                )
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
                let changed = tab.resize_split_direction(direction, viewport_size);
                (
                    super::topology_state::TopologyMutation::changed_if_dirty(
                        changed || was_maximized,
                    ),
                    false,
                )
            }
            PaneActionDto::SetSplitRatio { path, ratio } => {
                let Some(tab) = self.topology.active_multi_pane_unmaximized_mut(active_id) else {
                    return Ok((false, false));
                };
                let changed = tab.set_split_ratio(&path, ratio);
                (
                    super::topology_state::TopologyMutation::changed_if_dirty(changed),
                    false,
                )
            }
            PaneActionDto::ToggleBroadcastInput => {
                let Some(tab) = self.topology.active_multi_pane_unmaximized_mut(active_id) else {
                    return Ok((false, false));
                };
                tab.toggle_broadcast_input();
                (
                    super::topology_state::TopologyMutation::changed_transient(),
                    false,
                )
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
                (
                    super::topology_state::TopologyMutation {
                        changed: true,
                        dirty_workspace_state: true,
                        sync_persisted_groups: false,
                        newly_focused_session: tab.focused_session_id(),
                    },
                    false,
                )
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
                (
                    super::topology_state::TopologyMutation::changed_if_dirty(changed),
                    false,
                )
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
                (
                    super::topology_state::TopologyMutation::changed_dirty(),
                    false,
                )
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
                (
                    super::topology_state::TopologyMutation::changed_if_dirty(
                        tree_changed || was_maximized,
                    ),
                    false,
                )
            }
            PaneActionDto::DetachPaneToNewTab {
                pane,
                group_id,
                index,
            } => (
                self.topology
                    .detach_pane_to_new_tab(active_id, pane, group_id, index),
                false,
            ),
            PaneActionDto::MergePaneIntoTab { pane, target_tab } => (
                self.topology
                    .merge_pane_into_tab(active_id, pane, target_tab),
                false,
            ),
            PaneActionDto::Restart => {
                let Some(pane_id) = self
                    .topology
                    .tabs
                    .iter()
                    .find(|t| t.id == active_id)
                    .map(|t| t.focused_pane)
                else {
                    return Ok((false, false));
                };
                let restarted = self.restart_pane(pane_id, wake_tx)?.is_some();
                return Ok((restarted, false));
            }
            PaneActionDto::RestartPane(pane_id) => {
                let restarted = self.restart_pane(pane_id, wake_tx)?.is_some();
                return Ok((restarted, false));
            }
        };
        Ok((self.apply_topology_mutation(mutation), last_closed))
    }

    /// Restarts a held-exited pane in place, keeping its `pane_id`, tree position,
    /// and split ratios while swapping in a fresh `ServerSession`.
    ///
    /// Returns `Ok(Some(new_session_id))` when restarted, `Ok(None)` when the pane
    /// does not exist or is not exited, or `Err(err)` when spawning fails (leaving
    /// the held pane and its previous output completely intact).
    pub fn restart_pane(
        &mut self,
        pane_id: PaneIdDto,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<Option<SessionIdDto>> {
        let Some((tab_id, old_session_id)) = self.topology.find_pane(pane_id) else {
            return Ok(None);
        };
        let (size, mut restart_cmd, profile_id, working_directory, local_cwd) = {
            let Some(old_session) = self.sessions.get(&old_session_id) else {
                return Ok(None);
            };
            if !old_session.is_exited() {
                return Ok(None);
            }
            (
                old_session.size,
                old_session.launch_command.clone(),
                old_session.profile_id.clone(),
                old_session.working_directory.clone(),
                old_session.local_cwd_path(),
            )
        };

        if super::shell_inherit::is_wsl_program(restart_cmd.program.as_deref()) {
            if let Some(meta) = working_directory.as_ref() {
                super::shell_inherit::apply_wsl_working_directory(&mut restart_cmd.args, meta);
            }
        } else if let Some(path) = local_cwd
            && path.is_dir()
        {
            restart_cmd.directory = Some(path);
        }

        let new_session_id = self.spawn_session_with_profile(
            size,
            &restart_cmd,
            profile_id,
            Some(pane_id),
            wake_tx,
        )?;
        let Some(tab) = self.topology.tabs.iter_mut().find(|t| t.id == tab_id) else {
            self.retire_session(new_session_id, true);
            return Err(anyhow!("tab {} missing", tab_id.0));
        };
        let Some(swapped_old) = tab.replace_pane_session(pane_id, new_session_id) else {
            self.retire_session(new_session_id, true);
            return Err(anyhow!("pane {} missing", pane_id.0));
        };
        self.retire_session(swapped_old, true);
        self.mark_workspace_state_dirty(Instant::now());
        Ok(Some(new_session_id))
    }

    pub fn restart_focused_pane(
        &mut self,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<Option<SessionIdDto>> {
        let Some(active_id) = self.topology.active_tab else {
            return Ok(None);
        };
        let Some(pane_id) = self
            .topology
            .tabs
            .iter()
            .find(|t| t.id == active_id)
            .map(|t| t.focused_pane)
        else {
            return Ok(None);
        };
        self.restart_pane(pane_id, wake_tx)
    }

    pub fn remove_session_pane(&mut self, session_id: SessionIdDto) -> (bool, bool) {
        if self.topology.scratchpad_session == Some(session_id) {
            self.topology.scratchpad_session = None;
            self.retire_session(session_id, true);
            return (true, false);
        }
        let Some(tab_idx) = self.topology.find_tab_index_by_session(session_id) else {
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
