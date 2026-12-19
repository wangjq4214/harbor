//! Thin frontend session proxy synchronizing workspace/terminal state over `harbor-ipc`.

mod commands;
mod ipc_slot;
mod pane_registry;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use anyhow::Result;
use harbor_app::command::resolve_keybindings;
use harbor_app::workspace::WorkspaceUiController;
use harbor_config::FontSettings;
use harbor_ipc::endpoint::PipeEndpoint;
use harbor_ipc::protocol::{
    ClientMessage, ConfigUpdateDto, HostEffectDto, ServerMessage, SessionIdDto,
    TerminalProjectionDto,
};
use harbor_widget::effects::ControlFlowEffect;
use harbor_widget::winit::{SharedGpu, WinitWindowHost};
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};

use crate::effects::merge_wait;
use crate::event::AppEvent;
use crate::ipc_client::PendingIpcConnection;
use crate::window_helpers::logical_window_width;
use ipc_slot::IpcSessionSlot;
use pane_registry::RemotePaneRegistry;

/// Frontend proxy owning `TerminalRenderPipeline`s and IPC transport without local PTYs.
pub(crate) struct RemoteSessionCoordinator {
    ipc: IpcSessionSlot,
    panes: RemotePaneRegistry,
    pub(crate) workspace_ui: WorkspaceUiController,
    paste_confirmation: PasteConfirmationState,
    config_diagnostics: Vec<crate::diagnostics::DiagnosticConfigNotice>,
}

struct PasteConfirmationState {
    input_gate: Arc<AtomicBool>,
    pending: Option<(u64, SessionIdDto, String, bool)>,
}

impl PasteConfirmationState {
    fn new() -> Self {
        Self {
            input_gate: Arc::new(AtomicBool::new(false)),
            pending: None,
        }
    }

    fn input_gate(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.input_gate)
    }

    fn is_blocked(&self) -> bool {
        self.input_gate.load(Ordering::Acquire)
    }

    fn open(
        &mut self,
        generation: u64,
        session_id: SessionIdDto,
        raw_text: String,
        from_palette: bool,
    ) {
        self.input_gate.store(true, Ordering::Release);
        self.pending = Some((generation, session_id, raw_text, from_palette));
    }

    fn take_if_matching(&mut self, generation: u64) -> Option<(SessionIdDto, String, bool)> {
        let (pending_gen, sid, raw_text, from_palette) = self.pending.take()?;
        if pending_gen == generation {
            self.input_gate.store(false, Ordering::Release);
            Some((sid, raw_text, from_palette))
        } else {
            self.pending = Some((pending_gen, sid, raw_text, from_palette));
            None
        }
    }

    fn clear(&mut self, workspace_ui: &WorkspaceUiController) {
        self.pending = None;
        self.input_gate.store(false, Ordering::Release);
        workspace_ui.close_active_confirmation();
    }
}

impl RemoteSessionCoordinator {
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn from_initial_connection(
        pending: PendingIpcConnection,
        endpoint: PipeEndpoint,
        gpu: Arc<SharedGpu>,
        format: wgpu::TextureFormat,
        surface_size: (u32, u32),
        backdrop_available: bool,
        logical_width: f64,
        event_proxy: EventLoopProxy<AppEvent>,
    ) -> Result<(Self, harbor_app::command::ResolvedKeybindings)> {
        let (ipc, initial) =
            IpcSessionSlot::from_initial_connection(pending, endpoint, event_proxy)?;
        let font_settings = FontSettings {
            family: initial.config.font_family.clone(),
            size: initial.config.font_size,
        };
        let resolved_keys = resolve_keybindings(&initial.config.raw_keybindings);
        let paste_confirmation = PasteConfirmationState::new();
        let panes = RemotePaneRegistry::new(
            &gpu,
            format,
            font_settings,
            initial.config.palette,
            backdrop_available,
            initial.topology.clone(),
            ipc.writer_handle(),
            paste_confirmation.input_gate(),
        )?;

        let mut coordinator = Self {
            ipc,
            panes,
            workspace_ui: WorkspaceUiController::new(Vec::new(), None, logical_width),
            paste_confirmation,
            config_diagnostics: Vec::new(),
        };

        coordinator
            .ipc
            .send(&ClientMessage::SetBackdropAvailable(backdrop_available));
        coordinator.apply_workspace_snapshot(
            initial.topology,
            initial.sessions,
            initial.config,
            surface_size,
            logical_width,
        )?;

        Ok((coordinator, resolved_keys.keybindings))
    }

