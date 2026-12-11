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
