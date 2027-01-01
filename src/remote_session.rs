//! Thin frontend session proxy synchronizing workspace/terminal state over `harbor-ipc`.

mod admission;
mod commands;
mod convert;
mod copy_mode;
mod file_drop;
mod font_state;
mod ipc_slot;
mod pane_registry;
mod paste;
mod quick_select;
mod search;
mod server_events;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use anyhow::Result;
use harbor_app::command::AppCommand;
use harbor_app::workspace::WorkspaceUiController;
use harbor_config::UiFontSettings;
use harbor_ipc::endpoint::PipeEndpoint;
use harbor_ipc::protocol::{ClientMessage, SessionIdDto, TabIdDto};
use harbor_widget::effects::ControlFlowEffect;
use harbor_widget::prelude::FocusHandle;
use harbor_widget::winit::{SharedGpu, WinitWindowHost};
use winit::event_loop::EventLoopProxy;

use crate::effects::merge_wait;
use crate::event::AppEvent;
use crate::ipc_client::PendingIpcConnection;
use crate::window_helpers::logical_window_width;
use file_drop::FileDropState;
use ipc_slot::IpcSessionSlot;
use pane_registry::RemotePaneRegistry;
use search::{RemoteSearchState, SearchTarget};

/// Frontend proxy owning `TerminalRenderPipeline`s and IPC transport without local PTYs.
pub(crate) struct RemoteSessionCoordinator {
    ipc: IpcSessionSlot,
    panes: RemotePaneRegistry,
    pub(super) workspace_ui: WorkspaceUiController,
    ui_fonts: UiFontSettings,
    paste: PasteState,
    confirmation: ConfirmationState,
    editor: EditorState,
    config_diagnostics: Vec<crate::diagnostics::DiagnosticConfigNotice>,
    search: RemoteSearchState,
    scratchpad_search: RemoteSearchState,
    file_drop: FileDropState,
}

struct PasteState {
    image_path: bool,
    clipboard_images_dir: PathBuf,
}

struct EditorState {
    settings: Option<harbor_config::EditorSettings>,
    snapshots_dir: PathBuf,
}

/// Declarative host side effects returned by IPC message and command handlers.
#[derive(Default)]
pub(super) struct HostEffects {
    focus: Option<FocusHandle>,
    invalidate_external: bool,
    notify_external_surface: bool,
    request_frame: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HostEffectStep {
    RequestFocus(FocusHandle),
    InvalidateExternal,
    NotifyExternalSurface,
    RequestFrame,
}

impl HostEffects {
    fn frame() -> Self {
        Self {
            request_frame: true,
            ..Self::default()
        }
    }

    fn external_surface() -> Self {
        Self {
            notify_external_surface: true,
            ..Self::default()
        }
    }

    fn invalidate_and_frame() -> Self {
        Self {
            invalidate_external: true,
            request_frame: true,
            ..Self::default()
        }
    }

    fn focus_and_frame(focus: FocusHandle) -> Self {
        Self {
            focus: Some(focus),
            request_frame: true,
            ..Self::default()
        }
    }

    fn apply(self, host: &mut WinitWindowHost, wait: &mut Option<ControlFlowEffect>) {
        // Request focus before `invalidate_external` so `EventRouter::pending_focus_handle`
        // is armed prior to the synchronous `runtime.update` / `clear_dead_targets` rebuild;
        // otherwise rebuilding a split unmounts the old pane and restores focus onto it,
        // firing `pane_focused` and bouncing focus back to the previous pane.
        self.apply_in_order(|step| match step {
            HostEffectStep::RequestFocus(focus) => {
                merge_wait(wait, host.request_focus(&focus).wait);
            }
            HostEffectStep::InvalidateExternal => {
                merge_wait(
                    wait,
                    host.invalidate_external(harbor_widget::effects::ExternalInvalidation::new())
                        .wait,
                );
            }
            HostEffectStep::NotifyExternalSurface => {
                merge_wait(wait, host.notify_external_surface().wait);
            }
            HostEffectStep::RequestFrame => {
                merge_wait(wait, host.request_frame().wait);
            }
        });
    }

