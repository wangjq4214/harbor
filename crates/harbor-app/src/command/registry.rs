//! Static command registry and co-located availability policy.

use std::collections::HashMap;
use std::sync::OnceLock;

use harbor_widget::ext::{Key, Modifiers};
use harbor_widget::prelude::KeyChord;

use super::{
    AppCommand, AppearanceCommand, CommandDescriptor, PaneCommand, PaneLayoutPreset,
    TabGroupCommand, UpdateCommand, chord,
};
use crate::tab_model::{TabId, TabIndex};
use crate::tab_rail::view::TabCommand;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum AvailabilityPolicy {
    Always,
    ActiveTerminal,
    ActivePaneExited,
    PrimaryScreen(&'static str),
    SearchOpen,
    MultiPane,
    MultiPaneUnmaximized,
    PaneCountRange { min: usize, max: usize },
    TabExists(TabId),
    TabNumeric(TabIndex),
    TabMultiple,
    ActiveTabGroup,
    ActiveTabGroupHasColorTag,
    ActiveUngroupedTab,
    ActiveTabHasCustomTitle,
    ActiveTabHasColorTag,
    ScratchpadAlive,
    UpdateAvailable,
    Internal,
}

struct RegistryEntry {
    descriptor: CommandDescriptor,
    availability: AvailabilityPolicy,
}

fn registry_entries() -> &'static [RegistryEntry] {
    static ENTRIES: OnceLock<Vec<RegistryEntry>> = OnceLock::new();
    ENTRIES.get_or_init(build_registry_entries)
}

/// Returns a cached slice of the fixed initial registry in stable presentation order.
pub(crate) fn command_registry_slice() -> &'static [CommandDescriptor] {
    static REGISTRY: OnceLock<Vec<CommandDescriptor>> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        registry_entries()
            .iter()
            .map(|entry| entry.descriptor.clone())
            .collect()
    })
}

/// Returns the fixed initial registry in stable presentation order.
pub fn command_registry() -> Vec<CommandDescriptor> {
    command_registry_slice().to_vec()
}

fn registry_index() -> &'static HashMap<AppCommand, usize> {
    static INDEX: OnceLock<HashMap<AppCommand, usize>> = OnceLock::new();
    INDEX.get_or_init(|| {
        registry_entries()
            .iter()
            .enumerate()
            .map(|(idx, entry)| (entry.descriptor.command, idx))
            .collect()
    })
}

fn registry_entry(command: AppCommand) -> Option<&'static RegistryEntry> {
    let idx = *registry_index().get(&command)?;
    registry_entries().get(idx)
}

/// Whether a command is discoverable; internal and hidden intents are never admitted.
pub fn palette_command_supported(command: AppCommand) -> bool {
    registry_entry(command).is_some_and(|entry| entry.descriptor.palette_visible)
}

pub(super) fn availability_policy(command: AppCommand) -> AvailabilityPolicy {
    if let Some(entry) = registry_entry(command) {
        return entry.availability;
    }

    // Fallback for parameterized non-registry commands and internal intents.
    // Non-parameterized variants live in `build_registry_entries()`.
    match command {
        AppCommand::Tab(
            TabCommand::NewInGroup(_)
            | TabCommand::OpenContextMenu { .. }
            | TabCommand::OpenRename(Some(_))
            | TabCommand::CommitRename
            | TabCommand::ClearName(Some(_))
            | TabCommand::SetColorTag {
                tab_id: Some(_), ..
            }
            | TabCommand::TogglePin(Some(_))
            | TabCommand::ClosePopup,
        ) => AvailabilityPolicy::Always,
        AppCommand::Tab(TabCommand::Activate(id) | TabCommand::Close(id)) => {
            AvailabilityPolicy::TabExists(id)
        }
        AppCommand::Pane(PaneCommand::ApplyLayoutPreset {
            preset,
            anchor: Some(_),
        }) => {
            let (min, max) = preset.pane_count_range();
            AvailabilityPolicy::PaneCountRange { min, max }
        }
        AppCommand::Pane(
            PaneCommand::MaximizePane(_)
            | PaneCommand::ClosePane(_)
            | PaneCommand::RestartPane(_)
            | PaneCommand::Focus(_)
            | PaneCommand::SwapPanes { .. }
            | PaneCommand::DockPane { .. }
            | PaneCommand::DetachToNewTab { .. }
            | PaneCommand::MergeIntoTab { .. },
        ) => AvailabilityPolicy::ActiveTerminal,
        AppCommand::Group(
            TabGroupCommand::OpenContextMenu { .. }
            | TabGroupCommand::MoveTab { .. }
            | TabGroupCommand::MoveGroup { .. }
            | TabGroupCommand::CreateFromTabs { .. }
            | TabGroupCommand::CommitEditor
            | TabGroupCommand::ClosePopup
            | TabGroupCommand::OpenEditEditor(Some(_))
            | TabGroupCommand::ToggleCollapse(Some(_))
            | TabGroupCommand::TogglePersistent(Some(_))
            | TabGroupCommand::SetColorTag {
                group_id: Some(_), ..
            }
            | TabGroupCommand::Delete(Some(_)),
        ) => AvailabilityPolicy::Always,
        _ => AvailabilityPolicy::Internal,
    }
}

