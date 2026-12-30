//! Application action admission, palette completion, and diagnostics export.

use harbor_app::ProfileLaunchIntent;
use harbor_app::command::{AppCommand, AppCommandRequest, CommandCompletion, CommandSource};
use harbor_widget::winit::WinitWindowHost;

use super::RemoteSessionCoordinator;
use crate::event::AppEvent;

/// One step in the Host's drained FIFO: admission policy before execution.
pub(super) enum AppActionAdmission {
    Execute {
        request: AppCommandRequest,
        clear_palette_focus: bool,
        profile: Option<ProfileLaunchIntent>,
    },
    Rejected {
        request: AppCommandRequest,
        reason: &'static str,
        restore_terminal_focus: bool,
    },
}

impl RemoteSessionCoordinator {
    pub(super) fn complete_palette(
        &self,
        command: AppCommand,
        from_palette: bool,
        completion: CommandCompletion,
    ) {
        if from_palette {
            self.workspace_ui
                .report_palette_completion(command, Ok(completion));
        }
    }

    pub(super) fn spawn_diagnostics_export(&self, host: &WinitWindowHost) {
        let adapter = host.shared_gpu().adapter_info();
        let log_dir = crate::diagnostics::active_log_dir();
        let config_diagnostics = self.config_diagnostics_snapshot();
        let gpu = crate::diagnostics::DiagnosticGpuSummary {
            initialized: true,
            adapter_name: Some(adapter.name),
            backend: Some(format!("{:?}", adapter.backend)),
            device_type: Some(format!("{:?}", adapter.device_type)),
        };
        let proxy = self.ipc.event_proxy().clone();
        let endpoint = self.ipc.endpoint().clone();
        let _ = std::thread::Builder::new()
            .name("harbor-diagnostics-export".into())
            .spawn(move || {
                let input = crate::diagnostics::DiagnosticBundleInput::for_running_app(
                    &endpoint,
                    log_dir,
                    config_diagnostics,
                    gpu,
                );
                let outcome = crate::diagnostics::export_diagnostic_bundle(&input);
                let _ = proxy.send_event(AppEvent::DiagnosticsExported(outcome));
            });
    }

    pub(super) fn admit_action(&self, request: AppCommandRequest) -> Option<AppActionAdmission> {
        if !self.workspace_ui.popup_request_is_current(request) {
            return None;
        }
        if !self.workspace_ui.active_popup_admits(request) {
            return None;
        }
        let blocked = self.is_confirmation_blocked();
        let palette = matches!(request.source, CommandSource::Palette { .. });
        // Guard the atomic paste-confirmation gate even if no ConfirmationOverlayState
        // popup is currently mounted; when mounted, `admits_command` already enforces it.
        if blocked && !palette && !self.workspace_ui.confirmation_is_open() {
            return None;
        }
        if palette {
            let profile = self.workspace_ui.palette_profile_intent(request);
            if let Err(reason) = self.workspace_ui.take_palette_request(
                request,
                |id| self.panes.is_session_live(id),
                blocked,
            ) {
                return Some(AppActionAdmission::Rejected {
                    request,
                    reason,
                    restore_terminal_focus: !self.workspace_ui.popup_is_open() && !blocked,
                });
            }
            if request.command == AppCommand::LaunchProfile && profile.is_none() {
                return Some(AppActionAdmission::Rejected {
                    request,
                    reason: "Profile selection expired",
                    restore_terminal_focus: !self.workspace_ui.popup_is_open(),
                });
            }
            return Some(AppActionAdmission::Execute {
                request,
                clear_palette_focus: true,
                profile,
            });
        }
        Some(AppActionAdmission::Execute {
            request,
            clear_palette_focus: false,
            profile: None,
        })
    }
}
