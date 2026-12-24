//! Server workspace tab and pane layout tree operations.

use std::sync::mpsc;
use std::time::Instant;

use anyhow::{Result, anyhow};
use harbor_config::ProfileId;
use harbor_ipc::protocol::{
    GroupActionDto, GroupIdDto, PaneActionDto, PaneIdDto, PaneNodeDto, RailItemDto,
    ScratchpadActionDto, ScratchpadSummaryDto, SessionIdDto, SplitAxisDto, TabActionDto,
    TabGroupDto, TabIdDto, TabSummaryDto, WorkspaceTopologyDto,
};
use harbor_pty::{LocalDirectory, ShellCommand};
use harbor_terminal::{ProgramStatusKind, ProgressState, TerminalSize};

use super::pane_tree::{
    collect_preorder, dock_pane, remove_from_tree, resize_split_direction, select_directional_pane,
    set_split_ratio, split_tree, swap_leaves,
};
use super::{DEFAULT_COLS, DEFAULT_ROWS, ServerPane, ServerTab, ServerTabGroup, ServerWorkspace};
use crate::group_state::{normalize_group_directory, normalize_group_name};
use crate::runtime::ServerControl;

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
        self.create_tab_in_group_with_profile(group_id, override_command, None, wake_tx)
    }

    pub(super) fn create_tab_in_group_with_profile(
        &mut self,
        group_id: Option<GroupIdDto>,
        override_command: Option<&ShellCommand>,
        profile_id: Option<ProfileId>,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<(TabIdDto, SessionIdDto)> {
        let (tab_id, _pane_id, session_id) = self.create_tab_in_group_with_profile_ids(
            group_id,
            override_command,
            profile_id,
            wake_tx,
        )?;
        Ok((tab_id, session_id))
    }

    pub(super) fn create_tab_in_group_with_profile_ids(
        &mut self,
        group_id: Option<GroupIdDto>,
        override_command: Option<&ShellCommand>,
        profile_id: Option<ProfileId>,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<(TabIdDto, PaneIdDto, SessionIdDto)> {
        if let Some(gid) = group_id
            && !self.groups.iter().any(|g| g.id == gid)
        {
            return Err(anyhow!("tab group {} does not exist", gid.0));
        }
        let size = self.active_tab_session_size().unwrap_or(TerminalSize {
            rows: DEFAULT_ROWS,
            cols: DEFAULT_COLS,
        });
        let (cmd, _pinned_dir) = match override_command {
            Some(cmd) => (cmd.clone(), None),
            None => self.shell_command_for_group(group_id)?,
        };
        let pane_id = self.alloc_pane_id();
        let session_id =
            self.spawn_session_with_profile(size, &cmd, profile_id, Some(pane_id), wake_tx)?;
        let tab_id = self.alloc_tab_id();

        let mut expanded_persistent = false;
        if let Some(gid) = group_id {
            if let Some(group) = self.groups.iter_mut().find(|g| g.id == gid)
                && group.collapsed
            {
                group.collapsed = false;
                expanded_persistent = group.persistent;
            }
        } else {
            self.rail_order.push(RailItemDto::Tab(tab_id));
        }

        self.tabs.push(ServerTab {
            id: tab_id,
            group_id,
            focused_pane: pane_id,
            maximized_pane: None,
            broadcast_input: false,
            tree: PaneNodeDto::Leaf {
                pane_id,
                session_id,
                is_remote_ssh: false,
            },
            panes: vec![ServerPane {
                id: pane_id,
                session_id,
            }],
        });
        self.normalize_tab_order();
        if expanded_persistent {
            self.sync_persisted_groups();
        }
        self.active_tab = Some(tab_id);
        self.mark_workspace_state_dirty(Instant::now());
        Ok((tab_id, pane_id, session_id))
    }

    pub(super) fn normalize_tab_order(&mut self) {
        let mut remaining_tabs = std::mem::take(&mut self.tabs);
        let mut remaining_groups = std::mem::take(&mut self.groups);
        let mut ordered_tabs = Vec::with_capacity(remaining_tabs.len());
        let mut ordered_groups = Vec::with_capacity(remaining_groups.len());
        let mut cleaned_rail = Vec::with_capacity(self.rail_order.len());

        for item in std::mem::take(&mut self.rail_order) {
            match item {
                RailItemDto::Tab(tid) => {
                    if let Some(pos) = remaining_tabs
                        .iter()
                        .position(|t| t.id == tid && t.group_id.is_none())
                    {
                        ordered_tabs.push(remaining_tabs.remove(pos));
                        cleaned_rail.push(RailItemDto::Tab(tid));
                    }
                }
                RailItemDto::Group(gid) => {
                    if let Some(gpos) = remaining_groups.iter().position(|g| g.id == gid) {
                        ordered_groups.push(remaining_groups.remove(gpos));
                        cleaned_rail.push(RailItemDto::Group(gid));
                        let mut i = 0;
                        while i < remaining_tabs.len() {
                            if remaining_tabs[i].group_id == Some(gid) {
                                ordered_tabs.push(remaining_tabs.remove(i));
                            } else {
                                i += 1;
                            }
                        }
                    }
                }
            }
        }

        for group in remaining_groups {
            let gid = group.id;
            ordered_groups.push(group);
            cleaned_rail.push(RailItemDto::Group(gid));
            let mut i = 0;
            while i < remaining_tabs.len() {
                if remaining_tabs[i].group_id == Some(gid) {
                    ordered_tabs.push(remaining_tabs.remove(i));
                } else {
                    i += 1;
                }
            }
        }

        for mut tab in remaining_tabs {
            tab.group_id = None;
            cleaned_rail.push(RailItemDto::Tab(tab.id));
            ordered_tabs.push(tab);
        }

        self.tabs = ordered_tabs;
        self.groups = ordered_groups;
        self.rail_order = cleaned_rail;
    }

    pub(super) fn active_tab_session_size(&self) -> Option<TerminalSize> {
        let sid = self.active_session_id()?;
        self.sessions.get(&sid).map(|s| s.size)
    }

    pub(super) fn active_session_id(&self) -> Option<SessionIdDto> {
        let tab_id = self.active_tab?;
        self.tabs
            .iter()
            .find(|t| t.id == tab_id)?
            .focused_session_id()
    }

    pub(super) fn retire_session(&mut self, session_id: SessionIdDto) {
        self.notification_limiter.remove_session(session_id);
        self.prune_search_session(session_id);
        if let Some(mut session) = self.sessions.remove(&session_id) {
            session.retire();
        }
    }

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
            .tabs
            .iter()
            .find(|t| t.id == active_id)
            .map(|t| t.focused_pane)
            .ok_or_else(|| anyhow!("active tab missing"))?;
        let _ = self.split_pane_with_profile(
            active_id,
            target_pane,
            axis,
            cmd,
            profile_id,
            size,
            wake_tx,
        )?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn split_pane_with_profile(
        &mut self,
        tab_id: TabIdDto,
        target_pane: PaneIdDto,
        axis: SplitAxisDto,
        cmd: &ShellCommand,
        profile_id: Option<ProfileId>,
        size: TerminalSize,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<(PaneIdDto, SessionIdDto)> {
        if !self
            .tabs
            .iter()
            .any(|t| t.id == tab_id && t.panes.iter().any(|p| p.id == target_pane))
        {
            return Err(anyhow!("pane {} does not exist", target_pane.0));
        }
        let new_pane = self.alloc_pane_id();
        let new_session =
            self.spawn_session_with_profile(size, cmd, profile_id, Some(new_pane), wake_tx)?;
        let Some(tab) = self.tabs.iter_mut().find(|t| t.id == tab_id) else {
            self.retire_session(new_session);
            return Err(anyhow!("tab {} missing", tab_id.0));
        };
        if !split_tree(&mut tab.tree, target_pane, new_pane, new_session, axis) {
            self.retire_session(new_session);
            return Err(anyhow!("failed to split pane {}", target_pane.0));
        }
        tab.panes.push(ServerPane {
            id: new_pane,
            session_id: new_session,
        });
        tab.focused_pane = new_pane;
        tab.maximized_pane = None;
        Ok((new_pane, new_session))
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
        if tab.group_id.is_none() {
            self.rail_order
                .retain(|item| *item != RailItemDto::Tab(tab_id));
        }
        for pane in tab.panes {
            self.discard_resume_session(pane.session_id);
            self.retire_session(pane.session_id);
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
        if self.tabs.is_empty() {
            self.flush_workspace_state_if_enabled();
            true
        } else {
            self.mark_workspace_state_dirty(Instant::now());
            false
        }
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
            self.mark_workspace_state_dirty(Instant::now());
            true
        } else {
            false
        }
    }

    fn clear_tab_unread(&mut self, tab_id: TabIdDto) -> bool {
        let mut changed = false;
        if let Some(tab) = self.tabs.iter().find(|t| t.id == tab_id) {
            let focused_pane = tab.focused_pane;
            for pane in &tab.panes {
                if let Some(session) = self.sessions.get_mut(&pane.session_id) {
                    if session.unread {
                        session.unread = false;
                        changed = true;
                    }
                    if pane.id == focused_pane && session.needs_attention {
                        session.needs_attention = false;
                        changed = true;
                    }
                }
            }
        }
        changed
    }

    pub fn clear_active_pane_attention(&mut self) -> bool {
        let Some(sid) = self.active_session_id() else {
            return false;
        };
        if let Some(session) = self.sessions.get_mut(&sid)
            && session.needs_attention
        {
            session.needs_attention = false;
            return true;
        }
        false
    }

    /// Focuses the pane owning `session_id`, expanding a collapsed group if needed,
    /// and clears its `unread` and `needs_attention` flags.
    pub fn focus_session(&mut self, session_id: SessionIdDto) -> bool {
        let Some(tab_idx) = self
            .tabs
            .iter()
            .position(|t| t.panes.iter().any(|p| p.session_id == session_id))
        else {
            return false;
        };
        let (tab_id, group_id, tab_changed) = {
            let tab = &mut self.tabs[tab_idx];
            let Some(pane) = tab.panes.iter().find(|p| p.session_id == session_id) else {
                return false;
            };
            let mut changed = self.active_tab != Some(tab.id) || tab.focused_pane != pane.id;
            if let Some(max_pane) = tab.maximized_pane
                && max_pane != pane.id
            {
                tab.maximized_pane = None;
                changed = true;
            }
            tab.focused_pane = pane.id;
            (tab.id, tab.group_id, changed)
        };
        let mut expanded_group = false;
        let mut expanded_persistent = false;
        let mut topology_changed = tab_changed;
        if let Some(gid) = group_id
            && let Some(group) = self.groups.iter_mut().find(|g| g.id == gid)
            && group.collapsed
        {
            group.collapsed = false;
            expanded_group = true;
            expanded_persistent = group.persistent;
            topology_changed = true;
        }
        self.active_tab = Some(tab_id);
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
        for tab in &self.tabs {
            let mut leaves = Vec::new();
            collect_preorder(&tab.tree, &mut leaves);
            for (pane_id, session_id) in leaves {
                ordered.push((tab.id, pane_id, session_id));
            }
        }
        if ordered.is_empty() {
            return false;
        }

        let current_idx = self.active_tab.and_then(|active_tab| {
            let focused_pane = self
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
                let active_group = self
                    .active_tab
                    .and_then(|tid| self.tabs.iter().find(|t| t.id == tid))
                    .and_then(|t| t.group_id);
                let _ = self.create_tab_in_group(active_group, None, wake_tx)?;
                Ok((true, false))
            }
            TabActionDto::NewInGroup(group_id) => {
                let _ = self.create_tab_in_group(Some(group_id), None, wake_tx)?;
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

    pub fn execute_group_action(&mut self, action: GroupActionDto) -> Result<bool> {
        let changed = self.execute_group_action_inner(action)?;
        if changed {
            self.mark_workspace_state_dirty(Instant::now());
        }
        Ok(changed)
    }

    fn execute_group_action_inner(&mut self, action: GroupActionDto) -> Result<bool> {
        match action {
            GroupActionDto::Create {
                name,
                default_directory,
                persistent,
            } => {
                let id = self.alloc_group_id();
                let normalized_name = normalize_group_name(&name, id);
                let normalized_dir = normalize_group_directory(default_directory);
                self.groups.push(ServerTabGroup {
                    id,
                    name: normalized_name,
                    default_directory: normalized_dir,
                    collapsed: false,
                    persistent,
                });
                self.rail_order.push(RailItemDto::Group(id));
                self.normalize_tab_order();
                if persistent {
                    self.sync_persisted_groups();
                }
                Ok(true)
            }
            GroupActionDto::Update {
                group_id,
                name,
                default_directory,
            } => {
                let Some(group) = self.groups.iter_mut().find(|g| g.id == group_id) else {
                    return Err(anyhow!("tab group {} does not exist", group_id.0));
                };
                let normalized_name = normalize_group_name(&name, group_id);
                let normalized_dir = normalize_group_directory(default_directory);
                let changed =
                    group.name != normalized_name || group.default_directory != normalized_dir;
                group.name = normalized_name;
                group.default_directory = normalized_dir;
                let sync = changed && group.persistent;
                if sync {
                    self.sync_persisted_groups();
                }
                Ok(changed)
            }
            GroupActionDto::SetCollapsed {
                group_id,
                collapsed,
            } => {
                let Some(group) = self.groups.iter_mut().find(|g| g.id == group_id) else {
                    return Err(anyhow!("tab group {} does not exist", group_id.0));
                };
                if group.collapsed == collapsed {
                    return Ok(false);
                }
                group.collapsed = collapsed;
                if group.persistent {
                    self.sync_persisted_groups();
                }
                Ok(true)
            }
            GroupActionDto::SetPersistent {
                group_id,
                persistent,
            } => {
                let Some(group) = self.groups.iter_mut().find(|g| g.id == group_id) else {
                    return Err(anyhow!("tab group {} does not exist", group_id.0));
                };
                if group.persistent == persistent {
                    return Ok(false);
                }
                group.persistent = persistent;
                self.sync_persisted_groups();
                Ok(true)
            }
            GroupActionDto::Delete { group_id } => {
                let Some(pos) = self.groups.iter().position(|g| g.id == group_id) else {
                    return Err(anyhow!("tab group {} does not exist", group_id.0));
                };
                let removed = self.groups.remove(pos);
                let mut member_ids = Vec::new();
                for tab in &mut self.tabs {
                    if tab.group_id == Some(group_id) {
                        tab.group_id = None;
                        member_ids.push(tab.id);
                    }
                }
                let mut next_rail = Vec::with_capacity(self.rail_order.len() + member_ids.len());
                for item in std::mem::take(&mut self.rail_order) {
                    if item == RailItemDto::Group(group_id) {
                        next_rail.extend(member_ids.iter().copied().map(RailItemDto::Tab));
                    } else {
                        next_rail.push(item);
                    }
                }
                self.rail_order = next_rail;
                self.normalize_tab_order();
                if removed.persistent {
                    self.sync_persisted_groups();
                }
                Ok(true)
            }
            GroupActionDto::MoveTab {
                tab_id,
                group_id,
                index,
            } => {
                let Some(tab_pos) = self.tabs.iter().position(|t| t.id == tab_id) else {
                    return Err(anyhow!("tab {} does not exist", tab_id.0));
                };
                if let Some(gid) = group_id
                    && !self.groups.iter().any(|g| g.id == gid)
                {
                    return Err(anyhow!("tab group {} does not exist", gid.0));
                }
                let prev_group = self.tabs[tab_pos].group_id;
                if prev_group.is_none() {
                    self.rail_order
                        .retain(|item| *item != RailItemDto::Tab(tab_id));
                }
                let mut tab = self.tabs.remove(tab_pos);
                tab.group_id = group_id;

                match group_id {
                    Some(gid) => {
                        let member_positions: Vec<usize> = self
                            .tabs
                            .iter()
                            .enumerate()
                            .filter_map(|(i, t)| (t.group_id == Some(gid)).then_some(i))
                            .collect();
                        let offset = index
                            .unwrap_or(member_positions.len())
                            .min(member_positions.len());
                        let insert_at = if offset < member_positions.len() {
                            member_positions[offset]
                        } else {
                            member_positions
                                .last()
                                .map_or(self.tabs.len(), |&last| last + 1)
                        };
                        self.tabs.insert(insert_at, tab);
                    }
                    None => {
                        self.tabs.push(tab);
                        let insert_at = index
                            .unwrap_or(self.rail_order.len())
                            .min(self.rail_order.len());
                        self.rail_order.insert(insert_at, RailItemDto::Tab(tab_id));
                    }
                }
                self.normalize_tab_order();
                Ok(true)
            }
            GroupActionDto::CreateFromTabs {
                dragged_tab,
                target_tab,
            } => {
                if dragged_tab == target_tab {
                    return Err(anyhow!("cannot create a tab group from a single tab"));
                }
                let Some(dragged) = self.tabs.iter().find(|t| t.id == dragged_tab) else {
                    return Err(anyhow!("tab {} does not exist", dragged_tab.0));
                };
                let Some(target) = self.tabs.iter().find(|t| t.id == target_tab) else {
                    return Err(anyhow!("tab {} does not exist", target_tab.0));
                };
                if dragged.group_id.is_some() || target.group_id.is_some() {
                    return Err(anyhow!("hover-merge requires two ungrouped tabs"));
                }

                let inferred_dir = target
                    .panes
                    .iter()
                    .find(|p| p.id == target.focused_pane)
                    .and_then(|p| {
                        self.validated_session_local_directory_for_program(p.session_id, None)
                    })
                    .and_then(|local| {
                        let normalized: std::path::PathBuf =
                            local.logical_path().components().collect();
                        normalized.to_str().map(str::to_owned)
                    });

                let gid = self.alloc_group_id();
                let inferred_name = inferred_dir
                    .as_deref()
                    .and_then(|p| std::path::Path::new(p).file_name())
                    .and_then(|n| n.to_str())
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("Group {}", gid.0));

                self.groups.push(ServerTabGroup {
                    id: gid,
                    name: inferred_name,
                    default_directory: inferred_dir,
                    collapsed: false,
                    persistent: false,
                });

                self.rail_order
                    .retain(|item| *item != RailItemDto::Tab(dragged_tab));
                let mut replaced = false;
                for item in &mut self.rail_order {
                    if *item == RailItemDto::Tab(target_tab) {
                        *item = RailItemDto::Group(gid);
                        replaced = true;
                        break;
                    }
                }
                if !replaced {
                    self.rail_order.push(RailItemDto::Group(gid));
                }

                let target_pos = self
                    .tabs
                    .iter()
                    .position(|t| t.id == target_tab)
                    .expect("target tab verified above");
                let mut target_entry = self.tabs.remove(target_pos);
                let dragged_pos = self
                    .tabs
                    .iter()
                    .position(|t| t.id == dragged_tab)
                    .expect("dragged tab verified above");
                let mut dragged_entry = self.tabs.remove(dragged_pos);

                target_entry.group_id = Some(gid);
                dragged_entry.group_id = Some(gid);
                self.tabs.push(target_entry);
                self.tabs.push(dragged_entry);
                self.normalize_tab_order();
                Ok(true)
            }
        }
    }

    pub fn execute_pane_action(
        &mut self,
        action: PaneActionDto,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<(bool, bool)> {
        let is_broadcast_toggle = matches!(action, PaneActionDto::ToggleBroadcastInput);
        let is_close = matches!(action, PaneActionDto::Close | PaneActionDto::ClosePane(_));
        let (changed, last_closed) = self.execute_pane_action_inner(action, wake_tx)?;
        if changed && !is_broadcast_toggle && !is_close {
            self.mark_workspace_state_dirty(Instant::now());
        }
        Ok((changed, last_closed))
    }

    fn execute_pane_action_inner(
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
                let (source_session_id, size) = {
                    let tab = self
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
                    .tabs
                    .iter()
                    .find(|t| t.id == active_id)
                    .and_then(ServerTab::focused_session_id)
                else {
                    return Ok((false, false));
                };
                self.discard_resume_session(session_id);
                let (removed, last_closed) = self.remove_session_pane(session_id);
                Ok((removed, last_closed))
            }
            PaneActionDto::Next | PaneActionDto::Previous => {
                let Some((tab, _was_maximized)) = self.active_multi_pane_restoring_mut(active_id)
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
                    session.needs_attention = false;
                }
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
                tab.clear_broadcast_if_single_or_maximized();
                Ok((true, false))
            }
            PaneActionDto::MaximizePane(pane_id) => {
                let Some(tab) = self.tabs.iter_mut().find(|t| t.id == active_id) else {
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
                        session.needs_attention = false;
                    }
                }
                tab.clear_broadcast_if_single_or_maximized();
                Ok((true, false))
            }
            PaneActionDto::ClosePane(pane_id) => {
                let Some(session_id) = self
                    .tabs
                    .iter()
                    .find(|t| t.id == active_id)
                    .and_then(|t| t.panes.iter().find(|p| p.id == pane_id))
                    .map(|p| p.session_id)
                else {
                    return Ok((false, false));
                };
                self.discard_resume_session(session_id);
                let (removed, last_closed) = self.remove_session_pane(session_id);
                Ok((removed, last_closed))
            }
            PaneActionDto::FocusDirection(dir) => {
                let Some((tab, was_maximized)) = self.active_multi_pane_restoring_mut(active_id)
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
                    session.needs_attention = false;
                }
                Ok((true, false))
            }
            PaneActionDto::ResizeDirection(dir) => {
                let Some((tab, was_maximized)) = self.active_multi_pane_restoring_mut(active_id)
                else {
                    return Ok((false, false));
                };
                let changed = resize_split_direction(&mut tab.tree, tab.focused_pane, dir);
                Ok((changed || was_maximized, false))
            }
            PaneActionDto::SetSplitRatio { path, ratio } => {
                let Some(tab) = self.active_multi_pane_unmaximized_mut(active_id) else {
                    return Ok((false, false));
                };
                let changed = set_split_ratio(&mut tab.tree, &path, ratio);
                Ok((changed, false))
            }
            PaneActionDto::ToggleBroadcastInput => {
                let Some(tab) = self.active_multi_pane_unmaximized_mut(active_id) else {
                    return Ok((false, false));
                };
                tab.broadcast_input = !tab.broadcast_input;
                Ok((true, false))
            }
            PaneActionDto::Focus(pane_id) => {
                let Some(tab) = self.tabs.iter_mut().find(|t| t.id == active_id) else {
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
                    session.needs_attention = false;
                }
                Ok((true, false))
            }
            PaneActionDto::SwapPanes { source, target } => {
                if source == target {
                    return Ok((false, false));
                }
                let Some(tab) = self.active_multi_pane_unmaximized_mut(active_id) else {
                    return Ok((false, false));
                };
                if !tab.panes.iter().any(|p| p.id == source)
                    || !tab.panes.iter().any(|p| p.id == target)
                {
                    return Ok((false, false));
                }
                let changed = swap_leaves(&mut tab.tree, source, target);
                if changed {
                    let mut ordered = Vec::with_capacity(tab.panes.len());
                    collect_preorder(&tab.tree, &mut ordered);
                    tab.panes = ordered
                        .into_iter()
                        .map(|(id, session_id)| ServerPane { id, session_id })
                        .collect();
                }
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
                let Some(tab) = self.active_multi_pane_unmaximized_mut(active_id) else {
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
                tab.tree = next_tree;
                let mut ordered = Vec::with_capacity(tab.panes.len());
                collect_preorder(&tab.tree, &mut ordered);
                tab.panes = ordered
                    .into_iter()
                    .map(|(id, session_id)| ServerPane { id, session_id })
                    .collect();
                Ok((true, false))
            }
            PaneActionDto::DetachPaneToNewTab {
                pane,
                group_id,
                index,
            } => {
                if let Some(gid) = group_id
                    && !self.groups.iter().any(|g| g.id == gid)
                {
                    return Ok((false, false));
                }
                let Some(source_idx) = self.tabs.iter().position(|t| t.id == active_id) else {
                    return Ok((false, false));
                };
                if self.tabs[source_idx].panes.len() <= 1
                    || self.tabs[source_idx].maximized_pane.is_some()
                {
                    return Ok((false, false));
                }
                let Some(pane_idx) = self.tabs[source_idx]
                    .panes
                    .iter()
                    .position(|p| p.id == pane)
                else {
                    return Ok((false, false));
                };
                let moved_pane = self.tabs[source_idx].panes.remove(pane_idx);
                let moved_session_id = moved_pane.session_id;
                if let Some(new_tree) =
                    remove_from_tree(self.tabs[source_idx].tree.clone(), moved_pane.id)
                {
                    self.tabs[source_idx].tree = new_tree;
                }
                if self.tabs[source_idx].focused_pane == moved_pane.id {
                    let next_idx = pane_idx.min(self.tabs[source_idx].panes.len() - 1);
                    self.tabs[source_idx].focused_pane = self.tabs[source_idx].panes[next_idx].id;
                }
                self.tabs[source_idx].clear_broadcast_if_single_or_maximized();

                let new_tab_id = self.alloc_tab_id();
                let mut expanded_persistent = false;
                if let Some(gid) = group_id
                    && let Some(group) = self.groups.iter_mut().find(|g| g.id == gid)
                    && group.collapsed
                {
                    group.collapsed = false;
                    expanded_persistent = group.persistent;
                }
                let new_tab = ServerTab {
                    id: new_tab_id,
                    group_id,
                    focused_pane: moved_pane.id,
                    maximized_pane: None,
                    broadcast_input: false,
                    tree: PaneNodeDto::Leaf {
                        pane_id: moved_pane.id,
                        session_id: moved_session_id,
                        is_remote_ssh: false,
                    },
                    panes: vec![moved_pane],
                };
                match group_id {
                    Some(gid) => {
                        let member_positions: Vec<usize> = self
                            .tabs
                            .iter()
                            .enumerate()
                            .filter_map(|(i, t)| (t.group_id == Some(gid)).then_some(i))
                            .collect();
                        let offset = index
                            .unwrap_or(member_positions.len())
                            .min(member_positions.len());
                        let insert_at = if offset < member_positions.len() {
                            member_positions[offset]
                        } else {
                            member_positions
                                .last()
                                .map_or(self.tabs.len(), |&last| last + 1)
                        };
                        self.tabs.insert(insert_at, new_tab);
                    }
                    None => {
                        self.tabs.push(new_tab);
                        let insert_at = index
                            .unwrap_or(self.rail_order.len())
                            .min(self.rail_order.len());
                        self.rail_order
                            .insert(insert_at, RailItemDto::Tab(new_tab_id));
                    }
                }
                self.normalize_tab_order();
                if expanded_persistent {
                    self.sync_persisted_groups();
                }
                self.active_tab = Some(new_tab_id);
                if let Some(session) = self.sessions.get_mut(&moved_session_id) {
                    session.needs_attention = false;
                }
                Ok((true, false))
            }
            PaneActionDto::MergePaneIntoTab { pane, target_tab } => {
                if target_tab == active_id {
                    return Ok((false, false));
                }
                let Some(source_idx) = self.tabs.iter().position(|t| t.id == active_id) else {
                    return Ok((false, false));
                };
                let Some(target_idx) = self.tabs.iter().position(|t| t.id == target_tab) else {
                    return Ok((false, false));
                };
                if self.tabs[source_idx].panes.len() <= 1
                    || self.tabs[source_idx].maximized_pane.is_some()
                {
                    return Ok((false, false));
                }
                let Some(pane_idx) = self.tabs[source_idx]
                    .panes
                    .iter()
                    .position(|p| p.id == pane)
                else {
                    return Ok((false, false));
                };
                let moved_pane = self.tabs[source_idx].panes.remove(pane_idx);
                if let Some(new_tree) =
                    remove_from_tree(self.tabs[source_idx].tree.clone(), moved_pane.id)
                {
                    self.tabs[source_idx].tree = new_tree;
                }
                if self.tabs[source_idx].focused_pane == moved_pane.id {
                    let next_idx = pane_idx.min(self.tabs[source_idx].panes.len() - 1);
                    self.tabs[source_idx].focused_pane = self.tabs[source_idx].panes[next_idx].id;
                }
                self.tabs[source_idx].clear_broadcast_if_single_or_maximized();

                let target_group = self.tabs[target_idx].group_id;
                let mut expanded_persistent = false;
                if let Some(gid) = target_group
                    && let Some(group) = self.groups.iter_mut().find(|g| g.id == gid)
                    && group.collapsed
                {
                    group.collapsed = false;
                    expanded_persistent = group.persistent;
                }
                let target = &mut self.tabs[target_idx];
                // Auto-restore target tab if maximized before splitting horizontally beside its focused pane.
                target.maximized_pane = None;
                let anchor = target.focused_pane;
                split_tree(
                    &mut target.tree,
                    anchor,
                    moved_pane.id,
                    moved_pane.session_id,
                    SplitAxisDto::Horizontal,
                );
                let mut ordered = Vec::with_capacity(target.panes.len() + 1);
                collect_preorder(&target.tree, &mut ordered);
                target.panes = ordered
                    .into_iter()
                    .map(|(id, session_id)| ServerPane { id, session_id })
                    .collect();
                target.focused_pane = moved_pane.id;
                target.clear_broadcast_if_single_or_maximized();

                if expanded_persistent {
                    self.sync_persisted_groups();
                }
                self.active_tab = Some(target_tab);
                if let Some(session) = self.sessions.get_mut(&moved_pane.session_id) {
                    session.needs_attention = false;
                }
                Ok((true, false))
            }
        }
    }

    pub(super) fn resolve_scratchpad_command(&self) -> (ShellCommand, Option<LocalDirectory>) {
        let mut cmd = self.default_shell_command();
        let pinned = self.active_session_id().and_then(|active_sid| {
            let local = self.validated_session_local_directory_for_program(
                active_sid,
                cmd.program.as_deref(),
            )?;
            cmd.directory = Some(local.path().to_path_buf());
            Some(local)
        });
        (cmd, pinned)
    }

    pub fn execute_scratchpad_action(
        &mut self,
        action: ScratchpadActionDto,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<(bool, Option<SessionIdDto>)> {
        match action {
            ScratchpadActionDto::EnsureOpen => {
                if let Some(sid) = self.scratchpad_session {
                    let mut changed = false;
                    if let Some(session) = self.sessions.get_mut(&sid) {
                        if session.unread {
                            session.unread = false;
                            changed = true;
                        }
                        if session.needs_attention {
                            session.needs_attention = false;
                            changed = true;
                        }
                    }
                    return Ok((changed, None));
                }

                let size = self.active_tab_session_size().unwrap_or(TerminalSize {
                    rows: DEFAULT_ROWS,
                    cols: DEFAULT_COLS,
                });
                let (cmd, _pinned) = self.resolve_scratchpad_command();

                let session_id =
                    self.spawn_session_with_profile(size, &cmd, None, None, wake_tx)?;
                self.scratchpad_session = Some(session_id);
                Ok((true, Some(session_id)))
            }
            ScratchpadActionDto::Close => {
                let Some(sid) = self.scratchpad_session.take() else {
                    return Ok((false, None));
                };
                self.discard_resume_session(sid);
                self.retire_session(sid);
                Ok((true, None))
            }
            ScratchpadActionDto::PromoteToTab => {
                let Some(sid) = self.scratchpad_session.take() else {
                    return Ok((false, None));
                };
                let tab_id = self.alloc_tab_id();
                let pane_id = self.alloc_pane_id();
                self.rail_order.push(RailItemDto::Tab(tab_id));
                self.tabs.push(ServerTab {
                    id: tab_id,
                    group_id: None,
                    focused_pane: pane_id,
                    maximized_pane: None,
                    broadcast_input: false,
                    tree: PaneNodeDto::Leaf {
                        pane_id,
                        session_id: sid,
                        is_remote_ssh: false,
                    },
                    panes: vec![ServerPane {
                        id: pane_id,
                        session_id: sid,
                    }],
                });
                self.normalize_tab_order();
                self.active_tab = Some(tab_id);
                if let Some(session) = self.sessions.get_mut(&sid) {
                    session.unread = false;
                    session.needs_attention = false;
                }
                self.mark_workspace_state_dirty(Instant::now());
                Ok((true, None))
            }
            ScratchpadActionDto::ClearAttention => {
                let Some(sid) = self.scratchpad_session else {
                    return Ok((false, None));
                };
                let mut changed = false;
                if let Some(session) = self.sessions.get_mut(&sid) {
                    if session.unread {
                        session.unread = false;
                        changed = true;
                    }
                    if session.needs_attention {
                        session.needs_attention = false;
                        changed = true;
                    }
                }
                Ok((changed, None))
            }
        }
    }

    pub fn remove_session_pane(&mut self, session_id: SessionIdDto) -> (bool, bool) {
        if self.scratchpad_session == Some(session_id) {
            self.scratchpad_session = None;
            self.discard_resume_session(session_id);
            self.retire_session(session_id);
            return (true, false);
        }
        let Some(tab_idx) = self
            .tabs
            .iter()
            .position(|t| t.panes.iter().any(|p| p.session_id == session_id))
        else {
            return (false, self.tabs.is_empty());
        };
        self.retire_session(session_id);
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
        tab.clear_broadcast_if_single_or_maximized();
        self.mark_workspace_state_dirty(Instant::now());
        (true, false)
    }

    pub fn topology(&self) -> WorkspaceTopologyDto {
        let groups = self
            .groups
            .iter()
            .map(|group| TabGroupDto {
                id: group.id,
                name: group.name.clone(),
                default_directory: group.default_directory.clone(),
                collapsed: group.collapsed,
                persistent: group.persistent,
            })
            .collect();
        let rail_order = self.effective_rail_order();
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
                let command_status = focused_session
                    .and_then(|s| s.terminal.latest_command_status().or(s.command_status));
                let progress = focused_session
                    .map(|s| s.progress)
                    .unwrap_or(ProgressState::Hidden);
                let mut program_status = None;
                let mut needs_attention = false;
                for pane in &tab.panes {
                    if let Some(session) = self.sessions.get(&pane.session_id) {
                        program_status =
                            ProgramStatusKind::merge_active(program_status, session.program_status);
                        needs_attention |= session.needs_attention;
                    }
                }
                let unread = tab
                    .panes
                    .iter()
                    .any(|p| self.sessions.get(&p.session_id).is_some_and(|s| s.unread));
                TabSummaryDto {
                    id: tab.id,
                    group_id: tab.group_id,
                    title,
                    focused_pane: tab.focused_pane,
                    maximized_pane: tab.maximized_pane,
                    unread,
                    command_status,
                    progress,
                    program_status,
                    needs_attention,
                    broadcast_input: tab.broadcast_input,
                    tree: stamp_remote_ssh(&tab.tree, &self.sessions),
                }
            })
            .collect();
        let scratchpad = self
            .scratchpad_session
            .and_then(|sid| self.sessions.get(&sid))
            .map(|session| ScratchpadSummaryDto {
                session_id: session.id,
                title: session.title.clone(),
                unread: session.unread,
                command_status: session
                    .terminal
                    .latest_command_status()
                    .or(session.command_status),
                progress: session.progress,
                program_status: session.program_status,
                needs_attention: session.needs_attention,
            });
        WorkspaceTopologyDto {
            groups,
            rail_order,
            tabs,
            active_tab: self.active_tab,
            scratchpad,
        }
    }

    pub fn active_window_title(&self) -> String {
        if let Some(session) = self
            .active_session_id()
            .and_then(|sid| self.sessions.get(&sid))
        {
            return session.window_title();
        }
        "Harbor".to_owned()
    }

    fn active_multi_pane_unmaximized_mut(&mut self, active_id: TabIdDto) -> Option<&mut ServerTab> {
        let tab = self.tabs.iter_mut().find(|t| t.id == active_id)?;
        (tab.panes.len() > 1 && tab.maximized_pane.is_none()).then_some(tab)
    }

    fn active_multi_pane_restoring_mut(
        &mut self,
        active_id: TabIdDto,
    ) -> Option<(&mut ServerTab, bool)> {
        let tab = self.tabs.iter_mut().find(|t| t.id == active_id)?;
        if tab.panes.len() <= 1 {
            return None;
        }
        let was_maximized = tab.maximized_pane.take().is_some();
        Some((tab, was_maximized))
    }
}

fn stamp_remote_ssh(
    node: &PaneNodeDto,
    sessions: &std::collections::HashMap<SessionIdDto, super::ServerSession>,
) -> PaneNodeDto {
    match node {
        PaneNodeDto::Leaf {
            pane_id,
            session_id,
            ..
        } => {
            let is_remote_ssh = sessions.get(session_id).is_some_and(|session| {
                super::path_escape::is_ssh_program(
                    session
                        .terminal
                        .launch_provenance()
                        .and_then(|p| p.program.to_str()),
                )
            });
            PaneNodeDto::Leaf {
                pane_id: *pane_id,
                session_id: *session_id,
                is_remote_ssh,
            }
        }
        PaneNodeDto::Split {
            axis,
            ratio,
            first,
            second,
        } => PaneNodeDto::Split {
            axis: *axis,
            ratio: *ratio,
            first: Box::new(stamp_remote_ssh(first, sessions)),
            second: Box::new(stamp_remote_ssh(second, sessions)),
        },
    }
}