fn build_registry_entries() -> Vec<RegistryEntry> {
    let spec = |id: &'static str,
                label: &'static str,
                command: AppCommand,
                default_chord: Option<KeyChord>,
                palette_visible: bool,
                availability: AvailabilityPolicy| {
        debug_assert!(
            !palette_visible || availability != AvailabilityPolicy::Internal,
            "palette-visible command {id} must declare a non-Internal availability policy"
        );
        RegistryEntry {
            descriptor: CommandDescriptor {
                id,
                label,
                command,
                default_chords: default_chord.into_iter().collect(),
                palette_visible,
            },
            availability,
        }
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
    let scroll_alt =
        AvailabilityPolicy::PrimaryScreen("Scrolling is unavailable in the alternate screen");
    let shell_alt = AvailabilityPolicy::PrimaryScreen(
        "Shell integration workflows are unavailable in the alternate screen",
    );
    let layout_preset_spec = |id, label, preset: PaneLayoutPreset| {
        let (min, max) = preset.pane_count_range();
        spec(
            id,
            label,
            AppCommand::Pane(PaneCommand::ApplyLayoutPreset {
                preset,
                anchor: None,
            }),
            None,
            true,
            AvailabilityPolicy::PaneCountRange { min, max },
        )
    };

    vec![
        spec(
            "app.command-palette",
            "Open command palette",
            AppCommand::OpenCommandPalette,
            cs('p'),
            false,
            AvailabilityPolicy::Always,
        ),
        spec(
            "app.reload-configuration",
            "Reload configuration",
            AppCommand::ReloadConfiguration,
            cs('r'),
            true,
            AvailabilityPolicy::Always,
        ),
        spec(
            "app.new-tab",
            "New tab",
            AppCommand::Tab(TabCommand::New),
            ctrl('t'),
            true,
            AvailabilityPolicy::Always,
        ),
        spec(
            "app.close-active-tab",
            "Close active tab",
            AppCommand::Tab(TabCommand::CloseActive),
            cs('w'),
            true,
            AvailabilityPolicy::ActiveTerminal,
        ),
        spec(
            "app.next-tab",
            "Next tab",
            AppCommand::Tab(TabCommand::Next),
            Some(chord(Key::Tab, true, false)),
            true,
            AvailabilityPolicy::TabMultiple,
        ),
        spec(
            "app.previous-tab",
            "Previous tab",
            AppCommand::Tab(TabCommand::Previous),
            Some(chord(Key::Tab, true, true)),
            true,
            AvailabilityPolicy::TabMultiple,
        ),
        spec(
            "tab.rename",
            "Rename tab",
            AppCommand::Tab(TabCommand::OpenRename(None)),
            None,
            true,
            AvailabilityPolicy::ActiveTerminal,
        ),
        spec(
            "tab.clear-name",
            "Clear tab custom name",
            AppCommand::Tab(TabCommand::ClearName(None)),
            None,
            true,
            AvailabilityPolicy::ActiveTabHasCustomTitle,
        ),
        spec(
            "tab.toggle-pin",
            "Toggle pin tab",
            AppCommand::Tab(TabCommand::TogglePin(None)),
            None,
            true,
            AvailabilityPolicy::ActiveTerminal,
        ),
        spec(
            "tab.clear-color",
            "Clear tab color tag",
            AppCommand::Tab(TabCommand::SetColorTag {
                tab_id: None,
                color_tag: None,
            }),
            None,
            true,
            AvailabilityPolicy::ActiveTabHasColorTag,
        ),
        spec(
            "tab.set-color.red",
            "Set tab color: Red",
            AppCommand::Tab(TabCommand::SetColorTag {
                tab_id: None,
                color_tag: Some(crate::tab_model::TabColorTag::Red),
            }),
            None,
            true,
            AvailabilityPolicy::ActiveUngroupedTab,
        ),
        spec(
            "tab.set-color.orange",
            "Set tab color: Orange",
            AppCommand::Tab(TabCommand::SetColorTag {
                tab_id: None,
                color_tag: Some(crate::tab_model::TabColorTag::Orange),
            }),
            None,
            true,
            AvailabilityPolicy::ActiveUngroupedTab,
        ),
        spec(
            "tab.set-color.yellow",
            "Set tab color: Yellow",
            AppCommand::Tab(TabCommand::SetColorTag {
                tab_id: None,
                color_tag: Some(crate::tab_model::TabColorTag::Yellow),
            }),
            None,
            true,
            AvailabilityPolicy::ActiveUngroupedTab,
        ),
        spec(
            "tab.set-color.green",
            "Set tab color: Green",
            AppCommand::Tab(TabCommand::SetColorTag {
                tab_id: None,
                color_tag: Some(crate::tab_model::TabColorTag::Green),
            }),
            None,
            true,
            AvailabilityPolicy::ActiveUngroupedTab,
        ),
        spec(
            "tab.set-color.cyan",
            "Set tab color: Cyan",
            AppCommand::Tab(TabCommand::SetColorTag {
                tab_id: None,
                color_tag: Some(crate::tab_model::TabColorTag::Cyan),
            }),
            None,
            true,
            AvailabilityPolicy::ActiveUngroupedTab,
        ),
        spec(
            "tab.set-color.blue",
            "Set tab color: Blue",
            AppCommand::Tab(TabCommand::SetColorTag {
                tab_id: None,
                color_tag: Some(crate::tab_model::TabColorTag::Blue),
            }),
            None,
            true,
            AvailabilityPolicy::ActiveUngroupedTab,
        ),
        spec(
            "tab.set-color.purple",
            "Set tab color: Purple",
            AppCommand::Tab(TabCommand::SetColorTag {
                tab_id: None,
                color_tag: Some(crate::tab_model::TabColorTag::Purple),
            }),
            None,
            true,
            AvailabilityPolicy::ActiveUngroupedTab,
        ),
        spec(
            "app.toggle-tab-rail-compact",
            "Toggle compact tab rail",
            AppCommand::ToggleTabRailCompact,
            cs('\\'),
            true,
            AvailabilityPolicy::Always,
        ),
        spec(
            "app.toggle-tab-rail-hidden",
            "Toggle hide tab rail",
            AppCommand::ToggleTabRailHidden,
            cs('b'),
            true,
            AvailabilityPolicy::Always,
        ),
        spec(
            "app.toggle-scratchpad",
            "Toggle scratchpad",
            AppCommand::ToggleScratchpad,
            cs('j'),
            true,
            AvailabilityPolicy::Always,
        ),
        spec(
            "app.promote-scratchpad-to-tab",
            "Promote scratchpad to tab",
            AppCommand::PromoteScratchpadToTab,
            None,
            true,
            AvailabilityPolicy::ScratchpadAlive,
        ),
        spec(
            "app.close-scratchpad",
            "Close scratchpad",
            AppCommand::CloseScratchpad,
            None,
            true,
            AvailabilityPolicy::ScratchpadAlive,
        ),
        spec(
            "app.split-horizontal",
            "Split left/right",
            AppCommand::Pane(PaneCommand::SplitHorizontal),
            cs('d'),
            true,
            AvailabilityPolicy::ActiveTerminal,
        ),
        spec(
            "app.split-vertical",
            "Split top/bottom",
            AppCommand::Pane(PaneCommand::SplitVertical),
            cs('e'),
            true,
            AvailabilityPolicy::ActiveTerminal,
        ),
        spec(
            "app.next-pane",
            "Focus next pane",
            AppCommand::Pane(PaneCommand::Next),
            cs('}'),
            true,
            AvailabilityPolicy::ActiveTerminal,
        ),
        spec(
            "app.previous-pane",
            "Focus previous pane",
            AppCommand::Pane(PaneCommand::Previous),
            cs('{'),
            true,
            AvailabilityPolicy::ActiveTerminal,
        ),
        spec(
            "app.maximize-pane",
            "Maximize/restore pane",
            AppCommand::Pane(PaneCommand::Maximize),
            cs('m'),
            true,
            AvailabilityPolicy::ActiveTerminal,
        ),
        spec(
            "app.close-pane",
            "Close focused pane",
            AppCommand::Pane(PaneCommand::Close),
            ctrl('w'),
            true,
            AvailabilityPolicy::ActiveTerminal,
        ),
        spec(
            "pane.restart",
            "Restart exited pane",
            AppCommand::Pane(PaneCommand::Restart),
            None,
            true,
            AvailabilityPolicy::ActivePaneExited,
        ),
        spec(
            "app.focus-pane-left",
            "Focus pane left",
            AppCommand::Pane(PaneCommand::FocusLeft),
            Some(alt(Key::ArrowLeft, false)),
            true,
            AvailabilityPolicy::MultiPane,
        ),
        spec(
            "app.focus-pane-right",
            "Focus pane right",
            AppCommand::Pane(PaneCommand::FocusRight),
            Some(alt(Key::ArrowRight, false)),
            true,
            AvailabilityPolicy::MultiPane,
        ),
        spec(
            "app.focus-pane-up",
            "Focus pane up",
            AppCommand::Pane(PaneCommand::FocusUp),
            Some(alt(Key::ArrowUp, false)),
            true,
            AvailabilityPolicy::MultiPane,
        ),
        spec(
            "app.focus-pane-down",
            "Focus pane down",
            AppCommand::Pane(PaneCommand::FocusDown),
            Some(alt(Key::ArrowDown, false)),
            true,
            AvailabilityPolicy::MultiPane,
        ),
        spec(
            "app.resize-pane-left",
            "Resize pane left",
            AppCommand::Pane(PaneCommand::ResizeLeft),
            Some(alt(Key::ArrowLeft, true)),
            true,
            AvailabilityPolicy::MultiPane,
        ),
        spec(
            "app.resize-pane-right",
            "Resize pane right",
            AppCommand::Pane(PaneCommand::ResizeRight),
            Some(alt(Key::ArrowRight, true)),
            true,
            AvailabilityPolicy::MultiPane,
        ),
        spec(
            "app.resize-pane-up",
            "Resize pane up",
            AppCommand::Pane(PaneCommand::ResizeUp),
            Some(alt(Key::ArrowUp, true)),
            true,
            AvailabilityPolicy::MultiPane,
        ),
        spec(
            "app.resize-pane-down",
            "Resize pane down",
            AppCommand::Pane(PaneCommand::ResizeDown),
            Some(alt(Key::ArrowDown, true)),
            true,
            AvailabilityPolicy::MultiPane,
        ),
        spec(
            "app.toggle-broadcast-input",
            "Toggle broadcast input",
            AppCommand::Pane(PaneCommand::ToggleBroadcastInput),
            None,
            true,
            AvailabilityPolicy::MultiPaneUnmaximized,
        ),
        layout_preset_spec(
            "app.equalize-panes",
            "Equalize pane splits",
            PaneLayoutPreset::Equalize,
        ),
        layout_preset_spec(
            "app.layout-panes-columns",
            "Layout panes: Columns",
            PaneLayoutPreset::Columns,
        ),
        layout_preset_spec(
            "app.layout-panes-rows",
            "Layout panes: Rows",
            PaneLayoutPreset::Rows,
        ),
        layout_preset_spec(
            "app.layout-panes-grid",
            "Layout panes: Grid",
            PaneLayoutPreset::Grid,
        ),
        layout_preset_spec(
            "app.layout-panes-main-stack",
            "Layout panes: Main and stack",
            PaneLayoutPreset::MainStack,
        ),
        spec(
            "app.select-tab-1",
            "Select tab 1",
            AppCommand::Tab(TabCommand::Numeric(TabIndex::from_valid_u8(1))),
            ctrl('1'),
            true,
            AvailabilityPolicy::TabNumeric(TabIndex::from_valid_u8(1)),
        ),
        spec(
            "app.select-tab-2",
            "Select tab 2",
            AppCommand::Tab(TabCommand::Numeric(TabIndex::from_valid_u8(2))),
            ctrl('2'),
            true,
            AvailabilityPolicy::TabNumeric(TabIndex::from_valid_u8(2)),
        ),
        spec(
            "app.select-tab-3",
            "Select tab 3",
            AppCommand::Tab(TabCommand::Numeric(TabIndex::from_valid_u8(3))),
            ctrl('3'),
            true,
            AvailabilityPolicy::TabNumeric(TabIndex::from_valid_u8(3)),
        ),
        spec(
            "app.select-tab-4",
            "Select tab 4",
            AppCommand::Tab(TabCommand::Numeric(TabIndex::from_valid_u8(4))),
            ctrl('4'),
            true,
            AvailabilityPolicy::TabNumeric(TabIndex::from_valid_u8(4)),
        ),
        spec(
            "app.select-tab-5",
            "Select tab 5",
            AppCommand::Tab(TabCommand::Numeric(TabIndex::from_valid_u8(5))),
            ctrl('5'),
            true,
            AvailabilityPolicy::TabNumeric(TabIndex::from_valid_u8(5)),
        ),
        spec(
            "app.select-tab-6",
            "Select tab 6",
            AppCommand::Tab(TabCommand::Numeric(TabIndex::from_valid_u8(6))),
            ctrl('6'),
            true,
            AvailabilityPolicy::TabNumeric(TabIndex::from_valid_u8(6)),
        ),
        spec(
            "app.select-tab-7",
            "Select tab 7",
            AppCommand::Tab(TabCommand::Numeric(TabIndex::from_valid_u8(7))),
            ctrl('7'),
            true,
            AvailabilityPolicy::TabNumeric(TabIndex::from_valid_u8(7)),
        ),
        spec(
            "app.select-tab-8",
            "Select tab 8",
            AppCommand::Tab(TabCommand::Numeric(TabIndex::from_valid_u8(8))),
            ctrl('8'),
            true,
            AvailabilityPolicy::TabNumeric(TabIndex::from_valid_u8(8)),
        ),
        spec(
            "app.select-tab-9",
            "Select tab 9",
            AppCommand::Tab(TabCommand::Numeric(TabIndex::from_valid_u8(9))),
            ctrl('9'),
            true,
            AvailabilityPolicy::TabNumeric(TabIndex::from_valid_u8(9)),
        ),
        spec(
            "app.open-profile",
            "New session from profile…",
            AppCommand::OpenProfileChooser,
            None,
            true,
            AvailabilityPolicy::Always,
        ),
        spec(
            "app.tab-group-new",
            "New tab group…",
            AppCommand::Group(TabGroupCommand::OpenCreateEditor),
            None,
            true,
            AvailabilityPolicy::Always,
        ),
        spec(
            "app.tab-group-edit",
            "Edit active tab group…",
            AppCommand::Group(TabGroupCommand::OpenEditEditor(None)),
            None,
            true,
            AvailabilityPolicy::ActiveTabGroup,
        ),
        spec(
            "app.tab-group-toggle-collapse",
            "Toggle active tab group collapse",
            AppCommand::Group(TabGroupCommand::ToggleCollapse(None)),
            None,
            true,
            AvailabilityPolicy::ActiveTabGroup,
        ),
        spec(
            "app.tab-group-toggle-persistence",
            "Toggle active tab group persistence",
            AppCommand::Group(TabGroupCommand::TogglePersistent(None)),
            None,
            true,
            AvailabilityPolicy::ActiveTabGroup,
        ),
        spec(
            "app.tab-group-clear-color",
            "Clear active tab group color",
            AppCommand::Group(TabGroupCommand::SetColorTag {
                group_id: None,
                color_tag: None,
            }),
            None,
            true,
            AvailabilityPolicy::ActiveTabGroupHasColorTag,
        ),
        spec(
            "app.tab-group-set-color.red",
            "Set active tab group color: Red",
            AppCommand::Group(TabGroupCommand::SetColorTag {
                group_id: None,
                color_tag: Some(crate::tab_model::TabColorTag::Red),
            }),
            None,
            true,
            AvailabilityPolicy::ActiveTabGroup,
        ),
        spec(
            "app.tab-group-set-color.orange",
            "Set active tab group color: Orange",
            AppCommand::Group(TabGroupCommand::SetColorTag {
                group_id: None,
                color_tag: Some(crate::tab_model::TabColorTag::Orange),
            }),
            None,
            true,
            AvailabilityPolicy::ActiveTabGroup,
        ),
        spec(
            "app.tab-group-set-color.yellow",
            "Set active tab group color: Yellow",
            AppCommand::Group(TabGroupCommand::SetColorTag {
                group_id: None,
                color_tag: Some(crate::tab_model::TabColorTag::Yellow),
            }),
            None,
            true,
            AvailabilityPolicy::ActiveTabGroup,
        ),
        spec(
            "app.tab-group-set-color.green",
            "Set active tab group color: Green",
            AppCommand::Group(TabGroupCommand::SetColorTag {
                group_id: None,
                color_tag: Some(crate::tab_model::TabColorTag::Green),
            }),
            None,
            true,
            AvailabilityPolicy::ActiveTabGroup,
        ),
        spec(
            "app.tab-group-set-color.cyan",
            "Set active tab group color: Cyan",
            AppCommand::Group(TabGroupCommand::SetColorTag {
                group_id: None,
                color_tag: Some(crate::tab_model::TabColorTag::Cyan),
            }),
            None,
            true,
            AvailabilityPolicy::ActiveTabGroup,
        ),
        spec(
            "app.tab-group-set-color.blue",
            "Set active tab group color: Blue",
            AppCommand::Group(TabGroupCommand::SetColorTag {
                group_id: None,
                color_tag: Some(crate::tab_model::TabColorTag::Blue),
            }),
            None,
            true,
            AvailabilityPolicy::ActiveTabGroup,
        ),
        spec(
            "app.tab-group-set-color.purple",
            "Set active tab group color: Purple",
            AppCommand::Group(TabGroupCommand::SetColorTag {
                group_id: None,
                color_tag: Some(crate::tab_model::TabColorTag::Purple),
            }),
            None,
            true,
            AvailabilityPolicy::ActiveTabGroup,
        ),
        spec(
            "app.tab-group-delete",
            "Delete active tab group (ungroup tabs)",
            AppCommand::Group(TabGroupCommand::Delete(None)),
            None,
            true,
            AvailabilityPolicy::ActiveTabGroup,
        ),
        spec(
            "app.save-current-session",
            "Save current session as preset…",
            AppCommand::SaveCurrentSession,
            None,
            true,
            AvailabilityPolicy::ActiveTerminal,
        ),
        spec(
            "app.export-diagnostics",
            "Export diagnostics",
            AppCommand::ExportDiagnostics,
            None,
            true,
            AvailabilityPolicy::Always,
        ),
        spec(
            "terminal.copy",
            "Copy",
            AppCommand::Copy,
            cs('c'),
            true,
            AvailabilityPolicy::ActiveTerminal,
        ),
        spec(
            "terminal.copy-or-interrupt",
            "Copy or interrupt",
            AppCommand::CopyOrInterrupt,
            ctrl('c'),
            false,
            AvailabilityPolicy::Internal,
        ),
        spec(
            "terminal.paste",
            "Paste",
            AppCommand::Paste,
            ctrl('v'),
            true,
            AvailabilityPolicy::ActiveTerminal,
        ),
        spec(
            "terminal.page-up",
            "Page up",
            AppCommand::PageUp,
            Some(chord(Key::PageUp, false, false)),
            true,
            scroll_alt,
        ),
        spec(
            "terminal.page-down",
            "Page down",
            AppCommand::PageDown,
            Some(chord(Key::PageDown, false, false)),
            true,
            scroll_alt,
        ),
        spec(
            "terminal.scroll-to-top",
            "Scroll to top",
            AppCommand::ScrollToTop,
            Some(chord(Key::Home, false, false)),
            true,
            scroll_alt,
        ),
        spec(
            "terminal.scroll-to-bottom",
            "Scroll to bottom",
            AppCommand::ScrollToBottom,
            Some(chord(Key::End, false, false)),
            true,
            scroll_alt,
        ),
        spec(
            "shell.previous-prompt",
            "Previous prompt",
            AppCommand::PreviousPrompt,
            Some(chord(Key::ArrowUp, true, true)),
            true,
            shell_alt,
        ),
        spec(
            "shell.next-prompt",
            "Next prompt",
            AppCommand::NextPrompt,
            Some(chord(Key::ArrowDown, true, true)),
            true,
            shell_alt,
        ),
        spec(
            "shell.previous-failed-command",
            "Previous failed command",
            AppCommand::PreviousFailedCommand,
            None,
            true,
            shell_alt,
        ),
        spec(
            "shell.next-failed-command",
            "Next failed command",
            AppCommand::NextFailedCommand,
            None,
            true,
            shell_alt,
        ),
        spec(
            "shell.copy-command-output",
            "Copy command output",
            AppCommand::CopyCommandOutput,
            cs('o'),
            true,
            shell_alt,
        ),
        spec(
            "shell.open-output-in-editor",
            "Open command output in editor",
            AppCommand::OpenOutputInEditor,
            None,
            true,
            AvailabilityPolicy::ActiveTerminal,
        ),
        spec(
            "terminal.zoom-in",
            "Zoom in",
            AppCommand::ZoomIn,
            ctrl('='),
            true,
            AvailabilityPolicy::Always,
        ),
        spec(
            "terminal.zoom-out",
            "Zoom out",
            AppCommand::ZoomOut,
            ctrl('-'),
            true,
            AvailabilityPolicy::Always,
        ),
        spec(
            "terminal.zoom-reset",
            "Reset zoom",
            AppCommand::ZoomReset,
            ctrl('0'),
            true,
            AvailabilityPolicy::Always,
        ),
        spec(
            "terminal.clear-scrollback",
            "Clear scrollback",
            AppCommand::ClearScrollback,
            None,
            true,
            AvailabilityPolicy::PrimaryScreen(
                "Clearing scrollback is unavailable in the alternate screen",
            ),
        ),
        spec(
            "terminal.reset",
            "Reset terminal",
            AppCommand::ResetTerminal,
            None,
            true,
            AvailabilityPolicy::ActiveTerminal,
        ),
        spec(
            "app.next-attention-pane",
            "Next attention pane",
            AppCommand::NextAttentionPane,
            cs('a'),
            true,
            AvailabilityPolicy::ActiveTerminal,
        ),
        spec(
            "app.resume-sessions",
            "Resume interrupted sessions…",
            AppCommand::ResumeSessions,
            None,
            true,
            AvailabilityPolicy::Always,
        ),
        spec(
            "terminal.search",
            "Search current session",
            AppCommand::SearchOpen,
            cs('f'),
            true,
            AvailabilityPolicy::ActiveTerminal,
        ),
        spec(
            "terminal.search-next",
            "Next search match",
            AppCommand::SearchNext,
            Some(chord(Key::F3, false, false)),
            true,
            AvailabilityPolicy::SearchOpen,
        ),
        spec(
            "terminal.search-previous",
            "Previous search match",
            AppCommand::SearchPrevious,
            Some(chord(Key::F3, false, true)),
            true,
            AvailabilityPolicy::SearchOpen,
        ),
        spec(
            "terminal.search-close",
            "Close search",
            AppCommand::SearchClose,
            None,
            true,
            AvailabilityPolicy::SearchOpen,
        ),
        spec(
            "terminal.search-toggle-case-sensitive",
            "Toggle match case in search",
            AppCommand::SearchToggleCaseSensitive,
            None,
            true,
            AvailabilityPolicy::SearchOpen,
        ),
        spec(
            "terminal.search-toggle-regex",
            "Toggle regular expression in search",
            AppCommand::SearchToggleRegex,
            None,
            true,
            AvailabilityPolicy::SearchOpen,
        ),
        spec(
            "terminal.search-cycle-scope",
            "Cycle search scope",
            AppCommand::SearchCycleScope,
            None,
            true,
            AvailabilityPolicy::SearchOpen,
        ),
        spec(
            "terminal.quick-select",
            "Quick Select hints",
            AppCommand::QuickSelectOpen,
            Some(chord(Key::Space, true, true)),
            true,
            AvailabilityPolicy::ActiveTerminal,
        ),
        spec(
            "terminal.vi-copy-mode",
            "Enter Vi / Copy mode",
            AppCommand::CopyModeOpen,
            cs('x'),
            true,
            AvailabilityPolicy::PrimaryScreen(
                "Vi / Copy mode is unavailable in the alternate screen",
            ),
        ),
        spec(
            "app.appearance-system",
            "Appearance: Use system",
            AppCommand::Appearance(AppearanceCommand::UseSystem),
            None,
            true,
            AvailabilityPolicy::Always,
        ),
        spec(
            "app.appearance-dark",
            "Appearance: Dark",
            AppCommand::Appearance(AppearanceCommand::Dark),
            None,
            true,
            AvailabilityPolicy::Always,
        ),
        spec(
            "app.appearance-light",
            "Appearance: Light",
            AppCommand::Appearance(AppearanceCommand::Light),
            None,
            true,
            AvailabilityPolicy::Always,
        ),
        spec(
            "app.appearance-high-contrast",
            "Appearance: High contrast",
            AppCommand::Appearance(AppearanceCommand::HighContrast),
            None,
            true,
            AvailabilityPolicy::Always,
        ),
        spec(
            "app.appearance-toggle-reduced-transparency",
            "Appearance: Toggle reduced transparency",
            AppCommand::Appearance(AppearanceCommand::ToggleReducedTransparency),
            None,
            true,
            AvailabilityPolicy::Always,
        ),
        spec(
            "app.appearance-toggle-reduced-motion",
            "Appearance: Toggle reduced motion",
            AppCommand::Appearance(AppearanceCommand::ToggleReducedMotion),
            None,
            true,
            AvailabilityPolicy::Always,
        ),
        spec(
            "app.appearance-reset",
            "Appearance: Reset to config",
            AppCommand::Appearance(AppearanceCommand::ResetToConfig),
            None,
            true,
            AvailabilityPolicy::Always,
        ),
        spec(
            "app.check-for-updates",
            "Update: Check for updates",
            AppCommand::Update(UpdateCommand::CheckForUpdates),
            None,
            true,
            AvailabilityPolicy::Always,
        ),
        spec(
            "app.install-update",
            "Update: Install available update",
            AppCommand::Update(UpdateCommand::InstallAvailableUpdate),
            None,
            true,
            AvailabilityPolicy::UpdateAvailable,
        ),
        spec(
            "app.switch-update-channel-stable",
            "Update: Switch channel to Stable",
            AppCommand::Update(UpdateCommand::SwitchToStable),
            None,
            true,
            AvailabilityPolicy::Always,
        ),
        spec(
            "app.switch-update-channel-nightly",
            "Update: Switch channel to Nightly",
            AppCommand::Update(UpdateCommand::SwitchToNightly),
            None,
            true,
            AvailabilityPolicy::Always,
        ),
    ]
}
