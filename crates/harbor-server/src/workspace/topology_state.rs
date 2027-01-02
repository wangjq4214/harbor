//! Pure topology state owner for tab groups, rail ordering, tabs, focus, and scratchpad slot.

use anyhow::{Result, anyhow};
use harbor_ipc::protocol::{
    GroupIdDto, PaneIdDto, RailItemDto, SessionIdDto, SplitAxisDto, TabIdDto,
};

use super::{ServerTab, ServerTabGroup};
use crate::group_state::PersistedTabGroup;

/// Outcome of a pure topology mutation, applied uniformly by `ServerWorkspace`.
#[derive(Default)]
pub(super) struct TopologyMutation {
    pub(super) changed: bool,
    pub(super) dirty_workspace_state: bool,
    pub(super) sync_persisted_groups: bool,
    pub(super) newly_focused_session: Option<SessionIdDto>,
}

impl TopologyMutation {
    pub(super) const fn unchanged() -> Self {
        Self {
            changed: false,
            dirty_workspace_state: false,
            sync_persisted_groups: false,
            newly_focused_session: None,
        }
    }

    pub(super) const fn changed_dirty() -> Self {
        Self {
            changed: true,
            dirty_workspace_state: true,
            sync_persisted_groups: false,
            newly_focused_session: None,
        }
    }

    pub(super) const fn changed_transient() -> Self {
        Self {
            changed: true,
            dirty_workspace_state: false,
            sync_persisted_groups: false,
            newly_focused_session: None,
        }
    }

