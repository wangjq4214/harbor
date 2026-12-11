//! An unpublished split has its own terminal and focus, never the active source's input.
use super::*;
use crate::tab_manager::PaneBinding;

#[derive(Clone)]
pub struct SplitAuthentication {
    pub target: PaneBinding,
    pub bridge: TerminalWidgetBridge,
    pub focus: FocusHandle,
    pub allocation: Arc<Mutex<Option<Rect>>>,
}
impl crate::popups::Popup for SplitAuthentication {
    fn as_active_ref(&self) -> Option<crate::popups::ActivePopupRef<'_>> {
        Some(crate::popups::ActivePopupRef::SplitAuthentication(self))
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
    pub fn show_split_authentication(
        &self,
        target: PaneBinding,
        bridge: TerminalWidgetBridge,
    ) -> FocusHandle {
        let mut focus = None;
        self.update_state(|state| {
            focus = Some(state.popups.open(|_| SplitAuthentication {
                target,
                bridge,
                focus: FocusHandle::new(),
                allocation: Arc::default(),
            }));
            true
        });
        focus.expect("split authentication opened")
    }

    /// Host-turn-only admission for the one unpublished authentication terminal.
    /// At most one resize advances per call; drawing/observers never resize a PTY.
    pub fn advance_split_authentication(
        &self,
        target: PaneBinding,
        scale: f32,
        surface: (u32, u32),
        metrics: &harbor_terminal::TextMetrics,
    ) -> bool {
        let auth = self
            .store
            .state()
            .read()
            .popups
            .get::<SplitAuthentication>()
            .cloned();
        let Some(auth) = auth.filter(|auth| auth.target == target) else {
            return false;
        };
        let allocation = *auth.allocation.lock().expect("authentication allocation");
        match auth
            .bridge
            .advance_allocation_resize(allocation, scale, surface, metrics)
        {
            Ok(changed) => changed,
            Err(error) => {
                tracing::warn!(%error, "authentication allocation resize failed");
                false
            }
        }
    }
    pub fn close_split_authentication(&self, target: PaneBinding) {
        self.update_state(|state| {
            state
                .popups
                .get::<SplitAuthentication>()
                .is_some_and(|auth| auth.target == target)
                && state.popups.close_active_if::<SplitAuthentication>()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::popups::Popup;
    use crate::tab_manager::{PaneId, SessionId, TabId, TabManager, TerminalTabResources};
    use harbor_terminal::{Terminal, TextMetrics};
    use harbor_widget::layout::{Point, Size};
    use std::sync::atomic::AtomicBool;

    fn controller() -> (WorkspaceUiController, PaneBinding, TerminalWidgetBridge) {
        let mut tabs = TabManager::new();
        tabs.create_tab(|_, draw| {
            #[allow(clippy::arc_with_non_send_sync)]
            let terminal = Arc::new(Mutex::new(Terminal::new_headless(24, 80)));
            let bridge =
                TerminalWidgetBridge::new(draw, terminal.clone(), Arc::new(AtomicBool::new(false)));
            Ok(TerminalTabResources::new(terminal, bridge, "test"))
        })
        .unwrap();
        let active_bridge = tabs.active_bridge().unwrap();
        let ui = WorkspaceUiController::new(tabs.snapshots(), active_bridge, 1000.0);

        let target = PaneBinding {
            workspace: TabId(1),
            pane: PaneId(2),
            session: SessionId(3),
        };
        #[allow(clippy::arc_with_non_send_sync)]
        let auth_terminal = Arc::new(Mutex::new(Terminal::new_headless(24, 80)));
        let auth_bridge = TerminalWidgetBridge::new(
            harbor_widget::scene::primitive::ExternalDrawId::new(99),
            auth_terminal,
            Arc::new(AtomicBool::new(false)),
        );
        (ui, target, auth_bridge)
    }

    #[test]
    fn split_authentication_lifecycle_validates_target_and_advances_allocation_resize() {
        let (ui, target, bridge) = controller();
        let mismatched = PaneBinding {
            session: SessionId(999),
            ..target
        };
        let metrics = TextMetrics {
            cell_width: 10.0,
            line_height: 20.0,
            ascent: 16.0,
            underline_position: 17.0,
            underline_thickness: 1.0,
            strikethrough_position: 10.0,
            strikethrough_thickness: 1.0,
        };

        let _focus = ui.show_split_authentication(target, bridge);
        let auth = ui
            .store
            .state()
            .read()
            .popups
            .get::<SplitAuthentication>()
            .cloned()
            .expect("split authentication popup active");
        assert!(auth.blocks_shortcuts());

        // Set mounted allocation to 400x200 => (400-32)/10 = 36 cols, (200-32)/20 = 8 rows.
        *auth.allocation.lock().unwrap() =
            Some(Rect::from_min_size(Point::ZERO, Size::new(400.0, 200.0)));

        assert!(!ui.advance_split_authentication(mismatched, 1.0, (1000, 600), &metrics));
        assert!(ui.advance_split_authentication(target, 1.0, (1000, 600), &metrics));
        assert!(!ui.advance_split_authentication(target, 1.0, (1000, 600), &metrics));

        // Mismatched close must leave popup open; matching close dismisses it.
        ui.close_split_authentication(mismatched);
        assert!(
            ui.store
                .state()
                .read()
                .popups
                .get::<SplitAuthentication>()
                .is_some()
        );
        ui.close_split_authentication(target);
        assert!(
            ui.store
                .state()
                .read()
                .popups
                .get::<SplitAuthentication>()
                .is_none()
        );
    }
}
