//! Typed user-invokable commands and startup keybinding resolution.

use std::collections::{HashMap, HashSet};

use harbor_config::{RawKeybinding, RawKeybindings};
use harbor_widget::{
    KeyChord,
    input::event::{Key, Modifiers},
};

use crate::{
    tab_manager::{SessionId, TabGroupId, TabId, TabIndex},
    tab_view::{TabCommand, TabFocusPolicy},
};

/// Application chrome appearance and accessibility commands exposed in the Command Palette.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AppearanceCommand {
    UseSystem,
    Dark,
    Light,
    HighContrast,
    ToggleReducedTransparency,
    ToggleReducedMotion,
    ResetToConfig,
}

/// An application operation that may be invoked by UI controls or keybindings.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AppCommand {
    OpenCommandPalette,
    OpenProfileChooser,
    SaveCurrentSession,
    AdvanceQuickSave,
    CommitQuickSave,
    EditQuickSave,
    CancelQuickSave,
    ConfirmConfirmation,
    CancelConfirmation,
    ResumeSessions,
    ResumePendingRecord(u64),
    ResumeAllPendingRecords,
    DiscardPendingRecord(u64),
    DiscardAllPendingRecords,
    CloseResumeOverlay,
    /// Internal selection data lives in the generation-scoped palette, not a list index.
    LaunchProfile,
    BackToCommands(u64),
    /// Internal close intent tied to one editor lifetime.
    CloseCommandPalette(u64),
    Tab(TabCommand),
    ToggleTabRailCompact,
    ToggleTabRailHidden,
    ToggleScratchpad,
    MinimizeScratchpad,
    PromoteScratchpadToTab,
    CloseScratchpad,
    Pane(PaneCommand),
    Group(TabGroupCommand),
    Appearance(AppearanceCommand),
    Copy,
    CopyOrInterrupt,
    Paste,
    PageUp,
    PageDown,
    ScrollToTop,
    ScrollToBottom,
    PreviousPrompt,
    NextPrompt,
    CopyCommandOutput,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    ClearScrollback,
    ResetTerminal,
    NextAttentionPane,
    SearchOpen,
    SearchClose,
    SearchNext,
    SearchPrevious,
    SearchToggleCaseSensitive,
    SearchToggleRegex,
    SearchCycleScope,
    /// Internal coalesced query edit, absent from the configurable registry.
    SearchChanged,
    ReloadConfiguration,
    ExportDiagnostics,
    /// Internal presentation intent, deliberately absent from the command registry.
    DismissNotification(u64),
    /// Internal disconnect-recovery intent, absent from the command registry.
    RestartServer,
    /// Internal disconnect-recovery intent, absent from the command registry.
    ExitHarbor,
}

impl AppCommand {
    /// Returns true for commands that only operate on the primary buffer and
    /// must pass through when the alternate screen is active.
    pub fn requires_primary_screen(&self) -> bool {
        matches!(
            availability_policy(*self),
            AvailabilityPolicy::PrimaryScreen(_)
        )
    }

    /// Returns true for commands that only operate while the search bar is open
    /// and must pass through to the terminal when search is closed.
    pub fn requires_search_open(&self) -> bool {
        matches!(availability_policy(*self), AvailabilityPolicy::SearchOpen)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum AvailabilityPolicy {
    Always,
    ActiveTerminal,
    PrimaryScreen(&'static str),
    SearchOpen,
    MultiPane,
    MultiPaneUnmaximized,
    TabExists(TabId),
    TabNumeric(TabIndex),
    TabMultiple,
    ActiveTabGroup,
    ScratchpadAlive,
    Internal,
}

fn availability_policy(command: AppCommand) -> AvailabilityPolicy {
    match command {
        AppCommand::ReloadConfiguration
        | AppCommand::ExportDiagnostics
        | AppCommand::OpenCommandPalette
        | AppCommand::OpenProfileChooser
        | AppCommand::ResumeSessions
        | AppCommand::ToggleTabRailCompact
        | AppCommand::ToggleTabRailHidden
        | AppCommand::ToggleScratchpad
        | AppCommand::Appearance(_)
        | AppCommand::ZoomIn
        | AppCommand::ZoomOut
        | AppCommand::ZoomReset => AvailabilityPolicy::Always,
        AppCommand::Tab(tab_cmd) => match tab_cmd {
            TabCommand::New | TabCommand::NewInGroup(_) => AvailabilityPolicy::Always,
            TabCommand::Numeric(index) => AvailabilityPolicy::TabNumeric(index),
            TabCommand::Activate(id) | TabCommand::Close(id) => AvailabilityPolicy::TabExists(id),
            TabCommand::Next | TabCommand::Previous => AvailabilityPolicy::TabMultiple,
            TabCommand::CloseActive => AvailabilityPolicy::ActiveTerminal,
        },
        AppCommand::PreviousPrompt | AppCommand::NextPrompt | AppCommand::CopyCommandOutput => {
            AvailabilityPolicy::PrimaryScreen(
                "Shell integration workflows are unavailable in the alternate screen",
            )
        }
        AppCommand::ClearScrollback => AvailabilityPolicy::PrimaryScreen(
            "Clearing scrollback is unavailable in the alternate screen",
        ),
        AppCommand::PageUp
        | AppCommand::PageDown
        | AppCommand::ScrollToTop
        | AppCommand::ScrollToBottom => {
            AvailabilityPolicy::PrimaryScreen("Scrolling is unavailable in the alternate screen")
        }
        AppCommand::SearchClose
        | AppCommand::SearchNext
        | AppCommand::SearchPrevious
        | AppCommand::SearchToggleCaseSensitive
        | AppCommand::SearchToggleRegex
        | AppCommand::SearchCycleScope => AvailabilityPolicy::SearchOpen,
        AppCommand::Pane(pane_cmd) => match pane_cmd {
            PaneCommand::FocusLeft
            | PaneCommand::FocusRight
            | PaneCommand::FocusUp
            | PaneCommand::FocusDown
            | PaneCommand::ResizeLeft
            | PaneCommand::ResizeRight
            | PaneCommand::ResizeUp
            | PaneCommand::ResizeDown => AvailabilityPolicy::MultiPane,
            PaneCommand::ToggleBroadcastInput => AvailabilityPolicy::MultiPaneUnmaximized,
            PaneCommand::SplitHorizontal
            | PaneCommand::SplitVertical
            | PaneCommand::Next
            | PaneCommand::Previous
            | PaneCommand::Maximize
            | PaneCommand::MaximizePane(_)
            | PaneCommand::Close
            | PaneCommand::ClosePane(_)
            | PaneCommand::Focus(_)
            | PaneCommand::SwapPanes { .. }
            | PaneCommand::DockPane { .. }
            | PaneCommand::DetachToNewTab { .. }
            | PaneCommand::MergeIntoTab { .. } => AvailabilityPolicy::ActiveTerminal,
        },
        AppCommand::Group(group_cmd) => match group_cmd {
            TabGroupCommand::OpenCreateEditor
            | TabGroupCommand::OpenContextMenu { .. }
            | TabGroupCommand::MoveTab { .. }
            | TabGroupCommand::CreateFromTabs { .. }
            | TabGroupCommand::CommitEditor
            | TabGroupCommand::ClosePopup
            | TabGroupCommand::OpenEditEditor(Some(_))
            | TabGroupCommand::ToggleCollapse(Some(_))
            | TabGroupCommand::TogglePersistent(Some(_))
            | TabGroupCommand::Delete(Some(_)) => AvailabilityPolicy::Always,
            TabGroupCommand::OpenEditEditor(None)
            | TabGroupCommand::ToggleCollapse(None)
            | TabGroupCommand::TogglePersistent(None)
            | TabGroupCommand::Delete(None) => AvailabilityPolicy::ActiveTabGroup,
        },
        AppCommand::SaveCurrentSession
        | AppCommand::Copy
        | AppCommand::Paste
        | AppCommand::ResetTerminal
        | AppCommand::NextAttentionPane
        | AppCommand::SearchOpen => AvailabilityPolicy::ActiveTerminal,
        AppCommand::PromoteScratchpadToTab | AppCommand::CloseScratchpad => {
            AvailabilityPolicy::ScratchpadAlive
        }
        AppCommand::MinimizeScratchpad
        | AppCommand::AdvanceQuickSave
        | AppCommand::CommitQuickSave
        | AppCommand::EditQuickSave
        | AppCommand::CancelQuickSave
        | AppCommand::ConfirmConfirmation
        | AppCommand::CancelConfirmation
        | AppCommand::ResumePendingRecord(_)
        | AppCommand::ResumeAllPendingRecords
        | AppCommand::DiscardPendingRecord(_)
        | AppCommand::DiscardAllPendingRecords
        | AppCommand::CloseResumeOverlay
        | AppCommand::LaunchProfile
        | AppCommand::BackToCommands(_)
        | AppCommand::CloseCommandPalette(_)
        | AppCommand::CopyOrInterrupt
        | AppCommand::SearchChanged
        | AppCommand::DismissNotification(_)
        | AppCommand::RestartServer
        | AppCommand::ExitHarbor => AvailabilityPolicy::Internal,
    }
}

/// Workspace operations; explicit focus carries the complete original binding.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PaneCommand {
    SplitHorizontal,
    SplitVertical,
    Next,
    Previous,
    Maximize,
    MaximizePane(crate::tab_manager::PaneBinding),
    Close,
    ClosePane(crate::tab_manager::PaneBinding),
    Focus(crate::tab_manager::PaneBinding),
    FocusLeft,
    FocusRight,
    FocusUp,
    FocusDown,
    ResizeLeft,
    ResizeRight,
    ResizeUp,
    ResizeDown,
    ToggleBroadcastInput,
    SwapPanes {
        source: crate::tab_manager::PaneId,
        target: crate::tab_manager::PaneId,
    },
    DockPane {
        source: crate::tab_manager::PaneId,
        target: crate::tab_manager::PaneId,
        side: crate::pane_drag::PaneDockSide,
    },
    DetachToNewTab {
        pane: crate::tab_manager::PaneId,
        group_id: Option<crate::tab_manager::TabGroupId>,
        index: Option<usize>,
    },
    MergeIntoTab {
        pane: crate::tab_manager::PaneId,
        target_tab: crate::tab_manager::TabId,
    },
}

/// Vertical tab group management commands from rail headers, context menu, or palette.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum TabGroupCommand {
    OpenCreateEditor,
    OpenContextMenu {
        group_id: TabGroupId,
        x: i32,
        y: i32,
    },
    OpenEditEditor(Option<TabGroupId>),
    ToggleCollapse(Option<TabGroupId>),
    TogglePersistent(Option<TabGroupId>),
    Delete(Option<TabGroupId>),
    MoveTab {
        tab_id: TabId,
        group_id: Option<TabGroupId>,
        index: Option<usize>,
    },
    CreateFromTabs {
        dragged_tab: TabId,
        target_tab: TabId,
    },
    CommitEditor,
    ClosePopup,
}

/// Invocation origin is independent of shortcut consumption and focus disposition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommandSource {
    Direct,
    /// Editor/button intent scoped to the active popup, independent of its kind.
    Popup {
        generation: u64,
    },
    Palette {
        generation: u64,
        target: Option<SessionId>,
    },
}
/// A typed command plus source-specific focus disposition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct AppCommandRequest {
    pub command: AppCommand,
    pub focus: TabFocusPolicy,
    pub source: CommandSource,
}