    pub(super) fn changed_if_dirty(changed: bool) -> Self {
        Self {
            changed,
            dirty_workspace_state: changed,
            sync_persisted_groups: false,
            newly_focused_session: None,
        }
    }
}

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
                color_tag: group.color_tag,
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

    pub(super) fn move_group(
        &mut self,
        group_id: GroupIdDto,
        index: usize,
    ) -> Result<TopologyMutation> {
        let _ = self.require_group(group_id)?;
        let prev_rail = self.rail_order.clone();
        let prev_persisted_order: Vec<GroupIdDto> = self
            .groups
            .iter()
            .filter(|g| g.persistent)
            .map(|g| g.id)
            .collect();
        self.rail_order
            .retain(|item| *item != RailItemDto::Group(group_id));
        let insert_at = index.min(self.rail_order.len());
        self.rail_order
            .insert(insert_at, RailItemDto::Group(group_id));
        self.normalize_tab_order();
        if self.rail_order == prev_rail {
            return Ok(TopologyMutation::unchanged());
        }
        let next_persisted_order: Vec<GroupIdDto> = self
            .groups
            .iter()
            .filter(|g| g.persistent)
            .map(|g| g.id)
            .collect();
        Ok(TopologyMutation {
            changed: true,
            dirty_workspace_state: true,
            sync_persisted_groups: next_persisted_order != prev_persisted_order,
            newly_focused_session: None,
        })
    }

    pub(super) fn set_tab_pinned(&mut self, tab_id: TabIdDto, pinned: bool) -> bool {
        let Some(pos) = self.tabs.iter().position(|t| t.id == tab_id) else {
            return false;
        };
        if self.tabs[pos].pinned == pinned {
            return false;
        }
        let group_id = self.tabs[pos].group_id;
        self.tabs[pos].pinned = pinned;

        match group_id {
            Some(gid) => {
                let mut tab = self.tabs.remove(pos);
                tab.pinned = pinned;
                // Both pinning (end of pinned zone) and unpinning (start of unpinned zone)
                // place the tab right after the last pinned member in this group.
                let insert_at = self
                    .tabs
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| t.group_id == Some(gid) && t.pinned)
                    .map(|(i, _)| i + 1)
                    .next_back()
                    .or_else(|| self.tabs.iter().position(|t| t.group_id == Some(gid)))
                    .unwrap_or(self.tabs.len());
                self.tabs.insert(insert_at, tab);
            }
            None => {
                self.rail_order
                    .retain(|item| *item != RailItemDto::Tab(tab_id));
                let pinned_count = self
                    .rail_order
                    .iter()
                    .take_while(|item| {
                        matches!(
                            item,
                            RailItemDto::Tab(tid)
                                if self
                                    .tabs
                                    .iter()
                                    .any(|t| t.id == *tid && t.group_id.is_none() && t.pinned)
                        )
                    })
                    .count();
                // Both pinning (end of pinned zone) and unpinning (start of unpinned zone)
                // place the tab right after the current pinned ungrouped prefix.
                self.rail_order
                    .insert(pinned_count, RailItemDto::Tab(tab_id));
            }
        }
        self.normalize_tab_order();
        true
    }

    pub(super) fn normalize_tab_order(&mut self) {
        let mut remaining_tabs = std::mem::take(&mut self.tabs);
        let mut remaining_groups = std::mem::take(&mut self.groups);
        let mut ordered_pinned_tabs = Vec::new();
        let mut ordered_pinned_rail = Vec::new();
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
                        let tab = remaining_tabs.remove(pos);
                        if tab.pinned {
                            ordered_pinned_tabs.push(tab);
                            ordered_pinned_rail.push(RailItemDto::Tab(tid));
                        } else {
                            ordered_tabs.push(tab);
                            cleaned_rail.push(RailItemDto::Tab(tid));
                        }
                    }
                }
                RailItemDto::Group(gid) => {
                    if let Some(gpos) = remaining_groups.iter().position(|g| g.id == gid) {
                        ordered_groups.push(remaining_groups.remove(gpos));
                        cleaned_rail.push(RailItemDto::Group(gid));
                        let mut group_pinned = Vec::new();
                        let mut group_unpinned = Vec::new();
                        let mut i = 0;
                        while i < remaining_tabs.len() {
                            if remaining_tabs[i].group_id == Some(gid) {
                                let tab = remaining_tabs.remove(i);
                                if tab.pinned {
                                    group_pinned.push(tab);
                                } else {
                                    group_unpinned.push(tab);
                                }
                            } else {
                                i += 1;
                            }
                        }
                        ordered_tabs.extend(group_pinned);
                        ordered_tabs.extend(group_unpinned);
                    }
                }
            }
        }

        for group in remaining_groups {
            let gid = group.id;
            ordered_groups.push(group);
            cleaned_rail.push(RailItemDto::Group(gid));
            let mut group_pinned = Vec::new();
            let mut group_unpinned = Vec::new();
            let mut i = 0;
            while i < remaining_tabs.len() {
                if remaining_tabs[i].group_id == Some(gid) {
                    let tab = remaining_tabs.remove(i);
                    if tab.pinned {
                        group_pinned.push(tab);
                    } else {
                        group_unpinned.push(tab);
                    }
                } else {
                    i += 1;
                }
            }
            ordered_tabs.extend(group_pinned);
            ordered_tabs.extend(group_unpinned);
        }

        for mut tab in remaining_tabs {
            tab.group_id = None;
            if tab.pinned {
                ordered_pinned_rail.push(RailItemDto::Tab(tab.id));
                ordered_pinned_tabs.push(tab);
            } else {
                cleaned_rail.push(RailItemDto::Tab(tab.id));
                ordered_tabs.push(tab);
            }
        }

        ordered_pinned_tabs.extend(ordered_tabs);
        ordered_pinned_rail.extend(cleaned_rail);
        self.tabs = ordered_pinned_tabs;
        self.groups = ordered_groups;
        self.rail_order = ordered_pinned_rail;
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

    pub(super) fn create_group_from_tabs(
        &mut self,
        dragged_tab: TabIdDto,
        target_tab: TabIdDto,
        inferred_dir: Option<String>,
    ) -> Result<TopologyMutation> {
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
            color_tag: None,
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
        target_entry.color_tag = None;
        dragged_entry.group_id = Some(gid);
        dragged_entry.color_tag = None;
        self.tabs.push(target_entry);
        self.tabs.push(dragged_entry);
        self.normalize_tab_order();
        Ok(TopologyMutation::changed_dirty())
    }

    pub(super) fn detach_pane_to_new_tab(
        &mut self,
        active_id: TabIdDto,
        pane: PaneIdDto,
        group_id: Option<GroupIdDto>,
        index: Option<usize>,
    ) -> TopologyMutation {
        if let Some(gid) = group_id
            && !self.groups.iter().any(|g| g.id == gid)
        {
            return TopologyMutation::unchanged();
        }
        let Some(source_idx) = self.tabs.iter().position(|t| t.id == active_id) else {
            return TopologyMutation::unchanged();
        };
        if self.tabs[source_idx].panes.len() <= 1 || self.tabs[source_idx].maximized_pane.is_some()
        {
            return TopologyMutation::unchanged();
        }
        let Some(moved_pane) = self.tabs[source_idx].remove_pane(pane) else {
            return TopologyMutation::unchanged();
        };
        let moved_session_id = moved_pane.session_id;
        let new_tab_id = self.alloc_tab_id();
        let (_, expanded_persistent) = self.expand_group_if_collapsed(group_id);
        let new_tab = ServerTab::single(new_tab_id, group_id, moved_pane.id, moved_session_id);
        self.insert_tab_at(new_tab, group_id, index);
        self.active_tab = Some(new_tab_id);
        TopologyMutation {
            changed: true,
            dirty_workspace_state: true,
            sync_persisted_groups: expanded_persistent,
            newly_focused_session: Some(moved_session_id),
        }
    }

    pub(super) fn merge_pane_into_tab(
        &mut self,
        active_id: TabIdDto,
        pane: PaneIdDto,
        target_tab: TabIdDto,
    ) -> TopologyMutation {
        if target_tab == active_id {
            return TopologyMutation::unchanged();
        }
        let Some(source_idx) = self.tabs.iter().position(|t| t.id == active_id) else {
            return TopologyMutation::unchanged();
        };
        let Some(target_idx) = self.tabs.iter().position(|t| t.id == target_tab) else {
            return TopologyMutation::unchanged();
        };
        if self.tabs[source_idx].panes.len() <= 1 || self.tabs[source_idx].maximized_pane.is_some()
        {
            return TopologyMutation::unchanged();
        }
        let Some(moved_pane) = self.tabs[source_idx].remove_pane(pane) else {
            return TopologyMutation::unchanged();
        };
        let target_group = self.tabs[target_idx].group_id;
        let (_, expanded_persistent) = self.expand_group_if_collapsed(target_group);
        let target = &mut self.tabs[target_idx];
        // Auto-restore target tab if maximized before splitting horizontally beside its focused pane.
        let anchor = target.focused_pane;
        target.split_pane(
            anchor,
            moved_pane.id,
            moved_pane.session_id,
            SplitAxisDto::Horizontal,
        );
        self.active_tab = Some(target_tab);
        TopologyMutation {
            changed: true,
            dirty_workspace_state: true,
            sync_persisted_groups: expanded_persistent,
            newly_focused_session: Some(moved_pane.session_id),
        }
    }

    pub(super) fn promote_scratchpad_to_tab(&mut self) -> Option<(SessionIdDto, TopologyMutation)> {
        let sid = self.scratchpad_session.take()?;
        let tab_id = self.alloc_tab_id();
        let pane_id = self.alloc_pane_id();
        let tab = ServerTab::single(tab_id, None, pane_id, sid);
        self.insert_tab_at(tab, None, None);
        self.active_tab = Some(tab_id);
        Some((
            sid,
            TopologyMutation {
                changed: true,
                dirty_workspace_state: true,
                sync_persisted_groups: false,
                newly_focused_session: None,
            },
        ))
    }
}
