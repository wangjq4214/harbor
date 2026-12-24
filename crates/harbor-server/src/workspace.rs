//! Server-owned headless workspace, sessions, and PTY lifecycle.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::{Duration, Instant};

use crate::runtime::ServerControl;

use harbor_config::{Osc52WritePolicy, ProfileId, Settings, SettingsLoad};
use harbor_ipc::protocol::{
    ConfigUpdateDto, GroupIdDto, HostEffectDto, PaneIdDto, PaneNodeDto, RailItemDto, ServerMessage,
    SessionIdDto, TabGroupDto, TabIdDto,
};
use harbor_terminal::{
    ClipboardDelivery, CommandStatus, ProgramStatusKind, ProgressState, Terminal, TerminalSize,
    TerminalUpdate, WorkingDirectoryMetadata,
};

use crate::notification_rate_limit::NotificationRateLimiter;

mod commands;
mod control;
mod launch;
mod pane_tree;
mod path_escape;
mod project_launch;
mod restore;
mod search;
pub(crate) use search::empty_search_matches;
mod session;
mod shell_inherit;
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

impl ServerTabGroup {
    pub(super) fn to_dto(&self) -> TabGroupDto {
        TabGroupDto {
            id: self.id,
            name: self.name.clone(),
            default_directory: self.default_directory.clone(),
            collapsed: self.collapsed,
            persistent: self.persistent,
        }
    }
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
    pub(super) fn single(
        id: TabIdDto,
        group_id: Option<GroupIdDto>,
        pane_id: PaneIdDto,
        session_id: SessionIdDto,
    ) -> Self {
        Self {
            id,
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
        }
    }

    pub(super) fn sync_panes_from_tree(&mut self) {
        let mut ordered = Vec::with_capacity(self.panes.len());
        pane_tree::collect_preorder(&self.tree, &mut ordered);
        self.panes = ordered
            .into_iter()
            .map(|(id, session_id)| ServerPane { id, session_id })
            .collect();
    }