    pub(crate) fn config_diagnostics_snapshot(
        &self,
    ) -> Vec<crate::diagnostics::DiagnosticConfigNotice> {
        self.config_diagnostics.clone()
    }

    pub(crate) fn detach_and_close(&mut self) {
        self.paste_confirmation.clear(&self.workspace_ui);
        self.panes.clear_all_images();
        self.ipc.detach_and_close();
    }

    pub(crate) fn clear_active_confirmation(&mut self) {
        self.paste_confirmation.clear(&self.workspace_ui);
    }

    fn apply_workspace_snapshot(
        &mut self,
        topology: harbor_ipc::protocol::WorkspaceTopologyDto,
        sessions: Vec<harbor_ipc::protocol::SessionSnapshotDto>,
        config: ConfigUpdateDto,
        surface_size: (u32, u32),
        logical_width: f64,
    ) -> Result<()> {
        self.paste_confirmation.clear(&self.workspace_ui);
        self.apply_config_dto(&config, false);
        self.panes.apply_workspace_snapshot(
            topology,
            sessions,
            surface_size,
            logical_width,
            &self.workspace_ui,
        )?;
        for (session_id, image_id, image_revision) in self.panes.collect_missing_image_requests() {
            self.ipc.send(&ClientMessage::RequestImageData {
                session_id,
                image_id,
                image_revision,
            });
        }
        Ok(())
    }

