//! Application confirmation request and overlay state for paste and clipboard-write gates.

use harbor_terminal::ext::safe_preview_line;
use harbor_widget::{FocusHandle, ScrollController};
use std::sync::Arc;

/// Business kind of the active in-window confirmation request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmationKind {
    Paste,
    ClipboardWrite,
    Update,
}

/// Application-owned presentation data for an in-window confirmation overlay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfirmationRequest {
    pub kind: ConfirmationKind,
    pub title: String,
    pub preview_text: String,
    pub cancel_label: &'static str,
    pub confirm_label: &'static str,
}

impl ConfirmationRequest {
    pub fn paste(line_count: usize, preview_text: String) -> Self {
        Self {
            kind: ConfirmationKind::Paste,
            title: format!("Paste {line_count} lines?"),
            preview_text,
            cancel_label: "Cancel",
            confirm_label: "Paste",
        }
    }

    pub fn clipboard_write(title: String, preview_text: String) -> Self {
        Self {
            kind: ConfirmationKind::ClipboardWrite,
            title,
            preview_text,
            cancel_label: "Deny this request",
            confirm_label: "Allow this request",
        }
    }

    pub fn update(title: String, preview_text: String, confirm_label: &'static str) -> Self {
        Self {
            kind: ConfirmationKind::Update,
            title,
            preview_text,
            cancel_label: "Cancel",
            confirm_label,
        }
    }
}

#[derive(Clone)]
pub struct ConfirmationOverlayState {
    kind: ConfirmationKind,
    title: String,
    escaped_lines: Arc<Vec<String>>,
    cancel_label: &'static str,
    confirm_label: &'static str,
    scroll: ScrollController,
    cancel_focus: FocusHandle,
    confirm_focus: FocusHandle,
}

impl ConfirmationOverlayState {
    pub fn scroll_controller(&self) -> ScrollController {
        self.scroll.clone()
    }

    pub(crate) fn new(request: ConfirmationRequest) -> Self {
        let escaped_lines: Vec<String> = request
            .preview_text
            .lines()
            .map(safe_preview_line)
            .collect();
        Self {
            kind: request.kind,
            title: request.title,
            escaped_lines: Arc::new(escaped_lines),
            cancel_label: request.cancel_label,
            confirm_label: request.confirm_label,
            scroll: ScrollController::new(),
            cancel_focus: FocusHandle::new(),
            confirm_focus: FocusHandle::new(),
        }
    }

    pub fn kind(&self) -> ConfirmationKind {
        self.kind
    }

    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn escaped_lines(&self) -> &Arc<Vec<String>> {
        &self.escaped_lines
    }

    pub fn cancel_label(&self) -> &'static str {
        self.cancel_label
    }

    pub fn confirm_label(&self) -> &'static str {
        self.confirm_label
    }

    pub fn cancel_focus(&self) -> FocusHandle {
        self.cancel_focus
    }

    pub fn confirm_focus(&self) -> FocusHandle {
        self.confirm_focus
    }
}

impl crate::popups::Popup for ConfirmationOverlayState {
    fn as_active_ref(&self) -> Option<crate::popups::ActivePopupRef<'_>> {
        Some(crate::popups::ActivePopupRef::Confirmation(self))
    }

    fn focus(&self) -> FocusHandle {
        self.cancel_focus
    }

    fn close(&self) {}

    fn blocks_shortcuts(&self) -> bool {
        true
    }

    fn admits_command(&self, request: crate::command::AppCommandRequest) -> bool {
        use crate::command::{AppCommand, CommandSource};
        (matches!(request.source, CommandSource::Popup { .. })
            && matches!(
                request.command,
                AppCommand::ConfirmConfirmation | AppCommand::CancelConfirmation
            ))
            || matches!(request.source, CommandSource::Palette { .. })
    }
}

impl crate::workspace::WorkspaceUiController {
    pub fn open_confirmation(&self, request: ConfirmationRequest) -> (u64, FocusHandle) {
        self.open_popup(|_| ConfirmationOverlayState::new(request))
    }

    pub fn confirmation_is_open(&self) -> bool {
        self.is_popup_open::<ConfirmationOverlayState>()
    }

    pub fn confirmation_kind(&self) -> Option<ConfirmationKind> {
        self.read_popup(ConfirmationOverlayState::kind)
    }

    pub fn confirmation_generation(&self) -> Option<u64> {
        self.store
            .state()
            .read()
            .popups
            .generation_of::<ConfirmationOverlayState>()
    }

    pub fn is_confirmation_current(&self, generation: u64) -> bool {
        self.store
            .state()
            .read()
            .popups
            .is_current_of::<ConfirmationOverlayState>(generation)
    }

    pub fn close_confirmation(&self, generation: u64) -> bool {
        self.close_popup::<ConfirmationOverlayState>(generation)
    }

    pub fn close_active_confirmation(&self) -> bool {
        self.close_active_popup::<ConfirmationOverlayState>()
    }

    pub fn confirmation_scroll_controller(&self) -> Option<ScrollController> {
        self.read_popup(ConfirmationOverlayState::scroll_controller)
    }
}