    pub(super) fn detach_pane(&mut self, pane_id: PaneIdDto) -> Option<ServerPane> {
        let pane_idx = self.panes.iter().position(|p| p.id == pane_id)?;
        let moved_pane = self.panes.remove(pane_idx);
        if let Some(new_tree) = pane_tree::remove_from_tree(self.tree.clone(), moved_pane.id) {
            self.tree = new_tree;
        }
        if self.focused_pane == moved_pane.id {
            let next_idx = pane_idx.min(self.panes.len() - 1);
            self.focused_pane = self.panes[next_idx].id;
        }
        self.clear_broadcast_if_single_or_maximized();
        Some(moved_pane)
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
    is_resumed_session: bool,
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
    scratchpad_session: Option<SessionIdDto>,
    next_group_id: u64,
    next_tab_id: u64,
    next_pane_id: u64,
    next_session_id: u64,
    settings: Settings,
    config_path: Option<PathBuf>,
    group_state_path: Option<PathBuf>,
    workspace_state_path: Option<PathBuf>,
    workspace_state_deadline: Option<Instant>,
    cold_restore_attempted: bool,
    pending_startup_notices: Vec<HostEffectDto>,
    config_diagnostics: Vec<(bool, String)>,
    backdrop_available: bool,
    search: search::WorkspaceSearch,
    pending_quick_save: Option<crate::profile_save::SaveTransaction>,
    resume_store: crate::resume_state::ResumeRecordStore,
    is_elevated: bool,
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
        let resume_records_path = config_path
            .as_deref()
            .and_then(std::path::Path::parent)
            .map(|dir| harbor_config::resume_records_path_in_dir(dir, instance_key));
        let owner_sid =
            harbor_pty::current_user_sid_string().unwrap_or_else(|_| "unknown".to_owned());
        let is_elevated = harbor_pty::is_current_process_elevated();
        let resume_store =
            crate::resume_state::ResumeRecordStore::load(resume_records_path, owner_sid);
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
            scratchpad_session: None,
            next_group_id: max_group_id.saturating_add(1).max(1),
            next_tab_id: 1,
            next_pane_id: 1,
            next_session_id: 1,
            settings: loaded.settings,
            config_path,
            group_state_path,
            workspace_state_path,
            workspace_state_deadline: None,
            cold_restore_attempted: false,
            pending_startup_notices: Vec::new(),
            config_diagnostics,
            backdrop_available: false,
            search: search::WorkspaceSearch::default(),
            pending_quick_save: None,
            resume_store,
            is_elevated,
            notification_limiter: NotificationRateLimiter::default(),
        }
    }

    pub fn tab_count(&self) -> usize {
        self.tabs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn scratchpad_session_id(&self) -> Option<SessionIdDto> {
        self.scratchpad_session
    }

    pub fn config_dto(&self) -> ConfigUpdateDto {
        ConfigUpdateDto {
            font_family: self.settings.font.family.clone(),
            font_size: self.settings.font.size,
            palette: self.settings.colors,
            appearance: self.settings.appearance,
            raw_keybindings: self.settings.keybindings.clone(),
            profiles: self.settings.profiles.clone(),
            paste_image_path: self.settings.clipboard.paste_image_path,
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
                    focused_pane: tab.focused_pane,
                    maximized_pane: tab.maximized_pane,
                    tree: map_tree(&tab.tree),
                    panes,
                }
            })
            .collect();

        let rail_order = self.effective_rail_order();

        PersistedWorkspace {
            groups,
            rail_order,
            tabs,
            active_tab: self.active_tab.or_else(|| self.tabs.first().map(|t| t.id)),
        }
    }

    pub(super) fn effective_rail_order(&self) -> Vec<RailItemDto> {
        if self.rail_order.is_empty() && !self.tabs.is_empty() {
            self.tabs.iter().map(|t| RailItemDto::Tab(t.id)).collect()
        } else {
            self.rail_order.clone()
        }
    }

    pub(super) fn mark_workspace_state_dirty(&mut self, now: Instant) {
        if !self.settings.workspace.restore_session || self.workspace_state_path.is_none() {
            return;
        }
        self.workspace_state_deadline
            .get_or_insert(now + WORKSPACE_SAVE_DEBOUNCE);
    }

    /// Flushes the current workspace snapshot synchronously when `restore_session` is enabled.
    /// Save failures are logged and never crash or block shutdown.
    pub fn flush_workspace_state_if_enabled(&mut self) {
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
        if self.workspace_state_deadline.is_some_and(|d| now >= d) {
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

    pub(super) fn should_inject_osc7577_token(&self, program: Option<&str>) -> bool {
        self.settings.resume.policy != harbor_config::ResumePolicy::Deny
            && (!self.is_elevated || self.settings.resume.allow_elevated)
            && !crate::resume_executor::is_non_local_launcher(program)
    }

    pub fn resume_policy(&self) -> harbor_config::ResumePolicy {
        self.settings.resume.policy
    }

    pub fn is_elevated(&self) -> bool {
        self.is_elevated
    }

    pub fn resume_store(&self) -> &crate::resume_state::ResumeRecordStore {
        &self.resume_store
    }

    pub fn resume_store_mut(&mut self) -> &mut crate::resume_state::ResumeRecordStore {
        &mut self.resume_store
    }

    pub fn discard_resume_session(&mut self, session_id: SessionIdDto) {
        self.resume_store.discard_session(session_id.0);
    }

    pub fn reap_exited_resume_records(&mut self, now_unix_ms: u64) {
        self.resume_store
            .reap_exited_processes(now_unix_ms, harbor_pty::is_process_alive_with_start_time);
    }

    pub fn persist_resume_for_shutdown(&self) {
        self.resume_store
            .persist_for_shutdown(crate::resume_state::current_unix_ms());
    }

    /// Returns token-free, display-escaped DTOs for all pending OSC 7577 resume records.
    pub fn pending_resume_dtos(&self) -> Vec<harbor_ipc::protocol::PendingResumeRecordDto> {
        self.resume_store
            .pending_records()
            .iter()
            .map(|record| {
                let decision = harbor_config::evaluate_resume_trust(
                    &self.settings.resume,
                    &record.argv,
                    self.is_elevated,
                );
                let (suspected_credentials, warning) = match decision {
                    harbor_config::ResumeTrustDecision::Confirm {
                        suspected_credentials: true,
                    } => (
                        true,
                        Some("Suspected credential arguments detected; review carefully before resuming.".to_owned()),
                    ),
                    harbor_config::ResumeTrustDecision::Denied { reason } => {
                        (harbor_config::project::suspected_credentials(&record.argv), Some(reason.to_owned()))
                    }
                    _ => (false, None),
                };
                let program = record
                    .argv
                    .first()
                    .map(|p| harbor_config::escape_resume_display(p))
                    .unwrap_or_default();
                let cwd = record
                    .report_cwd
                    .as_deref()
                    .or(record.os_cwd.as_deref())
                    .map(harbor_config::escape_resume_display);
                harbor_ipc::protocol::PendingResumeRecordDto {
                    id: record.id,
                    escaped_command: harbor_config::format_escaped_command(&record.argv),
                    program,
                    arg_count: record.argv.len(),
                    cwd,
                    report_time: record.report_time,
                    suspected_credentials,
                    warning,
                }
            })
            .collect()
    }

    pub fn discard_resume_record(&mut self, record_id: u64) -> bool {
        self.resume_store.take_pending_by_id(record_id).is_some()
    }

    pub fn discard_all_resume_records(&mut self) -> usize {
        self.resume_store.take_all_pending().len()
    }

    /// Launches a single pending OSC 7577 resume record into a new local interactive `pwsh` tab.
    ///
    /// Removes the record on success or failure so failed launches are never retried automatically.
    pub fn launch_resume_record(
        &mut self,
        record_id: u64,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> anyhow::Result<Option<(TabIdDto, SessionIdDto)>> {
        let Some(record) = self
            .resume_store
            .pending_records()
            .iter()
            .find(|r| r.id == record_id)
            .cloned()
        else {
            return Ok(None);
        };
        let decision = harbor_config::evaluate_resume_trust(
            &self.settings.resume,
            &record.argv,
            self.is_elevated,
        );
        if let harbor_config::ResumeTrustDecision::Denied { reason } = decision {
            self.resume_store.mark_failed_and_remove(record_id);
            anyhow::bail!("{reason}");
        }
        let fallback_dir = self
            .settings
            .shell
            .directory
            .clone()
            .or_else(|| harbor_config::default_launch_directory().ok())
            .unwrap_or_else(|| PathBuf::from("."));
        let cmd = match crate::resume_executor::build_resume_shell_command(&record, &fallback_dir) {
            Ok(cmd) => cmd,
            Err(err) => {
                self.resume_store.mark_failed_and_remove(record_id);
                return Err(err);
            }
        };
        match self.create_tab(Some(&cmd), wake_tx) {
            Ok(created) => {
                if let Some(session) = self.sessions.get_mut(&created.1) {
                    session.is_resumed_session = true;
                }
                self.resume_store.take_pending_by_id(record_id);
                Ok(Some(created))
            }
            Err(err) => {
                self.resume_store.mark_failed_and_remove(record_id);
                Err(err)
            }
        }
    }

    /// Auto-resumes persisted pending records eligible under `[resume].policy = "allowlist"`.
    pub fn run_startup_auto_resumes(&mut self, wake_tx: &mpsc::Sender<ServerControl>) {
        let eligible_ids: Vec<u64> = self
            .resume_store
            .pending_records()
            .iter()
            .filter(|record| {
                matches!(
                    harbor_config::evaluate_resume_trust(
                        &self.settings.resume,
                        &record.argv,
                        self.is_elevated,
                    ),
                    harbor_config::ResumeTrustDecision::AutoResume
                )
            })
            .map(|r| r.id)
            .collect();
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