    fn apply_config_dto(&mut self, config: &ConfigUpdateDto, notify: bool) {
        let next_fonts = FontSettings {
            family: config.font_family.clone(),
            size: config.font_size,
        };
        self.panes.apply_config(config.palette, next_fonts);
        let resolved = resolve_keybindings(&config.raw_keybindings);
        self.workspace_ui.publish_keybindings(resolved.keybindings);
        self.workspace_ui.publish_profiles(config.profiles.clone());
        self.workspace_ui
            .publish_appearance_config(config.appearance);
        self.config_diagnostics = map_config_diagnostics(&config.diagnostics);
        if notify && !config.diagnostics.is_empty() {
            let text = config
                .diagnostics
                .iter()
                .map(|(_, m)| m.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            self.workspace_ui.publish_configuration_notice(
                harbor_app::notifications::ConfigurationNoticeSource::Reload,
                Some(text),
            );
        }
    }

    pub(crate) fn active_window_title(&self) -> String {
        self.panes.active_window_title()
    }

    pub(crate) fn update_presentation(&self, host: &WinitWindowHost) -> bool {
        self.workspace_ui
            .tabs()
            .update_presentation(logical_window_width(host.window()))
    }

    pub(crate) fn set_backdrop_available(&mut self, available: bool) {
        if self.panes.set_backdrop_available(available) {
            self.ipc
                .send(&ClientMessage::SetBackdropAvailable(available));
        }
    }

    pub(crate) fn sync_pane_allocations(&mut self, host: &WinitWindowHost) -> Option<Instant> {
        self.panes
            .sync_pane_allocations(&self.workspace_ui, host, &self.ipc)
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

        match msg {
            ServerMessage::WorkspaceSnapshot {
                topology,
                sessions,
                config,
            } => {
                self.workspace_ui.set_disconnected(None);
                if let Err(err) =
                    self.apply_workspace_snapshot(topology, sessions, config, surface, logical_w)
                {
                    tracing::warn!(%err, "failed to apply workspace snapshot");
                }
                host.window().set_title(&self.active_window_title());
                merge_wait(
                    &mut wait,
                    host.invalidate_external(harbor_widget::effects::ExternalInvalidation::new())
                        .wait,
                );
                merge_wait(&mut wait, host.request_frame().wait);
            }
            ServerMessage::WorkspaceTopologyChanged(topology) => {
                self.panes
                    .apply_topology_changed(topology, surface, logical_w, &self.workspace_ui);
                host.window().set_title(&self.active_window_title());
                merge_wait(
                    &mut wait,
                    host.invalidate_external(harbor_widget::effects::ExternalInvalidation::new())
                        .wait,
                );
                merge_wait(
                    &mut wait,
                    host.request_focus(&self.workspace_ui.terminal_focus()).wait,
                );
                merge_wait(&mut wait, host.request_frame().wait);
            }
            ServerMessage::TerminalUpdate {
                session_id,
                update_id,
                projection,
            } => {
                if let Some(entry) = self.panes.get(&session_id) {
                    let prev = entry.remote.latest_snapshot();
                    match TerminalProjectionDto::into_projection(projection, prev.as_deref(), now) {
                        Ok((proj, blink)) => {
                            let missing = entry
                                .remote
                                .take_missing_image_requests(&proj.image_placements);
                            entry.remote.apply_projection(update_id, proj, blink);
                            for (image_id, image_revision) in missing {
                                self.ipc.send(&ClientMessage::RequestImageData {
                                    session_id,
                                    image_id,
                                    image_revision,
                                });
                            }
                            merge_wait(
                                &mut wait,
                                host.invalidate_external(
                                    harbor_widget::effects::ExternalInvalidation::new(),
                                )
                                .wait,
                            );
                        }
                        Err(err) => {
                            tracing::debug!(%err, "delta apply failed; requesting full sync");
                            self.ipc
                                .send(&ClientMessage::RequestFullSync { session_id });
                        }
                    }
                }
            }
            ServerMessage::HostEffect(effect) => match effect {
                HostEffectDto::SetClipboard(text) => {
                    if let Ok(eff) = host.write_clipboard_checked(text) {
                        merge_wait(&mut wait, eff.wait);
                    }
                }
                HostEffectDto::RequestClipboardRead { request_id } => {
                    let text = arboard::Clipboard::new()
                        .and_then(|mut clipboard| clipboard.get_text())
                        .ok();
                    self.ipc
                        .send(&ClientMessage::ClipboardReadResponse { request_id, text });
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
                        harbor_app::notifications::ConfigurationNoticeSource::Operation,
                        Some(message),
                    );
                    merge_wait(&mut wait, host.request_frame().wait);
                }
            },
            ServerMessage::FocusWindow => {
                let window = host.window();
                window.set_minimized(false);
                window.set_visible(true);
                window.focus_window();
                #[cfg(windows)]
                if let Some(hwnd) = crate::chrome::win32_hwnd(window) {
                    unsafe {
                        let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(
                            windows::Win32::Foundation::HWND(hwnd as *mut std::ffi::c_void),
                        );
                    }
                }
                merge_wait(&mut wait, host.request_frame().wait);
            }
            ServerMessage::LastTabClosed | ServerMessage::ServerQuitting => {
                self.ipc.close_from_server();
                event_loop.exit();
            }
            ServerMessage::ConfigReloaded(config) => {
                self.apply_config_dto(&config, true);
                merge_wait(
                    &mut wait,
                    host.invalidate_external(harbor_widget::effects::ExternalInvalidation::new())
                        .wait,
                );
                merge_wait(&mut wait, host.request_frame().wait);
            }
            ServerMessage::SearchMatches {
                session_id,
                active_index,
                total,
                spans,
            } => {
                self.panes.set_highlight_spans(&session_id, spans);
                let status = if total == 0 {
                    "No Result".to_owned()
                } else {
                    let idx = active_index.map_or_else(|| "—".to_owned(), |i| (i + 1).to_string());
                    format!("{idx} / {total}")
                };
                self.workspace_ui.publish_search_status(&status);
                merge_wait(&mut wait, host.request_frame().wait);
            }
            ServerMessage::Pong { .. } => {}
            ServerMessage::TerminalImageData {
                session_id,
                image_id,
                image_revision,
                width,
                height,
                rgba,
            } => {
                if self.panes.apply_image_data(
                    session_id,
                    image_id,
                    image_revision,
                    width,
                    height,
                    rgba,
                ) {
                    merge_wait(
                        &mut wait,
                        host.invalidate_external(
                            harbor_widget::effects::ExternalInvalidation::new(),
                        )
                        .wait,
                    );
                    merge_wait(&mut wait, host.request_frame().wait);
                }
            }
            ServerMessage::TerminalImageEvict {
                session_id,
                image_ids,
            } => {
                if self.panes.evict_images(session_id, &image_ids) {
                    merge_wait(
                        &mut wait,
                        host.invalidate_external(
                            harbor_widget::effects::ExternalInvalidation::new(),
                        )
                        .wait,
                    );
                    merge_wait(&mut wait, host.request_frame().wait);
                }
            }
            ServerMessage::QuickSaveCaptured { result } => match result {
                Ok(draft) => {
                    if self.paste_confirmation.is_blocked()
                        || self.workspace_ui.confirmation_is_open()
                    {
                        self.ipc.send(&ClientMessage::CancelQuickSave);
                    } else {
                        let focus = self
                            .workspace_ui
                            .open_quick_save(harbor_app::QuickSaveDraft {
                                source: harbor_app::tab_manager::SessionId(draft.session_id.0),
                                launch: draft.launch,
                                project: draft.project,
                            });
                        merge_wait(&mut wait, host.request_focus(&focus).wait);
                        merge_wait(&mut wait, host.request_frame().wait);
                    }
                }
                Err(err) => {
                    self.workspace_ui.publish_configuration_notice(
                        harbor_app::notifications::ConfigurationNoticeSource::QuickSave,
                        Some(err),
                    );
                    merge_wait(&mut wait, host.request_frame().wait);
                }
            },
            ServerMessage::QuickSaveFinished { generation, result } => {
                if let Some(focus) = self.workspace_ui.finish_quick_save(generation, result) {
                    merge_wait(&mut wait, host.request_focus(&focus).wait);
                    merge_wait(&mut wait, host.request_frame().wait);
                }
            }
        }
        wait
    }

