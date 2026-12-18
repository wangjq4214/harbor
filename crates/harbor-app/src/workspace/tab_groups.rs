//! Application-owned vertical tab group context menu and create/edit overlay states.

use super::*;
use crate::popups::{ActivePopupRef, Popup};
use crate::tab_manager::{TabGroupId, TabGroupSnapshot};

/// In-window context menu opened by right-clicking a vertical tab group header.
#[derive(Clone)]
pub struct GroupContextMenuState {
    pub group_id: TabGroupId,
    pub anchor: (f32, f32),
    pub focus: FocusHandle,
}

impl Popup for GroupContextMenuState {
    fn as_active_ref(&self) -> Option<ActivePopupRef<'_>> {
        Some(ActivePopupRef::GroupContextMenu(self))
    }

    fn focus(&self) -> FocusHandle {
        self.focus
    }

    fn close(&self) {}

    fn blocks_shortcuts(&self) -> bool {
        true
    }
}

/// Whether the tab group editor overlay is creating a new group or editing an existing one.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum GroupEditorMode {
    Create,
    Edit(TabGroupId),
}

/// In-window modal overlay for creating or renaming/configuring a vertical tab group.
#[derive(Clone)]
pub struct GroupEditorState {
    pub mode: GroupEditorMode,
    pub name_input: TextEditingController,
    pub directory_input: TextEditingController,
    pub persistent: bool,
    pub name_focus: FocusHandle,
    pub directory_focus: FocusHandle,
}

impl Popup for GroupEditorState {
    fn as_active_ref(&self) -> Option<ActivePopupRef<'_>> {
        Some(ActivePopupRef::GroupEditor(self))
    }

    fn focus(&self) -> FocusHandle {
        self.name_focus
    }

    fn close(&self) {}

    fn blocks_shortcuts(&self) -> bool {
        true
    }
}

/// Validated submission extracted when confirming the group editor overlay.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GroupEditorSubmission {
    Create {
        name: String,
        default_directory: Option<String>,
        persistent: bool,
    },
    Update {
        group_id: TabGroupId,
        name: String,
        default_directory: Option<String>,
    },
}

fn trim_optional(raw: String) -> Option<String> {
    let trimmed = raw.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_owned())
}

impl WorkspaceUiController {
    pub fn open_group_context_menu(&self, group_id: TabGroupId, anchor: (f32, f32)) -> FocusHandle {
        let mut focus = None;
        self.update_state(|state| {
            focus = Some(state.popups.open(|_| GroupContextMenuState {
                group_id,
                anchor,
                focus: FocusHandle::new(),
            }));
            true
        });
        focus.expect("group context menu opened")
    }

    pub fn open_create_group_editor(&self) -> FocusHandle {
        let mut focus = None;
        self.update_state(|state| {
            focus = Some(state.popups.open(|_| GroupEditorState {
                mode: GroupEditorMode::Create,
                name_input: TextEditingController::new(""),
                directory_input: TextEditingController::new(""),
                persistent: false,
                name_focus: FocusHandle::new(),
                directory_focus: FocusHandle::new(),
            }));
            true
        });
        focus.expect("group create editor opened")
    }

    pub fn open_edit_group_editor(&self, group_id: TabGroupId) -> Option<FocusHandle> {
        let group = self.group_snapshot(group_id)?;
        let mut focus = None;
        self.update_state(|state| {
            focus = Some(state.popups.open(|_| GroupEditorState {
                mode: GroupEditorMode::Edit(group_id),
                name_input: TextEditingController::new(&group.name),
                directory_input: TextEditingController::new(
                    group.default_directory.as_deref().unwrap_or(""),
                ),
                persistent: group.persistent,
                name_focus: FocusHandle::new(),
                directory_focus: FocusHandle::new(),
            }));
            true
        });
        focus
    }

    pub fn set_group_editor_persistent(&self, generation: u64, persistent: bool) {
        self.update_state(|state| {
            if !state.popups.is_current_of::<GroupEditorState>(generation) {
                return false;
            }
            state
                .popups
                .update::<GroupEditorState>(|editor| editor.persistent = persistent);
            true
        });
    }

    pub fn take_group_editor_submission(&self, generation: u64) -> Option<GroupEditorSubmission> {
        let mut submission = None;
        self.update_state(|state| {
            if !state.popups.is_current_of::<GroupEditorState>(generation) {
                return false;
            }
            let Some(editor) = state.popups.get::<GroupEditorState>().cloned() else {
                return false;
            };
            let name = editor.name_input.text().trim().to_owned();
            let default_directory = trim_optional(editor.directory_input.text());
            submission = Some(match editor.mode {
                GroupEditorMode::Create => GroupEditorSubmission::Create {
                    name,
                    default_directory,
                    persistent: editor.persistent,
                },
                GroupEditorMode::Edit(group_id) => GroupEditorSubmission::Update {
                    group_id,
                    name,
                    default_directory,
                },
            });
            state.popups.close(generation)
        });
        submission
    }

    pub fn close_group_popup(&self, generation: u64) -> bool {
        let mut closed = false;
        self.update_state(|state| {
            closed = state.popups.close_if::<GroupContextMenuState>(generation)
                || state.popups.close_if::<GroupEditorState>(generation);
            closed
        });
        closed
    }

    pub fn active_tab_group_id(&self) -> Option<TabGroupId> {
        let state = self.tabs.state().read();
        state
            .snapshots
            .iter()
            .find(|snapshot| snapshot.active)
            .and_then(|snapshot| snapshot.group_id)
    }

    pub fn group_snapshot(&self, group_id: TabGroupId) -> Option<TabGroupSnapshot> {
        self.tabs
            .state()
            .read()
            .groups
            .iter()
            .find(|group| group.id == group_id)
            .cloned()
    }

    pub fn group_popup_is_open(&self) -> bool {
        let state = self.store.state().read();
        state.popups.is_open::<GroupContextMenuState>()
            || state.popups.is_open::<GroupEditorState>()
    }
}