impl AppCommandRequest {
    pub const fn popup(command: AppCommand, generation: u64) -> Self {
        Self {
            command,
            focus: TabFocusPolicy::Terminal,
            source: CommandSource::Popup { generation },
        }
    }
    pub const fn shortcut(command: AppCommand) -> Self {
        Self {
            command,
            focus: TabFocusPolicy::Terminal,
            source: CommandSource::Direct,
        }
    }

    pub const fn rail(command: TabCommand) -> Self {
        Self {
            command: AppCommand::Tab(command),
            focus: TabFocusPolicy::PreserveRail,
            source: CommandSource::Direct,
        }
    }

    pub const fn close_rail(id: TabId) -> Self {
        Self::rail(TabCommand::Close(id))
    }
}

/// Execution evidence, never inferred from FIFO insertion.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommandCompletion {
    Applied,
    Unchanged,
    PendingConfirmation,
}

/// Discoverable metadata for one configurable command.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CommandDescriptor {
    pub id: &'static str,
    pub label: &'static str,
    pub command: AppCommand,
    pub default_chords: Vec<KeyChord>,
    pub palette_visible: bool,
}

/// A complete, conflict-free keybinding table.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ResolvedKeybindings {
    bindings: Vec<(KeyChord, AppCommand)>,
}

impl ResolvedKeybindings {
    pub fn bindings(&self) -> impl Iterator<Item = (KeyChord, AppCommand)> + '_ {
        self.bindings.iter().copied()
    }

    /// Formats the first resolved chord bound to `command` (for example `"Ctrl+Shift+M"`),
    /// or returns `None` when the command is unbound.
    pub fn format_first_shortcut(&self, command: AppCommand) -> Option<String> {
        self.bindings
            .iter()
            .find(|(_, bound)| *bound == command)
            .map(|(chord, _)| chord.display_parts().join("+"))
    }
}

/// Result of resolving raw startup settings against the command registry.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct KeybindingResolution {
    pub keybindings: ResolvedKeybindings,
    pub diagnostics: Vec<String>,
    pub used_defaults: bool,
}

fn modifiers(ctrl: bool, shift: bool) -> Modifiers {
    Modifiers {
        ctrl,
        shift,
        ..Modifiers::default()
    }
}

fn chord(key: Key, ctrl: bool, shift: bool) -> KeyChord {
    KeyChord::new(key, modifiers(ctrl, shift))
}

/// Returns a cached slice of the fixed initial registry in stable presentation order.
pub(crate) fn command_registry_slice() -> &'static [CommandDescriptor] {
    static REGISTRY: std::sync::OnceLock<Vec<CommandDescriptor>> = std::sync::OnceLock::new();
    REGISTRY.get_or_init(build_command_registry)
}

/// Returns the fixed initial registry in stable presentation order.
pub fn command_registry() -> Vec<CommandDescriptor> {
    command_registry_slice().to_vec()
}

