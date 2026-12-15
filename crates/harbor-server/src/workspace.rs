//! Server-owned headless workspace (`TabManager` equivalent), sessions, and PTY lifecycle.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::mpsc;
use std::time::Instant;

use anyhow::{Context as _, Result, anyhow};
use harbor_config::{Osc52WritePolicy, Settings, SettingsLoad};
use harbor_ipc::protocol::{
    CommandStatusDto, ConfigUpdateDto, HostEffectDto, PaneActionDto, PaneGeometryDto, PaneIdDto,
    PaneNodeDto, PaneResizeDto, ScrollActionDto, SearchStepDto, ServerMessage, SessionIdDto,
    SessionSnapshotDto, SplitAxisDto, TabActionDto, TabIdDto, TabSummaryDto, TerminalProjectionDto,
    WorkspaceTopologyDto,
};
use harbor_pty::{ExecutablePolicy, LocalDirectory, PtyEndpoints, ShellCommand};
use harbor_terminal::{
    ClipboardDelivery, RenderTarget, Terminal, TerminalAppearance, TerminalEvent,
    TerminalOutputEvent, TerminalSize, TerminalUpdate, TextMetrics, UpdateDamage,
    WorkingDirectoryMetadata,
    literal_search::{LiteralSearch, SearchStatus},
    read_model::{ReadBudget, ReadScope},
};

use crate::config_watch::config_dto_from_load;
use crate::runtime::ServerControl;

const DEFAULT_ROWS: usize = 24;
const DEFAULT_COLS: usize = 80;
const MAX_PENDING_UPDATES: usize = 8;

struct ServerPane {
    id: PaneIdDto,
    session_id: SessionIdDto,
}

struct ServerTab {
    id: TabIdDto,
    focused_pane: PaneIdDto,
    maximized_pane: Option<PaneIdDto>,
    tree: PaneNodeDto,
    panes: Vec<ServerPane>,
}

struct ServerSession {
    id: SessionIdDto,
    terminal: Terminal,
    title: String,
    shell_fallback: String,
    working_directory: Option<WorkingDirectoryMetadata>,
    command_status: Option<CommandStatusDto>,
    unread: bool,
    size: TerminalSize,
    next_update_id: u64,
    pending_updates: BTreeMap<u64, TerminalUpdate>,
    synced_images: HashMap<u32, u64>,
}

impl ServerSession {
    fn committed_size(&self) -> TerminalSize {
        TerminalSize {
            rows: self.terminal.screen().rows(),
            cols: self.terminal.screen().cols(),
        }
    }

    fn retire(&mut self) {
        self.pending_updates.clear();
        self.synced_images.clear();
        self.terminal.retire_session();
    }

    fn collect_image_sync_messages(&mut self) -> Vec<ServerMessage> {
        let current = self.terminal.image_revisions();
        let current_ids: std::collections::HashSet<u32> =
            current.iter().map(|&(id, _)| id).collect();
        let mut evicted_ids: Vec<u32> = self
            .synced_images
            .keys()
            .copied()
            .filter(|id| !current_ids.contains(id))
            .collect();
        evicted_ids.sort_unstable();
        for &id in &evicted_ids {
            self.synced_images.remove(&id);
        }

        let mut msgs = Vec::new();
        if !evicted_ids.is_empty() {
            msgs.push(ServerMessage::TerminalImageEvict {
                session_id: self.id,
                image_ids: evicted_ids,
            });
        }

        for (image_id, rev) in current {
            if self.synced_images.get(&image_id) == Some(&rev) {
                continue;
            }
            if let Some(decoded) = self.terminal.image_data(image_id) {
                self.synced_images.insert(image_id, rev);
                msgs.push(ServerMessage::TerminalImageData {
                    session_id: self.id,
                    image_id,
                    image_revision: rev,
                    width: decoded.width,
                    height: decoded.height,
                    rgba: decoded.rgba.clone(),
                });
            }
        }
        msgs
    }

    fn record_update(&mut self, update: TerminalUpdate) -> u64 {
        let id = self.next_update_id;
        self.next_update_id = self.next_update_id.wrapping_add(1).max(1);
        self.pending_updates.insert(id, update);
        while self.pending_updates.len() > MAX_PENDING_UPDATES {
            if let Some(oldest) = self.pending_updates.keys().next().copied() {
                self.pending_updates.remove(&oldest);
            } else {
                break;
            }
        }
        id
    }

    fn capture_update_msg(&mut self, update: TerminalUpdate, now: Instant) -> ServerMessage {
        let blink = self.terminal.blink_visible_at(now);
        let dto = TerminalProjectionDto::from_projection(update.projection(), blink, now);
        let update_id = self.record_update(update);
        ServerMessage::TerminalUpdate {
            session_id: self.id,
            update_id,
            projection: dto,
        }
    }

    fn capture_terminal_update(&mut self, now: Instant, invalidate: bool) -> ServerMessage {
        if invalidate {
            self.terminal.invalidate_update();
        }
        let update = self.terminal.read_update(now);
        self.capture_update_msg(update, now)
    }

    fn capture_snapshot_dto(&mut self, now: Instant) -> SessionSnapshotDto {
        self.terminal.invalidate_update();
        let update = self.terminal.read_update(now);
        let blink = self.terminal.blink_visible_at(now);
        let dto = TerminalProjectionDto::from_projection(update.projection(), blink, now);
        let update_id = self.record_update(update);
        SessionSnapshotDto {
            session_id: self.id,
            title: self.title.clone(),
            update_id,
            projection: dto,
        }
    }
}

/// Outcome of draining PTY output and events for one session.
pub struct DrainOutcome {
    pub terminal_update: Option<ServerMessage>,
    pub image_messages: Vec<ServerMessage>,
    pub host_effects: Vec<HostEffectDto>,
    pub topology_changed: bool,
    pub more_pending: bool,
}

