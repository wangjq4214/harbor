//! Cold-start workspace layout restoration and safe CWD/profile fallback.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use harbor_config::ProfileId;
use harbor_ipc::protocol::{
    GroupIdDto, HostEffectDto, PaneIdDto, PaneNodeDto, RailItemDto, SessionIdDto, TabIdDto,
};
use harbor_pty::{ExecutablePolicy, ShellCommand};
use harbor_terminal::TerminalSize;

use super::{DEFAULT_COLS, DEFAULT_ROWS, ServerPane, ServerTab, ServerTabGroup, ServerWorkspace};
use crate::runtime::ServerControl;
use crate::workspace_state::{PersistedPaneNode, load_persisted_workspace};

impl ServerWorkspace {
    /// Drains non-blocking startup notices (e.g., missing saved profiles) for the attaching client.
    pub fn take_pending_startup_notices(&mut self) -> Vec<HostEffectDto> {
        std::mem::take(&mut self.pending_startup_notices)
    }

    /// Restores the saved workspace snapshot once on cold start when
    /// `[workspace].restore_session = true` and no live sessions exist.
    pub fn restore_workspace_if_enabled(&mut self, wake_tx: &mpsc::Sender<ServerControl>) {
        if self.cold_restore_attempted || !self.settings.workspace.restore_session {
            return;
        }
        if !self.tabs.is_empty() {
            self.cold_restore_attempted = true;
            return;
        }
        self.cold_restore_attempted = true;

        let Some(path) = self.workspace_state_path.clone() else {
            return;
        };
        let Some(snapshot) = load_persisted_workspace(&path) else {
            return;
        };
        if snapshot.tabs.is_empty() {
            return;
        }

        // Reconcile groups with tab-groups.json (already loaded into self.groups).
        let existing_group_ids: HashSet<GroupIdDto> = self.groups.iter().map(|g| g.id).collect();
        let referenced_group_ids: HashSet<GroupIdDto> =
            snapshot.tabs.iter().filter_map(|t| t.group_id).collect();
        let mut max_group_id = self.groups.iter().map(|g| g.id.0).max().unwrap_or(0);
        for group in &snapshot.groups {
            max_group_id = max_group_id.max(group.id.0);
            if existing_group_ids.contains(&group.id) {
                continue;
            }
            if referenced_group_ids.contains(&group.id) {
                self.groups.push(ServerTabGroup {
                    id: group.id,
                    name: group.name.clone(),
                    default_directory: group.default_directory.clone(),
                    collapsed: group.collapsed,
                    // Do not silently resurrect a deleted persistent group definition in
                    // tab-groups.json; keep it alive only for its restored open tabs.
                    persistent: false,
                });
            }
        }

        let group_dirs: HashMap<GroupIdDto, Option<String>> = self
            .groups
            .iter()
            .map(|g| (g.id, g.default_directory.clone()))
            .collect();

        // Advance ID counters past every restored ID to prevent future collisions.
        let max_tab_id = snapshot.tabs.iter().map(|t| t.id.0).max().unwrap_or(0);
        let max_pane_id = snapshot
            .tabs
            .iter()
            .flat_map(|t| t.panes.iter().map(|p| p.id.0))
            .max()
            .unwrap_or(0);
        self.next_group_id = self.next_group_id.max(max_group_id.saturating_add(1));
        self.next_tab_id = self.next_tab_id.max(max_tab_id.saturating_add(1));
        self.next_pane_id = self.next_pane_id.max(max_pane_id.saturating_add(1));

        let size = TerminalSize {
            rows: DEFAULT_ROWS,
            cols: DEFAULT_COLS,
        };
        let mut restored_tabs = Vec::with_capacity(snapshot.tabs.len());
        let mut restored_tab_ids = HashSet::with_capacity(snapshot.tabs.len());

        for ptab in snapshot.tabs {
            let group_id = ptab.group_id.filter(|gid| group_dirs.contains_key(gid));
            let group_default_dir = group_id
                .and_then(|gid| group_dirs.get(&gid))
                .and_then(|d| d.as_deref());

            let mut pane_sessions = HashMap::with_capacity(ptab.panes.len());
            let mut restored_panes = Vec::with_capacity(ptab.panes.len());

            for ppane in ptab.panes {
                // Reserved OSC 7577 slot (#292): intentionally ignored until trust/auth ships.
                let _ = &ppane.resume;

                let (cmd, profile_id) = self.resolve_restored_pane_command(
                    ppane.profile_id.as_deref(),
                    ppane.cwd.as_deref(),
                    group_default_dir,
                );
                match self.spawn_session_with_profile(size, &cmd, profile_id, wake_tx) {
                    Ok(session_id) => {
                        pane_sessions.insert(ppane.id, session_id);
                        restored_panes.push(ServerPane {
                            id: ppane.id,
                            session_id,
                        });
                    }
                    Err(err) => {
                        tracing::warn!(
                            pane_id = ppane.id.0,
                            tab_id = ptab.id.0,
                            %err,
                            "failed to spawn session while restoring workspace pane"
                        );
                        self.pending_startup_notices.push(HostEffectDto::Notice {
                            is_error: false,
                            message: format!(
                                "A saved pane could not be restored ({err}); skipped pane."
                            ),
                        });
                    }
                }
            }

            if restored_panes.is_empty() {
                continue;
            }
            let Some(tree) = prune_and_map_tree(&ptab.tree, &pane_sessions) else {
                for pane in restored_panes {
                    self.retire_session(pane.session_id);
                }
                continue;
            };
            let focused_pane = if pane_sessions.contains_key(&ptab.focused_pane) {
                ptab.focused_pane
            } else {
                restored_panes[0].id
            };
            let maximized_pane = ptab
                .maximized_pane
                .filter(|pid| restored_panes.len() > 1 && pane_sessions.contains_key(pid));

            restored_tab_ids.insert(ptab.id);
            restored_tabs.push(ServerTab {
                id: ptab.id,
                group_id,
                focused_pane,
                maximized_pane,
                // Always reset broadcast_input on restore (ADR 0124).
                broadcast_input: false,
                tree,
                panes: restored_panes,
            });
        }

        if restored_tabs.is_empty() {
            return;
        }

        let valid_group_ids: HashSet<GroupIdDto> = self.groups.iter().map(|g| g.id).collect();
        let ungrouped_tab_ids: HashSet<TabIdDto> = restored_tabs
            .iter()
            .filter(|t| t.group_id.is_none())
            .map(|t| t.id)
            .collect();
        let mut rail_order = Vec::with_capacity(snapshot.rail_order.len() + self.groups.len());
        for item in snapshot.rail_order {
            match item {
                RailItemDto::Group(gid) if valid_group_ids.contains(&gid) => {
                    rail_order.push(RailItemDto::Group(gid));
                }
                RailItemDto::Tab(tid)
                    if restored_tab_ids.contains(&tid) && ungrouped_tab_ids.contains(&tid) =>
                {
                    rail_order.push(RailItemDto::Tab(tid));
                }
                _ => {}
            }
        }

        self.rail_order = rail_order;
        self.tabs = restored_tabs;
        self.normalize_tab_order();
        self.active_tab = snapshot
            .active_tab
            .filter(|tid| self.tabs.iter().any(|t| t.id == *tid))
            .or_else(|| self.tabs.first().map(|t| t.id));
    }