    pub(crate) fn cancel_quick_save_on_focus_loss(&mut self) -> bool {
        if self.workspace_ui.cancel_quick_save_on_focus_loss() {
            self.ipc.send(&ClientMessage::CancelQuickSave);
            true
        } else {
            false
        }
    }

    pub(crate) fn handle_disconnect(
        &mut self,
        reason: String,
        host: &mut WinitWindowHost,
    ) -> Option<ControlFlowEffect> {
        if !self.ipc.handle_disconnect() {
            return None;
        }
        self.paste_confirmation.clear(&self.workspace_ui);
        self.workspace_ui.set_disconnected(Some(reason));
        let mut wait = host
            .request_focus(&self.workspace_ui.disconnect_focus())
            .wait;
        merge_wait(&mut wait, host.request_frame().wait);
        wait
    }

    pub(crate) fn restart_server_and_reattach(&mut self, host: &mut WinitWindowHost) -> Result<()> {
        let initial = self.ipc.restart_and_reattach()?;
        self.workspace_ui.set_disconnected(None);
        self.ipc.send(&ClientMessage::SetBackdropAvailable(
            self.panes.backdrop_available(),
        ));
        self.apply_workspace_snapshot(
            initial.topology,
            initial.sessions,
            initial.config,
            host.viewport().physical_size,
            logical_window_width(host.window()),
        )?;
        host.window().set_title(&self.active_window_title());
        Ok(())
    }
}