/// Authoritative server-side terminal and workspace state.
pub struct ServerWorkspace {
    tabs: Vec<ServerTab>,
    sessions: HashMap<SessionIdDto, ServerSession>,
    active_tab: Option<TabIdDto>,
    next_tab_id: u64,
    next_pane_id: u64,
    next_session_id: u64,
    settings: Settings,
    config_path: Option<PathBuf>,
    config_diagnostics: Vec<(bool, String)>,
    backdrop_available: bool,
    search_gate: LiteralSearch,
}

impl ServerWorkspace {
    pub fn new(config_path: Option<PathBuf>, loaded: SettingsLoad) -> Self {
        let config_diagnostics = loaded
            .diagnostics
            .iter()
            .map(|d| {
                (
                    d.level == harbor_config::DiagnosticLevel::Error,
                    d.message.clone(),
                )
            })
            .collect();
        Self {
            tabs: Vec::new(),
            sessions: HashMap::new(),
            active_tab: None,
            next_tab_id: 1,
            next_pane_id: 1,
            next_session_id: 1,
            settings: loaded.settings,
            config_path,
            config_diagnostics,
            backdrop_available: false,
            search_gate: LiteralSearch::default(),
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
            osc52_write: self.settings.clipboard.osc52_write,
            raw_keybindings: self.settings.keybindings.clone(),
            diagnostics: self.config_diagnostics.clone(),
        }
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
            directory: self.settings.shell.directory.clone(),
            ..ShellCommand::default()
        }
    }

    fn clipboard_delivery(&self) -> ClipboardDelivery {
        match self.settings.clipboard.osc52_write {
            Osc52WritePolicy::Deny => ClipboardDelivery::Discard,
            Osc52WritePolicy::Allow | Osc52WritePolicy::Confirm => ClipboardDelivery::Latest,
        }
    }

    fn spawn_session(
        &mut self,
        size: TerminalSize,
        command: &ShellCommand,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<SessionIdDto> {
        let session_id = self.alloc_session_id();
        let size = size.normalized();
        let endpoints = PtyEndpoints::spawn_shell(
            harbor_pty::TerminalSize {
                rows: size.rows,
                cols: size.cols,
            },
            command,
        )?;
        let shell_name = endpoints.shell_name().to_owned();
        let exit_tx = wake_tx.clone();
        endpoints.observe_exit(move || {
            let _ = exit_tx.send(ServerControl::PtyExited(session_id));
        })?;

        let mut terminal = Terminal::new_headless_with_history(
            size.rows,
            size.cols,
            TerminalAppearance::from_palette(self.settings.colors),
            self.settings.history,
        );
        terminal.set_backdrop_available(self.backdrop_available);
        terminal.set_clipboard_delivery(self.clipboard_delivery());

        let output_tx = wake_tx.clone();
        let terminal = terminal.start_session_from_endpoints(endpoints, move || {
            output_tx.send(ServerControl::PtyOutput(session_id)).is_ok()
        })?;

        self.sessions.insert(
            session_id,
            ServerSession {
                id: session_id,
                terminal,
                title: shell_name.clone(),
                shell_fallback: shell_name,
                working_directory: None,
                command_status: None,
                unread: false,
                size,
                next_update_id: 1,
                pending_updates: BTreeMap::new(),
                synced_images: HashMap::new(),
            },
        );
        Ok(session_id)
    }

    /// Creates a new tab running the configured default shell (or `override_command`).
    pub fn create_tab(
        &mut self,
        override_command: Option<&ShellCommand>,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<(TabIdDto, SessionIdDto)> {
        let size = self.active_tab_session_size().unwrap_or(TerminalSize {
            rows: DEFAULT_ROWS,
            cols: DEFAULT_COLS,
        });
        let cmd = override_command
            .cloned()
            .unwrap_or_else(|| self.default_shell_command());
        let session_id = self.spawn_session(size, &cmd, wake_tx)?;
        let tab_id = self.alloc_tab_id();
        let pane_id = self.alloc_pane_id();

        self.tabs.push(ServerTab {
            id: tab_id,
            focused_pane: pane_id,
            maximized_pane: None,
            tree: PaneNodeDto::Leaf {
                pane_id,
                session_id,
            },
            panes: vec![ServerPane {
                id: pane_id,
                session_id,
            }],
        });
        self.active_tab = Some(tab_id);
        Ok((tab_id, session_id))
    }

    fn active_tab_session_size(&self) -> Option<TerminalSize> {
        let tab_id = self.active_tab?;
        let tab = self.tabs.iter().find(|t| t.id == tab_id)?;
        let pane = tab.panes.iter().find(|p| p.id == tab.focused_pane)?;
        self.sessions.get(&pane.session_id).map(|s| s.size)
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
        for pane in tab.panes {
            if let Some(mut session) = self.sessions.remove(&pane.session_id) {
                session.retire();
            }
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
        self.tabs.is_empty()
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
            true
        } else {
            false
        }
    }

    fn clear_tab_unread(&mut self, tab_id: TabIdDto) {
        if let Some(tab) = self.tabs.iter().find(|t| t.id == tab_id) {
            for pane in &tab.panes {
                if let Some(session) = self.sessions.get_mut(&pane.session_id) {
                    session.unread = false;
                }
            }
        }
    }

    pub fn execute_tab_action(
        &mut self,
        action: TabActionDto,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<(bool, bool)> {
        // Returns (topology_changed, last_tab_closed)
        match action {
            TabActionDto::New => {
                let _ = self.create_tab(None, wake_tx)?;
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

    pub fn execute_pane_action(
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
                let (source_pane, source_session_id, size) = {
                    let tab = self
                        .tabs
                        .iter()
                        .find(|t| t.id == active_id)
                        .ok_or_else(|| anyhow!("active tab missing"))?;
                    let pane = tab
                        .panes
                        .iter()
                        .find(|p| p.id == tab.focused_pane)
                        .ok_or_else(|| anyhow!("focused pane missing"))?;
                    let size = self
                        .sessions
                        .get(&pane.session_id)
                        .map(|s| s.size)
                        .unwrap_or(TerminalSize {
                            rows: DEFAULT_ROWS,
                            cols: DEFAULT_COLS,
                        });
                    (tab.focused_pane, pane.session_id, size)
                };
                let (cmd, _pinned_dir) = self.resolve_split_command(source_session_id);
                let new_session = self.spawn_session(size, &cmd, wake_tx)?;
                let new_pane = self.alloc_pane_id();
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == active_id) {
                    if !split_tree(&mut tab.tree, source_pane, new_pane, new_session, axis) {
                        if let Some(mut session) = self.sessions.remove(&new_session) {
                            session.retire();
                        }
                        return Err(anyhow!("failed to split focused pane"));
                    }
                    tab.panes.push(ServerPane {
                        id: new_pane,
                        session_id: new_session,
                    });
                    tab.focused_pane = new_pane;
                    tab.maximized_pane = None;
                }
                Ok((true, false))
            }
            PaneActionDto::Close => {
                let Some(tab_idx) = self.tabs.iter().position(|t| t.id == active_id) else {
                    return Ok((false, false));
                };
                let focused = self.tabs[tab_idx].focused_pane;
                let session_id = self.tabs[tab_idx]
                    .panes
                    .iter()
                    .find(|p| p.id == focused)
                    .map(|p| p.session_id);
                let Some(session_id) = session_id else {
                    return Ok((false, false));
                };
                let (removed, last_closed) = self.remove_session_pane(session_id);
                Ok((removed, last_closed))
            }
            PaneActionDto::Next | PaneActionDto::Previous => {
                let Some(tab) = self.tabs.iter_mut().find(|t| t.id == active_id) else {
                    return Ok((false, false));
                };
                if tab.panes.len() <= 1 {
                    return Ok((false, false));
                }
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
                Ok((true, false))
            }
        }
    }

    pub fn remove_session_pane(&mut self, session_id: SessionIdDto) -> (bool, bool) {
        let Some(tab_idx) = self
            .tabs
            .iter()
            .position(|t| t.panes.iter().any(|p| p.session_id == session_id))
        else {
            return (false, self.tabs.is_empty());
        };
        if let Some(mut session) = self.sessions.remove(&session_id) {
            session.retire();
        }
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
        (true, false)
    }

    pub fn launch_profile(
        &mut self,
        profile_id: &str,
        in_new_tab: bool,
        wake_tx: &mpsc::Sender<ServerControl>,
    ) -> Result<()> {
        let profile = self
            .settings
            .profiles
            .get(profile_id)
            .ok_or_else(|| anyhow!("unknown profile '{profile_id}'"))?;
        let mut command = ShellCommand {
            executable_policy: ExecutablePolicy::Strict,
            program: profile.launch.program.clone(),
            args: profile.launch.args.clone(),
            environment: profile.launch.environment.clone(),
            directory: profile.launch.directory.clone(),
        };
        if command.directory.is_none() {
            command.directory = Some(std::env::current_dir()?);
        }
        if in_new_tab || self.tabs.is_empty() {
            let _ = self.create_tab(Some(&command), wake_tx)?;
        } else if let Some(active_id) = self.active_tab {
            let size = self.active_tab_session_size().unwrap_or(TerminalSize {
                rows: DEFAULT_ROWS,
                cols: DEFAULT_COLS,
            });
            let new_session = self.spawn_session(size, &command, wake_tx)?;
            let new_pane = self.alloc_pane_id();
            if let Some(tab) = self.tabs.iter_mut().find(|t| t.id == active_id) {
                let source = tab.focused_pane;
                if !split_tree(
                    &mut tab.tree,
                    source,
                    new_pane,
                    new_session,
                    SplitAxisDto::Vertical,
                ) {
                    if let Some(mut session) = self.sessions.remove(&new_session) {
                        session.retire();
                    }
                    return Err(anyhow!("failed to split focused pane for profile"));
                }
                tab.panes.push(ServerPane {
                    id: new_pane,
                    session_id: new_session,
                });
                tab.focused_pane = new_pane;
                tab.maximized_pane = None;
            }
        }
        Ok(())
    }

    pub fn topology(&self) -> WorkspaceTopologyDto {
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
                let working_directory = focused_session
                    .and_then(|s| s.working_directory.as_ref().map(|m| m.path().to_owned()));
                let command_status = focused_session.and_then(|s| {
                    s.terminal
                        .latest_command_status()
                        .map(CommandStatusDto::from)
                        .or(s.command_status)
                });
                let unread = tab
                    .panes
                    .iter()
                    .any(|p| self.sessions.get(&p.session_id).is_some_and(|s| s.unread));
                TabSummaryDto {
                    id: tab.id,
                    title,
                    focused_pane: tab.focused_pane,
                    maximized_pane: tab.maximized_pane,
                    unread,
                    working_directory,
                    command_status,
                    tree: tab.tree.clone(),
                }
            })
            .collect();
        WorkspaceTopologyDto {
            tabs,
            active_tab: self.active_tab,
        }
    }

    pub fn active_window_title(&self) -> String {
        let topology = self.topology();
        if let Some(active) = topology.active_tab
            && let Some(tab) = topology.tabs.iter().find(|t| t.id == active)
        {
            return format!("{} — Harbor", tab.title);
        }
        "Harbor".to_owned()
    }

    pub fn build_workspace_snapshot(&mut self, now: Instant) -> ServerMessage {
        let topology = self.topology();
        let config = self.config_dto();
        let sessions = self
            .sessions
            .values_mut()
            .map(|session| session.capture_snapshot_dto(now))
            .collect();
        ServerMessage::WorkspaceSnapshot {
            topology,
            sessions,
            config,
        }
    }

    pub fn request_full_sync(
        &mut self,
        session_id: SessionIdDto,
        now: Instant,
    ) -> Option<ServerMessage> {
        let session = self.sessions.get_mut(&session_id)?;
        Some(session.capture_terminal_update(now, true))
    }

    pub fn reset_client_image_sync(&mut self) {
        for session in self.sessions.values_mut() {
            session.synced_images.clear();
        }
    }

    pub fn collect_all_image_sync_messages(&mut self) -> Vec<ServerMessage> {
        let mut msgs = Vec::new();
        for session in self.sessions.values_mut() {
            msgs.extend(session.collect_image_sync_messages());
        }
        msgs
    }

    pub fn collect_session_image_sync_messages(
        &mut self,
        session_id: SessionIdDto,
    ) -> Vec<ServerMessage> {
        let Some(session) = self.sessions.get_mut(&session_id) else {
            return Vec::new();
        };
        session.collect_image_sync_messages()
    }

    pub fn handle_request_image_data(
        &mut self,
        session_id: SessionIdDto,
        image_id: u32,
        _requested_revision: u64,
    ) -> Option<ServerMessage> {
        let session = self.sessions.get_mut(&session_id)?;
        if session.terminal.is_session_closed() {
            return None;
        }
        let rev = session
            .terminal
            .image_revisions()
            .into_iter()
            .find_map(|(id, rev)| (id == image_id).then_some(rev))?;
        let decoded = session.terminal.image_data(image_id)?;
        session.synced_images.insert(image_id, rev);
        Some(ServerMessage::TerminalImageData {
            session_id,
            image_id,
            image_revision: rev,
            width: decoded.width,
            height: decoded.height,
            rgba: decoded.rgba.clone(),
        })
    }

    pub fn drain_session_output(
        &mut self,
        session_id: SessionIdDto,
        client_attached: bool,
        now: Instant,
    ) -> DrainOutcome {
        let is_active_tab = self
            .active_tab
            .and_then(|active| self.tabs.iter().find(|t| t.id == active))
            .is_some_and(|tab| tab.panes.iter().any(|p| p.session_id == session_id));
        let is_focused_pane = self
            .active_tab
            .and_then(|active| self.tabs.iter().find(|t| t.id == active))
            .and_then(|tab| tab.panes.iter().find(|p| p.id == tab.focused_pane))
            .is_some_and(|pane| pane.session_id == session_id);
        let osc52_policy = self.settings.clipboard.osc52_write;

        let Some(session) = self.sessions.get_mut(&session_id) else {
            return DrainOutcome {
                terminal_update: None,
                image_messages: Vec::new(),
                host_effects: Vec::new(),
                topology_changed: false,
                more_pending: false,
            };
        };

        let mut parsed_any = false;
        let mut more_pending = false;
        for step in 0..8 {
            if session.terminal.drain_pty() {
                parsed_any = true;
                if step == 7 {
                    more_pending = true;
                }
            } else {
                break;
            }
        }
        session.size = session.committed_size();

        let mut topology_changed = false;
        let mut host_effects = Vec::new();
        for event in session.terminal.drain_output_events() {
            match event {
                TerminalOutputEvent::TitleChanged(title) => {
                    let normalized = normalize_shell_title(title, &session.shell_fallback);
                    if session.title != normalized {
                        session.title = normalized;
                        topology_changed = true;
                        if is_focused_pane {
                            host_effects.push(HostEffectDto::SetWindowTitle(format!(
                                "{} — Harbor",
                                session.title
                            )));
                        }
                    }
                }
                TerminalOutputEvent::TitleReset => {
                    if session.title != session.shell_fallback {
                        session.title.clone_from(&session.shell_fallback);
                        topology_changed = true;
                        if is_focused_pane {
                            host_effects.push(HostEffectDto::SetWindowTitle(format!(
                                "{} — Harbor",
                                session.title
                            )));
                        }
                    }
                }
                TerminalOutputEvent::WorkingDirectoryChanged(meta) => {
                    let next = Some(meta);
                    if session.working_directory != next {
                        session.working_directory = next;
                        topology_changed = true;
                    }
                }
                TerminalOutputEvent::WorkingDirectoryReset => {
                    if session.working_directory.take().is_some() {
                        topology_changed = true;
                    }
                }
                TerminalOutputEvent::ClipboardWrite(write) => {
                    if osc52_policy == Osc52WritePolicy::Allow {
                        host_effects.push(HostEffectDto::SetClipboard(write.into_text()));
                    }
                }
                TerminalOutputEvent::ShellIntegration(_)
                | TerminalOutputEvent::ShellIntegrationReset
                | TerminalOutputEvent::Project(_) => {}
            }
        }

        let next_command_status = session
            .terminal
            .latest_command_status()
            .map(CommandStatusDto::from);
        if session.command_status != next_command_status {
            session.command_status = next_command_status;
            topology_changed = true;
        }

        if parsed_any && !is_active_tab && !session.unread {
            session.unread = true;
            topology_changed = true;
        }

        let image_messages = if client_attached {
            session.collect_image_sync_messages()
        } else {
            Vec::new()
        };

        let terminal_update = if client_attached {
            let update = session.terminal.read_update(now);
            let has_damage = match &update.damage {
                UpdateDamage::FullUpload => true,
                UpdateDamage::Ranges(ranges) => !ranges.is_empty(),
            };
            (parsed_any || has_damage || update.frame_demand.redraw_now)
                .then(|| session.capture_update_msg(update, now))
        } else {
            None
        };

        DrainOutcome {
            terminal_update,
            image_messages,
            host_effects,
            topology_changed,
            more_pending,
        }
    }

    pub fn is_session_closed(&self, session_id: SessionIdDto) -> bool {
        self.sessions
            .get(&session_id)
            .is_some_and(|s| s.terminal.is_session_closed() || s.terminal.shell_process_exited())
    }

    pub fn acknowledge_update(&mut self, session_id: SessionIdDto, update_id: u64) {
        let Some(session) = self.sessions.get_mut(&session_id) else {
            return;
        };
        if let Some(update) = session.pending_updates.remove(&update_id) {
            session.terminal.acknowledge_update(&update);
        }
        session.pending_updates.retain(|&id, _| id > update_id);
    }

    pub fn handle_terminal_input(
        &mut self,
        session_id: SessionIdDto,
        event: TerminalEvent,
        now: Instant,
    ) -> Result<(Option<ServerMessage>, Vec<HostEffectDto>)> {
        let Some(session) = self.sessions.get_mut(&session_id) else {
            return Ok((None, Vec::new()));
        };
        let outcome = session
            .terminal
            .handle_event_with_outcome(event)
            .context("terminal handle_event")?;
        let mut effects = Vec::new();
        if let Some(text) = outcome.clipboard_text {
            effects.push(HostEffectDto::SetClipboard(text));
        }
        if let Some(uri) = outcome.hyperlink_activation {
            effects.push(HostEffectDto::OpenHyperlink(uri));
        }
        let update = session.terminal.read_update(now);
        let has_damage = match &update.damage {
            UpdateDamage::FullUpload => true,
            UpdateDamage::Ranges(r) => !r.is_empty(),
        };
        let msg = (outcome.redraw || has_damage || update.frame_demand.redraw_now)
            .then(|| session.capture_update_msg(update, now));
        Ok((msg, effects))
    }

    pub fn handle_paste(&mut self, session_id: SessionIdDto, text: &str) -> Result<()> {
        let Some(session) = self.sessions.get_mut(&session_id) else {
            return Ok(());
        };
        let modes = session.terminal.snapshot().input_modes;
        let bytes = modes.paste(text.as_bytes());
        session.terminal.write_pty(&bytes)?;
        Ok(())
    }

    pub fn set_pane_geometries(&mut self, geometries: Vec<PaneGeometryDto>) {
        for geom in geometries {
            if let Some(session) = self.sessions.get_mut(&geom.session_id) {
                let target = RenderTarget::new_with_scale(
                    geom.allocation_origin,
                    geom.allocation_size,
                    geom.surface_size,
                    geom.scale_factor,
                );
                let metrics = TextMetrics {
                    cell_width: geom.cell_width,
                    line_height: geom.line_height,
                    ascent: geom.ascent,
                    underline_position: geom.underline_position,
                    underline_thickness: geom.underline_thickness,
                    strikethrough_position: geom.strikethrough_position,
                    strikethrough_thickness: geom.strikethrough_thickness,
                };
                session.terminal.set_input_geometry(target, &metrics);
            }
        }
    }

    pub fn resize_panes(
        &mut self,
        resizes: Vec<PaneResizeDto>,
        now: Instant,
    ) -> Vec<ServerMessage> {
        let mut updates = Vec::new();
        for resize in resizes {
            if let Some(session) = self.sessions.get_mut(&resize.session_id) {
                let target = TerminalSize {
                    rows: resize.rows,
                    cols: resize.cols,
                }
                .normalized();
                if session.terminal.resize_if_changed(target) {
                    session.size = session.committed_size();
                    updates.push(session.capture_terminal_update(now, false));
                }
            }
        }
        updates
    }

    pub fn copy_selection(
        &mut self,
        session_id: SessionIdDto,
        now: Instant,
    ) -> (Option<ServerMessage>, Vec<HostEffectDto>) {
        let Some(session) = self.sessions.get_mut(&session_id) else {
            return (None, Vec::new());
        };
        let outcome = session.terminal.command_copy_selection();
        let mut effects = Vec::new();
        if let Some(text) = outcome.clipboard_text {
            effects.push(HostEffectDto::SetClipboard(text));
        }
        let msg = outcome
            .redraw
            .then(|| session.capture_terminal_update(now, false));
        (msg, effects)
    }

    pub fn scroll_action(
        &mut self,
        session_id: SessionIdDto,
        action: ScrollActionDto,
        now: Instant,
    ) -> Option<ServerMessage> {
        let session = self.sessions.get_mut(&session_id)?;
        let outcome = match action {
            ScrollActionDto::PageUp => session.terminal.command_page_up(),
            ScrollActionDto::PageDown => session.terminal.command_page_down(),
            ScrollActionDto::Top => session.terminal.command_scroll_to_top(),
            ScrollActionDto::Bottom => session.terminal.command_scroll_to_bottom(),
        };
        outcome
            .redraw
            .then(|| session.capture_terminal_update(now, false))
    }

    pub fn previous_prompt(
        &mut self,
        session_id: SessionIdDto,
        now: Instant,
    ) -> Option<ServerMessage> {
        let session = self.sessions.get_mut(&session_id)?;
        session
            .terminal
            .previous_prompt()
            .then(|| session.capture_terminal_update(now, false))
    }

    pub fn next_prompt(&mut self, session_id: SessionIdDto, now: Instant) -> Option<ServerMessage> {
        let session = self.sessions.get_mut(&session_id)?;
        session
            .terminal
            .next_prompt()
            .then(|| session.capture_terminal_update(now, false))
    }

    pub fn copy_command_output(
        &mut self,
        session_id: SessionIdDto,
        now: Instant,
    ) -> (Option<ServerMessage>, Vec<HostEffectDto>) {
        let Some(session) = self.sessions.get_mut(&session_id) else {
            return (None, Vec::new());
        };
        let Some(text) = session.terminal.select_and_extract_command_output() else {
            return (None, Vec::new());
        };
        let update = session.capture_terminal_update(now, false);
        (Some(update), vec![HostEffectDto::SetClipboard(text)])
    }

    fn resolve_split_command(
        &self,
        source_session_id: SessionIdDto,
    ) -> (ShellCommand, Option<LocalDirectory>) {
        let mut cmd = self.default_shell_command();
        let mut pinned = None;
        if cmd.directory.is_none()
            && let Some(meta) = self
                .sessions
                .get(&source_session_id)
                .and_then(|s| s.working_directory.as_ref())
            && let Some(local) = harbor_pty::local_directory(meta.host(), meta.path())
        {
            cmd.directory = Some(local.path().to_path_buf());
            pinned = Some(local);
        }
        (cmd, pinned)
    }

    pub fn search_query(
        &mut self,
        session_id: SessionIdDto,
        query: Option<&str>,
        _step: Option<SearchStepDto>,
    ) -> ServerMessage {
        let Some(session) = self.sessions.get(&session_id) else {
            return ServerMessage::SearchMatches {
                session_id,
                active_index: None,
                total: 0,
                spans: Vec::new(),
            };
        };
        let Some(query) = query.filter(|q| !q.is_empty()) else {
            self.search_gate.cancel();
            return ServerMessage::SearchMatches {
                session_id,
                active_index: None,
                total: 0,
                spans: Vec::new(),
            };
        };
        self.search_gate.cancel();
        let Ok(mut job) = self.search_gate.start(
            &session.terminal,
            query,
            ReadScope::Retained {
                start_row: 0,
                row_count: usize::MAX,
            },
            ReadBudget::default(),
        ) else {
            return ServerMessage::SearchMatches {
                session_id,
                active_index: None,
                total: 0,
                spans: Vec::new(),
            };
        };
        while job.step(&session.terminal) == SearchStatus::Running {}
        if let Ok(accepted) = self
            .search_gate
            .accept(&session.terminal, job.into_results())
        {
            let total = accepted.ranges().len();
            let spans = session
                .terminal
                .project_content_ranges(accepted.ranges())
                .into_iter()
                .map(|span| (span.row as u64, span.start_col, span.end_col))
                .collect();
            ServerMessage::SearchMatches {
                session_id,
                active_index: (total > 0).then_some(0),
                total,
                spans,
            }
        } else {
            ServerMessage::SearchMatches {
                session_id,
                active_index: None,
                total: 0,
                spans: Vec::new(),
            }
        }
    }

    pub fn set_backdrop_available(&mut self, available: bool, now: Instant) -> Vec<ServerMessage> {
        if self.backdrop_available == available {
            return Vec::new();
        }
        self.backdrop_available = available;
        let mut updates = Vec::new();
        for session in self.sessions.values_mut() {
            session.terminal.set_backdrop_available(available);
            updates.push(session.capture_terminal_update(now, false));
        }
        updates
    }

    pub fn apply_settings(
        &mut self,
        loaded: SettingsLoad,
        now: Instant,
    ) -> (ConfigUpdateDto, Vec<ServerMessage>) {
        let dto = config_dto_from_load(&loaded);
        self.settings = loaded.settings;
        self.config_diagnostics = dto.diagnostics.clone();

        let mut updates = Vec::new();
        let delivery = self.clipboard_delivery();
        for session in self.sessions.values_mut() {
            session.terminal.set_clipboard_delivery(delivery);
            let size = session.committed_size();
            if let Ok(tx) = session
                .terminal
                .prepare_configuration_with_history(size, self.settings.history)
            {
                tx.commit(self.settings.colors, None, 1.0);
            }
            updates.push(session.capture_terminal_update(now, true));
        }

        (dto, updates)
    }

    pub fn reload_config_from_disk(
        &mut self,
        now: Instant,
    ) -> Result<(ConfigUpdateDto, Vec<ServerMessage>)> {
        let loaded = if let Some(path) = &self.config_path {
            harbor_config::load_candidate_from_path(path).map_err(|err| {
                let msg = err
                    .diagnostics
                    .into_iter()
                    .map(|d| d.message)
                    .collect::<Vec<_>>()
                    .join("; ");
                anyhow!("{msg}")
            })?
        } else {
            let (path, loaded) = harbor_config::load_with_path();
            self.config_path = path;
            loaded
        };
        Ok(self.apply_settings(loaded, now))
    }

    pub fn earliest_deadline(&self) -> Option<Instant> {
        let mut earliest: Option<Instant> = None;
        for session in self.sessions.values() {
            if let Some(d) = session.terminal.resize_deadline() {
                earliest = Some(earliest.map_or(d, |cur| cur.min(d)));
            }
        }
        earliest
    }

    pub fn poll_pending_resizes(
        &mut self,
        client_attached: bool,
        now: Instant,
    ) -> Vec<ServerMessage> {
        let mut updates = Vec::new();
        for session in self.sessions.values_mut() {
            if session.terminal.resize_pending() {
                let before = session.committed_size();
                let parsed = session.terminal.drain_pty();
                let after = session.committed_size();
                let resized = after != before;
                if resized {
                    session.size = after;
                }
                if (parsed || resized) && client_attached {
                    updates.push(session.capture_terminal_update(now, false));
                }
            }
        }
        updates
    }

    pub fn retire_all(&mut self) {
        self.tabs.clear();
        self.active_tab = None;
        for (_, mut session) in self.sessions.drain() {
            session.retire();
        }
    }
}

