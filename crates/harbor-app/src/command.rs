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
    QuickSelectKey {
        ch: char,
        paste: bool,
    },
    QuickSelectBackspace,
    QuickSelectCancel,
    CopyModeOpen,
    CopyModeKey(harbor_terminal::ext::CopyModeKey),
    CopyModeExit,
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
mod tests {
    use super::keybindings::{default_bindings, parse_keybinding};
    use super::*;
    use harbor_config::{RawKeybinding, RawKeybindings};
    use std::collections::{BTreeMap, HashSet};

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
        assert_eq!(registry.len(), 88);
        let copy_mode_entry = registry
            .iter()
            .find(|entry| entry.id == "terminal.vi-copy-mode")
            .expect("terminal.vi-copy-mode registered");
        assert!(copy_mode_entry.palette_visible);
        assert_eq!(
            copy_mode_entry.default_chords,
            vec![chord(Key::Character('x'), true, true)]
        );
        let quick_select_entry = registry
            .iter()
            .find(|entry| entry.id == "terminal.quick-select")
            .expect("terminal.quick-select registered");
        assert!(quick_select_entry.palette_visible);
        assert_eq!(
            quick_select_entry.default_chords,
            vec![chord(Key::Space, true, true)]
        );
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
            assert_eq!(super::keybindings::parse_key(token), Ok(key));
        }
        assert!(super::keybindings::parse_key("f0").is_err());
        assert!(super::keybindings::parse_key("f13").is_err());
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
    fn open_output_in_editor_is_palette_visible_unbound_and_alt_screen_enabled() {
        let entry = command_registry()
            .into_iter()
            .find(|e| e.command == AppCommand::OpenOutputInEditor)
            .expect("shell.open-output-in-editor must be registered");
        assert_eq!(entry.id, "shell.open-output-in-editor");
        assert_eq!(entry.label, "Open command output in editor");
        assert!(entry.palette_visible);
        assert!(entry.default_chords.is_empty());
        assert!(palette_command_supported(AppCommand::OpenOutputInEditor));

        let overridden = validate_keybindings(&raw(vec![(
            "shell.open-output-in-editor",
            vec![binding(&["ctrl", "shift"], "g")],
        )]))
        .unwrap();
        assert!(overridden.bindings().any(|b| b
            == (
                chord(Key::Character('g'), true, true),
                AppCommand::OpenOutputInEditor
            )));

        let tabs = [crate::tab_model::TabSnapshot {
            id: TabId(1),
            group_id: None,
            binding: crate::tab_model::PaneBinding {
                workspace: TabId(1),
                pane: crate::tab_model::PaneId(1),
                session: SessionId(1),
            },
            title: "pwsh".to_owned(),
            working_directory: None,
            shell_integration: None,
            command_status: None,
            command_duration_ms: None,
            progress: crate::tab_model::ProgressState::Hidden,
            program_status: None,
            needs_attention: false,
            unread: false,
            draw_id: harbor_widget::ext::ExternalDrawId::new(1),
            active: true,
            pane_count: 1,
            maximized: false,
            broadcast_input: false,
        }];
        for alternate_screen in [false, true] {
            assert!(
                command_availability(
                    AppCommand::OpenOutputInEditor,
                    &tabs,
                    CommandContext {
                        alternate_screen,
                        ..CommandContext::default()
                    },
                )
                .is_ok()
            );
        }
        assert!(
            command_availability(
                AppCommand::OpenOutputInEditor,
                &[],
                CommandContext::default(),
            )
            .is_err()
        );
    }

    #[test]
    fn failed_command_navigation_commands_are_palette_visible_unbound_and_primary_only() {
        let tabs = [crate::tab_model::TabSnapshot {
            id: TabId(1),
            group_id: None,
            binding: crate::tab_model::PaneBinding {
                workspace: TabId(1),
                pane: crate::tab_model::PaneId(1),
                session: SessionId(1),
            },
            title: "pwsh".to_owned(),
            working_directory: None,
            shell_integration: None,
            command_status: None,
            command_duration_ms: None,
            progress: crate::tab_model::ProgressState::Hidden,
            program_status: None,
            needs_attention: false,
            unread: false,
            draw_id: harbor_widget::ext::ExternalDrawId::new(1),
            active: true,
            pane_count: 1,
            maximized: false,
            broadcast_input: false,
        }];

        for (id, label, command) in [
            (
                "shell.previous-failed-command",
                "Previous failed command",
                AppCommand::PreviousFailedCommand,
            ),
            (
                "shell.next-failed-command",
                "Next failed command",
                AppCommand::NextFailedCommand,
            ),
        ] {
            let entry = command_registry()
                .into_iter()
                .find(|e| e.command == command)
                .expect("failed command navigation must be registered");
            assert_eq!(entry.id, id);
            assert_eq!(entry.label, label);
            assert!(entry.palette_visible);
            assert!(entry.default_chords.is_empty());
            assert!(palette_command_supported(command));

            let overridden =
                validate_keybindings(&raw(vec![(id, vec![binding(&["ctrl", "alt"], "f")])]))
                    .unwrap();
            assert!(overridden.bindings().any(|b| b
                == (
                    KeyChord::new(
                        Key::Character('f'),
                        Modifiers {
                            ctrl: true,
                            alt: true,
                            ..Modifiers::default()
                        },
                    ),
                    command
                )));

            assert!(
                command_availability(
                    command,
                    &tabs,
                    CommandContext {
                        alternate_screen: false,
                        ..CommandContext::default()
                    },
                )
                .is_ok()
            );
            assert!(
                command_availability(
                    command,
                    &tabs,
                    CommandContext {
                        alternate_screen: true,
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

        let make_snap = |pane_count, maximized| crate::tab_model::TabSnapshot {
            id: crate::tab_model::TabId(1),
            group_id: None,
            binding: crate::tab_model::PaneBinding {
                workspace: crate::tab_model::TabId(1),
                pane: crate::tab_model::PaneId(1),
                session: crate::tab_model::SessionId(1),
            },
            title: "pwsh".to_owned(),
            working_directory: None,
            shell_integration: None,
            command_status: None,
            command_duration_ms: None,
            progress: crate::tab_model::ProgressState::Hidden,
            program_status: None,
            needs_attention: false,
            unread: false,
            draw_id: harbor_widget::ext::ExternalDrawId::new(1),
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
    fn quick_layout_preset_commands_are_registered_unbound_and_pane_count_scoped() {
        let defaults = validate_keybindings(&RawKeybindings::default()).unwrap();
        let make_snap = |pane_count, maximized| crate::tab_model::TabSnapshot {
            id: crate::tab_model::TabId(1),
            group_id: None,
            binding: crate::tab_model::PaneBinding {
                workspace: crate::tab_model::TabId(1),
                pane: crate::tab_model::PaneId(1),
                session: crate::tab_model::SessionId(1),
            },
            title: "pwsh".to_owned(),
            working_directory: None,
            shell_integration: None,
            command_status: None,
            command_duration_ms: None,
            progress: crate::tab_model::ProgressState::Hidden,
            program_status: None,
            needs_attention: false,
            unread: false,
            draw_id: harbor_widget::ext::ExternalDrawId::new(1),
            active: true,
            pane_count,
            maximized,
            broadcast_input: false,
        };
        let ctx = CommandContext::default();
        for (id, label, preset, valid_counts) in [
            (
                "app.equalize-panes",
                "Equalize pane splits",
                PaneLayoutPreset::Equalize,
                &[2usize, 3, 4, 6][..],
            ),
            (
                "app.layout-panes-columns",
                "Layout panes: Columns",
                PaneLayoutPreset::Columns,
                &[2usize, 3, 4, 6][..],
            ),
            (
                "app.layout-panes-rows",
                "Layout panes: Rows",
                PaneLayoutPreset::Rows,
                &[2usize, 3, 4, 6][..],
            ),
            (
                "app.layout-panes-grid",
                "Layout panes: Grid",
                PaneLayoutPreset::Grid,
                &[4usize, 6][..],
            ),
            (
                "app.layout-panes-main-stack",
                "Layout panes: Main and stack",
                PaneLayoutPreset::MainStack,
                &[3usize, 4, 6][..],
            ),
        ] {
            let app_cmd = AppCommand::Pane(PaneCommand::ApplyLayoutPreset {
                preset,
                anchor: None,
            });
            let entry = command_registry()
                .into_iter()
                .find(|e| e.command == app_cmd)
                .expect("layout preset command must be registered");
            assert_eq!(entry.id, id);
            assert_eq!(entry.label, label);
            assert!(entry.palette_visible);
            assert!(palette_command_supported(app_cmd));
            assert!(!defaults.bindings().any(|(_, c)| c == app_cmd));

            let overridden =
                validate_keybindings(&raw(vec![(id, vec![binding(&["ctrl", "alt"], "l")])]))
                    .unwrap();
            assert!(overridden.bindings().any(|(_, c)| c == app_cmd));

            assert!(command_availability(app_cmd, &[], ctx).is_err());
            for count in [1usize, 2, 3, 4, 6, 7] {
                for maximized in [false, true] {
                    let expected_ok = valid_counts.contains(&count);
                    assert_eq!(
                        command_availability(app_cmd, &[make_snap(count, maximized)], ctx).is_ok(),
                        expected_ok,
                        "{id} count={count} maximized={maximized}"
                    );
                }
            }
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

    #[test]
    fn update_commands_are_palette_visible_unbound_and_availability_gated() {
        let registry = command_registry();
        for (id, cmd) in [
            (
                "app.check-for-updates",
                AppCommand::Update(UpdateCommand::CheckForUpdates),
            ),
            (
                "app.install-update",
                AppCommand::Update(UpdateCommand::InstallAvailableUpdate),
            ),
            (
                "app.switch-update-channel-stable",
                AppCommand::Update(UpdateCommand::SwitchToStable),
            ),
            (
                "app.switch-update-channel-nightly",
                AppCommand::Update(UpdateCommand::SwitchToNightly),
            ),
        ] {
            let entry = registry
                .iter()
                .find(|e| e.id == id)
                .expect("update command registered");
            assert_eq!(entry.command, cmd);
            assert!(entry.palette_visible);
            assert!(entry.default_chords.is_empty());
        }

        let install = AppCommand::Update(UpdateCommand::InstallAvailableUpdate);
        assert!(command_availability(install, &[], CommandContext::default()).is_err());
        assert_eq!(
            command_availability(
                install,
                &[],
                CommandContext {
                    update_available: true,
                    ..CommandContext::default()
                }
            ),
            Ok(())
        );
    }
}
