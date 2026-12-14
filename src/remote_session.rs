//! Thin frontend session proxy synchronizing workspace/terminal state over `harbor-ipc`.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use anyhow::Result;
use harbor_app::command::{
    AppCommand, AppCommandRequest, CommandCompletion, PaneCommand, resolve_keybindings,
};
use harbor_app::pane_layout::PaneLayout;
use harbor_app::tab_manager::{PaneBinding, PaneId, SessionId, TabId, TabSnapshot};
use harbor_app::tab_view::TabCommand;
use harbor_app::terminal_view::{
    RemoteTerminalHandle, TerminalWidgetBridge, terminal_target_and_size,
};
use harbor_app::workspace::WorkspaceUiController;
use harbor_config::{FontSettings, Osc52WritePolicy, Palette};
use harbor_ipc::endpoint::PipeEndpoint;
use harbor_ipc::protocol::{
    ClientMessage, ConfigUpdateDto, HostEffectDto, PaneActionDto, PaneGeometryDto, PaneIdDto,
    PaneNodeDto, PaneResizeDto, ScrollActionDto, SearchStepDto, ServerMessage, SessionIdDto,
    SessionSnapshotDto, SplitAxisDto, TabActionDto, TabIdDto, TerminalProjectionDto,
    WorkspaceTopologyDto,
};
use harbor_terminal::{
    PasteDisposition, Terminal, TerminalEvent, TerminalGpuAccess, TerminalKey,
    TerminalKeyboardEvent, TerminalModifiers, TerminalProjection, TerminalRenderPipeline,
    TerminalSize, TextMetrics, load_system_fonts, read_model::CellSpan,
};
use harbor_widget::effects::ControlFlowEffect;
use harbor_widget::scene::primitive::ExternalDrawId;
use harbor_widget::winit::{SharedGpu, WinitWindowHost};
use harbor_widget::{SplitAxis, SplitController};
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};

use crate::effects::merge_wait;
use crate::event::AppEvent;
use crate::ipc_client::{
    ConnectOutcome, IpcClient, ManagedIpcClient, PendingIpcConnection, connect_or_start_server,
};
use crate::window_helpers::{
    AppActionAdmission, TabDrainOutcome, format_window_title, logical_window_width,
};

struct RemotePaneEntry {
    draw_id: ExternalDrawId,
    bridge: TerminalWidgetBridge,
    remote: RemoteTerminalHandle,
    last_sent_size: Option<TerminalSize>,
    last_sent_geom: Option<(f32, (u32, u32), harbor_widget::layout::Rect)>,
}

/// Frontend proxy owning `TerminalRenderPipeline`s and IPC transport without local PTYs.
pub(crate) struct RemoteSessionCoordinator {
    managed_ipc: Option<ManagedIpcClient>,
    ipc_writer: Arc<Mutex<Option<IpcClient>>>,
    endpoint: PipeEndpoint,
    gpu: Arc<SharedGpu>,
    format: wgpu::TextureFormat,
    font_settings: FontSettings,
    metrics: TextMetrics,
    palette: Palette,
    osc52_write: Osc52WritePolicy,
    backdrop_available: bool,
    topology: WorkspaceTopologyDto,
    panes: HashMap<SessionIdDto, RemotePaneEntry>,
    next_draw_id: u64,
    pub(crate) workspace_ui: WorkspaceUiController,
    event_proxy: EventLoopProxy<AppEvent>,
    input_gate: Arc<AtomicBool>,
    pending_paste: Option<(u64, SessionIdDto, String, bool)>,
    config_diagnostics: Vec<crate::diagnostics::DiagnosticConfigNotice>,
    detaching: bool,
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
        let ServerMessage::WorkspaceSnapshot {
            topology,
            sessions,
            config,
        } = pending.initial_snapshot.clone()
        else {
            anyhow::bail!("server did not send WorkspaceSnapshot first");
        };

        let font_settings = FontSettings {
            family: config.font_family.clone(),
            size: config.font_size,
        };
        let fonts = load_system_fonts(&font_settings)?;
        let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
        let resolved_keys = resolve_keybindings(&config.raw_keybindings);
        let input_gate = Arc::new(AtomicBool::new(false));

        let msg_proxy = event_proxy.clone();
        let disc_proxy = event_proxy.clone();
        let managed = pending.into_managed_client(
            move |msg| {
                let _ = msg_proxy.send_event(AppEvent::ServerMessage(Box::new(msg)));
            },
            move |reason| {
                let _ = disc_proxy.send_event(AppEvent::ServerDisconnected(reason));
            },
        );
        let ipc_writer = Arc::new(Mutex::new(Some(managed.client.clone())));