fn split_tree(
    node: &mut PaneNodeDto,
    source: PaneIdDto,
    target: PaneIdDto,
    target_session: SessionIdDto,
    axis: SplitAxisDto,
) -> bool {
    match node {
        PaneNodeDto::Leaf { pane_id, .. } if *pane_id == source => {
            let first = Box::new(node.clone());
            let second = Box::new(PaneNodeDto::Leaf {
                pane_id: target,
                session_id: target_session,
            });
            *node = PaneNodeDto::Split {
                axis,
                ratio: 0.5,
                first,
                second,
            };
            true
        }
        PaneNodeDto::Leaf { .. } => false,
        PaneNodeDto::Split { first, second, .. } => {
            split_tree(first, source, target, target_session, axis)
                || split_tree(second, source, target, target_session, axis)
        }
    }
}

fn remove_from_tree(node: PaneNodeDto, target: PaneIdDto) -> Option<PaneNodeDto> {
    match node {
        PaneNodeDto::Leaf { pane_id, .. } => (pane_id != target).then_some(node),
        PaneNodeDto::Split {
            axis,
            ratio,
            first,
            second,
        } => match (
            remove_from_tree(*first, target),
            remove_from_tree(*second, target),
        ) {
            (Some(first), Some(second)) => Some(PaneNodeDto::Split {
                axis,
                ratio,
                first: Box::new(first),
                second: Box::new(second),
            }),
            (first, second) => first.or(second),
        },
    }
}

