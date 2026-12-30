//! Server workspace tab-group management actions.

use std::time::Instant;

use anyhow::{Result, anyhow};
use harbor_ipc::protocol::{GroupActionDto, RailItemDto};

use super::{ServerTabGroup, ServerWorkspace};
use crate::group_state::{normalize_group_directory, normalize_group_name};

impl ServerWorkspace {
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
                let id = self.topology.alloc_group_id();
                let normalized_name = normalize_group_name(&name, id);
                let normalized_dir = normalize_group_directory(default_directory);
                self.topology.groups.push(ServerTabGroup {
                    id,
                    name: normalized_name,
                    default_directory: normalized_dir,
                    collapsed: false,
                    persistent,
                });
                self.topology.rail_order.push(RailItemDto::Group(id));
                self.topology.normalize_tab_order();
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
                let Some(group) = self.topology.groups.iter_mut().find(|g| g.id == group_id) else {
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
                let Some(group) = self.topology.groups.iter_mut().find(|g| g.id == group_id) else {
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
                let Some(group) = self.topology.groups.iter_mut().find(|g| g.id == group_id) else {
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
                let Some(pos) = self.topology.groups.iter().position(|g| g.id == group_id) else {
                    return Err(anyhow!("tab group {} does not exist", group_id.0));
                };
                let removed = self.topology.groups.remove(pos);
                let mut member_ids = Vec::new();
                for tab in &mut self.topology.tabs {
                    if tab.group_id == Some(group_id) {
                        tab.group_id = None;
                        member_ids.push(tab.id);
                    }
                }
                let mut next_rail =
                    Vec::with_capacity(self.topology.rail_order.len() + member_ids.len());
                for item in std::mem::take(&mut self.topology.rail_order) {
                    if item == RailItemDto::Group(group_id) {
                        next_rail.extend(member_ids.iter().copied().map(RailItemDto::Tab));
                    } else {
                        next_rail.push(item);
                    }
                }
                self.topology.rail_order = next_rail;
                self.topology.normalize_tab_order();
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
                let Some(tab_pos) = self.topology.tabs.iter().position(|t| t.id == tab_id) else {
                    return Err(anyhow!("tab {} does not exist", tab_id.0));
                };
                if let Some(gid) = group_id {
                    let _ = self.require_group(gid)?;
                }
                let prev_group = self.topology.tabs[tab_pos].group_id;
                if prev_group.is_none() {
                    self.topology
                        .rail_order
                        .retain(|item| *item != RailItemDto::Tab(tab_id));
                }
                let mut tab = self.topology.tabs.remove(tab_pos);
                tab.group_id = group_id;
                self.topology.insert_tab_at(tab, group_id, index);
                Ok(true)
            }
            GroupActionDto::CreateFromTabs {
                dragged_tab,
                target_tab,
            } => {
                if dragged_tab == target_tab {
                    return Err(anyhow!("cannot create a tab group from a single tab"));
                }
                let Some(dragged) = self.topology.tabs.iter().find(|t| t.id == dragged_tab) else {
                    return Err(anyhow!("tab {} does not exist", dragged_tab.0));
                };
                let Some(target) = self.topology.tabs.iter().find(|t| t.id == target_tab) else {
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

                let gid = self.topology.alloc_group_id();
                let inferred_name = inferred_dir
                    .as_deref()
                    .and_then(|p| std::path::Path::new(p).file_name())
                    .and_then(|n| n.to_str())
                    .map(str::trim)
                    .filter(|n| !n.is_empty())
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("Group {}", gid.0));

                self.topology.groups.push(ServerTabGroup {
                    id: gid,
                    name: inferred_name,
                    default_directory: inferred_dir,
                    collapsed: false,
                    persistent: false,
                });

                self.topology
                    .rail_order
                    .retain(|item| *item != RailItemDto::Tab(dragged_tab));
                let mut replaced = false;
                for item in &mut self.topology.rail_order {
                    if *item == RailItemDto::Tab(target_tab) {
                        *item = RailItemDto::Group(gid);
                        replaced = true;
                        break;
                    }
                }
                if !replaced {
                    self.topology.rail_order.push(RailItemDto::Group(gid));
                }

                let target_pos = self
                    .topology
                    .tabs
                    .iter()
                    .position(|t| t.id == target_tab)
                    .expect("target tab verified above");
                let mut target_entry = self.topology.tabs.remove(target_pos);
                let dragged_pos = self
                    .topology
                    .tabs
                    .iter()
                    .position(|t| t.id == dragged_tab)
                    .expect("dragged tab verified above");
                let mut dragged_entry = self.topology.tabs.remove(dragged_pos);

                target_entry.group_id = Some(gid);
                dragged_entry.group_id = Some(gid);
                self.topology.tabs.push(target_entry);
                self.topology.tabs.push(dragged_entry);
                self.topology.normalize_tab_order();
                Ok(true)
            }
        }
    }
}