    fn apply_in_order(self, mut on_step: impl FnMut(HostEffectStep)) {
        if let Some(focus) = self.focus {
            on_step(HostEffectStep::RequestFocus(focus));
        }
        if self.invalidate_external {
            on_step(HostEffectStep::InvalidateExternal);
        }
        if self.notify_external_surface {
            on_step(HostEffectStep::NotifyExternalSurface);
        }
        if self.request_frame {
            on_step(HostEffectStep::RequestFrame);
        }
    }
}

enum PendingConfirmation {
    Paste {
        generation: u64,
        session_id: SessionIdDto,
        raw_text: String,
        from_palette: bool,
    },
    Update {
        ui_generation: u64,
        server_generation: u64,
    },
    ClosePinnedTab {
        generation: u64,
        tab_id: TabIdDto,
        from_palette: bool,
        command: AppCommand,
    },
}

impl PendingConfirmation {
    fn ui_generation(&self) -> u64 {
        match self {
            Self::Paste { generation, .. } => *generation,
            Self::Update { ui_generation, .. } => *ui_generation,
            Self::ClosePinnedTab { generation, .. } => *generation,
        }
    }
}

struct ConfirmationState {
    input_gate: Arc<AtomicBool>,
    pending: Option<PendingConfirmation>,
}

impl ConfirmationState {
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

    fn open_paste(
        &mut self,
        generation: u64,
        session_id: SessionIdDto,
        raw_text: String,
        from_palette: bool,
    ) {
        self.input_gate.store(true, Ordering::Release);
        self.pending = Some(PendingConfirmation::Paste {
            generation,
            session_id,
            raw_text,
            from_palette,
        });
    }

    fn open_update(&mut self, ui_generation: u64, server_generation: u64) {
        self.input_gate.store(true, Ordering::Release);
        self.pending = Some(PendingConfirmation::Update {
            ui_generation,
            server_generation,
        });
    }

    fn open_close_pinned_tab(
        &mut self,
        generation: u64,
        tab_id: TabIdDto,
        from_palette: bool,
        command: AppCommand,
    ) {
        self.input_gate.store(true, Ordering::Release);
        self.pending = Some(PendingConfirmation::ClosePinnedTab {
            generation,
            tab_id,
            from_palette,
            command,
        });
    }

    fn take_if_matching(&mut self, generation: u64) -> Option<PendingConfirmation> {
        let pending = self.pending.take()?;
        if pending.ui_generation() == generation {
            self.input_gate.store(false, Ordering::Release);
            Some(pending)
        } else {
            self.pending = Some(pending);
            None
        }
    }

    fn clear(&mut self, workspace_ui: &WorkspaceUiController) {
        self.pending = None;
        self.input_gate.store(false, Ordering::Release);
        workspace_ui.close_active_confirmation();
    }
}

pub(crate) struct RemoteSurfaceInit {
    pub(crate) gpu: Arc<SharedGpu>,
    pub(crate) format: wgpu::TextureFormat,
    pub(crate) surface_size: (u32, u32),
    pub(crate) scale_factor: f32,
    pub(crate) backdrop_available: bool,
    pub(crate) logical_width: f64,
}

impl RemoteSessionCoordinator {
    pub(crate) fn from_initial_connection(
        pending: PendingIpcConnection,
        endpoint: PipeEndpoint,
        surface: RemoteSurfaceInit,
        event_proxy: EventLoopProxy<AppEvent>,
    ) -> Result<(Self, harbor_app::command::ResolvedKeybindings)> {
        let RemoteSurfaceInit {
            gpu,
            format,
            surface_size,
            scale_factor,
            backdrop_available,
            logical_width,
        } = surface;
        let (ipc, initial) =
            IpcSessionSlot::from_initial_connection(pending, endpoint, event_proxy)?;
        let clipboard_images_dir =
            harbor_config::default_clipboard_images_dir(ipc.endpoint().instance_key.as_deref());
        let editor_snapshots_dir =
            harbor_config::default_editor_snapshots_dir(ipc.endpoint().instance_key.as_deref());
        let cleanup_dir = clipboard_images_dir.clone();
        let cleanup_editor_dir = editor_snapshots_dir.clone();
        let _ = std::thread::Builder::new()
            .name("harbor-clipboard-cleanup".into())
            .spawn(move || {
                let now = SystemTime::now();
                crate::clipboard_image::cleanup_expired_images(&cleanup_dir, now);
                crate::external_editor::cleanup_expired_snapshots(&cleanup_editor_dir, now);
            });
        let font_settings = initial.config.font.clone();
        let ui_fonts = font_settings.ui.clone();
        let confirmation = ConfirmationState::new();
        let panes = RemotePaneRegistry::new(
            &gpu,
            format,
            font_settings,
            scale_factor,
            backdrop_available,
            ipc.writer_handle(),
            confirmation.input_gate(),
        )?;

        let mut coordinator = Self {
            ipc,
            panes,
            workspace_ui: WorkspaceUiController::new(Vec::new(), None, logical_width),
            ui_fonts,
            paste: PasteState {
                image_path: initial.config.paste_image_path,
                clipboard_images_dir,
            },
            confirmation,
            editor: EditorState {
                settings: initial.config.editor.clone(),
                snapshots_dir: editor_snapshots_dir,
            },
            config_diagnostics: Vec::new(),
            search: RemoteSearchState::default(),
            scratchpad_search: RemoteSearchState::default(),
            file_drop: FileDropState::default(),
        };

        coordinator
            .ipc
            .send(&ClientMessage::SetBackdropAvailable(backdrop_available));
        let (_sync, resolved_keys) = coordinator.apply_workspace_snapshot(
            initial.topology,
            initial.sessions,
            initial.config,
            surface_size,
            logical_width,
        );

        Ok((coordinator, resolved_keys))
    }

