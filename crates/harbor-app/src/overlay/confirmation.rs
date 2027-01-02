//! Application confirmation request and overlay state for paste and clipboard-write gates.

use harbor_terminal::ext::safe_preview_line;
use harbor_widget::prelude::{FocusHandle, ScrollController};
use std::sync::Arc;

/// Release channel presented in update confirmation overlays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateChannelKind {
    Stable,
    Nightly,
}

impl UpdateChannelKind {
    fn label(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Nightly => "nightly",
        }
    }
}

/// Installed package format presented in update confirmation overlays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdatePackageKind {
    MsiPerUser,
    MsiPerMachine,
    PortableZip,
}

impl UpdatePackageKind {
    fn label(self) -> &'static str {
        match self {
            Self::MsiPerUser => "MSI (current-user scope)",
            Self::MsiPerMachine => "MSI (all-users scope)",
            Self::PortableZip => "Portable ZIP (harbor.portable)",
        }
    }
}

/// Domain payload describing a pending Harbor update confirmation prompt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateConfirmationDetails {
    pub current_display_version: String,
    pub current_channel: Option<UpdateChannelKind>,
    pub target_display_version: String,
    pub target_channel: UpdateChannelKind,
    pub is_channel_switch: bool,
    pub is_msi_downgrade: bool,
    pub package_kind: UpdatePackageKind,
    pub package_name: String,
    pub package_size: u64,
    pub expected_sha256: String,
    pub active_session_count: usize,
    pub restore_session_enabled: bool,
    pub config_pinned_channel: Option<UpdateChannelKind>,
}