fn map_config_diagnostics(
    diagnostics: &[(bool, String)],
) -> Vec<crate::diagnostics::DiagnosticConfigNotice> {
    diagnostics
        .iter()
        .map(|(is_err, msg)| crate::diagnostics::DiagnosticConfigNotice {
            level: if *is_err { "error" } else { "warning" },
            message: msg.clone(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_config_diagnostics_preserves_error_and_warning_levels() {
        let mapped = map_config_diagnostics(&[
            (true, "bad font".to_owned()),
            (false, "fallback applied".to_owned()),
        ]);
        assert_eq!(mapped.len(), 2);
        assert_eq!(mapped[0].level, "error");
        assert_eq!(mapped[0].message, "bad font");
        assert_eq!(mapped[1].level, "warning");
        assert_eq!(mapped[1].message, "fallback applied");
    }

    #[test]
    #[ignore = "gpu: run the matching explicit test recipe"]
    fn gpu_remote_pane_registry_apply_config_reloads_metrics_on_font_change() {
        let (device, queue) = crate::test_gpu::device();
        let mut registry = RemotePaneRegistry::from_device_queue(
            device,
            queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            FontSettings {
                family: None,
                size: 14.0,
            },
            Default::default(),
            false,
            harbor_ipc::protocol::WorkspaceTopologyDto {
                groups: Vec::new(),
                rail_order: Vec::new(),
                tabs: Vec::new(),
                active_tab: None,
            },
            Default::default(),
            Default::default(),
        )
        .expect("init remote pane registry");

        let before = registry.metrics();
        registry.apply_config(
            Default::default(),
            FontSettings {
                family: None,
                size: 24.0,
            },
        );
        let after = registry.metrics();
        assert!(
            after.line_height > before.line_height,
            "font reload must update text metrics: before={}, after={}",
            before.line_height,
            after.line_height
        );
    }

    #[test]
    fn system_font_reload_updates_text_metrics_without_gpu() {
        let small = harbor_terminal::load_system_fonts(&FontSettings {
            family: None,
            size: 12.0,
        })
        .expect("load 12pt fonts");
        let large = harbor_terminal::load_system_fonts(&FontSettings {
            family: None,
            size: 24.0,
        })
        .expect("load 24pt fonts");
        let m1 = harbor_terminal::TextMetrics::from_font_metrics(small.font_metrics());
        let m2 = harbor_terminal::TextMetrics::from_font_metrics(large.font_metrics());
        assert!(m2.line_height > m1.line_height);
    }

    #[test]
    fn next_zoom_font_size_steps_clamps_and_resets() {
        use pane_registry::{FontZoomAction, next_zoom_font_size};

        assert_eq!(
            next_zoom_font_size(24.0, 24.0, FontZoomAction::In),
            Some(26.0)
        );
        assert_eq!(
            next_zoom_font_size(24.0, 24.0, FontZoomAction::Out),
            Some(22.0)
        );
        assert_eq!(
            next_zoom_font_size(143.0, 24.0, FontZoomAction::In),
            Some(144.0)
        );
        assert_eq!(next_zoom_font_size(144.0, 24.0, FontZoomAction::In), None);
        assert_eq!(
            next_zoom_font_size(7.0, 24.0, FontZoomAction::Out),
            Some(6.0)
        );
        assert_eq!(next_zoom_font_size(6.0, 24.0, FontZoomAction::Out), None);
        assert_eq!(
            next_zoom_font_size(30.0, 24.0, FontZoomAction::Reset),
            Some(24.0)
        );
        assert_eq!(next_zoom_font_size(24.0, 24.0, FontZoomAction::Reset), None);
    }

    #[test]
    #[ignore = "gpu: run the matching explicit test recipe"]
    fn gpu_remote_pane_registry_runtime_zoom_updates_metrics_and_clears_on_config_reload() {
        use pane_registry::FontZoomAction;

        let (device, queue) = crate::test_gpu::device();
        let baseline = FontSettings {
            family: None,
            size: 24.0,
        };
        let mut registry = RemotePaneRegistry::from_device_queue(
            device,
            queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            baseline.clone(),
            Default::default(),
            false,
            harbor_ipc::protocol::WorkspaceTopologyDto {
                groups: Vec::new(),
                rail_order: Vec::new(),
                tabs: Vec::new(),
                active_tab: None,
            },
            Default::default(),
            Default::default(),
        )
        .expect("init remote pane registry");

        let base_metrics = registry.metrics();
        assert!(registry.apply_font_zoom(FontZoomAction::In));
        assert_eq!(registry.font_size(), 26.0);
        assert_eq!(registry.runtime_font_size(), Some(26.0));
        assert!(registry.metrics().line_height > base_metrics.line_height);

        // Reloading config (even with identical baseline font.size) clears runtime zoom override.
        registry.apply_config(Default::default(), baseline.clone());
        assert_eq!(registry.font_size(), 24.0);
        assert_eq!(registry.runtime_font_size(), None);
        assert_eq!(registry.metrics().line_height, base_metrics.line_height);

        // Zoom out and explicit reset also restore baseline.
        assert!(registry.apply_font_zoom(FontZoomAction::Out));
        assert_eq!(registry.font_size(), 22.0);
        assert!(registry.apply_font_zoom(FontZoomAction::Reset));
        assert_eq!(registry.font_size(), 24.0);
        assert_eq!(registry.runtime_font_size(), None);
        assert!(!registry.apply_font_zoom(FontZoomAction::Reset));
    }

    #[test]
    fn paste_confirmation_state_clear_releases_input_gate_and_pending_payload() {
        use std::sync::atomic::Ordering;
        let mut state = PasteConfirmationState::new();
        let gate = state.input_gate();
        assert!(!gate.load(Ordering::Acquire));

        state.open(7, SessionIdDto(1), "line1\nline2".into(), true);
        assert!(gate.load(Ordering::Acquire));
        assert!(state.take_if_matching(6).is_none());
        assert!(gate.load(Ordering::Acquire));

        let ui = WorkspaceUiController::new(Vec::new(), None, 800.0);
        state.clear(&ui);
        assert!(!gate.load(Ordering::Acquire));
        assert!(state.take_if_matching(7).is_none());
    }
}
