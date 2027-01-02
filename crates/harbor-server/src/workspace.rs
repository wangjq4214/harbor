//! Server-owned headless workspace, sessions, and PTY lifecycle.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Instant;

use crate::runtime::ServerControl;

use harbor_config::{Diagnostic, Osc52WritePolicy, ProfileId, Settings, SettingsLoad};
use harbor_ipc::protocol::{
    ConfigUpdateDto, GroupIdDto, HostEffectDto, PaneExitStateDto, PaneIdDto, ServerMessage,
    SessionIdDto, TabColorTagDto, TabGroupDto, TabIdDto,
};
use harbor_terminal::events::{
    ClipboardDelivery, CommandStatus, ProgramStatusKind, ProgressState, WorkingDirectoryMetadata,
};
use harbor_terminal::{Terminal, TerminalSize, TerminalUpdate};

use crate::notification_rate_limit::NotificationRateLimiter;

mod commands;
mod config;
mod control;
mod groups;
mod launch;
mod pane_tree;
mod panes;
mod path_escape;
mod persistence;
mod project_launch;
mod resize;
mod restore;
mod resume;
mod scratchpad;
mod search;
pub(crate) use search::empty_search_matches;
mod session;
mod shell_inherit;
mod tabs;
pub(crate) use tabs::normalize_tab_title;
mod topology_state;

const DEFAULT_ROWS: usize = 24;
const DEFAULT_COLS: usize = 80;
const MAX_PENDING_UPDATES: usize = 8;
const RESIZE_RETRY_MAX_ATTEMPTS: u8 = 4;
pub(super) const RESIZE_RETRY_BACKOFFS: [std::time::Duration; RESIZE_RETRY_MAX_ATTEMPTS as usize] = [
    std::time::Duration::from_millis(100),
    std::time::Duration::from_millis(250),
    std::time::Duration::from_millis(500),
    std::time::Duration::from_millis(1000),
];
#[cfg(test)]
use persistence::WORKSPACE_SAVE_DEBOUNCE;
#[cfg(test)]
use std::time::Duration;

struct ServerPane {
    id: PaneIdDto,
    session_id: SessionIdDto,
}

struct ServerTabGroup {
    id: GroupIdDto,
    name: String,
    default_directory: Option<String>,
    color_tag: Option<TabColorTagDto>,
    collapsed: bool,
    persistent: bool,
}

impl ServerTabGroup {
    pub(super) fn to_dto(&self) -> TabGroupDto {
        TabGroupDto {
            id: self.id,
            name: self.name.clone(),
            default_directory: self.default_directory.clone(),
            color_tag: self.color_tag,
            collapsed: self.collapsed,
            persistent: self.persistent,
        }
    }
}

struct ServerTab {
    id: TabIdDto,
    group_id: Option<GroupIdDto>,
    custom_title: Option<String>,
    color_tag: Option<TabColorTagDto>,
    pinned: bool,
    focused_pane: PaneIdDto,
    maximized_pane: Option<PaneIdDto>,
    broadcast_input: bool,
    tree: pane_tree::PaneTree,
    panes: Vec<ServerPane>,
}

impl ServerTab {
    pub(super) fn single(
        id: TabIdDto,
        group_id: Option<GroupIdDto>,
        pane_id: PaneIdDto,
        session_id: SessionIdDto,
    ) -> Self {
        Self::from_tree(
            id,
            group_id,
            pane_id,
            None,
            pane_tree::PaneTree::Leaf {
                pane_id,
                session_id,
            },
        )
    }

    pub(super) fn from_tree(
        id: TabIdDto,
        group_id: Option<GroupIdDto>,
        focused_pane: PaneIdDto,
        maximized_pane: Option<PaneIdDto>,
        tree: pane_tree::PaneTree,
    ) -> Self {
        let mut tab = Self {
            id,
            group_id,
            custom_title: None,
            color_tag: None,
            pinned: false,
            focused_pane,
            maximized_pane,
            broadcast_input: false,
            tree,
            panes: Vec::new(),
        };
        tab.sync_panes_from_tree();
        tab
    }

    pub(super) fn panes(&self) -> &[ServerPane] {
        &self.panes
    }

    pub(super) fn sync_panes_from_tree(&mut self) {
        let mut ordered = Vec::with_capacity(self.panes.len());
        pane_tree::collect_preorder(&self.tree, &mut ordered);
        self.panes = ordered
            .into_iter()
            .map(|(id, session_id)| ServerPane { id, session_id })
            .collect();
    }

