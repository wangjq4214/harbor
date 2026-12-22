//! Server-owned headless workspace, sessions, and PTY lifecycle.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::time::{Duration, Instant};

use harbor_config::{Osc52WritePolicy, ProfileId, Settings, SettingsLoad};
use harbor_ipc::protocol::{
    ConfigUpdateDto, GroupIdDto, HostEffectDto, PaneIdDto, PaneNodeDto, RailItemDto, ServerMessage,
    SessionIdDto, TabIdDto,
};
use harbor_pty::{LocalDirectory, ShellCommand};
use harbor_terminal::{
    ClipboardDelivery, CommandStatus, ProgramStatusKind, ProgressState, Terminal, TerminalSize,
    TerminalUpdate, WorkingDirectoryMetadata,
};

use crate::notification_rate_limit::NotificationRateLimiter;

mod commands;
mod pane_tree;
mod project_launch;
mod restore;
mod search;
pub(crate) use search::empty_search_matches;
mod session;
mod topology;

pub use search::SearchQueryOutcome;

const DEFAULT_ROWS: usize = 24;
const DEFAULT_COLS: usize = 80;
const MAX_PENDING_UPDATES: usize = 8;
const WORKSPACE_SAVE_DEBOUNCE: Duration = Duration::from_millis(750);

struct ServerPane {
    id: PaneIdDto,
    session_id: SessionIdDto,
}

struct ServerTabGroup {
    id: GroupIdDto,
    name: String,
    default_directory: Option<String>,
    collapsed: bool,
    persistent: bool,
}

struct ServerTab {
    id: TabIdDto,
    group_id: Option<GroupIdDto>,
    focused_pane: PaneIdDto,
    maximized_pane: Option<PaneIdDto>,
    broadcast_input: bool,
    tree: PaneNodeDto,
    panes: Vec<ServerPane>,
}

impl ServerTab {
    fn focused_session_id(&self) -> Option<SessionIdDto> {
        self.panes
            .iter()
            .find(|p| p.id == self.focused_pane)
            .map(|p| p.session_id)
    }

    fn split_focused(
        &mut self,
        new_pane: PaneIdDto,
        new_session: SessionIdDto,
        axis: harbor_ipc::protocol::SplitAxisDto,
    ) -> bool {
        if !pane_tree::split_tree(
            &mut self.tree,
            self.focused_pane,
            new_pane,
            new_session,
            axis,
        ) {
            return false;
        }
        self.panes.push(ServerPane {
            id: new_pane,
            session_id: new_session,
        });
        self.focused_pane = new_pane;
        self.maximized_pane = None;
        true
    }

    fn clear_broadcast_if_single_or_maximized(&mut self) {
        if self.panes.len() <= 1 || self.maximized_pane.is_some() {
            self.broadcast_input = false;
        }
    }
}

struct ServerSession {
    id: SessionIdDto,
    profile_id: Option<ProfileId>,
    terminal: Terminal,
    title: String,
    shell_fallback: String,
    working_directory: Option<WorkingDirectoryMetadata>,
    command_status: Option<CommandStatus>,
    progress: ProgressState,
    program_status: Option<ProgramStatusKind>,
    needs_attention: bool,
    unread: bool,
    size: TerminalSize,
    next_update_id: u64,
    pending_updates: BTreeMap<u64, TerminalUpdate>,
    synced_images: HashMap<u32, u64>,
}

impl ServerSession {
    pub(super) fn window_title(&self) -> String {
        format!("{} — Harbor", self.title)
    }

    pub(super) fn reset_metadata(&mut self) -> bool {
        let mut changed = false;
        if self.title != self.shell_fallback {
            self.title.clone_from(&self.shell_fallback);
            changed = true;
        }
        if self.command_status.take().is_some() {
            changed = true;
        }
        if self.progress != ProgressState::Hidden {
            self.progress = ProgressState::Hidden;
            changed = true;
        }
        if self.program_status.take().is_some() {
            changed = true;
        }
        if self.needs_attention {
            self.needs_attention = false;
            changed = true;
        }
        if self.unread {
            self.unread = false;
            changed = true;
        }
        changed
    }
}

pub(super) fn map_config_diagnostics(
    diagnostics: &[harbor_config::Diagnostic],
) -> Vec<(bool, String)> {
    diagnostics
        .iter()
        .map(|d| {
            (
                d.level == harbor_config::DiagnosticLevel::Error,
                d.message.clone(),
            )
        })
        .collect()
}