    pub(crate) fn ui_fonts(&self) -> &UiFontSettings {
        &self.ui_fonts
    }

    pub(super) fn is_confirmation_blocked(&self) -> bool {
        self.confirmation.is_blocked() || self.workspace_ui.confirmation_is_open()
    }

    pub(super) fn config_diagnostics_snapshot(
        &self,
    ) -> Vec<crate::diagnostics::DiagnosticConfigNotice> {
        self.config_diagnostics.clone()
    }

    pub(crate) fn detach_and_close(&mut self) {
        self.confirmation.clear(&self.workspace_ui);
        self.clear_quick_select();
        self.panes.clear_all_images();
        self.ipc.detach_and_close();
    }

    pub(crate) fn trim_image_cache(&self, max_bytes: usize) {
        let freed = self.panes.trim_image_cache(max_bytes);
        if freed > 0 {
            tracing::debug!(
                freed_bytes = freed,
                max_bytes,
                "trimmed kitty GPU image cache"
            );
        }
    }

    pub(crate) fn trim_idle_text_resources(&self, now: Instant, max_idle: Duration) -> bool {
        self.panes.trim_idle_text_resources(now, max_idle)
    }

    pub(crate) fn workspace_ui_handle(&self) -> WorkspaceUiController {
        self.workspace_ui.clone()
    }

    pub(crate) fn terminal_focus(&self) -> FocusHandle {
        self.workspace_ui.terminal_focus()
    }

    pub(crate) fn resolved_appearance(&self) -> harbor_app::workspace::ResolvedAppearance {
        self.workspace_ui.resolved_appearance()
    }

    pub(crate) fn set_software_renderer(&self, software: bool) {
        self.workspace_ui.set_software_renderer(software);
    }

    pub(crate) fn set_backdrop(&self, available: bool, fallback: [f32; 3]) {
        self.workspace_ui.set_backdrop(available, fallback);
    }

    pub(crate) fn publish_system_appearance(
        &self,
        signals: harbor_app::workspace::SystemAppearanceSignals,
    ) -> bool {
        self.workspace_ui.publish_system_appearance(signals)
    }

    pub(crate) fn publish_configuration_notice(
        &self,
        source: harbor_app::overlay::notifications::ConfigurationNoticeSource,
        message: Option<String>,
    ) {
        self.workspace_ui
            .publish_configuration_notice(source, message);
    }

    pub(crate) fn active_window_title(&self) -> String {
        self.panes.active_window_title()
    }

    pub(crate) fn active_progress_state(&self) -> harbor_terminal::events::ProgressState {
        self.panes.active_progress_state()
    }