    pub(super) fn split_pane(
        &mut self,
        target_pane: PaneIdDto,
        new_pane: PaneIdDto,
        new_session: SessionIdDto,
        axis: harbor_ipc::protocol::SplitAxisDto,
    ) -> bool {
        if !pane_tree::split_tree(&mut self.tree, target_pane, new_pane, new_session, axis) {
            return false;
        }
        self.sync_panes_from_tree();
        self.focused_pane = new_pane;
        self.maximized_pane = None;
        self.clear_broadcast_if_single_or_maximized();
        true
    }

    pub(super) fn swap_panes(&mut self, source: PaneIdDto, target: PaneIdDto) -> bool {
        if !pane_tree::swap_leaves(&mut self.tree, source, target) {
            return false;
        }
        self.sync_panes_from_tree();
        true
    }

    pub(super) fn replace_pane_session(
        &mut self,
        target_pane: PaneIdDto,
        new_session: SessionIdDto,
    ) -> Option<SessionIdDto> {
        let old_session = pane_tree::replace_session(&mut self.tree, target_pane, new_session)?;
        self.sync_panes_from_tree();
        Some(old_session)
    }

    pub(super) fn replace_tree(&mut self, new_tree: pane_tree::PaneTree) {
        self.tree = new_tree;
        self.sync_panes_from_tree();
        self.clear_broadcast_if_single_or_maximized();
    }

    pub(super) fn resize_split_direction(
        &mut self,
        direction: harbor_ipc::protocol::PaneDirectionDto,
        viewport_size: Option<harbor_ipc::protocol::LogicalSizeDto>,
    ) -> bool {
        pane_tree::resize_split_direction(
            &mut self.tree,
            self.focused_pane,
            direction,
            viewport_size,
        )
    }

    pub(super) fn set_split_ratio(
        &mut self,
        path: &[harbor_ipc::protocol::SplitBranchDto],
        ratio: f32,
    ) -> bool {
        pane_tree::set_split_ratio(&mut self.tree, path, ratio)
    }

    pub(super) fn toggle_broadcast_input(&mut self) {
        self.broadcast_input = !self.broadcast_input;
    }

    pub(super) fn toggle_maximize(&mut self) -> bool {
        if self.panes.len() <= 1 {
            return false;
        }
        self.maximized_pane = if self.maximized_pane.is_some() {
            None
        } else {
            Some(self.focused_pane)
        };
        self.clear_broadcast_if_single_or_maximized();
        true
    }

    pub(super) fn maximize_pane(&mut self, pane_id: PaneIdDto) -> (bool, Option<SessionIdDto>) {
        if self.panes.len() <= 1 || !self.panes.iter().any(|p| p.id == pane_id) {
            return (false, None);
        }
        let newly_focused = if self.maximized_pane == Some(pane_id) {
            self.maximized_pane = None;
            None
        } else {
            self.focused_pane = pane_id;
            self.maximized_pane = Some(pane_id);
            self.focused_session_id()
        };
        self.clear_broadcast_if_single_or_maximized();
        (true, newly_focused)
    }

    pub(super) fn remove_pane(&mut self, pane_id: PaneIdDto) -> Option<ServerPane> {
        let pane_idx = self.panes.iter().position(|p| p.id == pane_id)?;
        let removed_pane = self.panes.remove(pane_idx);
        if let Some(new_tree) = pane_tree::remove_from_tree(self.tree.clone(), removed_pane.id) {
            self.tree = new_tree;
            self.sync_panes_from_tree();
            if self.focused_pane == removed_pane.id {
                let next_idx = pane_idx.min(self.panes.len() - 1);
                self.focused_pane = self.panes[next_idx].id;
            }
            if self.maximized_pane == Some(removed_pane.id) {
                self.maximized_pane = None;
            }
            self.clear_broadcast_if_single_or_maximized();
        } else {
            self.panes.clear();
            self.maximized_pane = None;
            self.broadcast_input = false;
        }
        Some(removed_pane)
    }

    fn focused_session_id(&self) -> Option<SessionIdDto> {
        self.panes
            .iter()
            .find(|p| p.id == self.focused_pane)
            .map(|p| p.session_id)
    }