fn build_command_registry() -> Vec<CommandDescriptor> {
    let spec = |id: &'static str,
                label: &'static str,
                command: AppCommand,
                default_chord: Option<KeyChord>,
                palette_visible: bool| CommandDescriptor {
        id,
        label,
        command,
        default_chords: default_chord.into_iter().collect(),
        palette_visible,
    };
    let alt = |key: Key, shift: bool| {
        KeyChord::new(
            key,
            Modifiers {
                alt: true,
                shift,
                ..Modifiers::default()
            },
        )
    };
    let cs = |c: char| Some(chord(Key::Character(c), true, true));
    let ctrl = |c: char| Some(chord(Key::Character(c), true, false));

    vec![
        spec(
            "app.command-palette",
            "Open command palette",
            AppCommand::OpenCommandPalette,
            cs('p'),
            false,
        ),
        spec(
            "app.reload-configuration",
            "Reload configuration",
            AppCommand::ReloadConfiguration,
            cs('r'),
            true,
        ),
        spec(
            "app.new-tab",
            "New tab",
            AppCommand::Tab(TabCommand::New),
            ctrl('t'),
            true,
        ),
        spec(
            "app.close-active-tab",
            "Close active tab",
            AppCommand::Tab(TabCommand::CloseActive),
            cs('w'),
            true,
        ),
        spec(
            "app.next-tab",
            "Next tab",
            AppCommand::Tab(TabCommand::Next),
            Some(chord(Key::Tab, true, false)),
            true,
        ),
        spec(
            "app.previous-tab",
            "Previous tab",
            AppCommand::Tab(TabCommand::Previous),
            Some(chord(Key::Tab, true, true)),
            true,
        ),
        spec(
            "app.toggle-tab-rail-compact",
            "Toggle compact tab rail",
            AppCommand::ToggleTabRailCompact,
            cs('\\'),
            true,
        ),
        spec(
            "app.toggle-tab-rail-hidden",
            "Toggle hide tab rail",
            AppCommand::ToggleTabRailHidden,
            cs('b'),
            true,
        ),
        spec(
            "app.toggle-scratchpad",
            "Toggle scratchpad",
            AppCommand::ToggleScratchpad,
            cs('j'),
            true,
        ),
        spec(
            "app.promote-scratchpad-to-tab",
            "Promote scratchpad to tab",
            AppCommand::PromoteScratchpadToTab,
            None,
            true,
        ),
        spec(
            "app.close-scratchpad",
            "Close scratchpad",
            AppCommand::CloseScratchpad,
            None,
            true,
        ),
        spec(
            "app.split-horizontal",
            "Split left/right",
            AppCommand::Pane(PaneCommand::SplitHorizontal),
            cs('d'),
            true,
        ),
        spec(
            "app.split-vertical",
            "Split top/bottom",
            AppCommand::Pane(PaneCommand::SplitVertical),
            cs('e'),
            true,
        ),
        spec(
            "app.next-pane",
            "Focus next pane",
            AppCommand::Pane(PaneCommand::Next),
            cs('}'),
            true,
        ),
        spec(
            "app.previous-pane",
            "Focus previous pane",
            AppCommand::Pane(PaneCommand::Previous),
            cs('{'),
            true,
        ),
        spec(
            "app.maximize-pane",
            "Maximize/restore pane",
            AppCommand::Pane(PaneCommand::Maximize),
            cs('m'),
            true,
        ),
        spec(
            "app.close-pane",
            "Close focused pane",
            AppCommand::Pane(PaneCommand::Close),
            ctrl('w'),
            true,
        ),
        spec(
            "app.focus-pane-left",
            "Focus pane left",
            AppCommand::Pane(PaneCommand::FocusLeft),
            Some(alt(Key::ArrowLeft, false)),
            true,
        ),
        spec(
            "app.focus-pane-right",
            "Focus pane right",
            AppCommand::Pane(PaneCommand::FocusRight),
            Some(alt(Key::ArrowRight, false)),
            true,
        ),
        spec(
            "app.focus-pane-up",
            "Focus pane up",
            AppCommand::Pane(PaneCommand::FocusUp),
            Some(alt(Key::ArrowUp, false)),
            true,
        ),
        spec(
            "app.focus-pane-down",
            "Focus pane down",
            AppCommand::Pane(PaneCommand::FocusDown),
            Some(alt(Key::ArrowDown, false)),
            true,
        ),
        spec(
            "app.resize-pane-left",
            "Resize pane left",
            AppCommand::Pane(PaneCommand::ResizeLeft),
            Some(alt(Key::ArrowLeft, true)),
            true,
        ),
        spec(
            "app.resize-pane-right",
            "Resize pane right",
            AppCommand::Pane(PaneCommand::ResizeRight),
            Some(alt(Key::ArrowRight, true)),
            true,
        ),
        spec(
            "app.resize-pane-up",
            "Resize pane up",
            AppCommand::Pane(PaneCommand::ResizeUp),
            Some(alt(Key::ArrowUp, true)),
            true,
        ),
        spec(
            "app.resize-pane-down",
            "Resize pane down",
            AppCommand::Pane(PaneCommand::ResizeDown),
            Some(alt(Key::ArrowDown, true)),
            true,
        ),
        spec(
            "app.toggle-broadcast-input",
            "Toggle broadcast input",
            AppCommand::Pane(PaneCommand::ToggleBroadcastInput),
            None,
            true,
        ),
        spec(
            "app.select-tab-1",
            "Select tab 1",
            AppCommand::Tab(TabCommand::Numeric(TabIndex::from_valid_u8(1))),
            ctrl('1'),
            true,
        ),
        spec(
            "app.select-tab-2",
            "Select tab 2",
            AppCommand::Tab(TabCommand::Numeric(TabIndex::from_valid_u8(2))),
            ctrl('2'),
            true,
        ),
        spec(
            "app.select-tab-3",
            "Select tab 3",
            AppCommand::Tab(TabCommand::Numeric(TabIndex::from_valid_u8(3))),
            ctrl('3'),
            true,
        ),
        spec(
            "app.select-tab-4",
            "Select tab 4",
            AppCommand::Tab(TabCommand::Numeric(TabIndex::from_valid_u8(4))),
            ctrl('4'),
            true,
        ),
        spec(
            "app.select-tab-5",
            "Select tab 5",
            AppCommand::Tab(TabCommand::Numeric(TabIndex::from_valid_u8(5))),
            ctrl('5'),
            true,
        ),
        spec(
            "app.select-tab-6",
            "Select tab 6",
            AppCommand::Tab(TabCommand::Numeric(TabIndex::from_valid_u8(6))),
            ctrl('6'),
            true,
        ),
        spec(
            "app.select-tab-7",
            "Select tab 7",
            AppCommand::Tab(TabCommand::Numeric(TabIndex::from_valid_u8(7))),
            ctrl('7'),
            true,
        ),
        spec(
            "app.select-tab-8",
            "Select tab 8",
            AppCommand::Tab(TabCommand::Numeric(TabIndex::from_valid_u8(8))),
            ctrl('8'),
            true,
        ),
        spec(
            "app.select-tab-9",
            "Select tab 9",
            AppCommand::Tab(TabCommand::Numeric(TabIndex::from_valid_u8(9))),
            ctrl('9'),
            true,
        ),
        spec(
            "app.open-profile",
            "New session from profile…",
            AppCommand::OpenProfileChooser,
            None,
            true,
        ),
        spec(
            "app.tab-group-new",
            "New tab group…",
            AppCommand::Group(TabGroupCommand::OpenCreateEditor),
            None,
            true,
        ),
        spec(
            "app.tab-group-edit",
            "Edit active tab group…",
            AppCommand::Group(TabGroupCommand::OpenEditEditor(None)),
            None,
            true,
        ),
        spec(
            "app.tab-group-toggle-collapse",
            "Toggle active tab group collapse",
            AppCommand::Group(TabGroupCommand::ToggleCollapse(None)),
            None,
            true,
        ),
        spec(
            "app.tab-group-toggle-persistence",
            "Toggle active tab group persistence",
            AppCommand::Group(TabGroupCommand::TogglePersistent(None)),
            None,
            true,
        ),
        spec(
            "app.tab-group-delete",
            "Delete active tab group (ungroup tabs)",
            AppCommand::Group(TabGroupCommand::Delete(None)),
            None,
            true,
        ),
        spec(
            "app.save-current-session",
            "Save current session as preset…",
            AppCommand::SaveCurrentSession,
            None,
            true,
        ),
        spec(
            "app.export-diagnostics",
            "Export diagnostics",
            AppCommand::ExportDiagnostics,
            None,
            true,
        ),
        spec("terminal.copy", "Copy", AppCommand::Copy, cs('c'), true),
        spec(
            "terminal.copy-or-interrupt",
            "Copy or interrupt",
            AppCommand::CopyOrInterrupt,
            ctrl('c'),
            false,
        ),
        spec(
            "terminal.paste",
            "Paste",
            AppCommand::Paste,
            ctrl('v'),
            true,
        ),
        spec(
            "terminal.page-up",
            "Page up",
            AppCommand::PageUp,
            Some(chord(Key::PageUp, false, false)),
            true,
        ),
        spec(
            "terminal.page-down",
            "Page down",
            AppCommand::PageDown,
            Some(chord(Key::PageDown, false, false)),
            true,
        ),
        spec(
            "terminal.scroll-to-top",
            "Scroll to top",
            AppCommand::ScrollToTop,
            Some(chord(Key::Home, false, false)),
            true,
        ),
        spec(
            "terminal.scroll-to-bottom",
            "Scroll to bottom",
            AppCommand::ScrollToBottom,
            Some(chord(Key::End, false, false)),
            true,
        ),
        spec(
            "shell.previous-prompt",
            "Previous prompt",
            AppCommand::PreviousPrompt,
            Some(chord(Key::ArrowUp, true, true)),
            true,
        ),
        spec(
            "shell.next-prompt",
            "Next prompt",
            AppCommand::NextPrompt,
            Some(chord(Key::ArrowDown, true, true)),
            true,
        ),
        spec(
            "shell.copy-command-output",
            "Copy command output",
            AppCommand::CopyCommandOutput,
            cs('o'),
            true,
        ),
        spec(
            "terminal.zoom-in",
            "Zoom in",
            AppCommand::ZoomIn,
            ctrl('='),
            true,
        ),
        spec(
            "terminal.zoom-out",
            "Zoom out",
            AppCommand::ZoomOut,
            ctrl('-'),
            true,
        ),
        spec(
            "terminal.zoom-reset",
            "Reset zoom",
            AppCommand::ZoomReset,
            ctrl('0'),
            true,
        ),
        spec(
            "terminal.clear-scrollback",
            "Clear scrollback",
            AppCommand::ClearScrollback,
            None,
            true,
        ),
        spec(
            "terminal.reset",
            "Reset terminal",
            AppCommand::ResetTerminal,
            None,
            true,
        ),
        spec(
            "app.next-attention-pane",
            "Next attention pane",
            AppCommand::NextAttentionPane,
            cs('a'),
            true,
        ),
        spec(
            "app.resume-sessions",
            "Resume interrupted sessions…",
            AppCommand::ResumeSessions,
            None,
            true,
        ),
        spec(
            "terminal.search",
            "Search current session",
            AppCommand::SearchOpen,
            cs('f'),
            true,
        ),
        spec(
            "terminal.search-next",
            "Next search match",
            AppCommand::SearchNext,
            Some(chord(Key::F3, false, false)),
            true,
        ),
        spec(
            "terminal.search-previous",
            "Previous search match",
            AppCommand::SearchPrevious,
            Some(chord(Key::F3, false, true)),
            true,
        ),
        spec(
            "terminal.search-close",
            "Close search",
            AppCommand::SearchClose,
            None,
            true,
        ),
        spec(
            "terminal.search-toggle-case-sensitive",
            "Toggle match case in search",
            AppCommand::SearchToggleCaseSensitive,
            None,
            true,
        ),
        spec(
            "terminal.search-toggle-regex",
            "Toggle regular expression in search",
            AppCommand::SearchToggleRegex,
            None,
            true,
        ),
        spec(
            "terminal.search-cycle-scope",
            "Cycle search scope",
            AppCommand::SearchCycleScope,
            None,
            true,
        ),
        spec(
            "app.appearance-system",
            "Appearance: Use system",
            AppCommand::Appearance(AppearanceCommand::UseSystem),
            None,
            true,
        ),
        spec(
            "app.appearance-dark",
            "Appearance: Dark",
            AppCommand::Appearance(AppearanceCommand::Dark),
            None,
            true,
        ),
        spec(
            "app.appearance-light",
            "Appearance: Light",
            AppCommand::Appearance(AppearanceCommand::Light),
            None,
            true,
        ),
        spec(
            "app.appearance-high-contrast",
            "Appearance: High contrast",
            AppCommand::Appearance(AppearanceCommand::HighContrast),
            None,
            true,
        ),
        spec(
            "app.appearance-toggle-reduced-transparency",
            "Appearance: Toggle reduced transparency",
            AppCommand::Appearance(AppearanceCommand::ToggleReducedTransparency),
            None,
            true,
        ),
        spec(
            "app.appearance-toggle-reduced-motion",
            "Appearance: Toggle reduced motion",
            AppCommand::Appearance(AppearanceCommand::ToggleReducedMotion),
            None,
            true,
        ),
        spec(
            "app.appearance-reset",
            "Appearance: Reset to config",
            AppCommand::Appearance(AppearanceCommand::ResetToConfig),
            None,
            true,
        ),
    ]
}

