//! Server-owned headless workspace (`TabManager` equivalent), sessions, and PTY lifecycle.

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;

use harbor_config::{Osc52WritePolicy, Settings, SettingsLoad};
use harbor_ipc::protocol::{
    CommandStatusDto, ConfigUpdateDto, HostEffectDto, PaneIdDto, PaneNodeDto, ServerMessage,
    SessionIdDto, TabIdDto,
};
use harbor_pty::ShellCommand;
use harbor_terminal::{
    ClipboardDelivery, Terminal, TerminalSize, TerminalUpdate, WorkingDirectoryMetadata,
    literal_search::LiteralSearch,
};

mod commands;
mod project_launch;
mod session;
mod topology;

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
    pending_quick_save: Option<crate::profile_save::SaveTransaction>,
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
            pending_quick_save: None,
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
            osc52_write: self.settings.clipboard.osc52_write,
            raw_keybindings: self.settings.keybindings.clone(),
            profiles: self.settings.profiles.clone(),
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
            directory: self
                .settings
                .shell
                .directory
                .clone()
                .or_else(|| harbor_config::default_launch_directory().ok()),
            ..ShellCommand::default()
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
mod tests;