    #[cfg(test)]
    fn split_focused(
        &mut self,
        new_pane: PaneIdDto,
        new_session: SessionIdDto,
        axis: harbor_ipc::protocol::SplitAxisDto,
    ) -> bool {
        self.split_pane(self.focused_pane, new_pane, new_session, axis)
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
    is_resumed_session: bool,
    launch_command: harbor_pty::ShellCommand,
    exit_state: Option<PaneExitStateDto>,
    terminal: Terminal,
    title: String,
    shell_fallback: String,
    working_directory: Option<WorkingDirectoryMetadata>,
    command_status: Option<CommandStatus>,
    command_duration_ms: Option<u64>,
    progress: ProgressState,
    program_status: Option<ProgramStatusKind>,
    pending_command_status: Option<CommandStatus>,
    pending_program_status: Option<ProgramStatusKind>,
    needs_attention: bool,
    unread: bool,
    size: TerminalSize,
    next_update_id: u64,
    pending_updates: BTreeMap<u64, TerminalUpdate>,
    synced_images: HashMap<u32, u64>,
    project_recognition: crate::project_recognition::ProjectRecognition,
    pending_resize_retry: Option<(TerminalSize, Instant)>,
    resize_retry_attempts: u8,
}

/// Outcome of evaluating a session exit against the effective `ExitBehavior` policy.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SessionExitDisposition {
    AlreadyHandled,
    Held,
    Removed { last_closed: bool },
}

impl ServerSession {
    pub(super) fn is_exited(&self) -> bool {
        self.exit_state.is_some()
    }

    pub(super) fn mark_exited(&mut self, exit_code: Option<u32>) {
        self.exit_state = Some(PaneExitStateDto { exit_code });
        self.progress = ProgressState::Hidden;
        self.program_status = None;
        self.pending_program_status = None;
        self.pending_resize_retry = None;
        self.resize_retry_attempts = 0;
        self.terminal.retire_session();
    }

    pub(super) fn clear_pending_status(&mut self) -> bool {
        let mut changed = false;
        if self.pending_command_status.take().is_some() {
            changed = true;
        }
        if self.pending_program_status.take().is_some() {
            changed = true;
        }
        changed
    }

    pub(super) fn clear_attention(&mut self) -> bool {
        if self.needs_attention {
            self.needs_attention = false;
            true
        } else {
            false
        }
    }

    pub(super) fn clear_unread_and_attention(&mut self) -> bool {
        let mut changed = false;
        if self.unread {
            self.unread = false;
            changed = true;
        }
        changed |= self.clear_attention();
        changed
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
        if self.command_duration_ms.take().is_some() {
            changed = true;
        }
        if self.progress != ProgressState::Hidden {
            self.progress = ProgressState::Hidden;
            changed = true;
        }
        if self.program_status.take().is_some() {
            changed = true;
        }
        changed |= self.clear_pending_status();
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
    topology: topology_state::WorkspaceTopology,
    sessions: HashMap<SessionIdDto, ServerSession>,
    next_session_id: u64,
    settings: Settings,
    config_path: Option<PathBuf>,
    persistence: persistence::PersistenceCoordinator,
    config_diagnostics: Vec<Diagnostic>,
    backdrop_available: bool,
    search: search::SearchCoordinator,
    pending_quick_save: Option<crate::profile_save::SaveTransaction>,
    resume: resume::ResumeCoordinator,
    notification_limiter: NotificationRateLimiter,
    background_resize_cursor: usize,
    shell_integration_dir: Option<PathBuf>,
    shell_integration_materialized: Option<PathBuf>,
}

impl ServerWorkspace {
    #[cfg(test)]
    pub fn new(config_path: Option<PathBuf>, loaded: SettingsLoad) -> Self {
        Self::new_with_instance_key(config_path, loaded, None)
    }

    pub fn new_with_instance_key(
        config_path: Option<PathBuf>,
        loaded: SettingsLoad,
        instance_key: Option<&str>,
    ) -> Self {
        let config_diagnostics = loaded.diagnostics;
        let resume = resume::ResumeCoordinator::load(config_path.as_deref(), instance_key);
        let (persistence, restored) = persistence::PersistenceCoordinator::from_config_path(
            config_path.as_deref(),
            instance_key,
        );
        let shell_integration_dir =
            crate::shell_integration::resolve_dir(config_path.as_deref(), instance_key);
        let topology = topology_state::WorkspaceTopology::from_restored_groups(restored);
        Self {
            topology,
            sessions: HashMap::new(),
            next_session_id: 1,
            settings: loaded.settings,
            config_path,
            persistence,
            config_diagnostics,
            backdrop_available: false,
            search: search::SearchCoordinator::default(),
            pending_quick_save: None,
            resume,
            notification_limiter: NotificationRateLimiter::default(),
            background_resize_cursor: 0,
            shell_integration_dir,
            shell_integration_materialized: None,
        }
    }

