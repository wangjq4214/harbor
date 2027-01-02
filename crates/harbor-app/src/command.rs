//! Typed user-invokable commands and startup keybinding resolution.

mod keybindings;
mod registry;

pub use keybindings::{
    KeybindingResolution, ResolvedKeybindings, resolve_keybindings, validate_keybindings,
};
pub(crate) use registry::command_registry_slice;
pub use registry::{command_registry, palette_command_supported};

use harbor_widget::ext::{Key, Modifiers};
use harbor_widget::prelude::{ActionOutcome, KeyChord};

use crate::{
    tab_model::{SessionId, TabGroupId, TabId},
    tab_rail::view::{TabCommand, TabFocusPolicy},
};
use registry::{AvailabilityPolicy, availability_policy};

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

/// Built-in channel-aware auto-update commands exposed in the Command Palette.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum UpdateCommand {
    CheckForUpdates,
    InstallAvailableUpdate,
    SwitchToStable,
    SwitchToNightly,
}

/// Internal Quick Save wizard commands dispatched within an active popup lifetime.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum QuickSaveCommand {
    Advance,
    Commit,
    Edit,
    Cancel,
}

/// Internal confirmation modal commands dispatched within an active popup lifetime.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ConfirmationCommand {
    Confirm,
    Cancel,
}

/// Internal session-resume overlay commands dispatched within an active popup lifetime.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum ResumeCommand {
    ResumeRecord(u64),
    ResumeAll,
    DiscardRecord(u64),
    DiscardAll,
    Close,
}

/// Internal Quick Select overlay commands dispatched within an active popup lifetime.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum QuickSelectCommand {
    Key { ch: char, paste: bool },
    Backspace,
    Cancel,
}

/// Internal Vi / Copy mode overlay commands dispatched within an active popup lifetime.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum CopyModeCommand {
    Key(harbor_terminal::ext::CopyModeKey),
    Exit,
}

/// An application operation that may be invoked by UI controls or keybindings.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum AppCommand {
    OpenCommandPalette,
    OpenProfileChooser,
    SaveCurrentSession,
    QuickSave(QuickSaveCommand),
    Confirmation(ConfirmationCommand),
    ResumeSessions,
    Resume(ResumeCommand),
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
    Update(UpdateCommand),
    Copy,
    CopyOrInterrupt,
    Paste,
    PageUp,
    PageDown,
    ScrollToTop,
    ScrollToBottom,
    PreviousPrompt,
    NextPrompt,
    PreviousFailedCommand,
    NextFailedCommand,
    CopyCommandOutput,
    OpenOutputInEditor,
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
    QuickSelectOpen,
    QuickSelect(QuickSelectCommand),
    CopyModeOpen,
    CopyMode(CopyModeCommand),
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

/// Quick pane layout presets supported for `2..=6` pane tabs.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PaneLayoutPreset {
    Equalize,
    Columns,
    Rows,
    Grid,
    MainStack,
}

