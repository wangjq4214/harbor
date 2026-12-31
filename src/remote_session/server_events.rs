//! Server IPC event handling, workspace snapshot application, and config reload mapping.

use std::time::Instant;

use harbor_app::command::resolve_keybindings;
use harbor_app::tab_model::SessionId;
use harbor_ipc::protocol::{
    ClientMessage, ConfigUpdateDto, HostEffectDto, ServerMessage, WorkspaceTopologyDto,
};
use harbor_widget::effects::ControlFlowEffect;
use harbor_widget::winit::WinitWindowHost;
use winit::event_loop::ActiveEventLoop;

use super::{HostEffects, RemoteSessionCoordinator, SearchTarget, convert};
use crate::effects::merge_wait;
use crate::window_helpers::logical_window_width;

impl RemoteSessionCoordinator {
    pub(super) fn apply_workspace_snapshot(
        &mut self,
        topology: WorkspaceTopologyDto,
        sessions: Vec<harbor_ipc::protocol::SessionSnapshotDto>,
        config: ConfigUpdateDto,
        surface_size: (u32, u32),
        logical_width: f64,
    ) -> (
        harbor_app::scratchpad::ScratchpadSyncOutcome,
        harbor_app::command::ResolvedKeybindings,
    ) {
        self.confirmation.clear(&self.workspace_ui);
        self.clear_quick_select();
        self.clear_copy_mode();
        self.clear_file_drop_highlight();
        let resolved_keys = self.apply_config_dto(&config, false);
        let sync_outcome = self.panes.apply_workspace_snapshot(
            topology,
            sessions,
            surface_size,
            logical_width,
            &self.workspace_ui,
        );
        for (session_id, image_id, image_revision) in self.panes.collect_missing_image_requests() {
            self.ipc.send(&ClientMessage::RequestImageData {
                session_id,
                image_id,
                image_revision,
            });
        }
        (sync_outcome, resolved_keys)
    }

