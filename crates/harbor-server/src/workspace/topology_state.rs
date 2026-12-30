//! Pure topology state owner for tab groups, rail ordering, tabs, focus, and scratchpad slot.

use anyhow::{Result, anyhow};
use harbor_ipc::protocol::{GroupIdDto, PaneIdDto, RailItemDto, SessionIdDto, TabIdDto};

use super::{ServerTab, ServerTabGroup};
use crate::group_state::PersistedTabGroup;

/// Cohesive owner of server tab/group/pane topology and ID counters.
pub(super) struct WorkspaceTopology {
    pub(super) groups: Vec<ServerTabGroup>,
    pub(super) rail_order: Vec<RailItemDto>,
    pub(super) tabs: Vec<ServerTab>,
    pub(super) active_tab: Option<TabIdDto>,
    pub(super) scratchpad_session: Option<SessionIdDto>,
    pub(super) next_group_id: u64,
    pub(super) next_tab_id: u64,
    pub(super) next_pane_id: u64,
}

impl WorkspaceTopology {
    pub(super) fn from_restored_groups(restored: Vec<PersistedTabGroup>) -> Self {
        let mut groups = Vec::with_capacity(restored.len());
        let mut rail_order = Vec::with_capacity(restored.len());
        let mut max_group_id = 0u64;
        for group in restored {
            max_group_id = max_group_id.max(group.id.0);
            rail_order.push(RailItemDto::Group(group.id));
            groups.push(ServerTabGroup {
                id: group.id,
                name: group.name,
                default_directory: group.default_directory,
                collapsed: group.collapsed,
                persistent: true,
            });
        }
        Self {
            groups,
            rail_order,
            tabs: Vec::new(),
            active_tab: None,
            scratchpad_session: None,
            next_group_id: max_group_id.saturating_add(1).max(1),
            next_tab_id: 1,
            next_pane_id: 1,
        }
    }

    pub(super) fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub(super) fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    #[cfg(test)]
    pub(super) fn scratchpad_session_id(&self) -> Option<SessionIdDto> {
        self.scratchpad_session
    }

    pub(super) fn alloc_group_id(&mut self) -> GroupIdDto {
        let id = GroupIdDto(self.next_group_id);
        self.next_group_id += 1;
        id
    }

    pub(super) fn alloc_tab_id(&mut self) -> TabIdDto {
        let id = TabIdDto(self.next_tab_id);
        self.next_tab_id += 1;
        id
    }

    pub(super) fn alloc_pane_id(&mut self) -> PaneIdDto {
        let id = PaneIdDto(self.next_pane_id);
        self.next_pane_id += 1;
        id
    }

    pub(super) fn clear(&mut self) {
        self.groups.clear();
        self.rail_order.clear();
        self.tabs.clear();
        self.active_tab = None;
        self.scratchpad_session = None;
    }

    pub(super) fn effective_rail_order(&self) -> Vec<RailItemDto> {
        if self.rail_order.is_empty() && !self.tabs.is_empty() {
            self.tabs.iter().map(|t| RailItemDto::Tab(t.id)).collect()
        } else {
            self.rail_order.clone()
        }
    }

    pub(super) fn require_group(&self, group_id: GroupIdDto) -> Result<&ServerTabGroup> {
        self.groups
            .iter()
            .find(|g| g.id == group_id)
            .ok_or_else(|| anyhow!("tab group {} does not exist", group_id.0))
    }

    pub(super) fn active_tab_group(&self) -> Option<GroupIdDto> {
        self.active_tab
            .and_then(|tid| self.tabs.iter().find(|t| t.id == tid))
            .and_then(|t| t.group_id)
    }

    pub(super) fn active_session_id(&self) -> Option<SessionIdDto> {
        let tab_id = self.active_tab?;
        self.tabs
            .iter()
            .find(|t| t.id == tab_id)?
            .focused_session_id()
    }

    pub(super) fn session_group_id(&self, session_id: SessionIdDto) -> Option<GroupIdDto> {
        self.find_tab_by_session(session_id)
            .and_then(|t| t.group_id)
    }

    pub(super) fn find_pane(&self, pane_id: PaneIdDto) -> Option<(TabIdDto, SessionIdDto)> {
        for tab in &self.tabs {
            if let Some(pane) = tab.panes.iter().find(|p| p.id == pane_id) {
                return Some((tab.id, pane.session_id));
            }
        }
        None
    }

    pub(super) fn find_tab_by_session(&self, session_id: SessionIdDto) -> Option<&ServerTab> {
        self.tabs
            .iter()
            .find(|t| t.panes.iter().any(|p| p.session_id == session_id))
    }

    pub(super) fn find_tab_index_by_session(&self, session_id: SessionIdDto) -> Option<usize> {
        self.tabs
            .iter()
            .position(|t| t.panes.iter().any(|p| p.session_id == session_id))
    }

    pub(super) fn remove_tab(&mut self, tab_id: TabIdDto) -> Option<(usize, ServerTab)> {
        let idx = self.tabs.iter().position(|t| t.id == tab_id)?;
        let tab = self.tabs.remove(idx);
        if tab.group_id.is_none() {
            self.rail_order
                .retain(|item| *item != RailItemDto::Tab(tab_id));
        }
        Some((idx, tab))
    }

    pub(super) fn delete_group(&mut self, group_id: GroupIdDto) -> Result<ServerTabGroup> {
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
        Ok(removed)
    }

    pub(super) fn active_session_in_group(&self, group_id: GroupIdDto) -> Option<SessionIdDto> {
        let active_id = self.active_tab?;
        let tab = self.tabs.iter().find(|t| t.id == active_id)?;
        (tab.group_id == Some(group_id))
            .then(|| tab.focused_session_id())
            .flatten()
    }

    pub(super) fn expand_group_if_collapsed(
        &mut self,
        group_id: Option<GroupIdDto>,
    ) -> (bool, bool) {
        if let Some(gid) = group_id
            && let Some(group) = self.groups.iter_mut().find(|g| g.id == gid)
            && group.collapsed
        {
            group.collapsed = false;
            return (true, group.persistent);
        }
        (false, false)
    }

    pub(super) fn insert_tab_at(
        &mut self,
        tab: ServerTab,
        group_id: Option<GroupIdDto>,
        index: Option<usize>,
    ) {
        let tab_id = tab.id;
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

    pub(super) fn active_multi_pane_unmaximized_mut(
        &mut self,
        active_id: TabIdDto,
    ) -> Option<&mut ServerTab> {
        let tab = self.tabs.iter_mut().find(|t| t.id == active_id)?;
        (tab.panes.len() > 1 && tab.maximized_pane.is_none()).then_some(tab)
    }

    pub(super) fn active_multi_pane_restoring_mut(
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