impl PaneLayoutPreset {
    /// Inclusive `(min, max)` pane-count bounds supported by this preset.
    pub const fn pane_count_range(self) -> (usize, usize) {
        match self {
            Self::Equalize | Self::Columns | Self::Rows => (2, 6),
            Self::MainStack => (3, 6),
            Self::Grid => (4, 6),
        }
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
    MaximizePane(crate::tab_model::PaneBinding),
    Close,
    ClosePane(crate::tab_model::PaneBinding),
    Restart,
    RestartPane(crate::tab_model::PaneBinding),
    Focus(crate::tab_model::PaneBinding),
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
        source: crate::tab_model::PaneId,
        target: crate::tab_model::PaneId,
    },
    DockPane {
        source: crate::tab_model::PaneId,
        target: crate::tab_model::PaneId,
        side: crate::pane::drag::PaneDockSide,
    },
    DetachToNewTab {
        pane: crate::tab_model::PaneId,
        group_id: Option<crate::tab_model::TabGroupId>,
        index: Option<usize>,
    },
    MergeIntoTab {
        pane: crate::tab_model::PaneId,
        target_tab: crate::tab_model::TabId,
    },
    ApplyLayoutPreset {
        preset: PaneLayoutPreset,
        anchor: Option<crate::tab_model::PaneId>,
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
    SetColorTag {
        group_id: Option<TabGroupId>,
        color_tag: Option<crate::tab_model::TabColorTag>,
    },
    Delete(Option<TabGroupId>),
    MoveTab {
        tab_id: TabId,
        group_id: Option<TabGroupId>,
        index: Option<usize>,
    },
    MoveGroup {
        group_id: TabGroupId,
        index: usize,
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

/// Current execution facts, separate from source-specific shortcut consumption.
#[derive(Clone, Copy, Debug, Default)]
pub struct CommandContext {
    pub alternate_screen: bool,
    pub search_open: bool,
    pub has_scratchpad: bool,
    pub update_available: bool,
    pub active_tab_group_has_color_tag: bool,
}

/// Shared availability facts used by palette presentation and authoritative Host revalidation.
/// Shortcut routing remains source-specific (including terminal pass-through).
pub fn command_availability(
    command: AppCommand,
    snapshots: &[crate::tab_model::TabSnapshot],
    context: CommandContext,
) -> Result<(), &'static str> {
    let active = snapshots.iter().find(|tab| tab.active);
    match availability_policy(command) {
        AvailabilityPolicy::Always => Ok(()),
        AvailabilityPolicy::ActiveTerminal => active.map(|_| ()).ok_or("No active terminal"),
        AvailabilityPolicy::ActivePaneExited => {
            let tab = active.ok_or("No active terminal")?;
            if tab.focused_pane_exited {
                Ok(())
            } else {
                Err("Focused pane is still running")
            }
        }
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
        AvailabilityPolicy::PaneCountRange { min, max } => {
            let tab = active.ok_or("No active terminal")?;
            if tab.pane_count < min {
                Err("Not enough panes for this layout")
            } else if tab.pane_count > max {
                Err("Quick layouts support up to 6 panes")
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
        AvailabilityPolicy::ActiveTabGroupHasColorTag => active
            .and_then(|tab| tab.group_id)
            .filter(|_| context.active_tab_group_has_color_tag)
            .map(|_| ())
            .ok_or("Active tab group has no color tag"),
        AvailabilityPolicy::ActiveUngroupedTab => active
            .filter(|tab| tab.group_id.is_none())
            .map(|_| ())
            .ok_or("Grouped tabs inherit their group color"),
        AvailabilityPolicy::ActiveTabHasCustomTitle => active
            .filter(|tab| tab.custom_title.is_some())
            .map(|_| ())
            .ok_or("Active tab has no custom name"),
        AvailabilityPolicy::ActiveTabHasColorTag => active
            .filter(|tab| tab.group_id.is_none() && tab.color_tag.is_some())
            .map(|_| ())
            .ok_or("Active tab has no color tag"),
        AvailabilityPolicy::ScratchpadAlive => context
            .has_scratchpad
            .then_some(())
            .ok_or("No active scratchpad"),
        AvailabilityPolicy::UpdateAvailable => context
            .update_available
            .then_some(())
            .ok_or("No update is currently available"),
        AvailabilityPolicy::Internal => Err("Command is not available in the palette"),
    }
}

/// Evaluates whether a matched workspace shortcut should be consumed by Harbor
/// or passed through to the focused terminal/application state.
pub fn command_shortcut_outcome(
    command: AppCommand,
    has_non_empty_selection: bool,
    is_alt_screen: bool,
    search_open: bool,
) -> ActionOutcome {
    match command {
        AppCommand::CopyOrInterrupt if !has_non_empty_selection => ActionOutcome::PassThrough,
        cmd if cmd.requires_search_open() && !search_open => ActionOutcome::PassThrough,
        cmd if cmd.requires_primary_screen() && is_alt_screen => ActionOutcome::PassThrough,
        _ => ActionOutcome::Consumed,
    }
}

#[cfg(test)]
mod tests;