    fn apply_config_dto(
        &mut self,
        config: &ConfigUpdateDto,
        notify: bool,
    ) -> harbor_app::command::ResolvedKeybindings {
        self.paste.image_path = config.paste_image_path;
        self.editor.settings = config.editor.clone();
        let next_fonts = config.font.clone();
        self.ui_fonts = next_fonts.ui.clone();
        self.panes.apply_config(next_fonts);
        self.panes
            .set_unfocused_cursor_style(config.cursor.unfocused);
        let resolved = resolve_keybindings(&config.raw_keybindings);
        self.workspace_ui
            .publish_keybindings(resolved.keybindings.clone());
        self.workspace_ui.publish_profiles(config.profiles.clone());
        self.workspace_ui
            .publish_appearance_config(config.appearance);
        self.workspace_ui.publish_terminal_palette(config.palette);
        self.config_diagnostics = map_config_diagnostics(&config.diagnostics);
        if notify && !config.diagnostics.is_empty() {
            let text = config
                .diagnostics
                .iter()
                .map(|d| d.message.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            self.workspace_ui.publish_configuration_notice(
                harbor_app::overlay::notifications::ConfigurationNoticeSource::Reload,
                Some(text),
            );
        }
        resolved.keybindings
    }

    pub(crate) fn apply_server_message(
        &mut self,
        msg: ServerMessage,
        host: &mut WinitWindowHost,
        event_loop: &ActiveEventLoop,
    ) -> Option<ControlFlowEffect> {
        let mut wait = None;
        let now = Instant::now();
        let surface = host.viewport().physical_size;
        let logical_w = logical_window_width(host.window());
        let mut effects = HostEffects::default();

        match msg {
            ServerMessage::WorkspaceSnapshot {
                topology,
                sessions,
                config,
            } => {
                self.workspace_ui.set_disconnected(None);
                self.apply_workspace_snapshot(topology, sessions, config, surface, logical_w);
                host.window().set_title(&self.active_window_title());
                effects = HostEffects {
                    focus: (!self.workspace_ui.popup_is_open())
                        .then(|| self.workspace_ui.terminal_focus()),
                    invalidate_external: true,
                    request_frame: true,
                    ..HostEffects::default()
                };
            }
            ServerMessage::WorkspaceTopologyChanged(topology) => {
                let preserve_search = self.search.take_pending_navigation()
                    && self.workspace_ui.search_query().is_some();
                self.clear_file_drop_highlight();
                let sp_sync = self.panes.apply_topology_changed(
                    topology,
                    surface,
                    logical_w,
                    &self.workspace_ui,
                );
                if sp_sync.closed_or_lost {
                    self.clear_search_highlights(SearchTarget::Scratchpad);
                }
                let quick_select_closed = self.reconcile_quick_select_state();
                let copy_mode_closed = self.reconcile_copy_mode_state();
                if preserve_search && let Some(active) = self.panes.active_session_id() {
                    self.workspace_ui
                        .retarget_search_source(SessionId(active.0));
                }
                host.window().set_title(&self.active_window_title());
                let focus = if sp_sync.became_expanded {
                    Some(self.workspace_ui.scratchpad().focus_handle())
                } else if sp_sync.closed_or_lost || quick_select_closed || copy_mode_closed {
                    Some(self.workspace_ui.terminal_focus())
                } else if self.workspace_ui.scratchpad().is_expanded() || preserve_search {
                    None
                } else {
                    Some(self.workspace_ui.terminal_focus())
                };
                effects = HostEffects {
                    focus,
                    invalidate_external: true,
                    request_frame: true,
                    ..HostEffects::default()
                };
            }
            ServerMessage::TerminalUpdate {
                session_id,
                update_id,
                projection,
            } => {
                match self
                    .panes
                    .apply_terminal_update(session_id, update_id, projection, now)
                {
                    super::pane_registry::TerminalUpdateOutcome::MissingPane => {}
                    super::pane_registry::TerminalUpdateOutcome::Applied { missing_images } => {
                        for (image_id, image_revision) in missing_images {
                            self.ipc.send(&ClientMessage::RequestImageData {
                                session_id,
                                image_id,
                                image_revision,
                            });
                        }
                        effects = match self.sync_copy_mode_after_update(session_id) {
                            super::copy_mode::CopyModeSync::Closed => HostEffects {
                                focus: Some(self.workspace_ui.terminal_focus()),
                                invalidate_external: true,
                                request_frame: true,
                                ..HostEffects::default()
                            },
                            super::copy_mode::CopyModeSync::Updated => HostEffects {
                                notify_external_surface: true,
                                request_frame: true,
                                ..HostEffects::default()
                            },
                            super::copy_mode::CopyModeSync::Unchanged => {
                                HostEffects::external_surface()
                            }
                        };
                    }
                    super::pane_registry::TerminalUpdateOutcome::NeedsFullSync(err) => {
                        tracing::debug!(%err, "delta apply failed; requesting full sync");
                        self.ipc
                            .send(&ClientMessage::RequestFullSync { session_id });
                    }
                }
            }
            ServerMessage::HostEffect(effect) => match effect {
                HostEffectDto::SetClipboard(text) => {
                    if let Ok(eff) = host.write_clipboard_checked(text) {
                        merge_wait(&mut wait, eff.wait);
                    }
                }
                HostEffectDto::OpenHyperlink(uri) => {
                    if let Err(err) = crate::hyperlink::open(&uri) {
                        tracing::warn!(%err, uri, "failed to open hyperlink");
                    }
                }
                HostEffectDto::SetWindowTitle(title) => {
                    host.window().set_title(&title);
                }
                HostEffectDto::Notice {
                    is_error: _,
                    message,
                } => {
                    self.workspace_ui.publish_configuration_notice(
                        harbor_app::overlay::notifications::ConfigurationNoticeSource::Operation,
                        Some(message),
                    );
                    effects = HostEffects::frame();
                }
                HostEffectDto::UpdateNotice {
                    is_error: _,
                    message,
                } => {
                    self.workspace_ui.publish_configuration_notice(
                        harbor_app::overlay::notifications::ConfigurationNoticeSource::Update,
                        Some(message),
                    );
                    effects = HostEffects::frame();
                }
                HostEffectDto::TerminalNotification { title, body } => {
                    self.workspace_ui.publish_terminal_notification(title, body);
                    effects = HostEffects::frame();
                }
                HostEffectDto::OpenInExternalEditor { text } => {
                    if let Err(err) = crate::external_editor::open_text_in_external_editor(
                        &self.editor.snapshots_dir,
                        self.editor.settings.as_ref(),
                        &text,
                    ) {
                        tracing::warn!(%err, "failed to open terminal output in external editor");
                        self.workspace_ui.publish_configuration_notice(
                            harbor_app::overlay::notifications::ConfigurationNoticeSource::Operation,
                            Some(err.to_string()),
                        );
                        effects = HostEffects::frame();
                    }
                }
            },
            ServerMessage::FocusWindow => {
                crate::window_helpers::focus_and_raise_window(host.window());
                effects = HostEffects::frame();
            }
            ServerMessage::LastTabClosed | ServerMessage::ServerQuitting => {
                self.ipc.close_from_server();
                event_loop.exit();
            }
            ServerMessage::ConfigReloaded(config) => {
                self.apply_config_dto(&config, true);
                effects = HostEffects::invalidate_and_frame();
            }
            ServerMessage::SearchMatches {
                session_id,
                status,
                active_session_id: _,
                active_index,
                total,
                session_spans,
            } => {
                let target = if self.panes.scratchpad_session_id() == Some(session_id) {
                    SearchTarget::Scratchpad
                } else {
                    SearchTarget::Main
                };
                self.apply_search_matches(target, status, active_index, total, session_spans, now);
                effects = HostEffects::frame();
            }
            ServerMessage::Pong { .. } => {}
            ServerMessage::TerminalImageData {
                session_id,
                image_id,
                image_revision,
                image,
            } => {
                if self.panes.apply_image_data(
                    session_id,
                    image_id,
                    image_revision,
                    image.width,
                    image.height,
                    image.rgba,
                ) {
                    effects = HostEffects {
                        notify_external_surface: true,
                        request_frame: true,
                        ..HostEffects::default()
                    };
                }
            }
            ServerMessage::TerminalImageEvict {
                session_id,
                image_ids,
            } => {
                if self.panes.evict_images(session_id, &image_ids) {
                    effects = HostEffects {
                        notify_external_surface: true,
                        request_frame: true,
                        ..HostEffects::default()
                    };
                }
            }
            ServerMessage::QuickSaveCaptured { result } => match result {
                Ok(draft) => {
                    if self.is_confirmation_blocked() {
                        self.ipc.send(&ClientMessage::CancelQuickSave);
                    } else {
                        let focus = self
                            .workspace_ui
                            .open_quick_save(harbor_app::QuickSaveDraft {
                                source: harbor_app::tab_model::SessionId(draft.session_id.0),
                                launch: draft.launch,
                                project: draft.project,
                            });
                        effects = HostEffects::focus_and_frame(focus);
                    }
                }
                Err(err) => {
                    self.workspace_ui.publish_configuration_notice(
                        harbor_app::overlay::notifications::ConfigurationNoticeSource::QuickSave,
                        Some(err),
                    );
                    effects = HostEffects::frame();
                }
            },
            ServerMessage::QuickSaveFinished { generation, result } => {
                if let Some(focus) = self.workspace_ui.finish_quick_save(generation, result) {
                    effects = HostEffects::focus_and_frame(focus);
                }
            }
            ServerMessage::PendingResumes {
                records,
                open_overlay,
            } => {
                if self.is_confirmation_blocked() {
                    // Never stomp an active paste/OSC 52 confirmation overlay.
                } else {
                    let was_open = self.workspace_ui.resume_overlay_is_open();
                    let views = records
                        .into_iter()
                        .map(convert::resume_record_to_view)
                        .collect();
                    if let Some((_gen, focus)) = self
                        .workspace_ui
                        .open_or_update_resume_overlay(views, open_overlay)
                    {
                        effects = HostEffects::focus_and_frame(focus);
                    } else if was_open && !self.workspace_ui.resume_overlay_is_open() {
                        effects = HostEffects::focus_and_frame(self.workspace_ui.terminal_focus());
                    }
                }
            }
            ServerMessage::UpdateStatusChanged { available, .. } => {
                self.workspace_ui.set_update_available(available.is_some());
                effects = HostEffects::frame();
            }
            ServerMessage::UpdateConfirmationRequested(dto) => {
                let details = convert::update_confirmation_details(&dto);
                let req =
                    harbor_app::overlay::confirmation::ConfirmationRequest::from_update_details(
                        &details,
                    );
                let (ui_gen, focus) = self.workspace_ui.open_confirmation(req);
                self.confirmation.open_update(ui_gen, dto.generation);
                effects = HostEffects::focus_and_frame(focus);
            }
        }
        effects.apply(host, &mut wait);
        wait
    }
}

pub(super) fn map_config_diagnostics(
    diagnostics: &[harbor_config::Diagnostic],
) -> Vec<crate::diagnostics::DiagnosticConfigNotice> {
    diagnostics
        .iter()
        .map(|diag| crate::diagnostics::DiagnosticConfigNotice {
            level: match diag.level {
                harbor_config::DiagnosticLevel::Error => "error",
                harbor_config::DiagnosticLevel::Warning => "warning",
            },
            message: diag.message.clone(),
        })
        .collect()
}