/// OS tray notification queued by `ServerWorkspace` for `harbor-server`'s tray host.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TrayNotification {
    pub session_id: SessionIdDto,
    pub title: String,
    pub body: String,
}

/// Outcome of draining PTY output and events for one session.
pub struct DrainOutcome {
    pub terminal_update: Option<ServerMessage>,
    pub image_messages: Vec<ServerMessage>,
    pub host_effects: Vec<HostEffectDto>,
    pub tray_notifications: Vec<TrayNotification>,
    pub topology_changed: bool,
    pub more_pending: bool,
}

/// Authoritative server-side terminal and workspace state.
pub struct ServerWorkspace {
    groups: Vec<ServerTabGroup>,
    rail_order: Vec<RailItemDto>,
    tabs: Vec<ServerTab>,
    sessions: HashMap<SessionIdDto, ServerSession>,
    active_tab: Option<TabIdDto>,
    next_group_id: u64,
    next_tab_id: u64,
    next_pane_id: u64,
    next_session_id: u64,
    settings: Settings,
    config_path: Option<PathBuf>,
    group_state_path: Option<PathBuf>,
    workspace_state_path: Option<PathBuf>,
    workspace_state_dirty: bool,
    workspace_state_deadline: Option<Instant>,
    cold_restore_attempted: bool,
    pending_startup_notices: Vec<HostEffectDto>,
    config_diagnostics: Vec<(bool, String)>,
    backdrop_available: bool,
    search: search::WorkspaceSearch,
    pending_quick_save: Option<crate::profile_save::SaveTransaction>,
    notification_limiter: NotificationRateLimiter,
}

impl ServerWorkspace {
    pub fn new(config_path: Option<PathBuf>, loaded: SettingsLoad) -> Self {
        Self::new_with_instance_key(config_path, loaded, None)
    }