    pub(super) fn resolve_restored_pane_command(
        &mut self,
        saved_profile_id: Option<&str>,
        saved_cwd: Option<&str>,
        group_default_dir: Option<&str>,
    ) -> (ShellCommand, Option<ProfileId>) {
        let valid_saved_cwd = saved_cwd
            .and_then(validate_saved_local_directory)
            .map(|local| local.path().to_path_buf());
        let fallback_dir = valid_saved_cwd
            .clone()
            .or_else(|| self.resolve_fallback_directory(group_default_dir));

        let Some(raw_pid) = saved_profile_id else {
            return (self.default_shell_in_dir(fallback_dir), None);
        };

        let Some(profile) = self.settings.profiles.get(raw_pid) else {
            self.pending_startup_notices.push(HostEffectDto::Notice {
                is_error: false,
                message: format!(
                    "Saved profile '{raw_pid}' is missing from config.toml; launched default shell instead."
                ),
            });
            return (self.default_shell_in_dir(fallback_dir), None);
        };

        if let Some(recipe) = &profile.project {
            return match super::project_launch::resolve(profile, recipe) {
                Ok(cmd) => (cmd, ProfileId::new(raw_pid)),
                Err(err) => {
                    tracing::warn!(
                        profile_id = raw_pid,
                        %err,
                        "saved project profile unavailable during restore; falling back to default shell"
                    );
                    self.pending_startup_notices.push(HostEffectDto::Notice {
                        is_error: false,
                        message: format!(
                            "Saved profile '{raw_pid}' could not be restored ({err}); launched default shell instead."
                        ),
                    });
                    (self.default_shell_in_dir(fallback_dir), None)
                }
            };
        }

        let directory = valid_saved_cwd
            .or_else(|| {
                profile
                    .launch
                    .directory
                    .as_deref()
                    .filter(|p| p.is_absolute() && p.is_dir())
                    .map(Path::to_path_buf)
            })
            .or_else(|| self.resolve_fallback_directory(group_default_dir));

        let command = ShellCommand {
            executable_policy: ExecutablePolicy::Strict,
            program: profile.launch.program.clone(),
            args: profile.launch.args.clone(),
            environment: profile.launch.environment.clone(),
            directory,
        };
        (command, ProfileId::new(raw_pid))
    }