fn normalize_shell_title(title: String, shell_fallback: &str) -> String {
    let basename = title
        .rsplit(['\\', '/'])
        .find(|component| !component.is_empty())
        .unwrap_or(&title);
    let suffix_start = basename.len().saturating_sub(4);
    let shell_name = basename
        .get(..suffix_start)
        .filter(|_| {
            basename
                .get(suffix_start..)
                .is_some_and(|suffix| suffix.eq_ignore_ascii_case(".exe"))
        })
        .unwrap_or(basename);

    if shell_name.eq_ignore_ascii_case(shell_fallback) {
        shell_fallback.to_owned()
    } else {
        title
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_workspace_with_headless_session() -> (ServerWorkspace, SessionIdDto) {
        let mut ws = ServerWorkspace::new(
            None,
            harbor_config::SettingsLoad {
                settings: harbor_config::Settings::default(),
                diagnostics: Vec::new(),
            },
        );
        let sid = SessionIdDto(42);
        let tab_id = TabIdDto(1);
        let pane_id = PaneIdDto(1);
        let term = Terminal::new_headless(8, 20);
        ws.sessions.insert(
            sid,
            ServerSession {
                id: sid,
                terminal: term,
                title: "pwsh".to_owned(),
                shell_fallback: "pwsh".to_owned(),
                working_directory: None,
                command_status: None,
                unread: false,
                size: TerminalSize { rows: 8, cols: 20 },
                next_update_id: 1,
                pending_updates: BTreeMap::new(),
                synced_images: HashMap::new(),
            },
        );
        ws.tabs.push(ServerTab {
            id: tab_id,
            focused_pane: pane_id,
            maximized_pane: None,
            tree: PaneNodeDto::Leaf {
                pane_id,
                session_id: sid,
            },
            panes: vec![ServerPane {
                id: pane_id,
                session_id: sid,
            }],
        });
        ws.active_tab = Some(tab_id);
        (ws, sid)
    }

    #[test]
    fn incremental_image_sync_reattach_resync_and_stale_session_rejection() {
        let (mut ws, sid) = test_workspace_with_headless_session();

        // Feed a Kitty graphics image transmit + display into the server session.
        ws.sessions
            .get_mut(&sid)
            .unwrap()
            .terminal
            .put_bytes(b"\x1b_Ga=T,i=9,f=32,s=1,v=1,c=2,r=2;AQIDBA==\x1b\\");

        // Initial incremental sync emits TerminalImageData once; second poll emits nothing.
        let initial = ws.collect_all_image_sync_messages();
        assert_eq!(initial.len(), 1);
        assert!(matches!(
            &initial[0],
            ServerMessage::TerminalImageData {
                session_id,
                image_id: 9,
                width: 1,
                height: 1,
                rgba,
                ..
            } if *session_id == sid && rgba == &[1, 2, 3, 4]
        ));
        assert!(ws.collect_all_image_sync_messages().is_empty());

        // Simulate client detach -> reset_client_image_sync -> reattach -> surviving image resyncs.
        ws.reset_client_image_sync();
        let resync = ws.collect_all_image_sync_messages();
        assert_eq!(resync.len(), 1);
        assert!(matches!(
            &resync[0],
            ServerMessage::TerminalImageData {
                session_id,
                image_id: 9,
                ..
            } if *session_id == sid
        ));

        // On-demand request succeeds for live session and rejects stale session IDs.
        assert!(ws.handle_request_image_data(sid, 9, 1).is_some());
        assert!(
            ws.handle_request_image_data(SessionIdDto(999), 9, 1)
                .is_none()
        );

        // Deleting with free_data emits TerminalImageEvict.
        ws.sessions
            .get_mut(&sid)
            .unwrap()
            .terminal
            .put_bytes(b"\x1b_Ga=d,d=I,i=9\x1b\\");
        let evict = ws.collect_all_image_sync_messages();
        assert_eq!(
            evict,
            vec![ServerMessage::TerminalImageEvict {
                session_id: sid,
                image_ids: vec![9],
            }]
        );

        // Removing the pane retires the session and rejects subsequent image requests.
        let (removed, last_closed) = ws.remove_session_pane(sid);
        assert!(removed && last_closed);
        assert!(ws.handle_request_image_data(sid, 9, 1).is_none());
    }

    #[test]
    fn resize_panes_emits_full_projection_after_acknowledged_snapshot() {
        use harbor_ipc::protocol::ProjectionCellsDto;

        let (mut ws, sid) = test_workspace_with_headless_session();
        let now = Instant::now();
        ws.sessions
            .get_mut(&sid)
            .unwrap()
            .terminal
            .put_str("hello world across width");

        let ServerMessage::WorkspaceSnapshot { mut sessions, .. } =
            ws.build_workspace_snapshot(now)
        else {
            panic!("expected workspace snapshot");
        };
        let initial = sessions.remove(0);
        ws.acknowledge_update(sid, initial.update_id);
        let (mut current_proj, _) = initial.projection.into_projection(None, now).unwrap();

        for cols in [12, 30, 20] {
            let msgs = ws.resize_panes(
                vec![PaneResizeDto {
                    session_id: sid,
                    rows: 8,
                    cols,
                }],
                now,
            );
            assert_eq!(msgs.len(), 1);
            let ServerMessage::TerminalUpdate {
                session_id,
                update_id,
                projection,
            } = msgs.into_iter().next().unwrap()
            else {
                panic!("expected terminal update");
            };
            assert_eq!(session_id, sid);
            assert!(matches!(projection.cells, ProjectionCellsDto::Full(_)));
            let (next_proj, _) = projection
                .into_projection(Some(&current_proj.snapshot), now)
                .expect("resize projection must apply cleanly without delta mismatch");
            assert_eq!(next_proj.snapshot.cols, cols);
            assert_eq!(ws.sessions.get(&sid).unwrap().size.cols, cols);
            ws.acknowledge_update(sid, update_id);
            current_proj = next_proj;
        }
    }

    #[test]
    fn split_command_inherits_validated_osc7_respects_shell_directory_and_rejects_untrusted_uris() {
        let temp = tempfile::tempdir().expect("tempdir");
        let valid_dir = temp.path().join("split_target");
        let configured_dir = temp.path().join("configured_dir");
        std::fs::create_dir_all(&valid_dir).expect("create valid dir");
        std::fs::create_dir_all(&configured_dir).expect("create configured dir");

        let valid_uri = format!(
            "file://localhost/{}",
            valid_dir
                .to_string_lossy()
                .replace('\\', "/")
                .trim_start_matches('/')
        );

        let (mut ws, sid) = test_workspace_with_headless_session();

        // Feed valid local OSC 7 metadata into the source session.
        {
            let session = ws.sessions.get_mut(&sid).unwrap();
            session.terminal.put_str(&format!("\x1b]7;{valid_uri}\x07"));
            for event in session.terminal.drain_output_events() {
                if let TerminalOutputEvent::WorkingDirectoryChanged(meta) = event {
                    session.working_directory = Some(meta);
                }
            }
        }

        // With [shell].directory unset, SplitPane inherits validated local OSC 7 directory,
        // while NewTab (default_shell_command) stays on None.
        let (split_cmd, pinned) = ws.resolve_split_command(sid);
        assert_eq!(split_cmd.directory.as_deref(), Some(valid_dir.as_path()));
        assert!(pinned.is_some());
        assert_eq!(ws.default_shell_command().directory, None);

        // When [shell].directory is configured, SplitPane prefers [shell].directory over OSC 7.
        ws.settings.shell.directory = Some(configured_dir.clone());
        let (override_cmd, override_pinned) = ws.resolve_split_command(sid);
        assert_eq!(
            override_cmd.directory.as_deref(),
            Some(configured_dir.as_path())
        );
        assert!(override_pinned.is_none());
        ws.settings.shell.directory = None;

        // Untrusted, remote, UNC, traversal, backslash, and missing paths must be rejected safely.
        for bad_uri in [
            "file://remote-host/C:/Windows",
            "file://127.0.0.1/C:/Windows",
            "file:////remote-host/share",
            "file:///C:/../Windows",
            "file:///C:/%5C%5Cremote/share",
            "file:///C:/harbor-nonexistent-osc7-dir-99999",
        ] {
            let session = ws.sessions.get_mut(&sid).unwrap();
            session.working_directory = None;
            session.terminal.put_str(&format!("\x1b]7;{bad_uri}\x07"));
            for event in session.terminal.drain_output_events() {
                if let TerminalOutputEvent::WorkingDirectoryChanged(meta) = event {
                    session.working_directory = Some(meta);
                }
            }
            let (fallback_cmd, fallback_pinned) = ws.resolve_split_command(sid);
            assert_eq!(
                fallback_cmd.directory, None,
                "uri must not inherit: {bad_uri}"
            );
            assert!(fallback_pinned.is_none(), "uri must not pin: {bad_uri}");
        }
    }

    #[test]
    fn command_workflows_sync_status_across_reattach_and_reject_stale_sessions() {
        let (mut ws, sid) = test_workspace_with_headless_session();
        let now = Instant::now();

        {
            let session = ws.sessions.get_mut(&sid).unwrap();
            session.terminal.put_str(
                "\x1b]133;A\x07$ \x1b]133;B\x07echo first\x1b]133;C\x07\r\nfirst-out\r\n\x1b]133;D;0\x07",
            );
            session.terminal.put_str(
                "\x1b]133;A\x07$ \x1b]133;B\x07fail\x1b]133;C\x07\r\nsecond-out\r\n\x1b]133;D;2\x07",
            );
            session.command_status = session
                .terminal
                .latest_command_status()
                .map(CommandStatusDto::from);
        }

        // Detach/reattach snapshot preserves latest CommandStatusDto.
        let ServerMessage::WorkspaceSnapshot { topology, .. } = ws.build_workspace_snapshot(now)
        else {
            panic!("expected WorkspaceSnapshot");
        };
        assert_eq!(
            topology.tabs[0].command_status,
            Some(CommandStatusDto::Finished(Some(2)))
        );

        // Prompt navigation + CopyCommandOutput target navigated command.
        assert!(ws.previous_prompt(sid, now).is_some());
        assert!(ws.previous_prompt(sid, now).is_some());
        let (update, effects) = ws.copy_command_output(sid, now);
        assert!(update.is_some());
        assert_eq!(
            effects,
            vec![HostEffectDto::SetClipboard("first-out".to_owned())]
        );

        // Stale / unknown session IDs are rejected cleanly without side effects.
        let stale = SessionIdDto(999);
        assert!(ws.previous_prompt(stale, now).is_none());
        assert!(ws.next_prompt(stale, now).is_none());
        let (stale_update, stale_effects) = ws.copy_command_output(stale, now);
        assert!(stale_update.is_none());
        assert!(stale_effects.is_empty());
    }
}