    pub fn tab_count(&self) -> usize {
        self.topology.tab_count()
    }

    fn apply_topology_mutation(&mut self, mutation: topology_state::TopologyMutation) -> bool {
        if let Some(sid) = mutation.newly_focused_session
            && let Some(session) = self.sessions.get_mut(&sid)
        {
            session.clear_attention();
        }
        if mutation.newly_focused_session.is_some()
            && let Some(active_tab) = self.topology.active_tab
        {
            self.clear_tab_pending_status(active_tab);
        }
        if mutation.sync_persisted_groups {
            self.sync_persisted_groups();
        }
        if mutation.dirty_workspace_state {
            self.mark_workspace_state_dirty(Instant::now());
        }
        mutation.changed
    }

    #[cfg(test)]
    pub fn is_empty(&self) -> bool {
        self.topology.is_empty()
    }

    #[cfg(test)]
    pub fn scratchpad_session_id(&self) -> Option<SessionIdDto> {
        self.topology.scratchpad_session_id()
    }

    pub fn update_settings(&self) -> harbor_config::UpdateSettings {
        self.settings.update
    }

    pub fn active_session_count(&self) -> usize {
        self.sessions.len()
    }

    pub fn restore_session_enabled(&self) -> bool {
        self.settings.workspace.restore_session
    }

    pub fn config_dto(&self) -> ConfigUpdateDto {
        ConfigUpdateDto {
            font: self.settings.font.clone(),
            palette: self.settings.colors,
            cursor: self.settings.cursor,
            gpu: self.settings.gpu,
            appearance: self.settings.appearance,
            raw_keybindings: self.settings.keybindings.clone(),
            profiles: self.settings.profiles.clone(),
            paste_image_path: self.settings.clipboard.paste_image_path,
            editor: self.settings.editor.clone(),
            diagnostics: self.config_diagnostics.clone(),
        }
    }

    pub(super) fn sync_persisted_groups(&self) {
        self.persistence
            .sync_persisted_groups(&self.topology.groups);
    }

    pub(crate) fn capture_persisted_workspace(&self) -> crate::workspace_state::PersistedWorkspace {
        use crate::workspace_state::{
            PersistedPane, PersistedPaneNode, PersistedTab, PersistedWorkspace,
            PersistedWorkspaceGroup,
        };

        fn map_tree(node: &pane_tree::PaneTree) -> PersistedPaneNode {
            match node {
                pane_tree::PaneTree::Leaf { pane_id, .. } => {
                    PersistedPaneNode::Leaf { pane_id: *pane_id }
                }
                pane_tree::PaneTree::Split {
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
            .topology
            .groups
            .iter()
            .map(|group| PersistedWorkspaceGroup {
                id: group.id,
                name: group.name.clone(),
                default_directory: group.default_directory.clone(),
                color_tag: group.color_tag,
                collapsed: group.collapsed,
                persistent: group.persistent,
            })
            .collect();

        let tabs = self
            .topology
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
                            .and_then(ServerSession::local_cwd_path)
                            .and_then(|path| path.to_str().map(str::to_owned));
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
                    custom_title: tab.custom_title.clone(),
                    color_tag: tab.color_tag,
                    pinned: tab.pinned,
                    focused_pane: tab.focused_pane,
                    maximized_pane: tab.maximized_pane,
                    tree: map_tree(&tab.tree),
                    panes,
                }
            })
            .collect();

        let rail_order = self.topology.effective_rail_order();

        PersistedWorkspace {
            groups,
            rail_order,
            tabs,
            active_tab: self
                .topology
                .active_tab
                .or_else(|| self.topology.tabs.first().map(|t| t.id)),
        }
    }

    pub(super) fn mark_workspace_state_dirty(&mut self, now: Instant) {
        self.persistence
            .mark_dirty(self.settings.workspace.restore_session, now);
    }

    /// Flushes the current workspace snapshot synchronously when `restore_session` is enabled.
    /// Save failures are logged and never crash or block shutdown.
    pub fn flush_workspace_state_if_enabled(&mut self) {
        let Some(path) = self
            .persistence
            .should_save_snapshot(self.settings.workspace.restore_session)
            .map(PathBuf::from)
        else {
            return;
        };
        let snapshot = self.capture_persisted_workspace();
        persistence::PersistenceCoordinator::save_snapshot(&path, &snapshot);
    }

