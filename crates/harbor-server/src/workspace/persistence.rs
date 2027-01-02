//! Persistence coordination for tab groups, debounced workspace state, and startup notices.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use harbor_ipc::protocol::HostEffectDto;

use super::ServerTabGroup;
use crate::group_state::{PersistedTabGroup, load_persisted_groups, save_persisted_groups};
use crate::workspace_state::{
    PersistedWorkspace, load_persisted_workspace, save_persisted_workspace,
};

pub(super) const WORKSPACE_SAVE_DEBOUNCE: Duration = Duration::from_millis(750);

/// Owns state-file paths, debounce deadlines, cold-restore gating, and startup notices.
pub(super) struct PersistenceCoordinator {
    group_state_path: Option<PathBuf>,
    workspace_state_path: Option<PathBuf>,
    workspace_state_deadline: Option<Instant>,
    cold_restore_attempted: bool,
    pending_startup_notices: Vec<HostEffectDto>,
}

impl PersistenceCoordinator {
    pub(super) fn from_config_path(
        config_path: Option<&Path>,
        instance_key: Option<&str>,
    ) -> (Self, Vec<PersistedTabGroup>) {
        let dir = config_path.and_then(Path::parent);
        let group_state_path = dir.map(|d| harbor_config::tab_groups_path_in_dir(d, instance_key));
        let workspace_state_path =
            dir.map(|d| harbor_config::workspace_state_path_in_dir(d, instance_key));
        let restored = group_state_path
            .as_deref()
            .map(load_persisted_groups)
            .unwrap_or_default();
        let coordinator = Self {
            group_state_path,
            workspace_state_path,
            workspace_state_deadline: None,
            cold_restore_attempted: false,
            pending_startup_notices: Vec::new(),
        };
        (coordinator, restored)
    }

    pub(super) fn sync_persisted_groups(&self, groups: &[ServerTabGroup]) {
        let Some(path) = &self.group_state_path else {
            return;
        };
        let persisted: Vec<PersistedTabGroup> = groups
            .iter()
            .filter(|group| group.persistent)
            .map(|group| PersistedTabGroup {
                id: group.id,
                name: group.name.clone(),
                default_directory: group.default_directory.clone(),
                color_tag: group.color_tag,
                collapsed: group.collapsed,
            })
            .collect();
        if let Err(err) = save_persisted_groups(path, &persisted) {
            tracing::warn!(path = %path.display(), %err, "failed to persist tab groups");
        }
    }

    pub(super) fn mark_dirty(&mut self, restore_enabled: bool, now: Instant) {
        if !restore_enabled || self.workspace_state_path.is_none() {
            return;
        }
        self.workspace_state_deadline
            .get_or_insert(now + WORKSPACE_SAVE_DEBOUNCE);
    }

    pub(super) fn clear_deadline(&mut self) {
        self.workspace_state_deadline = None;
    }

    pub(super) fn deadline(&self) -> Option<Instant> {
        self.workspace_state_deadline
    }

    pub(super) fn is_due(&self, now: Instant) -> bool {
        self.workspace_state_deadline.is_some_and(|d| now >= d)
    }

    pub(super) fn should_save_snapshot(&mut self, restore_enabled: bool) -> Option<&Path> {
        self.workspace_state_deadline = None;
        if !restore_enabled {
            return None;
        }
        self.workspace_state_path.as_deref()
    }

    pub(super) fn save_snapshot(path: &Path, snapshot: &PersistedWorkspace) {
        if let Err(err) = save_persisted_workspace(path, snapshot) {
            tracing::warn!(path = %path.display(), %err, "failed to persist workspace state");
        }
    }

    pub(super) fn begin_cold_restore(&mut self, restore_enabled: bool) -> bool {
        if self.cold_restore_attempted || !restore_enabled {
            return false;
        }
        self.cold_restore_attempted = true;
        true
    }

    pub(super) fn load_workspace_snapshot(&self) -> Option<PersistedWorkspace> {
        let path = self.workspace_state_path.as_deref()?;
        load_persisted_workspace(path)
    }

    pub(super) fn push_startup_notice(&mut self, message: String) {
        self.pending_startup_notices.push(HostEffectDto::Notice {
            is_error: false,
            message,
        });
    }

    pub(super) fn take_startup_notices(&mut self) -> Vec<HostEffectDto> {
        std::mem::take(&mut self.pending_startup_notices)
    }

    #[cfg(test)]
    pub(super) fn set_workspace_state_path(&mut self, path: Option<PathBuf>) {
        self.workspace_state_path = path;
    }

    #[cfg(test)]
    pub(super) fn set_deadline(&mut self, deadline: Option<Instant>) {
        self.workspace_state_deadline = deadline;
    }

    #[cfg(test)]
    pub(super) fn cold_restore_attempted(&self) -> bool {
        self.cold_restore_attempted
    }
}