        let mut coordinator = Self {
            managed_ipc: Some(managed),
            ipc_writer,
            endpoint,
            gpu,
            format,
            font_settings,
            metrics,
            palette: config.palette,
            osc52_write: config.osc52_write,
            backdrop_available,
            topology: topology.clone(),
            panes: HashMap::new(),
            next_draw_id: 1,
            workspace_ui: WorkspaceUiController::new(Vec::new(), None, logical_width),
            event_proxy,
            input_gate,
            pending_paste: None,
            config_diagnostics: config
                .diagnostics
                .iter()
                .map(|(is_err, msg)| crate::diagnostics::DiagnosticConfigNotice {
                    level: if *is_err { "error" } else { "warning" },
                    message: msg.clone(),
                })
                .collect(),
            detaching: false,
        };

        coordinator.send_client_message(ClientMessage::SetBackdropAvailable(backdrop_available));
        coordinator.apply_workspace_snapshot(
            topology,
            sessions,
            config,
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

    fn send_client_message(&self, msg: ClientMessage) {
        if let Ok(guard) = self.ipc_writer.lock()
            && let Some(client) = guard.as_ref()
        {
            let _ = client.send(&msg);
        }
    }

    pub(crate) fn detach_and_close(&mut self) {
        self.detaching = true;
        if let Ok(mut guard) = self.ipc_writer.lock()
            && let Some(client) = guard.take()
        {
            client.detach_and_close();
        }
        self.managed_ipc = None;
    }

    fn alloc_draw_id(&mut self) -> ExternalDrawId {
        let id = ExternalDrawId::new(self.next_draw_id);
        self.next_draw_id += 1;
        id
    }

    fn ensure_pane_entry(
        &mut self,
        session_id: SessionIdDto,
        initial: Option<(u64, TerminalProjection, bool)>,
        surface_size: (u32, u32),
    ) -> Result<()> {
        if let Some(entry) = self.panes.get(&session_id) {
            if let Some((update_id, proj, blink)) = initial {
                entry.remote.apply_projection(update_id, proj, blink);
            }
            return Ok(());
        }

        let draw_id = self.alloc_draw_id();
        let fonts = load_system_fonts(&self.font_settings)?;
        let (init_update_id, init_proj, init_blink) = initial.unwrap_or_else(|| {
            let mut t = Terminal::new_headless(24, 80);
            t.set_backdrop_available(self.backdrop_available);
            let now = Instant::now();
            let proj = t.read_update(now).projection().clone();
            (0, proj, true)
        });
        let gpu = TerminalGpuAccess::new(self.gpu.device(), self.gpu.queue(), self.format);
        let renderer = TerminalRenderPipeline::new(
            gpu,
            (surface_size.0.max(1), surface_size.1.max(1)),
            fonts,
            self.metrics,
            &init_proj,
        )?;

        let event_ipc = Arc::clone(&self.ipc_writer);
        let on_event = Arc::new(move |event: TerminalEvent| {
            if let Ok(guard) = event_ipc.lock()
                && let Some(client) = guard.as_ref()
            {
                let _ = client.send(&ClientMessage::TerminalInput { session_id, event });
            }
        });

        let ack_ipc = Arc::clone(&self.ipc_writer);
        let on_ack = Arc::new(move |update_id: u64| {
            if update_id == 0 {
                return;
            }
            if let Ok(guard) = ack_ipc.lock()
                && let Some(client) = guard.as_ref()
            {
                let _ = client.send(&ClientMessage::AcknowledgeUpdate {
                    session_id,
                    update_id,
                });
            }
        });

        let sync_ipc = Arc::clone(&self.ipc_writer);
        let on_sync = Arc::new(move || {
            if let Ok(guard) = sync_ipc.lock()
                && let Some(client) = guard.as_ref()
            {
                let _ = client.send(&ClientMessage::RequestFullSync { session_id });
            }
        });

        let (bridge, remote) = TerminalWidgetBridge::new_remote(
            draw_id,
            Some(renderer),
            Arc::clone(&self.input_gate),
            on_event,
            on_ack,
            on_sync,
        );
        if init_update_id > 0 {
            remote.apply_projection(init_update_id, init_proj, init_blink);
        } else {
            remote.apply_projection(0, init_proj, init_blink);
            self.send_client_message(ClientMessage::RequestFullSync { session_id });
        }

        self.panes.insert(
            session_id,
            RemotePaneEntry {
                draw_id,
                bridge,
                remote,
                last_sent_size: None,
                last_sent_geom: None,
            },
        );
        Ok(())
    }

    fn apply_workspace_snapshot(
        &mut self,
        topology: WorkspaceTopologyDto,
        sessions: Vec<SessionSnapshotDto>,
        config: ConfigUpdateDto,
        surface_size: (u32, u32),
        logical_width: f64,
    ) -> Result<()> {
        let now = Instant::now();
        self.apply_config_dto(&config, false);
        let mut session_map: HashMap<SessionIdDto, SessionSnapshotDto> =
            sessions.into_iter().map(|s| (s.session_id, s)).collect();

        let live_ids = collect_topology_session_ids(&topology);
        self.panes.retain(|sid, entry| {
            let keep = live_ids.contains(sid);
            if !keep {
                entry.bridge.retire();
            }
            keep
        });

        for sid in &live_ids {
            let initial = session_map.remove(sid).and_then(|s| {
                let update_id = s.update_id;
                s.projection
                    .into_projection(None, now)
                    .ok()
                    .map(|(p, blink)| (update_id, p, blink))
            });
            self.ensure_pane_entry(*sid, initial, surface_size)?;
        }

        self.topology = topology;
        self.sync_ui_from_topology(logical_width);
        Ok(())
    }

    fn apply_config_dto(&mut self, config: &ConfigUpdateDto, notify: bool) {
        self.palette = config.palette;
        self.osc52_write = config.osc52_write;
        self.font_settings = FontSettings {
            family: config.font_family.clone(),
            size: config.font_size,
        };
        let resolved = resolve_keybindings(&config.raw_keybindings);
        self.workspace_ui.publish_keybindings(resolved.keybindings);
        self.config_diagnostics = config
            .diagnostics
            .iter()
            .map(|(is_err, msg)| crate::diagnostics::DiagnosticConfigNotice {
                level: if *is_err { "error" } else { "warning" },
                message: msg.clone(),
            })
            .collect();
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

    fn sync_ui_from_topology(&self, logical_width: f64) {
        let mut snapshots = Vec::with_capacity(self.topology.tabs.len());
        let mut active_bridge = None;
        let mut active_layout = None;
        let mut live_sessions = Vec::new();

        for tab in &self.topology.tabs {
            let active = self.topology.active_tab == Some(tab.id);
            let focused_session =
                find_session_for_pane(&tab.tree, tab.focused_pane).unwrap_or(SessionIdDto(0));
            let draw_id = self
                .panes
                .get(&focused_session)
                .map(|p| p.draw_id)
                .unwrap_or_else(|| ExternalDrawId::new(1));
            let binding = PaneBinding {
                workspace: TabId(tab.id.0),
                pane: PaneId(tab.focused_pane.0),
                session: SessionId(focused_session.0),
            };
            if active {
                active_bridge = self.panes.get(&focused_session).map(|p| p.bridge.clone());
                active_layout =
                    build_pane_layout(TabId(tab.id.0), &tab.tree, tab.maximized_pane, &self.panes);
            }
            for sid in collect_tree_sessions(&tab.tree) {
                live_sessions.push(SessionId(sid.0));
            }
            snapshots.push(TabSnapshot {
                id: TabId(tab.id.0),
                binding,
                title: tab.title.clone(),
                working_directory: None,
                shell_integration: None,
                unread: tab.unread,
                draw_id,
                active,
            });
        }

        self.workspace_ui.sync_remote_panes(
            snapshots,
            active_bridge,
            active_layout,
            &live_sessions,
            logical_width,
        );
    }

    pub(crate) fn active_session_id(&self) -> Option<SessionIdDto> {
        let active = self.topology.active_tab?;
        let tab = self.topology.tabs.iter().find(|t| t.id == active)?;
        find_session_for_pane(&tab.tree, tab.focused_pane)
    }

    pub(crate) fn active_window_title(&self) -> String {
        if let Some(active) = self.topology.active_tab
            && let Some(tab) = self.topology.tabs.iter().find(|t| t.id == active)
        {
            return format_window_title(&tab.title);
        }
        "Harbor".to_owned()
    }

    pub(crate) fn update_presentation(&self, host: &WinitWindowHost) -> bool {
        self.workspace_ui
            .tabs()
            .update_presentation(logical_window_width(host.window()))
    }

    pub(crate) fn sync_pane_allocations(&mut self, host: &WinitWindowHost) {
        let viewport = host.viewport();
        let scale = viewport.scale_factor;
        let surface = viewport.physical_size;
        self.workspace_ui
            .publish_pane_input_metrics(scale, surface, self.metrics);

        let allocations = self.workspace_ui.pane_allocations();
        let mut resizes = Vec::new();
        let mut geometries = Vec::new();

        for alloc in allocations {
            let sid = SessionIdDto(alloc.binding.session.0);
            let Some(entry) = self.panes.get_mut(&sid) else {
                continue;
            };
            let Some((target, size)) =
                terminal_target_and_size(alloc.rect, scale, surface, &self.metrics)
            else {
                continue;
            };
            if entry.last_sent_size != Some(size) {
                entry.last_sent_size = Some(size);
                resizes.push(PaneResizeDto {
                    session_id: sid,
                    rows: size.rows,
                    cols: size.cols,
                });
            }
            let geom_key = (scale, surface, alloc.rect);
            if entry.last_sent_geom != Some(geom_key) {
                entry.last_sent_geom = Some(geom_key);
                geometries.push(PaneGeometryDto {
                    session_id: sid,
                    allocation_origin: target.allocation_origin,
                    allocation_size: target.allocation_size,
                    surface_size: target.surface_size,
                    scale_factor: target.scale_factor,
                    cell_width: self.metrics.cell_width,
                    line_height: self.metrics.line_height,
                    ascent: self.metrics.ascent,
                    underline_position: self.metrics.underline_position,
                    underline_thickness: self.metrics.underline_thickness,
                    strikethrough_position: self.metrics.strikethrough_position,
                    strikethrough_thickness: self.metrics.strikethrough_thickness,
                });
            }
        }

        if !geometries.is_empty() {
            self.send_client_message(ClientMessage::SetPaneGeometry(geometries));
        }
        if !resizes.is_empty() {
            self.send_client_message(ClientMessage::ResizePanes(resizes));
        }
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
                let live_ids = collect_topology_session_ids(&topology);
                self.panes.retain(|sid, entry| {
                    let keep = live_ids.contains(sid);
                    if !keep {
                        entry.bridge.retire();
                    }
                    keep
                });
                for sid in &live_ids {
                    if let Err(err) = self.ensure_pane_entry(*sid, None, surface) {
                        tracing::warn!(%err, "failed to create remote pane entry");
                    }
                }
                self.topology = topology;
                self.sync_ui_from_topology(logical_w);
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
                            entry.remote.apply_projection(update_id, proj, blink);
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
                            self.send_client_message(ClientMessage::RequestFullSync { session_id });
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
                    self.send_client_message(ClientMessage::ClipboardReadResponse {
                        request_id,
                        text,
                    });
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
                self.detaching = true;
                if let Ok(mut guard) = self.ipc_writer.lock()
                    && let Some(client) = guard.take()
                {
                    client.close();
                }
                self.managed_ipc = None;
                event_loop.exit();
            }
            ServerMessage::ConfigReloaded(config) => {
                self.apply_config_dto(&config, true);
                merge_wait(&mut wait, host.request_frame().wait);
            }
            ServerMessage::SearchMatches {
                session_id,
                active_index,
                total,
                spans,
            } => {
                if let Some(entry) = self.panes.get(&session_id) {
                    let converted: Vec<CellSpan> = spans
                        .into_iter()
                        .map(|(row, start_col, end_col)| CellSpan {
                            row: row as usize,
                            start_col,
                            end_col,
                        })
                        .collect();
                    entry.remote.set_highlight_spans(converted);
                }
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
        }
        wait
    }

    pub(crate) fn handle_disconnect(
        &mut self,
        reason: String,
        host: &mut WinitWindowHost,
    ) -> Option<ControlFlowEffect> {
        if self.detaching {
            return None;
        }
        if let Ok(mut guard) = self.ipc_writer.lock() {
            *guard = None;
        }
        self.managed_ipc = None;
        self.workspace_ui.set_disconnected(Some(reason));
        host.request_frame().wait
    }

    pub(crate) fn restart_server_and_reattach(&mut self, host: &mut WinitWindowHost) -> Result<()> {
        match connect_or_start_server(&self.endpoint)? {
            ConnectOutcome::Connected(pending) => {
                let ServerMessage::WorkspaceSnapshot {
                    topology,
                    sessions,
                    config,
                } = pending.initial_snapshot.clone()
                else {
                    anyhow::bail!("server did not send WorkspaceSnapshot on restart");
                };
                let msg_proxy = self.event_proxy.clone();
                let disc_proxy = self.event_proxy.clone();
                let managed = pending.into_managed_client(
                    move |msg| {
                        let _ = msg_proxy.send_event(AppEvent::ServerMessage(Box::new(msg)));
                    },
                    move |reason| {
                        let _ = disc_proxy.send_event(AppEvent::ServerDisconnected(reason));
                    },
                );
                if let Ok(mut guard) = self.ipc_writer.lock() {
                    *guard = Some(managed.client.clone());
                }
                self.managed_ipc = Some(managed);
                self.detaching = false;
                self.workspace_ui.set_disconnected(None);
                self.send_client_message(ClientMessage::SetBackdropAvailable(
                    self.backdrop_available,
                ));
                self.apply_workspace_snapshot(
                    topology,
                    sessions,
                    config,
                    host.viewport().physical_size,
                    logical_window_width(host.window()),
                )?;
                host.window().set_title(&self.active_window_title());
                Ok(())
            }
            ConnectOutcome::FocusedExisting => {
                anyhow::bail!("unexpected FocusedExisting while restarting server");
            }
        }
    }

    pub(crate) fn drain_app_commands(
        &mut self,
        host: &mut WinitWindowHost,
        event_loop: &ActiveEventLoop,
    ) -> TabDrainOutcome {
        let mut result = TabDrainOutcome::default();
        let actions = self.workspace_ui.drain_actions();

        for request in actions {
            if matches!(request.command, AppCommand::RestartServer) {
                match self.restart_server_and_reattach(host) {
                    Ok(()) => {
                        merge_wait(
                            &mut result.wait,
                            host.invalidate_external(
                                harbor_widget::effects::ExternalInvalidation::new(),
                            )
                            .wait,
                        );
                        merge_wait(&mut result.wait, host.request_frame().wait);
                    }
                    Err(err) => {
                        self.workspace_ui
                            .set_disconnected(Some(format!("Restart failed: {err:#}")));
                        merge_wait(&mut result.wait, host.request_frame().wait);
                    }
                }
                continue;
            }
            if matches!(request.command, AppCommand::ExitHarbor) {
                result.close_window = true;
                break;
            }

            if self.workspace_ui.is_disconnected() {
                continue;
            }

            let mut iter = std::iter::once(request);
            let Some(admission) = self.admit_action(&mut iter) else {
                continue;
            };
            let (request, from_palette, profile) = match admission {
                AppActionAdmission::Rejected {
                    request,
                    reason,
                    restore_terminal_focus,
                } => {
                    self.workspace_ui.report_palette_result(
                        request.command,
                        Err(&format!("Rejected: {reason}")),
                    );
                    if restore_terminal_focus {
                        merge_wait(
                            &mut result.wait,
                            host.request_focus(&self.workspace_ui.terminal_focus()).wait,
                        );
                    }
                    merge_wait(&mut result.wait, host.request_frame().wait);
                    continue;
                }
                AppActionAdmission::Execute {
                    request,
                    clear_palette_focus,
                    profile,
                } => {
                    if clear_palette_focus {
                        merge_wait(&mut result.wait, host.clear_focus().wait);
                    }
                    (request, clear_palette_focus, profile)
                }
            };

            match request.command {
                AppCommand::Tab(cmd) => {
                    let action = match cmd {
                        TabCommand::New => TabActionDto::New,
                        TabCommand::Close(id) => TabActionDto::Close(TabIdDto(id.0)),
                        TabCommand::CloseActive => TabActionDto::CloseActive,
                        TabCommand::Activate(id) => TabActionDto::Activate(TabIdDto(id.0)),
                        TabCommand::Next => TabActionDto::Next,
                        TabCommand::Previous => TabActionDto::Previous,
                        TabCommand::Numeric(idx) => TabActionDto::Numeric(idx.get()),
                    };
                    self.send_client_message(ClientMessage::TabAction(action));
                    if from_palette {
                        self.workspace_ui
                            .report_palette_result(request.command, Ok(()));
                    }
                }
                AppCommand::Pane(cmd) => match cmd {
                    PaneCommand::SplitHorizontal => {
                        self.send_client_message(ClientMessage::PaneAction(
                            PaneActionDto::SplitHorizontal,
                        ));
                        if from_palette {
                            self.workspace_ui
                                .report_palette_result(request.command, Ok(()));
                        }
                    }
                    PaneCommand::SplitVertical => {
                        self.send_client_message(ClientMessage::PaneAction(
                            PaneActionDto::SplitVertical,
                        ));
                        if from_palette {
                            self.workspace_ui
                                .report_palette_result(request.command, Ok(()));
                        }
                    }
                    PaneCommand::Close => {
                        self.send_client_message(ClientMessage::PaneAction(PaneActionDto::Close));
                        if from_palette {
                            self.workspace_ui
                                .report_palette_result(request.command, Ok(()));
                        }
                    }
                    PaneCommand::Next => {
                        self.send_client_message(ClientMessage::PaneAction(PaneActionDto::Next));
                    }
                    PaneCommand::Previous => {
                        self.send_client_message(ClientMessage::PaneAction(
                            PaneActionDto::Previous,
                        ));
                    }
                    PaneCommand::Maximize => {
                        self.send_client_message(ClientMessage::PaneAction(
                            PaneActionDto::Maximize,
                        ));
                    }
                    PaneCommand::Focus(_) => {}
                },
                AppCommand::OpenCommandPalette => {
                    let focus = self.workspace_ui.open_palette();
                    merge_wait(&mut result.wait, host.request_focus(&focus).wait);
                }
                AppCommand::OpenProfileChooser => {
                    let focus = self.workspace_ui.open_profile_chooser();
                    merge_wait(&mut result.wait, host.request_focus(&focus).wait);
                }
                AppCommand::BackToCommands(generation) => {
                    if let Some(focus) = self.workspace_ui.back_to_commands(generation) {
                        merge_wait(&mut result.wait, host.request_focus(&focus).wait);
                    }
                }
                AppCommand::CloseCommandPalette(generation) => {
                    if self.workspace_ui.close_palette(generation) {
                        merge_wait(
                            &mut result.wait,
                            host.request_focus(&self.workspace_ui.terminal_focus()).wait,
                        );
                    }
                }
                AppCommand::LaunchProfile => {
                    if let Some(intent) = profile {
                        self.send_client_message(ClientMessage::LaunchProfile {
                            profile_id: intent.profile.as_str().to_owned(),
                            in_new_tab: true,
                        });
                        self.workspace_ui
                            .report_palette_result(request.command, Ok(()));
                    }
                }
                AppCommand::Copy | AppCommand::CopyOrInterrupt => {
                    if let Some(sid) = self.active_session_id() {
                        let has_sel = self
                            .panes
                            .get(&sid)
                            .is_some_and(|p| p.remote.has_selection());
                        if has_sel {
                            self.send_client_message(ClientMessage::CopySelection {
                                session_id: sid,
                            });
                            if from_palette {
                                self.workspace_ui.report_palette_completion(
                                    request.command,
                                    Ok(CommandCompletion::Applied),
                                );
                            }
                        } else if request.command == AppCommand::CopyOrInterrupt {
                            self.send_client_message(ClientMessage::TerminalInput {
                                session_id: sid,
                                event: TerminalEvent::Keyboard(TerminalKeyboardEvent::key_down(
                                    TerminalKey::Character('c'),
                                    TerminalModifiers {
                                        ctrl: true,
                                        ..Default::default()
                                    },
                                )),
                            });
                        } else if from_palette {
                            self.workspace_ui.report_palette_completion(
                                request.command,
                                Ok(CommandCompletion::Unchanged),
                            );
                        }
                    }
                }
                AppCommand::Paste => {
                    if let Some(sid) = self.active_session_id() {
                        match arboard::Clipboard::new()
                            .and_then(|mut clipboard| clipboard.get_text())
                        {
                            Ok(text) => {
                                let modes = self
                                    .panes
                                    .get(&sid)
                                    .map(|p| p.remote.input_modes())
                                    .unwrap_or_default();
                                match PasteDisposition::decide(modes, &text) {
                                    PasteDisposition::SendDirect => {
                                        self.send_client_message(ClientMessage::PasteText {
                                            session_id: sid,
                                            text,
                                        });
                                        if from_palette {
                                            self.workspace_ui.report_palette_completion(
                                                request.command,
                                                Ok(CommandCompletion::Applied),
                                            );
                                        }
                                    }
                                    PasteDisposition::Confirm { raw_text } => {
                                        let preview_lines: Vec<String> = raw_text
                                            .lines()
                                            .map(harbor_terminal::safe_preview_line)
                                            .collect();
                                        let preview = preview_lines.join("\n");
                                        let req =
                                            harbor_app::confirmation::ConfirmationRequest::paste(
                                                raw_text.lines().count(),
                                                preview,
                                            );
                                        let (generation, focus) =
                                            self.workspace_ui.open_confirmation(req);
                                        self.input_gate.store(true, Ordering::Release);
                                        self.pending_paste =
                                            Some((generation, sid, raw_text, from_palette));
                                        merge_wait(
                                            &mut result.wait,
                                            host.request_focus(&focus).wait,
                                        );
                                        merge_wait(&mut result.wait, host.request_frame().wait);
                                    }
                                }
                            }
                            Err(_) => {
                                if from_palette {
                                    self.workspace_ui.report_palette_completion(
                                        request.command,
                                        Ok(CommandCompletion::Unchanged),
                                    );
                                }
                            }
                        }
                    }
                }
                AppCommand::ConfirmConfirmation | AppCommand::CancelConfirmation => {
                    let harbor_app::command::CommandSource::Popup { generation } = request.source
                    else {
                        continue;
                    };
                    let confirmed = matches!(request.command, AppCommand::ConfirmConfirmation);
                    if let Some((pending_gen, sid, raw_text, from_palette)) =
                        self.pending_paste.take()
                    {
                        if pending_gen == generation {
                            self.workspace_ui.close_confirmation(generation);
                            self.input_gate.store(false, Ordering::Release);
                            if confirmed {
                                self.send_client_message(ClientMessage::PasteText {
                                    session_id: sid,
                                    text: raw_text,
                                });
                            }
                            if from_palette {
                                self.workspace_ui.report_palette_completion(
                                    AppCommand::Paste,
                                    Ok(if confirmed {
                                        CommandCompletion::Applied
                                    } else {
                                        CommandCompletion::Unchanged
                                    }),
                                );
                            }
                            merge_wait(
                                &mut result.wait,
                                host.request_focus(&self.workspace_ui.terminal_focus()).wait,
                            );
                            merge_wait(&mut result.wait, host.request_frame().wait);
                        } else {
                            self.pending_paste = Some((pending_gen, sid, raw_text, from_palette));
                        }
                    }
                }
                AppCommand::PageUp
                | AppCommand::PageDown
                | AppCommand::ScrollToTop
                | AppCommand::ScrollToBottom => {
                    if let Some(sid) = self.active_session_id() {
                        let action = match request.command {
                            AppCommand::PageUp => ScrollActionDto::PageUp,
                            AppCommand::PageDown => ScrollActionDto::PageDown,
                            AppCommand::ScrollToTop => ScrollActionDto::Top,
                            AppCommand::ScrollToBottom => ScrollActionDto::Bottom,
                            _ => unreachable!(),
                        };
                        self.send_client_message(ClientMessage::ScrollAction {
                            session_id: sid,
                            action,
                        });
                    }
                }
                AppCommand::SearchOpen => {
                    if let Some(sid) = self.active_session_id() {
                        self.workspace_ui.open_search(SessionId(sid.0));
                        let focus = self.workspace_ui.search_focus();
                        merge_wait(&mut result.wait, host.request_focus(&focus).wait);
                        merge_wait(&mut result.wait, host.request_frame().wait);
                    }
                }
                AppCommand::SearchClose => {
                    if let Some(sid) = self.active_session_id() {
                        if let Some(entry) = self.panes.get(&sid) {
                            entry.remote.set_highlight_spans(Vec::new());
                        }
                        self.send_client_message(ClientMessage::SearchQuery {
                            session_id: sid,
                            query: None,
                            step: None,
                        });
                    }
                    self.workspace_ui.close_search();
                    merge_wait(
                        &mut result.wait,
                        host.request_focus(&self.workspace_ui.terminal_focus()).wait,
                    );
                    merge_wait(&mut result.wait, host.request_frame().wait);
                }
                AppCommand::SearchChanged => {
                    if let Some((_, query)) = self.workspace_ui.search_query()
                        && let Some(sid) = self.active_session_id()
                    {
                        self.send_client_message(ClientMessage::SearchQuery {
                            session_id: sid,
                            query: Some(query),
                            step: None,
                        });
                    }
                }
                AppCommand::SearchNext | AppCommand::SearchPrevious => {
                    if let Some((_, query)) = self.workspace_ui.search_query()
                        && let Some(sid) = self.active_session_id()
                    {
                        let step = if request.command == AppCommand::SearchNext {
                            SearchStepDto::Next
                        } else {
                            SearchStepDto::Previous
                        };
                        self.send_client_message(ClientMessage::SearchQuery {
                            session_id: sid,
                            query: Some(query),
                            step: Some(step),
                        });
                    }
                }
                AppCommand::ReloadConfiguration => {
                    self.send_client_message(ClientMessage::ReloadConfiguration);
                }
                AppCommand::ExportDiagnostics => {
                    let adapter = host.shared_gpu().adapter_info();
                    let (config_path, _) = harbor_config::load_with_path();
                    let mut input = crate::diagnostics::DiagnosticBundleInput {
                        log_dir: crate::diagnostics::active_log_dir(),
                        output_parent: None,
                        config_path,
                        portable: harbor_config::is_portable_mode(),
                        config_diagnostics: self.config_diagnostics_snapshot(),
                        gpu: crate::diagnostics::DiagnosticGpuSummary {
                            initialized: true,
                            adapter_name: Some(adapter.name),
                            backend: Some(format!("{:?}", adapter.backend)),
                            device_type: Some(format!("{:?}", adapter.device_type)),
                        },
                        server: crate::diagnostics::DiagnosticServerSummary::default(),
                        windows_build: {
                            let build = crate::backdrop::os_build();
                            (build > 0).then_some(build)
                        },
                        conpty_dir: std::env::current_exe()
                            .ok()
                            .and_then(|exe| exe.parent().map(|dir| dir.join("conpty"))),
                        tail_cap_bytes: crate::diagnostics::DEFAULT_BUNDLE_TAIL_BYTES,
                    };
                    let proxy = self.event_proxy.clone();
                    let _ = std::thread::Builder::new()
                        .name("harbor-diagnostics-export".into())
                        .spawn(move || {
                            input.server = crate::diagnostics::probe_server_status();
                            let outcome = crate::diagnostics::export_diagnostic_bundle(&input);
                            let _ = proxy.send_event(AppEvent::DiagnosticsExported(outcome));
                        });
                    merge_wait(&mut result.wait, host.request_frame().wait);
                }
                AppCommand::DismissNotification(revision) => {
                    self.workspace_ui.dismiss_notification(revision);
                    merge_wait(&mut result.wait, host.request_frame().wait);
                }
                AppCommand::SaveCurrentSession
                | AppCommand::AdvanceQuickSave
                | AppCommand::CommitQuickSave
                | AppCommand::EditQuickSave
                | AppCommand::CancelQuickSave
                | AppCommand::CancelSplit(_)
                | AppCommand::RestartServer
                | AppCommand::ExitHarbor => {}
            }

            if event_loop.exiting() {
                result.close_window = true;
                break;
            }
        }
        result
    }

    fn admit_action(
        &self,
        actions: &mut impl Iterator<Item = AppCommandRequest>,
    ) -> Option<AppActionAdmission> {
        use harbor_app::command::CommandSource;
        let request = actions.next()?;
        if !self.workspace_ui.popup_request_is_current(request) {
            return None;
        }
        let blocked =
            self.input_gate.load(Ordering::Acquire) || self.workspace_ui.confirmation_is_open();
        let palette = matches!(request.source, CommandSource::Palette { .. });
        let is_confirmation = matches!(request.source, CommandSource::Popup { .. })
            && matches!(
                request.command,
                AppCommand::ConfirmConfirmation | AppCommand::CancelConfirmation
            );
        if is_confirmation {
            return Some(AppActionAdmission::Execute {
                request,
                clear_palette_focus: false,
                profile: None,
            });
        }
        if blocked && !palette {
            return None;
        }
        if palette {
            let profile = self.workspace_ui.palette_profile_intent(request);
            let tabs_state = self.workspace_ui.tabs.state.read().clone();
            let active_session = self.active_session_id();
            if let Err(reason) = self.workspace_ui.take_palette_request_with(
                request,
                &tabs_state.snapshots,
                tabs_state.active_bridge.as_ref(),
                |id| active_session.is_some_and(|s| s.0 == id.0 && self.panes.contains_key(&s)),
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

fn collect_topology_session_ids(topology: &WorkspaceTopologyDto) -> Vec<SessionIdDto> {
    let mut ids = Vec::new();
    for tab in &topology.tabs {
        ids.extend(collect_tree_sessions(&tab.tree));
    }
    ids
}

fn collect_tree_sessions(node: &PaneNodeDto) -> Vec<SessionIdDto> {
    match node {
        PaneNodeDto::Leaf { session_id, .. } => vec![*session_id],
        PaneNodeDto::Split { first, second, .. } => {
            let mut out = collect_tree_sessions(first);
            out.extend(collect_tree_sessions(second));
            out
        }
    }
}

fn find_session_for_pane(node: &PaneNodeDto, target: PaneIdDto) -> Option<SessionIdDto> {
    match node {
        PaneNodeDto::Leaf {
            pane_id,
            session_id,
        } if *pane_id == target => Some(*session_id),
        PaneNodeDto::Leaf { .. } => None,
        PaneNodeDto::Split { first, second, .. } => {
            find_session_for_pane(first, target).or_else(|| find_session_for_pane(second, target))
        }
    }
}

fn build_pane_layout(
    tab_id: TabId,
    node: &PaneNodeDto,
    maximized: Option<PaneIdDto>,
    panes: &HashMap<SessionIdDto, RemotePaneEntry>,
) -> Option<PaneLayout> {
    if let Some(max_pane) = maximized {
        let sid = find_session_for_pane(node, max_pane)?;
        let entry = panes.get(&sid)?;
        return Some(PaneLayout::Leaf {
            binding: PaneBinding {
                workspace: tab_id,
                pane: PaneId(max_pane.0),
                session: SessionId(sid.0),
            },
            bridge: entry.bridge.clone(),
        });
    }
    match node {
        PaneNodeDto::Leaf {
            pane_id,
            session_id,
        } => {
            let entry = panes.get(session_id)?;
            Some(PaneLayout::Leaf {
                binding: PaneBinding {
                    workspace: tab_id,
                    pane: PaneId(pane_id.0),
                    session: SessionId(session_id.0),
                },
                bridge: entry.bridge.clone(),
            })
        }
        PaneNodeDto::Split {
            axis,
            ratio,
            first,
            second,
        } => {
            let first = build_pane_layout(tab_id, first, None, panes)?;
            let second = build_pane_layout(tab_id, second, None, panes)?;
            let axis = match axis {
                SplitAxisDto::Horizontal => SplitAxis::Horizontal,
                SplitAxisDto::Vertical => SplitAxis::Vertical,
            };
            Some(PaneLayout::Split {
                axis,
                ratio: SplitController::new(*ratio),
                first: Box::new(first),
                second: Box::new(second),
            })
        }
    }
}