    /// Persists debounced workspace state once its deadline has elapsed.
    pub fn poll_workspace_state_save(&mut self, now: Instant) {
        if self.persistence.is_due(now) {
            self.flush_workspace_state_if_enabled();
        }
    }

    fn alloc_session_id(&mut self) -> SessionIdDto {
        let id = SessionIdDto(self.next_session_id);
        self.next_session_id += 1;
        id
    }

    pub(super) fn should_inject_osc7577_token(&self, program: Option<&str>) -> bool {
        self.resume
            .should_inject_token(&self.settings.resume, program)
    }

    pub fn resume_policy(&self) -> harbor_config::ResumePolicy {
        self.settings.resume.policy
    }

    pub fn discard_resume_session(&mut self, session_id: SessionIdDto) {
        self.resume.discard_session(session_id);
    }

    pub fn reap_exited_resume_records(&mut self, now_unix_ms: u64) {
        self.resume.reap_exited(now_unix_ms);
    }

    pub fn persist_resume_for_shutdown(&self) {
        self.resume.persist_for_shutdown();
    }

    /// Returns token-free, display-escaped DTOs for all pending OSC 7577 resume records.
    pub fn pending_resume_dtos(&self) -> Vec<harbor_ipc::protocol::PendingResumeRecordDto> {
        self.resume.pending_dtos(&self.settings.resume)
    }

    pub fn discard_resume_record(&mut self, record_id: u64) -> bool {
        self.resume.discard_record(record_id)
    }

    pub fn discard_all_resume_records(&mut self) -> usize {
        self.resume.discard_all()
    }

    /// Launches a single pending OSC 7577 resume record into a new local interactive `pwsh` tab.
    ///
    /// Removes the record on success or failure so failed launches are never retried automatically.
    pub fn launch_resume_record(
        &mut self,
        record_id: u64,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> anyhow::Result<Option<(TabIdDto, SessionIdDto)>> {
        let fallback_dir = self
            .settings
            .shell
            .directory
            .clone()
            .or_else(|| harbor_config::default_launch_directory().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let Some(cmd) =
            self.resume
                .prepare_launch(record_id, &self.settings.resume, &fallback_dir)?
        else {
            return Ok(None);
        };
        match self.create_tab(Some(&cmd), wake_tx) {
            Ok(created) => {
                if let Some(session) = self.sessions.get_mut(&created.1) {
                    session.is_resumed_session = true;
                }
                self.resume.complete_launch(record_id, true);
                Ok(Some(created))
            }
            Err(err) => {
                self.resume.complete_launch(record_id, false);
                Err(err)
            }
        }
    }

    /// Launches all currently pending resume records, returning `(any_launched, error_messages)`.
    pub fn launch_all_resume_records(
        &mut self,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> (bool, Vec<String>) {
        let ids: Vec<u64> = self
            .pending_resume_dtos()
            .into_iter()
            .map(|r| r.id)
            .collect();
        let mut any_launched = false;
        let mut errors = Vec::new();
        for id in ids {
            match self.launch_resume_record(id, wake_tx) {
                Ok(Some(_)) => any_launched = true,
                Ok(None) => {}
                Err(err) => errors.push(format!("{err:#}")),
            }
        }
        (any_launched, errors)
    }

    /// Auto-resumes persisted pending records eligible under `[resume].policy = "allowlist"`.
    pub fn run_startup_auto_resumes(&mut self, wake_tx: &mpsc::Sender<ServerControl>) {
        let eligible_ids = self.resume.eligible_auto_resume_ids(&self.settings.resume);
        for id in eligible_ids {
            if let Err(err) = self.launch_resume_record(id, wake_tx) {
                tracing::warn!(record_id = id, %err, "auto-resume failed; record will not be retried");
            }
        }
    }

    fn clipboard_delivery(&self) -> ClipboardDelivery {
        match self.settings.clipboard.osc52_write {
            Osc52WritePolicy::Deny => ClipboardDelivery::Discard,
            Osc52WritePolicy::Allow | Osc52WritePolicy::Confirm => ClipboardDelivery::Latest,
        }
    }
}

#[cfg(test)]
use launch::resolve_group_directory_with_home;

#[cfg(test)]
mod tests;