/// Business kind of the active in-window confirmation request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConfirmationKind {
    Paste,
    ClipboardWrite,
    Update,
    ClosePinnedTab,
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

    pub fn close_pinned_tab(title: &str, pane_count: usize) -> Self {
        let pane_detail = if pane_count <= 1 {
            "1 pane".to_owned()
        } else {
            format!("{pane_count} panes")
        };
        Self {
            kind: ConfirmationKind::ClosePinnedTab,
            title: "Close pinned tab?".to_owned(),
            preview_text: format!(
                "Tab \"{title}\" ({pane_detail}) is pinned to prevent accidental closure.\nClose this tab anyway?"
            ),
            cancel_label: "Cancel",
            confirm_label: "Close Tab",
        }
    }

    pub fn from_update_details(details: &UpdateConfirmationDetails) -> Self {
        let current_ch = details
            .current_channel
            .map(UpdateChannelKind::label)
            .unwrap_or("dev");
        let target_ch = details.target_channel.label();
        let pkg_label = details.package_kind.label();
        let title = if details.is_msi_downgrade {
            format!(
                "Downgrade Harbor to {} ({})?",
                details.target_display_version, target_ch
            )
        } else if details.is_channel_switch {
            format!(
                "Switch Harbor to {} ({})?",
                details.target_display_version, target_ch
            )
        } else {
            format!(
                "Update Harbor to {} ({})?",
                details.target_display_version, target_ch
            )
        };
        let size_mb = (details.package_size as f64) / (1024.0 * 1024.0);
        let mut lines = vec![
            format!(
                "Current: {} ({current_ch})",
                details.current_display_version
            ),
            format!("Target:  {} ({target_ch})", details.target_display_version),
            format!("Package: {} ({pkg_label})", details.package_name),
            format!("Size:    {size_mb:.2} MiB ({} bytes)", details.package_size),
            format!(
                "SHA-256: {} (verified before apply)",
                details.expected_sha256
            ),
            if details.restore_session_enabled {
                format!(
                    "Active sessions: {} (will close on restart; session restore is enabled)",
                    details.active_session_count
                )
            } else {
                format!(
                    "Active sessions: {} (will close on restart)",
                    details.active_session_count
                )
            },
        ];
        if details.is_msi_downgrade {
            lines.push(String::new());
            lines.push(
                "Warning: Target stable version is lower than the installed nightly MSI. Harbor will uninstall the current MSI and immediately install the target stable MSI in the same scope and directory while preserving ~/.harbor/config.toml."
                    .to_owned(),
            );
        }
        if let Some(pinned) = details.config_pinned_channel {
            lines.push(String::new());
            lines.push(format!(
                "Note: config.toml pins [update].channel = \"{}\". Future restarts will follow config.toml unless changed or set back to \"auto\".",
                pinned.label()
            ));
        }
        let confirm_label = if details.is_msi_downgrade {
            "Downgrade & Restart"
        } else {
            "Download & Update"
        };
        Self::update(title, lines.join("\n"), confirm_label)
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

impl crate::overlay::popups::Popup for ConfirmationOverlayState {
    fn as_active_ref(&self) -> Option<crate::overlay::popups::ActivePopupRef<'_>> {
        Some(crate::overlay::popups::ActivePopupRef::Confirmation(self))
    }

    fn focus(&self) -> FocusHandle {
        self.cancel_focus
    }

    fn close(&self) {}

    fn blocks_shortcuts(&self) -> bool {
        true
    }

    fn admits_command(&self, request: crate::command::AppCommandRequest) -> bool {
        use crate::command::{AppCommand, CommandSource, ConfirmationCommand};
        (matches!(request.source, CommandSource::Popup { .. })
            && matches!(
                request.command,
                AppCommand::Confirmation(ConfirmationCommand::Confirm)
                    | AppCommand::Confirmation(ConfirmationCommand::Cancel)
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

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_update_details() -> UpdateConfirmationDetails {
        UpdateConfirmationDetails {
            current_display_version: "0.2.4".to_owned(),
            current_channel: Some(UpdateChannelKind::Stable),
            target_display_version: "0.2.5".to_owned(),
            target_channel: UpdateChannelKind::Stable,
            is_channel_switch: false,
            is_msi_downgrade: false,
            package_kind: UpdatePackageKind::MsiPerUser,
            package_name: "harbor-0.2.5-x64.msi".to_owned(),
            package_size: 10 * 1024 * 1024,
            expected_sha256: "deadbeef".to_owned(),
            active_session_count: 2,
            restore_session_enabled: false,
            config_pinned_channel: None,
        }
    }

    #[test]
    fn from_update_details_formats_standard_update() {
        let req = ConfirmationRequest::from_update_details(&sample_update_details());
        assert_eq!(req.kind, ConfirmationKind::Update);
        assert_eq!(req.title, "Update Harbor to 0.2.5 (stable)?");
        assert_eq!(req.confirm_label, "Download & Update");
        assert_eq!(req.cancel_label, "Cancel");
        assert!(req.preview_text.contains("Current: 0.2.4 (stable)"));
        assert!(req.preview_text.contains("Target:  0.2.5 (stable)"));
        assert!(req.preview_text.contains("MSI (current-user scope)"));
        assert!(
            req.preview_text
                .contains("Active sessions: 2 (will close on restart)")
        );
    }

    #[test]
    fn from_update_details_formats_channel_switch_downgrade_and_notes() {
        let mut details = sample_update_details();
        details.current_channel = None;
        details.target_channel = UpdateChannelKind::Nightly;
        details.is_channel_switch = true;
        details.package_kind = UpdatePackageKind::PortableZip;
        details.restore_session_enabled = true;
        details.config_pinned_channel = Some(UpdateChannelKind::Stable);

        let switch_req = ConfirmationRequest::from_update_details(&details);
        assert_eq!(switch_req.title, "Switch Harbor to 0.2.5 (nightly)?");
        assert!(switch_req.preview_text.contains("Current: 0.2.4 (dev)"));
        assert!(
            switch_req
                .preview_text
                .contains("Portable ZIP (harbor.portable)")
        );
        assert!(
            switch_req
                .preview_text
                .contains("session restore is enabled")
        );
        assert!(
            switch_req
                .preview_text
                .contains("[update].channel = \"stable\"")
        );

        details.is_msi_downgrade = true;
        details.package_kind = UpdatePackageKind::MsiPerMachine;
        let downgrade_req = ConfirmationRequest::from_update_details(&details);
        assert_eq!(downgrade_req.title, "Downgrade Harbor to 0.2.5 (nightly)?");
        assert_eq!(downgrade_req.confirm_label, "Downgrade & Restart");
        assert!(downgrade_req.preview_text.contains("MSI (all-users scope)"));
        assert!(
            downgrade_req
                .preview_text
                .contains("Warning: Target stable version")
        );
    }

    #[test]
    fn close_pinned_tab_request_describes_title_and_pane_count() {
        let single = ConfirmationRequest::close_pinned_tab("API Server", 1);
        assert_eq!(single.kind, ConfirmationKind::ClosePinnedTab);
        assert_eq!(single.title, "Close pinned tab?");
        assert_eq!(single.cancel_label, "Cancel");
        assert_eq!(single.confirm_label, "Close Tab");
        assert!(single.preview_text.contains("API Server"));
        assert!(single.preview_text.contains("1 pane"));

        let multi = ConfirmationRequest::close_pinned_tab("Logs", 3);
        assert!(multi.preview_text.contains("3 panes"));
    }
}