    pub fn new_with_instance_key(
        config_path: Option<PathBuf>,
        loaded: SettingsLoad,
        instance_key: Option<&str>,
    ) -> Self {
        let config_diagnostics = map_config_diagnostics(&loaded.diagnostics);
        let group_state_path = config_path
            .as_deref()
            .and_then(std::path::Path::parent)
            .map(|dir| harbor_config::tab_groups_path_in_dir(dir, instance_key));
        let workspace_state_path = config_path
            .as_deref()
            .and_then(std::path::Path::parent)
            .map(|dir| harbor_config::workspace_state_path_in_dir(dir, instance_key));
        let restored = group_state_path
            .as_deref()
            .map(crate::group_state::load_persisted_groups)
            .unwrap_or_default();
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
            sessions: HashMap::new(),
            active_tab: None,
            next_group_id: max_group_id.saturating_add(1).max(1),
            next_tab_id: 1,
            next_pane_id: 1,
            next_session_id: 1,
            settings: loaded.settings,
            config_path,
            group_state_path,
            workspace_state_path,
            workspace_state_dirty: false,
            workspace_state_deadline: None,
            cold_restore_attempted: false,
            pending_startup_notices: Vec::new(),
            config_diagnostics,
            backdrop_available: false,
            search: search::WorkspaceSearch::default(),
            pending_quick_save: None,
            notification_limiter: NotificationRateLimiter::default(),
        }
    }

    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn config_dto(&self) -> ConfigUpdateDto {
        ConfigUpdateDto {
            font_family: self.settings.font.family.clone(),
            font_size: self.settings.font.size,
            palette: self.settings.colors,
            appearance: self.settings.appearance,
            raw_keybindings: self.settings.keybindings.clone(),
            profiles: self.settings.profiles.clone(),
            diagnostics: self.config_diagnostics.clone(),
        }
    }

    pub(super) fn sync_persisted_groups(&self) {
        let Some(path) = &self.group_state_path else {
            return;
        };
        let persisted: Vec<crate::group_state::PersistedTabGroup> = self
            .groups
            .iter()
            .filter(|group| group.persistent)
            .map(|group| crate::group_state::PersistedTabGroup {
                id: group.id,
                name: group.name.clone(),
                default_directory: group.default_directory.clone(),
                collapsed: group.collapsed,
            })
            .collect();
        if let Err(err) = crate::group_state::save_persisted_groups(path, &persisted) {
            tracing::warn!(path = %path.display(), %err, "failed to persist tab groups");
        }
    }

    pub(crate) fn capture_persisted_workspace(&self) -> crate::workspace_state::PersistedWorkspace {
        use crate::workspace_state::{
            PersistedPane, PersistedPaneNode, PersistedTab, PersistedWorkspace,
            PersistedWorkspaceGroup,
        };

        fn map_tree(node: &PaneNodeDto) -> PersistedPaneNode {
            match node {
                PaneNodeDto::Leaf { pane_id, .. } => PersistedPaneNode::Leaf { pane_id: *pane_id },
                PaneNodeDto::Split {
                    axis,
                    ratio,
                    first,
                    second,
                } => PersistedPaneNode::Split {
                    axis: *axis,
                    ratio: *ratio,
                    first: Box::new(map_tree(first)),
                    second: Box::new(map_tree(second)),
                },
            }
        }

        let groups = self
            .groups
            .iter()
            .map(|group| PersistedWorkspaceGroup {
                id: group.id,
                name: group.name.clone(),
                default_directory: group.default_directory.clone(),
                collapsed: group.collapsed,
                persistent: group.persistent,
            })
            .collect();

        let tabs = self
            .tabs
            .iter()
            .map(|tab| {
                let panes = tab
                    .panes
                    .iter()
                    .map(|pane| {
                        let session = self.sessions.get(&pane.session_id);
                        let profile_id = session
                            .and_then(|s| s.profile_id.as_ref())
                            .map(|id| id.as_str().to_owned());
                        let cwd = session
                            .and_then(|s| s.working_directory.as_ref())
                            .and_then(|meta| harbor_pty::local_directory(meta.host(), meta.path()))
                            .and_then(|local| local.path().to_str().map(str::to_owned));
                        PersistedPane {
                            id: pane.id,
                            profile_id,
                            cwd,
                            resume: None,
                        }
                    })
                    .collect();
                PersistedTab {
                    id: tab.id,
                    group_id: tab.group_id,
                    focused_pane: tab.focused_pane,
                    maximized_pane: tab.maximized_pane,
                    tree: map_tree(&tab.tree),
                    panes,
                }
            })
            .collect();

        let rail_order = if self.rail_order.is_empty() && !self.tabs.is_empty() {
            self.tabs.iter().map(|t| RailItemDto::Tab(t.id)).collect()
        } else {
            self.rail_order.clone()
        };

        PersistedWorkspace {
            groups,
            rail_order,
            tabs,
            active_tab: self.active_tab.or_else(|| self.tabs.first().map(|t| t.id)),
        }
    }

    pub(super) fn mark_workspace_state_dirty(&mut self, now: Instant) {
        if !self.settings.workspace.restore_session || self.workspace_state_path.is_none() {
            return;
        }
        self.workspace_state_dirty = true;
        if self.workspace_state_deadline.is_none() {
            self.workspace_state_deadline = Some(now + WORKSPACE_SAVE_DEBOUNCE);
        }
    }

    /// Flushes the current workspace snapshot synchronously when `restore_session` is enabled.
    /// Save failures are logged and never crash or block shutdown.
    pub fn flush_workspace_state_if_enabled(&mut self) {
        self.workspace_state_dirty = false;
        self.workspace_state_deadline = None;
        if !self.settings.workspace.restore_session {
            return;
        }
        let Some(path) = self.workspace_state_path.as_deref() else {
            return;
        };
        let snapshot = self.capture_persisted_workspace();
        if let Err(err) = crate::workspace_state::save_persisted_workspace(path, &snapshot) {
            tracing::warn!(path = %path.display(), %err, "failed to persist workspace state");
        }
    }

    /// Persists debounced workspace state once its deadline has elapsed.
    pub fn poll_workspace_state_save(&mut self, now: Instant) {
        if self.workspace_state_dirty && self.workspace_state_deadline.is_some_and(|d| now >= d) {
            self.flush_workspace_state_if_enabled();
        }
    }

    fn alloc_group_id(&mut self) -> GroupIdDto {
        let id = GroupIdDto(self.next_group_id);
        self.next_group_id += 1;
        id
    }

    fn alloc_tab_id(&mut self) -> TabIdDto {
        let id = TabIdDto(self.next_tab_id);
        self.next_tab_id += 1;
        id
    }

    fn alloc_pane_id(&mut self) -> PaneIdDto {
        let id = PaneIdDto(self.next_pane_id);
        self.next_pane_id += 1;
        id
    }

    fn alloc_session_id(&mut self) -> SessionIdDto {
        let id = SessionIdDto(self.next_session_id);
        self.next_session_id += 1;
        id
    }

    fn default_shell_command(&self) -> ShellCommand {
        ShellCommand {
            program: self.settings.shell.program.clone(),
            args: self.settings.shell.args.clone(),
            environment: self.settings.shell.environment.clone(),
            directory: self
                .settings
                .shell
                .directory
                .clone()
                .or_else(|| harbor_config::default_launch_directory().ok()),
            ..ShellCommand::default()
        }
    }

    pub(super) fn resolve_group_directory(&self, raw: &str) -> anyhow::Result<PathBuf> {
        resolve_group_directory_with(raw, harbor_config::expand_tilde_path)
    }

    pub(super) fn validated_session_local_directory(
        &self,
        session_id: SessionIdDto,
    ) -> Option<LocalDirectory> {
        let meta = self.sessions.get(&session_id)?.working_directory.as_ref()?;
        harbor_pty::local_directory(meta.host(), meta.path())
    }

    pub(super) fn session_group_id(&self, session_id: SessionIdDto) -> Option<GroupIdDto> {
        self.tabs
            .iter()
            .find(|t| t.panes.iter().any(|p| p.session_id == session_id))
            .and_then(|t| t.group_id)
    }

    pub(super) fn active_session_in_group(&self, group_id: GroupIdDto) -> Option<SessionIdDto> {
        let active_id = self.active_tab?;
        let tab = self.tabs.iter().find(|t| t.id == active_id)?;
        (tab.group_id == Some(group_id))
            .then(|| tab.focused_session_id())
            .flatten()
    }

    pub(super) fn shell_command_for_group_fallback(
        &self,
        group_id: Option<GroupIdDto>,
    ) -> anyhow::Result<ShellCommand> {
        if let Some(gid) = group_id {
            let group = self
                .groups
                .iter()
                .find(|g| g.id == gid)
                .ok_or_else(|| anyhow::anyhow!("tab group {} does not exist", gid.0))?;
            if let Some(raw) = group.default_directory.as_deref() {
                let directory = self.resolve_group_directory(raw)?;
                return Ok(ShellCommand {
                    program: self.settings.shell.program.clone(),
                    args: self.settings.shell.args.clone(),
                    environment: self.settings.shell.environment.clone(),
                    directory: Some(directory),
                    ..ShellCommand::default()
                });
            }
        }
        Ok(self.default_shell_command())
    }

    pub(super) fn shell_command_for_group(
        &self,
        group_id: Option<GroupIdDto>,
    ) -> anyhow::Result<(ShellCommand, Option<LocalDirectory>)> {
        if let Some(gid) = group_id {
            if !self.groups.iter().any(|g| g.id == gid) {
                return Err(anyhow::anyhow!("tab group {} does not exist", gid.0));
            }
            if let Some(active_sid) = self.active_session_in_group(gid)
                && let Some(local) = self.validated_session_local_directory(active_sid)
            {
                let mut cmd = self.default_shell_command();
                cmd.directory = Some(local.path().to_path_buf());
                return Ok((cmd, Some(local)));
            }
            return Ok((self.shell_command_for_group_fallback(Some(gid))?, None));
        }
        Ok((self.default_shell_command(), None))
    }

    fn clipboard_delivery(&self) -> ClipboardDelivery {
        match self.settings.clipboard.osc52_write {
            Osc52WritePolicy::Deny => ClipboardDelivery::Discard,
            Osc52WritePolicy::Allow | Osc52WritePolicy::Confirm => ClipboardDelivery::Latest,
        }
    }
}

fn resolve_group_directory_with(
    raw: &str,
    expand: impl FnOnce(&str) -> Result<PathBuf, &'static str>,
) -> anyhow::Result<PathBuf> {
    harbor_config::validate_directory_string(raw, expand)
        .map_err(|msg| anyhow::anyhow!("group default directory invalid: {msg}"))
}

#[cfg(test)]
fn resolve_group_directory_with_home(
    raw: &str,
    home: Option<&std::path::Path>,
) -> anyhow::Result<PathBuf> {
    resolve_group_directory_with(raw, |path| {
        harbor_config::expand_tilde_path_with(path, home)
    })
}

#[cfg(test)]
mod tests;