    pub(super) fn resolve_fallback_directory(
        &self,
        group_default_dir: Option<&str>,
    ) -> Option<PathBuf> {
        group_default_dir
            .and_then(|raw| self.resolve_group_directory(raw).ok())
            .or_else(|| {
                self.settings
                    .shell
                    .directory
                    .as_deref()
                    .filter(|p| p.is_absolute() && p.is_dir())
                    .map(Path::to_path_buf)
            })
            .or_else(|| harbor_config::default_launch_directory().ok())
    }

    fn default_shell_in_dir(&self, directory: Option<PathBuf>) -> ShellCommand {
        ShellCommand {
            program: self.settings.shell.program.clone(),
            args: self.settings.shell.args.clone(),
            environment: self.settings.shell.environment.clone(),
            directory,
            ..ShellCommand::default()
        }
    }
}

fn validate_saved_local_directory(raw: &str) -> Option<harbor_pty::LocalDirectory> {
    if let Some(local) = harbor_pty::local_directory(None, raw) {
        return Some(local);
    }
    #[cfg(windows)]
    {
        let bytes = raw.as_bytes();
        if bytes.len() >= 3
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && (bytes[2] == b'\\' || bytes[2] == b'/')
        {
            let normalized = format!("/{}", raw.replace('\\', "/"));
            return harbor_pty::local_directory(None, &normalized);
        }
    }
    None
}

fn prune_and_map_tree(
    node: &PersistedPaneNode,
    sessions: &HashMap<PaneIdDto, SessionIdDto>,
) -> Option<PaneNodeDto> {
    match node {
        PersistedPaneNode::Leaf { pane_id } => {
            sessions
                .get(pane_id)
                .copied()
                .map(|session_id| PaneNodeDto::Leaf {
                    pane_id: *pane_id,
                    session_id,
                })
        }
        PersistedPaneNode::Split {
            axis,
            ratio,
            first,
            second,
        } => {
            let left = prune_and_map_tree(first, sessions);
            let right = prune_and_map_tree(second, sessions);
            match (left, right) {
                (Some(first), Some(second)) => Some(PaneNodeDto::Split {
                    axis: *axis,
                    ratio: *ratio,
                    first: Box::new(first),
                    second: Box::new(second),
                }),
                (Some(only), None) | (None, Some(only)) => Some(only),
                (None, None) => None,
            }
        }
    }
}