fn default_bindings(registry: &[CommandDescriptor]) -> ResolvedKeybindings {
    ResolvedKeybindings {
        bindings: registry
            .iter()
            .flat_map(|entry| {
                entry
                    .default_chords
                    .iter()
                    .copied()
                    .map(|chord| (chord, entry.command))
            })
            .collect(),
    }
}

/// Resolves a live candidate without exposing startup fallback as acceptance.
pub fn validate_keybindings(raw: &RawKeybindings) -> Result<ResolvedKeybindings, Vec<String>> {
    let resolution = resolve_keybindings(raw);
    if resolution.used_defaults {
        Err(resolution.diagnostics)
    } else {
        Ok(resolution.keybindings)
    }
}
/// Resolves all overrides atomically. Any semantic error restores all defaults.
pub fn resolve_keybindings(raw: &RawKeybindings) -> KeybindingResolution {
    let registry = command_registry_slice();
    let defaults = default_bindings(registry);
    let mut diagnostics = Vec::new();
    if !raw.valid {
        diagnostics.push("keybindings: invalid value shape; using all defaults".to_owned());
        return KeybindingResolution {
            keybindings: defaults,
            diagnostics,
            used_defaults: true,
        };
    }

    let by_id: HashMap<_, _> = registry.iter().map(|entry| (entry.id, entry)).collect();
    for id in raw.entries.keys() {
        if !by_id.contains_key(id.as_str()) {
            diagnostics.push(format!("keybindings: unknown command `{id}`"));
        }
    }

    let mut bindings = Vec::new();
    let mut owners: HashMap<KeyChord, &str> = HashMap::new();
    for entry in registry {
        let configured = raw.entries.get(entry.id);
        let mut local = HashSet::new();
        if let Some(raw_bindings) = configured {
            for (index, raw_binding) in raw_bindings.iter().enumerate() {
                match parse_keybinding(raw_binding) {
                    Ok(chord) => {
                        if !local.insert(chord) {
                            diagnostics.push(format!(
                                "keybindings.{}.bindings[{index}] repeats a binding",
                                entry.id
                            ));
                            continue;
                        }
                        if let Some(owner) = owners.insert(chord, entry.id) {
                            diagnostics.push(format!(
                                "keybindings.{}.bindings[{index}] conflicts with `{owner}`",
                                entry.id
                            ));
                        }
                        bindings.push((chord, entry.command));
                    }
                    Err(reason) => diagnostics.push(format!(
                        "keybindings.{}.bindings[{index}] {reason}",
                        entry.id
                    )),
                }
            }
        } else {
            for chord in &entry.default_chords {
                if let Some(owner) = owners.insert(*chord, entry.id) {
                    diagnostics.push(format!(
                        "default keybinding conflict between `{owner}` and `{}`",
                        entry.id
                    ));
                }
                bindings.push((*chord, entry.command));
            }
        }
    }

    if diagnostics.is_empty() {
        KeybindingResolution {
            keybindings: ResolvedKeybindings { bindings },
            diagnostics,
            used_defaults: false,
        }
    } else {
        KeybindingResolution {
            keybindings: defaults,
            diagnostics,
            used_defaults: true,
        }
    }
}

/// Parses one documented structured single-stroke binding with an exact modifier set.
fn parse_keybinding(raw: &RawKeybinding) -> Result<KeyChord, &'static str> {
    let mut modifiers = Modifiers::default();
    for raw_modifier in &raw.modifiers {
        let modifier = raw_modifier.trim().to_ascii_lowercase();
        match modifier.as_str() {
            "ctrl" | "control" if !modifiers.ctrl => modifiers.ctrl = true,
            "shift" if !modifiers.shift => modifiers.shift = true,
            "alt" if !modifiers.alt => modifiers.alt = true,
            "meta" | "super" | "win" if !modifiers.meta => modifiers.meta = true,
            "ctrl" | "control" | "shift" | "alt" | "meta" | "super" | "win" => {
                return Err("contains a repeated modifier");
            }
            _ => return Err("contains an unsupported modifier"),
        }
    }

    let key = raw.key.trim().to_ascii_lowercase();
    if key.is_empty() {
        return Err("key must not be empty");
    }
    Ok(KeyChord::new(parse_key(&key)?, modifiers))
}

fn parse_key(token: &str) -> Result<Key, &'static str> {
    let named = match token {
        "tab" => Some(Key::Tab),
        "enter" => Some(Key::Enter),
        "space" => Some(Key::Space),
        "escape" | "esc" => Some(Key::Escape),
        "backspace" => Some(Key::Backspace),
        "insert" => Some(Key::Insert),
        "delete" => Some(Key::Delete),
        "home" => Some(Key::Home),
        "end" => Some(Key::End),
        "pageup" | "page-up" => Some(Key::PageUp),
        "pagedown" | "page-down" => Some(Key::PageDown),
        "up" => Some(Key::ArrowUp),
        "down" => Some(Key::ArrowDown),
        "left" => Some(Key::ArrowLeft),
        "right" => Some(Key::ArrowRight),
        "f1" => Some(Key::F1),
        "f2" => Some(Key::F2),
        "f3" => Some(Key::F3),
        "f4" => Some(Key::F4),
        "f5" => Some(Key::F5),
        "f6" => Some(Key::F6),
        "f7" => Some(Key::F7),
        "f8" => Some(Key::F8),
        "f9" => Some(Key::F9),
        "f10" => Some(Key::F10),
        "f11" => Some(Key::F11),
        "f12" => Some(Key::F12),
        _ => None,
    };
    if let Some(key) = named {
        return Ok(key);
    }
    let mut chars = token.chars();
    match (chars.next(), chars.next()) {
        (Some(character), None) if !character.is_control() => Ok(Key::Character(character)),
        _ => Err("contains an unsupported key"),
    }
}