    pub(crate) fn set_window_focused(&self, focused: bool) {
        self.ipc.send(&ClientMessage::SetWindowFocused(focused));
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

    pub(crate) fn sync_renderer_visibility(&mut self, host: &WinitWindowHost) {
        self.panes
            .sync_renderer_visibility(host.viewport().physical_size, &self.workspace_ui);
    }

    pub(crate) fn sync_scale_factor(&mut self, host: &WinitWindowHost) -> bool {
        self.panes.sync_scale_factor(host.viewport().scale_factor)
    }

    pub(crate) fn sync_pane_allocations(&mut self, host: &mut WinitWindowHost) -> Option<Instant> {
        let sync = self.panes.sync_pane_allocations(&self.workspace_ui, host);
        if let Some(open_sid) = self.workspace_ui.quick_select_session() {
            let sid_dto = SessionIdDto(open_sid.0);
            let geom_or_size_changed = sync.geometries.iter().any(|g| g.session_id == sid_dto)
                || sync.resizes.iter().any(|r| r.session_id == sid_dto);
            if geom_or_size_changed {
                self.clear_quick_select();
                let _ = host.request_focus(&self.workspace_ui.terminal_focus());
                let _ =
                    host.invalidate_external(harbor_widget::effects::ExternalInvalidation::new());
            }
        }
        if !sync.geometries.is_empty() {
            self.ipc
                .send(&ClientMessage::SetPaneGeometry(sync.geometries));
        }
        if !sync.resizes.is_empty() {
            self.ipc.send(&ClientMessage::ResizePanes(sync.resizes));
        }
        sync.next_deadline
    }

    pub(crate) fn advance_idle(
        &mut self,
        now: Instant,
        host: &WinitWindowHost,
    ) -> (bool, Option<Instant>) {
        let mut changed = false;
        let mut earliest: Option<Instant> = None;
        let mut merge = |item_changed: bool, deadline: Option<Instant>| {
            changed |= item_changed;
            if let Some(d) = deadline {
                earliest = Some(earliest.map_or(d, |cur| cur.min(d)));
            }
        };

        for target in [SearchTarget::Main, SearchTarget::Scratchpad] {
            let (label, deadline) = self.search_state_mut(target).advance_busy_timer(now);
            if let Some(label) = label {
                self.publish_search_status(target, &label);
                merge(true, deadline);
            } else {
                merge(false, deadline);
            }
        }

        let (notices_expired, notice_deadline) = self.workspace_ui.advance_notifications(now);
        merge(notices_expired, notice_deadline);

        let (drag_changed, drag_deadline) = self.workspace_ui.advance_tab_drag(now);
        merge(drag_changed, drag_deadline);

        let (rail_hover_changed, rail_hover_deadline) = self.workspace_ui.advance_rail_hover(now);
        merge(rail_hover_changed, rail_hover_deadline);

        let (scratchpad_idle_changed, scratchpad_idle_deadline) =
            self.workspace_ui.scratchpad().advance_idle(now);
        if scratchpad_idle_changed {
            self.sync_renderer_visibility(host);
        }
        merge(scratchpad_idle_changed, scratchpad_idle_deadline);

        const IDLE_WARP_TIMEOUT: Duration = Duration::from_secs(30);
        let _ = self.panes.trim_idle_text_resources(now, IDLE_WARP_TIMEOUT);
        merge(
            false,
            self.panes.idle_text_resource_deadline(IDLE_WARP_TIMEOUT),
        );

        self.flush_pending_file_drop();

        (changed, earliest)
    }

    pub(crate) fn handle_window_focus(
        &mut self,
        focused: bool,
        host: &mut WinitWindowHost,
        wait: &mut Option<ControlFlowEffect>,
    ) {
        if !focused && self.clear_file_drop_highlight() {
            merge_wait(wait, host.request_frame().wait);
        }
        self.workspace_ui.set_window_active(focused);
        self.set_window_focused(focused);
        merge_wait(wait, host.request_frame().wait);
        if !focused
            && (self.workspace_ui.cancel_palette() || self.cancel_quick_save_on_focus_loss())
        {
            merge_wait(
                wait,
                host.request_focus(&self.workspace_ui.terminal_focus()).wait,
            );
        }
    }

    fn cancel_quick_save_on_focus_loss(&mut self) -> bool {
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
        self.confirmation.clear(&self.workspace_ui);
        self.clear_quick_select();
        self.workspace_ui.set_disconnected(Some(reason));
        let mut wait = None;
        HostEffects::focus_and_frame(self.workspace_ui.disconnect_focus()).apply(host, &mut wait);
        wait
    }

    pub(super) fn restart_server_and_reattach(&mut self, host: &mut WinitWindowHost) -> Result<()> {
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
        );
        host.window().set_title(&self.active_window_title());
        Ok(())
    }
}
