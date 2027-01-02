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
                    color_tag: None,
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
            GroupActionDto::SetColorTag {
                group_id,
                color_tag,
            } => {
                let Some(group) = self.topology.groups.iter_mut().find(|g| g.id == group_id) else {
                    return Err(anyhow!("tab group {} does not exist", group_id.0));
                };
                if group.color_tag == color_tag {
                    return Ok(false);
                }
                group.color_tag = color_tag;
                if group.persistent {
                    self.sync_persisted_groups();
                }
                Ok(true)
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
                let removed = self.topology.delete_group(group_id)?;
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
                if let Some(gid) = group_id {
                    let _ = self.topology.require_group(gid)?;
                }
                let Some((_prev_idx, mut tab)) = self.topology.remove_tab(tab_id) else {
                    return Err(anyhow!("tab {} does not exist", tab_id.0));
                };
                tab.group_id = group_id;
                if group_id.is_some() {
                    // Grouped tabs inherit their group's color and drop independent tab color.
                    tab.color_tag = None;
                }
                self.topology.insert_tab_at(tab, group_id, index);
                Ok(true)
            }
            GroupActionDto::MoveGroup { group_id, index } => {
                let mutation = self.topology.move_group(group_id, index)?;
                Ok(self.apply_topology_mutation(mutation))
            }
            GroupActionDto::CreateFromTabs {
                dragged_tab,
                target_tab,
            } => {
                let inferred_dir = self
                    .topology
                    .tabs
                    .iter()
                    .find(|t| t.id == target_tab)
                    .and_then(|target| target.panes.iter().find(|p| p.id == target.focused_pane))
                    .and_then(|p| {
                        self.validated_session_local_directory_for_program(p.session_id, None)
                    })
                    .and_then(|local| {
                        let normalized: std::path::PathBuf =
                            local.logical_path().components().collect();
                        normalized.to_str().map(str::to_owned)
                    });
                let mutation =
                    self.topology
                        .create_group_from_tabs(dragged_tab, target_tab, inferred_dir)?;
                Ok(self.apply_topology_mutation(mutation))
            }
        }
    }
}
