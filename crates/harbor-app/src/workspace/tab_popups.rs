//! Application-owned tab context menu and manual rename overlay states.

use super::*;
use crate::overlay::popups::{ActivePopupRef, Popup};
use crate::tab_model::TabId;

/// In-window context menu opened by right-clicking a tab row.
#[derive(Clone)]
pub struct TabContextMenuState {
    pub tab_id: TabId,
    pub anchor: (f32, f32),
    pub focus: FocusHandle,
}

impl Popup for TabContextMenuState {
    fn as_active_ref(&self) -> Option<ActivePopupRef<'_>> {
        Some(ActivePopupRef::TabContextMenu(self))
    }

    fn focus(&self) -> FocusHandle {
        self.focus
    }

    fn close(&self) {}

    fn blocks_shortcuts(&self) -> bool {
        true
    }

    fn dismisses_rail_hover(&self) -> bool {
        false
    }
}

/// In-window modal overlay for manually renaming a tab.
#[derive(Clone)]
pub struct TabRenameState {
    pub tab_id: TabId,
    pub title_input: TextEditingController,
    pub focus: FocusHandle,
}

impl Popup for TabRenameState {
    fn as_active_ref(&self) -> Option<ActivePopupRef<'_>> {
        Some(ActivePopupRef::TabRename(self))
    }

    fn focus(&self) -> FocusHandle {
        self.focus
    }

    fn close(&self) {}

    fn blocks_shortcuts(&self) -> bool {
        true
    }
}

impl WorkspaceUiController {
    pub fn open_tab_context_menu(&self, tab_id: TabId, anchor: (f32, f32)) -> FocusHandle {
        self.open_popup(|_| TabContextMenuState {
            tab_id,
            anchor,
            focus: FocusHandle::new(),
        })
        .1
    }

    pub fn open_tab_rename(&self, tab_id: TabId) -> Option<FocusHandle> {
        let tab = self.tab_snapshot(tab_id)?;
        let initial = tab.custom_title.as_deref().unwrap_or(&tab.title);
        Some(
            self.open_popup(|_| TabRenameState {
                tab_id,
                title_input: TextEditingController::new(initial),
                focus: FocusHandle::new(),
            })
            .1,
        )
    }

    pub fn take_tab_rename_submission(&self, generation: u64) -> Option<(TabId, Option<String>)> {
        let mut submission = None;
        self.update_state(|state| {
            if !state.popups.is_current_of::<TabRenameState>(generation) {
                return false;
            }
            let Some(editor) = state.popups.get::<TabRenameState>().cloned() else {
                return false;
            };
            let raw = editor.title_input.text();
            let trimmed = raw.trim();
            let title = (!trimmed.is_empty()).then(|| trimmed.to_owned());
            submission = Some((editor.tab_id, title));
            state.popups.close(generation)
        });
        submission
    }

    pub fn close_tab_popup(&self, generation: u64) -> bool {
        self.update_state_if(
            |state| {
                state
                    .popups
                    .is_current_of::<TabContextMenuState>(generation)
                    || state.popups.is_current_of::<TabRenameState>(generation)
            },
            |state| {
                state.popups.close_if::<TabContextMenuState>(generation)
                    || state.popups.close_if::<TabRenameState>(generation)
            },
        )
    }

    pub fn tab_snapshot(&self, tab_id: TabId) -> Option<TabSnapshot> {
        self.tabs
            .state()
            .read()
            .snapshots
            .iter()
            .find(|snapshot| snapshot.id == tab_id)
            .cloned()
    }

    pub fn active_tab_snapshot(&self) -> Option<TabSnapshot> {
        self.tabs
            .state()
            .read()
            .snapshots
            .iter()
            .find(|snapshot| snapshot.active)
            .cloned()
    }

    pub fn tab_popup_is_open(&self) -> bool {
        self.is_popup_open::<TabContextMenuState>() || self.is_popup_open::<TabRenameState>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab_model::{PaneBinding, PaneId, ProgressState, SessionId, TabColorTag};
    use harbor_widget::ext::ExternalDrawId;

    fn test_tab(id: u64, title: &str, custom_title: Option<&str>) -> TabSnapshot {
        TabSnapshot {
            id: TabId(id),
            group_id: None,
            binding: PaneBinding {
                workspace: TabId(id),
                pane: PaneId(id),
                session: SessionId(id),
            },
            title: title.to_owned(),
            custom_title: custom_title.map(str::to_owned),
            color_tag: Some(TabColorTag::Blue),
            pinned: false,
            working_directory: None,
            shell_integration: None,
            command_status: None,
            command_duration_ms: None,
            progress: ProgressState::Hidden,
            program_status: None,
            pending_command_status: None,
            pending_program_status: None,
            needs_attention: false,
            unread: false,
            draw_id: ExternalDrawId::new(id),
            active: true,
            pane_count: 1,
            maximized: false,
            broadcast_input: false,
            focused_pane_exited: false,
        }
    }

    #[test]
    fn tab_context_menu_and_rename_share_popup_slot_exclusivity() {
        let ui = WorkspaceUiController::new(vec![test_tab(1, "pwsh", Some("API"))], None, 1200.0);

        let _menu_focus = ui.open_tab_context_menu(TabId(1), (10.0, 20.0));
        assert!(ui.is_popup_open::<TabContextMenuState>());
        assert!(!ui.is_popup_open::<TabRenameState>());

        let _rename_focus = ui.open_tab_rename(TabId(1)).expect("live tab");
        assert!(!ui.is_popup_open::<TabContextMenuState>());
        assert!(ui.is_popup_open::<TabRenameState>());

        let generation = ui
            .store
            .state()
            .read()
            .popups
            .generation()
            .expect("popup gen");
        ui.store
            .state()
            .read()
            .popups
            .get::<TabRenameState>()
            .unwrap()
            .title_input
            .set_text("  Build  ");
        assert_eq!(
            ui.take_tab_rename_submission(generation),
            Some((TabId(1), Some("Build".to_owned())))
        );
        assert!(!ui.tab_popup_is_open());

        let _rename_focus = ui.open_tab_rename(TabId(1)).expect("live tab");
        let gen2 = ui
            .store
            .state()
            .read()
            .popups
            .generation()
            .expect("popup gen");
        ui.store
            .state()
            .read()
            .popups
            .get::<TabRenameState>()
            .unwrap()
            .title_input
            .set_text("   ");
        assert_eq!(ui.take_tab_rename_submission(gen2), Some((TabId(1), None)));
        assert!(!ui.tab_popup_is_open());
    }
}