/// Whether a command is discoverable; internal and hidden intents are never admitted.
pub fn palette_command_supported(command: AppCommand) -> bool {
    command_registry_slice()
        .iter()
        .any(|entry| entry.palette_visible && entry.command == command)
}

/// Current execution facts, separate from source-specific shortcut consumption.
#[derive(Clone, Copy, Debug, Default)]
pub struct CommandContext {
    pub alternate_screen: bool,
    pub search_open: bool,
    pub has_scratchpad: bool,
}

/// Shared availability facts used by palette presentation and authoritative Host revalidation.
/// Shortcut routing remains source-specific (including terminal pass-through).
pub fn command_availability(
    command: AppCommand,
    snapshots: &[crate::tab_manager::TabSnapshot],
    context: CommandContext,
) -> Result<(), &'static str> {
    let active = snapshots.iter().find(|tab| tab.active);
    match availability_policy(command) {
        AvailabilityPolicy::Always => Ok(()),
        AvailabilityPolicy::ActiveTerminal => active.map(|_| ()).ok_or("No active terminal"),
        AvailabilityPolicy::PrimaryScreen(alt_err) => {
            active.ok_or("No active terminal")?;
            if context.alternate_screen {
                Err(alt_err)
            } else {
                Ok(())
            }
        }
        AvailabilityPolicy::SearchOpen => {
            active.ok_or("No active terminal")?;
            context.search_open.then_some(()).ok_or("Search is closed")
        }
        AvailabilityPolicy::MultiPane => {
            let tab = active.ok_or("No active terminal")?;
            if tab.pane_count <= 1 {
                Err("Requires multiple panes")
            } else {
                Ok(())
            }
        }
        AvailabilityPolicy::MultiPaneUnmaximized => {
            let tab = active.ok_or("No active terminal")?;
            if tab.pane_count <= 1 {
                Err("Requires multiple panes")
            } else if tab.maximized {
                Err("Unavailable while a pane is maximized")
            } else {
                Ok(())
            }
        }
        AvailabilityPolicy::TabExists(id) => snapshots
            .iter()
            .any(|tab| tab.id == id)
            .then_some(())
            .ok_or("Tab no longer exists"),
        AvailabilityPolicy::TabNumeric(index) => {
            let tab = snapshots
                .get(index.to_zero_based())
                .ok_or("Tab does not exist")?;
            if tab.active {
                Err("Tab is already active")
            } else {
                Ok(())
            }
        }
        AvailabilityPolicy::TabMultiple => {
            if snapshots.len() < 2 {
                Err("No other tab")
            } else {
                active.map(|_| ()).ok_or("No active terminal")
            }
        }
        AvailabilityPolicy::ActiveTabGroup => active
            .and_then(|tab| tab.group_id)
            .map(|_| ())
            .ok_or("Active tab is not in a tab group"),
        AvailabilityPolicy::ScratchpadAlive => context
            .has_scratchpad
            .then_some(())
            .ok_or("No active scratchpad"),
        AvailabilityPolicy::Internal => Err("Command is not available in the palette"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn binding(modifiers: &[&str], key: &str) -> RawKeybinding {
        RawKeybinding {
            modifiers: modifiers
                .iter()
                .map(|modifier| (*modifier).to_owned())
                .collect(),
            key: key.to_owned(),
        }
    }

    fn raw(entries: Vec<(&str, Vec<RawKeybinding>)>) -> RawKeybindings {
        RawKeybindings {
            entries: entries
                .into_iter()
                .map(|(id, bindings)| (id.to_owned(), bindings))
                .collect::<BTreeMap<_, _>>(),
            valid: true,
        }
    }

    #[test]
    fn palette_opener_uses_atomic_override_multiple_unbind_and_conflict_policy() {
        let command = AppCommand::OpenCommandPalette;
        let default = chord(Key::Character('p'), true, true);
        let defaults = resolve_keybindings(&RawKeybindings::default()).keybindings;
        assert!(
            defaults
                .bindings()
                .any(|binding| binding == (default, command))
        );
        let replaced = validate_keybindings(&raw(vec![(
            "app.command-palette",
            vec![binding(&["ctrl"], "p"), binding(&["alt"], "p")],
        )]))
        .unwrap();
        assert_eq!(
            replaced
                .bindings()
                .filter(|(_, bound)| *bound == command)
                .count(),
            2
        );
        assert!(
            !replaced
                .bindings()
                .any(|binding| binding == (default, command))
        );
        let unbound = validate_keybindings(&raw(vec![("app.command-palette", vec![])])).unwrap();
        assert!(!unbound.bindings().any(|(_, bound)| bound == command));
        let conflict = raw(vec![("app.command-palette", vec![binding(&["ctrl"], "t")])]);
        assert!(validate_keybindings(&conflict).is_err());
        let fallback = resolve_keybindings(&conflict);
        assert!(fallback.used_defaults);
        assert_eq!(fallback.keybindings, defaults);
    }

    #[test]
    fn reload_command_is_configurable_and_live_semantics_never_return_fallback() {
        let defaults = validate_keybindings(&RawKeybindings::default()).unwrap();
        assert!(
            defaults
                .bindings()
                .any(|(key, command)| command == AppCommand::ReloadConfiguration
                    && key == chord(Key::Character('r'), true, true))
        );
        let unbound =
            validate_keybindings(&raw(vec![("app.reload-configuration", vec![])])).unwrap();
        assert!(
            !unbound
                .bindings()
                .any(|(_, command)| command == AppCommand::ReloadConfiguration)
        );
        for entry in [
            ("unknown.command", vec![]),
            ("app.reload-configuration", vec![binding(&["ctrl"], "t")]),
            (
                "app.reload-configuration",
                vec![binding(&["ctrl", "ctrl"], "r")],
            ),
            (
                "app.reload-configuration",
                vec![binding(&[], "unsupported")],
            ),
            (
                "app.reload-configuration",
                vec![binding(&[], "r"), binding(&[], "r")],
            ),
        ] {
            assert!(validate_keybindings(&raw(vec![entry])).is_err());
        }
    }
    #[test]
    fn registry_ids_and_defaults_are_unique_and_complete() {
        let registry = command_registry();
        assert_eq!(registry.len(), 74);
        let resume_entry = registry
            .iter()
            .find(|entry| entry.id == "app.resume-sessions")
            .expect("app.resume-sessions registered");
        assert!(resume_entry.palette_visible);
        assert!(resume_entry.default_chords.is_empty());
        assert_eq!(
            registry
                .iter()
                .map(|entry| entry.id)
                .collect::<HashSet<_>>()
                .len(),
            registry.len()
        );
        let defaults: Vec<_> = registry
            .iter()
            .flat_map(|entry| entry.default_chords.iter())
            .collect();
        assert_eq!(
            defaults.iter().copied().collect::<HashSet<_>>().len(),
            defaults.len()
        );
        assert!(
            registry
                .iter()
                .find(|entry| entry.id == "terminal.copy")
                .unwrap()
                .palette_visible
        );
        assert!(
            !registry
                .iter()
                .find(|entry| entry.id == "terminal.copy-or-interrupt")
                .unwrap()
                .palette_visible
        );
    }

    #[test]
    fn partial_replacement_multiple_bindings_and_empty_unbind_are_supported() {
        let resolved = resolve_keybindings(&raw(vec![
            ("app.new-tab", vec![binding(&["ctrl"], "n")]),
            (
                "terminal.paste",
                vec![binding(&["ctrl"], "v"), binding(&["shift"], "insert")],
            ),
            ("terminal.page-up", vec![]),
        ]));
        assert!(!resolved.used_defaults);
        let bindings: Vec<_> = resolved.keybindings.bindings().collect();
        assert!(bindings.contains(&(
            chord(Key::Character('n'), true, false),
            AppCommand::Tab(TabCommand::New)
        )));
        assert!(
            !bindings
                .iter()
                .any(|(_, command)| *command == AppCommand::PageUp)
        );
        assert_eq!(
            bindings
                .iter()
                .filter(|(_, command)| *command == AppCommand::Paste)
                .count(),
            2
        );
    }

    #[test]
    fn structured_fields_resolve_independently_to_an_exact_chord() {
        let chord = parse_keybinding(&binding(&["control", "SHIFT", "alt", "win"], "TAB")).unwrap();
        assert_eq!(
            chord,
            KeyChord::new(
                Key::Tab,
                Modifiers {
                    ctrl: true,
                    shift: true,
                    alt: true,
                    meta: true,
                }
            )
        );
    }

    #[test]
    fn semantic_errors_restore_the_complete_default_table() {
        let cases = [
            raw(vec![("unknown", vec![binding(&["ctrl"], "x")])]),
            raw(vec![("app.new-tab", vec![binding(&["hyper"], "n")])]),
            raw(vec![("app.new-tab", vec![binding(&["ctrl"], "f13")])]),
            raw(vec![("app.new-tab", vec![binding(&["ctrl"], "")])]),
            raw(vec![(
                "app.new-tab",
                vec![binding(&["ctrl", "control"], "n")],
            )]),
            raw(vec![(
                "app.new-tab",
                vec![binding(&["ctrl"], "n"), binding(&["ctrl"], "n")],
            )]),
            raw(vec![("app.new-tab", vec![binding(&["ctrl"], "w")])]),
            raw(vec![(
                "app.new-tab",
                vec![binding(&["ctrl"], "n"), binding(&["ctrl"], "N")],
            )]),
            raw(vec![("app.new-tab", vec![binding(&["ctrl"], "W")])]),
        ];

        for overrides in cases {
            let resolved = resolve_keybindings(&overrides);
            assert!(resolved.used_defaults);
            assert_eq!(resolved.keybindings, default_bindings(&command_registry()));
            assert!(!resolved.diagnostics.is_empty());
        }
    }

    #[test]
    fn diagnostics_identify_command_and_binding_index() {
        let resolved = resolve_keybindings(&raw(vec![(
            /* duplicate second record */
            "app.new-tab",
            vec![binding(&["ctrl"], "n"), binding(&["ctrl"], "n")],
        )]));
        assert!(
            resolved
                .diagnostics
                .iter()
                .any(|message| message.contains("keybindings.app.new-tab.bindings[1]"))
        );
    }

    #[test]
    fn pane_bindings_keep_close_tab_intent_and_atomic_conflicts_unbinding() {
        let defaults = validate_keybindings(&RawKeybindings::default()).unwrap();
        assert!(
            defaults
                .bindings()
                .any(|(key, cmd)| key == chord(Key::Character('w'), true, false)
                    && cmd == AppCommand::Pane(PaneCommand::Close))
        );
        assert!(
            defaults
                .bindings()
                .any(|(key, cmd)| key == chord(Key::Character('w'), true, true)
                    && cmd == AppCommand::Tab(TabCommand::CloseActive))
        );
        let conflict = raw(vec![(
            "app.close-active-tab",
            vec![binding(&["ctrl"], "w")],
        )]);
        assert!(validate_keybindings(&conflict).is_err());
        assert_eq!(resolve_keybindings(&conflict).keybindings, defaults);
        for id in [
            "app.split-horizontal",
            "app.split-vertical",
            "app.next-pane",
            "app.previous-pane",
            "app.maximize-pane",
            "app.close-pane",
        ] {
            let command = command_registry()
                .into_iter()
                .find(|entry| entry.id == id)
                .unwrap()
                .command;
            let unbound = validate_keybindings(&raw(vec![(id, vec![])])).unwrap();
            assert!(!unbound.bindings().any(|(_, cmd)| cmd == command));
            assert!(
                validate_keybindings(&raw(vec![(
                    id,
                    vec![binding(&["alt"], "x"), binding(&["alt"], "x")]
                )]))
                .is_err()
            );
            assert!(validate_keybindings(&raw(vec![(id, vec![binding(&["ctrl"], "t")])])).is_err());
            let overridden =
                validate_keybindings(&raw(vec![(id, vec![binding(&["alt"], "x")])])).unwrap();
            assert_eq!(
                overridden
                    .bindings()
                    .filter(|(_, cmd)| *cmd == command)
                    .count(),
                1
            );
        }
    }

    #[test]
    fn export_diagnostics_is_registered_in_palette_and_always_available() {
        let entry = command_registry()
            .into_iter()
            .find(|entry| entry.command == AppCommand::ExportDiagnostics)
            .expect("ExportDiagnostics must be registered");
        assert_eq!(entry.id, "app.export-diagnostics");
        assert_eq!(entry.label, "Export diagnostics");
        assert!(entry.palette_visible);
        assert!(palette_command_supported(AppCommand::ExportDiagnostics));

        assert_eq!(
            command_availability(
                AppCommand::ExportDiagnostics,
                &[],
                CommandContext {
                    alternate_screen: true,
                    search_open: false,
                    ..CommandContext::default()
                },
            ),
            Ok(())
        );
    }

    #[test]
    fn parse_key_recognizes_function_keys_f1_through_f12() {
        let expected = [
            ("f1", Key::F1),
            ("f2", Key::F2),
            ("f3", Key::F3),
            ("f4", Key::F4),
            ("f5", Key::F5),
            ("f6", Key::F6),
            ("f7", Key::F7),
            ("f8", Key::F8),
            ("f9", Key::F9),
            ("f10", Key::F10),
            ("f11", Key::F11),
            ("f12", Key::F12),
        ];
        for (token, key) in expected {
            assert_eq!(super::parse_key(token), Ok(key));
        }
        assert!(super::parse_key("f0").is_err());
        assert!(super::parse_key("f13").is_err());
        let validated = validate_keybindings(&raw(vec![(
            "app.reload-configuration",
            vec![binding(&["ctrl", "shift"], "f5")],
        )]))
        .unwrap();
        assert!(validated.bindings().any(|(key, cmd)| {
            key == chord(Key::F5, true, true) && cmd == AppCommand::ReloadConfiguration
        }));
    }

    #[test]
    fn shell_workflow_commands_are_registered_configurable_and_gated_by_alt_screen() {
        let defaults = validate_keybindings(&RawKeybindings::default()).unwrap();
        let expected = [
            (
                "shell.previous-prompt",
                "Previous prompt",
                AppCommand::PreviousPrompt,
                chord(Key::ArrowUp, true, true),
            ),
            (
                "shell.next-prompt",
                "Next prompt",
                AppCommand::NextPrompt,
                chord(Key::ArrowDown, true, true),
            ),
            (
                "shell.copy-command-output",
                "Copy command output",
                AppCommand::CopyCommandOutput,
                chord(Key::Character('o'), true, true),
            ),
        ];

        for (id, label, command, default_chord) in expected {
            let entry = command_registry()
                .into_iter()
                .find(|e| e.command == command)
                .expect("shell workflow command must be registered");
            assert_eq!(entry.id, id);
            assert_eq!(entry.label, label);
            assert!(entry.palette_visible);
            assert!(palette_command_supported(command));
            assert!(defaults.bindings().any(|b| b == (default_chord, command)));

            let overridden =
                validate_keybindings(&raw(vec![(id, vec![binding(&["alt"], "k")])])).unwrap();
            assert!(overridden.bindings().any(|b| b
                == (
                    KeyChord::new(
                        Key::Character('k'),
                        Modifiers {
                            alt: true,
                            ..Modifiers::default()
                        },
                    ),
                    command
                )));
            assert!(!overridden.bindings().any(|b| b == (default_chord, command)));

            assert!(
                command_availability(
                    command,
                    &[],
                    CommandContext {
                        alternate_screen: false,
                        search_open: false,
                        ..CommandContext::default()
                    },
                )
                .is_err()
            );
        }
    }

    #[test]
    fn appearance_commands_are_registered_palette_visible_and_always_available() {
        for (id, label, command) in [
            (
                "app.appearance-system",
                "Appearance: Use system",
                AppearanceCommand::UseSystem,
            ),
            (
                "app.appearance-dark",
                "Appearance: Dark",
                AppearanceCommand::Dark,
            ),
            (
                "app.appearance-light",
                "Appearance: Light",
                AppearanceCommand::Light,
            ),
            (
                "app.appearance-high-contrast",
                "Appearance: High contrast",
                AppearanceCommand::HighContrast,
            ),
            (
                "app.appearance-toggle-reduced-transparency",
                "Appearance: Toggle reduced transparency",
                AppearanceCommand::ToggleReducedTransparency,
            ),
            (
                "app.appearance-toggle-reduced-motion",
                "Appearance: Toggle reduced motion",
                AppearanceCommand::ToggleReducedMotion,
            ),
            (
                "app.appearance-reset",
                "Appearance: Reset to config",
                AppearanceCommand::ResetToConfig,
            ),
        ] {
            let cmd = AppCommand::Appearance(command);
            let entry = command_registry()
                .into_iter()
                .find(|e| e.command == cmd)
                .expect("appearance command must be registered");
            assert_eq!(entry.id, id);
            assert_eq!(entry.label, label);
            assert!(entry.palette_visible);
            assert!(palette_command_supported(cmd));
            assert_eq!(
                command_availability(
                    cmd,
                    &[],
                    CommandContext {
                        alternate_screen: true,
                        search_open: true,
                        ..CommandContext::default()
                    },
                ),
                Ok(())
            );
        }
    }

    #[test]
    fn daily_terminal_commands_are_registered_configurable_and_scoped() {
        let defaults = validate_keybindings(&RawKeybindings::default()).unwrap();

        for (id, label, command, expected_chord) in [
            (
                "terminal.zoom-in",
                "Zoom in",
                AppCommand::ZoomIn,
                Some(chord(Key::Character('='), true, false)),
            ),
            (
                "terminal.zoom-out",
                "Zoom out",
                AppCommand::ZoomOut,
                Some(chord(Key::Character('-'), true, false)),
            ),
            (
                "terminal.zoom-reset",
                "Reset zoom",
                AppCommand::ZoomReset,
                Some(chord(Key::Character('0'), true, false)),
            ),
            (
                "terminal.clear-scrollback",
                "Clear scrollback",
                AppCommand::ClearScrollback,
                None,
            ),
            (
                "terminal.reset",
                "Reset terminal",
                AppCommand::ResetTerminal,
                None,
            ),
        ] {
            let entry = command_registry()
                .into_iter()
                .find(|e| e.command == command)
                .expect("daily terminal command must be registered");
            assert_eq!(entry.id, id);
            assert_eq!(entry.label, label);
            assert!(entry.palette_visible);
            assert!(palette_command_supported(command));

            match expected_chord {
                Some(default_chord) => {
                    assert!(defaults.bindings().any(|b| b == (default_chord, command)));
                }
                None => {
                    assert!(!defaults.bindings().any(|(_, cmd)| cmd == command));
                }
            }

            let overridden =
                validate_keybindings(&raw(vec![(id, vec![binding(&["alt"], "k")])])).unwrap();
            assert!(overridden.bindings().any(|b| {
                b == (
                    KeyChord::new(
                        Key::Character('k'),
                        Modifiers {
                            alt: true,
                            ..Modifiers::default()
                        },
                    ),
                    command,
                )
            }));
        }

        // Zoom commands are always available even with no active terminal or in alt screen.
        for zoom in [
            AppCommand::ZoomIn,
            AppCommand::ZoomOut,
            AppCommand::ZoomReset,
        ] {
            assert!(!zoom.requires_primary_screen());
            assert_eq!(
                command_availability(
                    zoom,
                    &[],
                    CommandContext {
                        alternate_screen: true,
                        search_open: true,
                        ..CommandContext::default()
                    },
                ),
                Ok(())
            );
        }

        // ClearScrollback requires primary screen; ResetTerminal requires an active terminal
        // but works on both primary and alternate screens.
        assert!(AppCommand::ClearScrollback.requires_primary_screen());
        assert!(!AppCommand::ResetTerminal.requires_primary_screen());
        assert!(
            command_availability(
                AppCommand::ClearScrollback,
                &[],
                CommandContext {
                    alternate_screen: false,
                    search_open: false,
                    ..CommandContext::default()
                },
            )
            .is_err()
        );
        assert!(
            command_availability(
                AppCommand::ResetTerminal,
                &[],
                CommandContext {
                    alternate_screen: false,
                    search_open: false,
                    ..CommandContext::default()
                },
            )
            .is_err()
        );
    }

    #[test]
    fn pane_navigation_resize_and_broadcast_commands_are_registered_and_scoped() {
        let defaults = validate_keybindings(&RawKeybindings::default()).unwrap();
        let alt_only = Modifiers {
            alt: true,
            ..Modifiers::default()
        };
        let alt_shift = Modifiers {
            alt: true,
            shift: true,
            ..Modifiers::default()
        };
        for (id, label, cmd, expected_chord) in [
            (
                "app.focus-pane-left",
                "Focus pane left",
                PaneCommand::FocusLeft,
                Some(KeyChord::new(Key::ArrowLeft, alt_only)),
            ),
            (
                "app.focus-pane-right",
                "Focus pane right",
                PaneCommand::FocusRight,
                Some(KeyChord::new(Key::ArrowRight, alt_only)),
            ),
            (
                "app.focus-pane-up",
                "Focus pane up",
                PaneCommand::FocusUp,
                Some(KeyChord::new(Key::ArrowUp, alt_only)),
            ),
            (
                "app.focus-pane-down",
                "Focus pane down",
                PaneCommand::FocusDown,
                Some(KeyChord::new(Key::ArrowDown, alt_only)),
            ),
            (
                "app.resize-pane-left",
                "Resize pane left",
                PaneCommand::ResizeLeft,
                Some(KeyChord::new(Key::ArrowLeft, alt_shift)),
            ),
            (
                "app.resize-pane-right",
                "Resize pane right",
                PaneCommand::ResizeRight,
                Some(KeyChord::new(Key::ArrowRight, alt_shift)),
            ),
            (
                "app.resize-pane-up",
                "Resize pane up",
                PaneCommand::ResizeUp,
                Some(KeyChord::new(Key::ArrowUp, alt_shift)),
            ),
            (
                "app.resize-pane-down",
                "Resize pane down",
                PaneCommand::ResizeDown,
                Some(KeyChord::new(Key::ArrowDown, alt_shift)),
            ),
            (
                "app.toggle-broadcast-input",
                "Toggle broadcast input",
                PaneCommand::ToggleBroadcastInput,
                None,
            ),
        ] {
            let app_cmd = AppCommand::Pane(cmd);
            let entry = command_registry()
                .into_iter()
                .find(|e| e.command == app_cmd)
                .expect("pane command must be registered");
            assert_eq!(entry.id, id);
            assert_eq!(entry.label, label);
            assert!(entry.palette_visible);
            assert!(palette_command_supported(app_cmd));
            match expected_chord {
                Some(c) => assert!(defaults.bindings().any(|b| b == (c, app_cmd))),
                None => assert!(!defaults.bindings().any(|(_, c)| c == app_cmd)),
            }

            let overridden =
                validate_keybindings(&raw(vec![(id, vec![binding(&["ctrl", "alt"], "j")])]))
                    .unwrap();
            assert!(overridden.bindings().any(|b| {
                b == (
                    KeyChord::new(
                        Key::Character('j'),
                        Modifiers {
                            ctrl: true,
                            alt: true,
                            ..Modifiers::default()
                        },
                    ),
                    app_cmd,
                )
            }));
        }

        let make_snap = |pane_count, maximized| crate::tab_manager::TabSnapshot {
            id: crate::tab_manager::TabId(1),
            group_id: None,
            binding: crate::tab_manager::PaneBinding {
                workspace: crate::tab_manager::TabId(1),
                pane: crate::tab_manager::PaneId(1),
                session: crate::tab_manager::SessionId(1),
            },
            title: "pwsh".to_owned(),
            working_directory: None,
            shell_integration: None,
            command_status: None,
            progress: crate::tab_manager::ProgressState::Hidden,
            program_status: None,
            needs_attention: false,
            unread: false,
            draw_id: harbor_widget::scene::primitive::ExternalDrawId::new(1),
            active: true,
            pane_count,
            maximized,
            broadcast_input: false,
        };
        let ctx = CommandContext::default();
        for cmd in [
            PaneCommand::FocusLeft,
            PaneCommand::FocusRight,
            PaneCommand::FocusUp,
            PaneCommand::FocusDown,
            PaneCommand::ResizeLeft,
            PaneCommand::ResizeRight,
            PaneCommand::ResizeUp,
            PaneCommand::ResizeDown,
            PaneCommand::ToggleBroadcastInput,
        ] {
            let app_cmd = AppCommand::Pane(cmd);
            assert!(command_availability(app_cmd, &[], ctx).is_err());
            assert!(command_availability(app_cmd, &[make_snap(1, false)], ctx).is_err());
            if cmd == PaneCommand::ToggleBroadcastInput {
                assert!(command_availability(app_cmd, &[make_snap(2, true)], ctx).is_err());
            } else {
                assert_eq!(
                    command_availability(app_cmd, &[make_snap(2, true)], ctx),
                    Ok(())
                );
            }
            assert_eq!(
                command_availability(app_cmd, &[make_snap(2, false)], ctx),
                Ok(())
            );
        }
    }

    #[test]
    fn palette_visible_registry_commands_have_non_internal_availability_policy() {
        for entry in command_registry() {
            let policy = availability_policy(entry.command);
            if entry.palette_visible {
                assert_ne!(
                    policy,
                    AvailabilityPolicy::Internal,
                    "palette-visible command {:?} must declare an explicit availability policy",
                    entry.command
                );
            }
            assert_eq!(
                entry.command.requires_primary_screen(),
                matches!(policy, AvailabilityPolicy::PrimaryScreen(_)),
                "requires_primary_screen must agree with AvailabilityPolicy for {:?}",
                entry.command
            );
        }
    }

    #[test]
    fn next_attention_pane_is_registered_with_ctrl_shift_a_and_supports_override() {
        let entry = command_registry()
            .into_iter()
            .find(|e| e.id == "app.next-attention-pane")
            .expect("app.next-attention-pane must be registered");
        assert_eq!(entry.command, AppCommand::NextAttentionPane);
        assert!(entry.palette_visible);
        assert_eq!(
            entry.default_chords,
            vec![chord(Key::Character('a'), true, true)]
        );
        assert_eq!(
            availability_policy(entry.command),
            AvailabilityPolicy::ActiveTerminal
        );

        let mut raw = harbor_config::RawKeybindings::default();
        raw.entries.insert(
            "app.next-attention-pane".to_owned(),
            vec![harbor_config::RawKeybinding {
                modifiers: vec!["ctrl".to_owned(), "alt".to_owned()],
                key: "a".to_owned(),
            }],
        );
        let resolved = resolve_keybindings(&raw);
        let default_chord = chord(Key::Character('a'), true, true);
        let override_chord = KeyChord::new(
            Key::Character('a'),
            Modifiers {
                ctrl: true,
                alt: true,
                ..Modifiers::default()
            },
        );
        assert!(
            resolved
                .keybindings
                .bindings()
                .all(|(c, cmd)| !(c == default_chord && cmd == AppCommand::NextAttentionPane))
        );
        assert_eq!(
            resolved
                .keybindings
                .bindings()
                .find(|&(c, _)| c == override_chord)
                .map(|(_, cmd)| cmd),
            Some(AppCommand::NextAttentionPane)
        );
    }

    #[test]
    fn search_close_requires_search_open() {
        assert!(AppCommand::SearchClose.requires_search_open());
        assert!(AppCommand::SearchNext.requires_search_open());
        assert!(!AppCommand::SearchOpen.requires_search_open());
    }

    #[test]
    fn tab_rail_toggle_commands_are_registered_palette_visible_and_overridable() {
        let registry = command_registry();
        let compact = registry
            .iter()
            .find(|entry| entry.id == "app.toggle-tab-rail-compact")
            .expect("compact toggle command registered");
        assert_eq!(compact.command, AppCommand::ToggleTabRailCompact);
        assert!(compact.palette_visible);
        assert_eq!(
            compact.default_chords,
            vec![chord(Key::Character('\\'), true, true)]
        );

        let hidden = registry
            .iter()
            .find(|entry| entry.id == "app.toggle-tab-rail-hidden")
            .expect("hidden toggle command registered");
        assert_eq!(hidden.command, AppCommand::ToggleTabRailHidden);
        assert!(hidden.palette_visible);
        assert_eq!(
            hidden.default_chords,
            vec![chord(Key::Character('b'), true, true)]
        );

        let defaults = resolve_keybindings(&RawKeybindings::default());
        assert!(
            defaults.diagnostics.is_empty(),
            "{:?}",
            defaults.diagnostics
        );
        assert!(
            defaults
                .keybindings
                .bindings()
                .any(|(c, cmd)| c == chord(Key::Character('\\'), true, true)
                    && cmd == AppCommand::ToggleTabRailCompact)
        );
        assert!(
            defaults
                .keybindings
                .bindings()
                .any(|(c, cmd)| c == chord(Key::Character('b'), true, true)
                    && cmd == AppCommand::ToggleTabRailHidden)
        );

        let mut raw = RawKeybindings::default();
        raw.entries.insert(
            "app.toggle-tab-rail-hidden".to_owned(),
            vec![harbor_config::RawKeybinding {
                modifiers: vec!["ctrl".to_owned(), "alt".to_owned()],
                key: "b".to_owned(),
            }],
        );
        let resolved = resolve_keybindings(&raw);
        assert!(
            resolved.diagnostics.is_empty(),
            "{:?}",
            resolved.diagnostics
        );
        let override_chord = KeyChord::new(
            Key::Character('b'),
            Modifiers {
                ctrl: true,
                alt: true,
                ..Modifiers::default()
            },
        );
        assert_eq!(
            resolved
                .keybindings
                .bindings()
                .find(|&(c, _)| c == override_chord)
                .map(|(_, cmd)| cmd),
            Some(AppCommand::ToggleTabRailHidden)
        );
    }

    #[test]
    fn scratchpad_commands_are_registered_configurable_and_availability_gated() {
        let registry = command_registry();
        let toggle = registry
            .iter()
            .find(|e| e.id == "app.toggle-scratchpad")
            .expect("app.toggle-scratchpad registered");
        assert_eq!(toggle.command, AppCommand::ToggleScratchpad);
        assert!(toggle.palette_visible);
        assert_eq!(
            toggle.default_chords,
            vec![chord(Key::Character('j'), true, true)]
        );
        assert_eq!(
            availability_policy(toggle.command),
            AvailabilityPolicy::Always
        );

        for (id, cmd) in [
            (
                "app.promote-scratchpad-to-tab",
                AppCommand::PromoteScratchpadToTab,
            ),
            ("app.close-scratchpad", AppCommand::CloseScratchpad),
        ] {
            let entry = registry
                .iter()
                .find(|e| e.id == id)
                .expect("scratchpad lifecycle command registered");
            assert_eq!(entry.command, cmd);
            assert!(entry.palette_visible);
            assert!(entry.default_chords.is_empty());
            assert!(
                command_availability(cmd, &[], CommandContext::default()).is_err(),
                "{id} requires a live scratchpad"
            );
            assert_eq!(
                command_availability(
                    cmd,
                    &[],
                    CommandContext {
                        has_scratchpad: true,
                        ..CommandContext::default()
                    }
                ),
                Ok(())
            );
        }

        // Default Ctrl+Shift+J and TOML override support.
        let defaults = resolve_keybindings(&RawKeybindings::default());
        assert!(
            defaults
                .keybindings
                .bindings()
                .any(|(c, cmd)| c == chord(Key::Character('j'), true, true)
                    && cmd == AppCommand::ToggleScratchpad)
        );
        let mut raw_overrides = RawKeybindings::default();
        raw_overrides.entries.insert(
            "app.toggle-scratchpad".to_owned(),
            vec![binding(&["ctrl", "alt"], "j")],
        );
        let resolved = resolve_keybindings(&raw_overrides);
        assert!(
            resolved.diagnostics.is_empty(),
            "{:?}",
            resolved.diagnostics
        );
        assert!(resolved.keybindings.bindings().any(|(c, cmd)| c
            == KeyChord::new(
                Key::Character('j'),
                Modifiers {
                    ctrl: true,
                    alt: true,
                    ..Modifiers::default()
                }
            )
            && cmd == AppCommand::ToggleScratchpad));
    }
}
