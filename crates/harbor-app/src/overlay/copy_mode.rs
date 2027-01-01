//! Application-owned modal state for server-authoritative Vi / Copy mode.

pub use harbor_terminal::ext::CopyModeKey;
pub use harbor_terminal::snapshot::{
    CopyModePendingOperator, CopyModeProjection, CopyModeVisualKind,
};
use harbor_widget::prelude::{FocusHandle, Rect};

use crate::tab_model::SessionId;

/// Exclusive modal popup state mirroring projected server-owned Vi / Copy mode.
#[derive(Clone)]
pub struct CopyModeOverlayState {
    session_id: SessionId,
    pane_rect: Rect,
    projection: CopyModeProjection,
    server_confirmed: bool,
    focus: FocusHandle,
}

impl CopyModeOverlayState {
    pub(crate) fn new(
        session_id: SessionId,
        pane_rect: Rect,
        projection: CopyModeProjection,
    ) -> Self {
        Self {
            session_id,
            pane_rect,
            projection,
            server_confirmed: false,
            focus: FocusHandle::new(),
        }
    }

    pub fn is_server_confirmed(&self) -> bool {
        self.server_confirmed
    }

    pub fn session_id(&self) -> SessionId {
        self.session_id
    }

    pub fn pane_rect(&self) -> Rect {
        self.pane_rect
    }

    pub fn projection(&self) -> CopyModeProjection {
        self.projection
    }

    pub fn update_projection(&mut self, projection: CopyModeProjection, pane_rect: Option<Rect>) {
        self.projection = projection;
        self.server_confirmed = true;
        if let Some(rect) = pane_rect {
            self.pane_rect = rect;
        }
    }
}

impl crate::overlay::popups::Popup for CopyModeOverlayState {
    fn as_active_ref(&self) -> Option<crate::overlay::popups::ActivePopupRef<'_>> {
        Some(crate::overlay::popups::ActivePopupRef::CopyMode(self))
    }

    fn focus(&self) -> FocusHandle {
        self.focus
    }

    fn close(&self) {}

    fn blocks_shortcuts(&self) -> bool {
        true
    }

    fn admits_command(&self, request: crate::command::AppCommandRequest) -> bool {
        use crate::command::{AppCommand, CommandSource, CopyModeCommand};
        matches!(request.source, CommandSource::Popup { .. })
            && matches!(
                request.command,
                AppCommand::CopyMode(CopyModeCommand::Key(_))
                    | AppCommand::CopyMode(CopyModeCommand::Exit)
            )
    }
}

impl crate::workspace::WorkspaceUiController {
    pub fn open_copy_mode(
        &self,
        session_id: SessionId,
        pane_rect: Rect,
        projection: CopyModeProjection,
    ) -> (u64, FocusHandle) {
        self.open_popup(|_| CopyModeOverlayState::new(session_id, pane_rect, projection))
    }

    pub fn copy_mode_is_open(&self) -> bool {
        self.is_popup_open::<CopyModeOverlayState>()
    }

    pub fn copy_mode_session(&self) -> Option<SessionId> {
        self.read_popup(CopyModeOverlayState::session_id)
    }

    pub fn copy_mode_server_confirmed(&self) -> bool {
        self.read_popup(CopyModeOverlayState::is_server_confirmed)
            .unwrap_or(false)
    }

    pub fn copy_mode_generation(&self) -> Option<u64> {
        self.store
            .state()
            .read()
            .popups
            .generation_of::<CopyModeOverlayState>()
    }

    pub fn update_copy_mode(
        &self,
        session_id: SessionId,
        projection: CopyModeProjection,
        pane_rect: Option<Rect>,
    ) -> bool {
        let mut updated = false;
        self.update_state_if(
            |state| {
                state
                    .popups
                    .get::<CopyModeOverlayState>()
                    .is_some_and(|overlay| overlay.session_id() == session_id)
            },
            |state| {
                state.popups.update::<CopyModeOverlayState>(|overlay| {
                    overlay.update_projection(projection, pane_rect);
                    updated = true;
                });
                updated
            },
        );
        updated
    }

    pub fn close_copy_mode(&self, generation: u64) -> bool {
        self.close_popup::<CopyModeOverlayState>(generation)
    }

    pub fn close_active_copy_mode(&self) -> bool {
        self.close_active_popup::<CopyModeOverlayState>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{AppCommand, AppCommandRequest, CopyModeCommand};
    use crate::overlay::popups::{ActivePopupRef, PopupSlot};
    use harbor_widget::prelude::{Point, Size};

    fn sample_projection(visual: Option<CopyModeVisualKind>) -> CopyModeProjection {
        CopyModeProjection {
            visual,
            cursor_col: 2,
            cursor_row: 1,
            pending_count: None,
            pending_operator: None,
            cursor_line_1based: 5,
            total_lines: 20,
        }
    }

    fn sample_rect() -> Rect {
        Rect::from_min_size(Point::ZERO, Size::new(400.0, 200.0))
    }

    #[test]
    fn copy_mode_popup_exclusivity_command_admission_and_confirmation() {
        let mut slot = PopupSlot::default();
        let _focus = slot.open(|_| {
            CopyModeOverlayState::new(SessionId(7), sample_rect(), sample_projection(None))
        });
        let generation = slot.generation().unwrap();
        assert!(slot.is_open::<CopyModeOverlayState>());
        assert!(matches!(
            slot.active_ref(),
            Some(ActivePopupRef::CopyMode(_))
        ));

        let popup = slot.active().unwrap();
        assert!(popup.blocks_shortcuts());
        assert!(popup.admits_command(AppCommandRequest::popup(
            AppCommand::CopyMode(CopyModeCommand::Key(CopyModeKey::Down)),
            generation,
        )));
        assert!(popup.admits_command(AppCommandRequest::popup(
            AppCommand::CopyMode(CopyModeCommand::Exit),
            generation,
        )));
        assert!(
            !popup.admits_command(AppCommandRequest::shortcut(AppCommand::CopyMode(
                CopyModeCommand::Exit
            )))
        );
        assert!(!popup.admits_command(AppCommandRequest::popup(AppCommand::Paste, generation)));
        assert!(AppCommand::CopyModeOpen.requires_primary_screen());

        let state = slot.get::<CopyModeOverlayState>().unwrap();
        assert!(!state.is_server_confirmed());
        slot.update::<CopyModeOverlayState>(|overlay| {
            overlay.update_projection(sample_projection(Some(CopyModeVisualKind::Block)), None);
        });
        let state = slot.get::<CopyModeOverlayState>().unwrap();
        assert!(state.is_server_confirmed());
        assert_eq!(state.projection().visual, Some(CopyModeVisualKind::Block));
    }
}
