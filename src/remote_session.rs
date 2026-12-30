//! Thin frontend session proxy synchronizing workspace/terminal state over `harbor-ipc`.

mod commands;
mod convert;
mod ipc_slot;
mod pane_registry;

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant, SystemTime};

use anyhow::Result;
use harbor_app::command::resolve_keybindings;
use harbor_app::tab_manager::{PaneId, SessionId};
use harbor_app::workspace::WorkspaceUiController;
use harbor_config::{FontSettings, UiFontSettings};
use harbor_ipc::endpoint::PipeEndpoint;
use harbor_ipc::protocol::{
    ClientMessage, ConfigUpdateDto, HostEffectDto, PaneIdDto, SearchOptionsDto, SearchScopeDto,
    SearchStatusDto, ServerMessage, SessionIdDto, SessionSearchSpansDto, TerminalProjectionDto,
    UpdateChannelDto, UpdateConfirmationDto, UpdatePackageKindDto, WorkspaceTopologyDto,
};

const SEARCH_BUSY_DELAY: Duration = Duration::from_millis(200);
use harbor_widget::effects::ControlFlowEffect;
use harbor_widget::layout::Point;
use harbor_widget::winit::{SharedGpu, WinitWindowHost};
use winit::event_loop::{ActiveEventLoop, EventLoopProxy};

use crate::effects::merge_wait;
use crate::event::AppEvent;
use crate::ipc_client::PendingIpcConnection;
use crate::window_helpers::logical_window_width;
use ipc_slot::IpcSessionSlot;
use pane_registry::RemotePaneRegistry;

/// Coalesced same-pump external file drop batch waiting to be flushed over IPC.
#[derive(Clone, Debug, Eq, PartialEq)]
struct PendingFileDrop {
    pane_id: PaneIdDto,
    paths: Vec<String>,
}

/// Pure, unit-testable state machine for external file drag-and-drop coalescing and gating.
#[derive(Default)]
struct FileDropState {
    pending: Option<PendingFileDrop>,
}

impl FileDropState {
    fn hover(
        &self,
        blocked: bool,
        target: Option<PaneId>,
        pane_drag: &harbor_app::pane_drag::PaneDragController,
    ) -> bool {
        let next = if blocked { None } else { target };
        pane_drag.set_file_drop_pane(next)
    }

    fn cancel(&mut self, pane_drag: &harbor_app::pane_drag::PaneDragController) -> bool {
        self.pending = None;
        pane_drag.set_file_drop_pane(None)
    }

    fn drop_file(
        &mut self,
        blocked: bool,
        target: Option<PaneId>,
        path: PathBuf,
        pane_drag: &harbor_app::pane_drag::PaneDragController,
    ) -> bool {
        let highlight_changed = pane_drag.set_file_drop_pane(None);
        if blocked {
            self.pending = None;
            return highlight_changed;
        }
        let path_str = path.to_string_lossy().into_owned();
        if let Some(pending) = &mut self.pending {
            pending.paths.push(path_str);
            return highlight_changed;
        }
        let Some(PaneId(pane_raw)) = target else {
            return highlight_changed;
        };
        self.pending = Some(PendingFileDrop {
            pane_id: PaneIdDto(pane_raw),
            paths: vec![path_str],
        });
        highlight_changed
    }

    fn take_batch(&mut self) -> Option<PendingFileDrop> {
        let batch = self.pending.take()?;
        (!batch.paths.is_empty()).then_some(batch)
    }
}

fn format_update_confirmation(dto: &UpdateConfirmationDto) -> (String, String, &'static str) {
    let channel_name = |c: UpdateChannelDto| match c {
        UpdateChannelDto::Stable => "stable",
        UpdateChannelDto::Nightly => "nightly",
    };
    let current_ch = dto
        .summary
        .current_channel
        .map(channel_name)
        .unwrap_or("dev");
    let target_ch = channel_name(dto.summary.target_channel);
    let pkg_label = match dto.package_kind {
        UpdatePackageKindDto::MsiPerUser => "MSI (current-user scope)",
        UpdatePackageKindDto::MsiPerMachine => "MSI (all-users scope)",
        UpdatePackageKindDto::PortableZip => "Portable ZIP (harbor.portable)",
    };
    let title = if dto.summary.is_msi_downgrade {
        format!(
            "Downgrade Harbor to {} ({})?",
            dto.summary.target_display_version, target_ch
        )
    } else if dto.summary.is_channel_switch {
        format!(
            "Switch Harbor to {} ({})?",
            dto.summary.target_display_version, target_ch
        )
    } else {
        format!(
            "Update Harbor to {} ({})?",
            dto.summary.target_display_version, target_ch
        )
    };
    let size_mb = (dto.package_size as f64) / (1024.0 * 1024.0);
    let mut lines = vec![
        format!(
            "Current: {} ({current_ch})",
            dto.summary.current_display_version
        ),
        format!(
            "Target:  {} ({target_ch})",
            dto.summary.target_display_version
        ),
        format!("Package: {} ({pkg_label})", dto.package_name),
        format!("Size:    {size_mb:.2} MiB ({} bytes)", dto.package_size),
        format!("SHA-256: {} (verified before apply)", dto.expected_sha256),
        if dto.restore_session_enabled {
            format!(
                "Active sessions: {} (will close on restart; session restore is enabled)",
                dto.active_session_count
            )
        } else {
            format!(
                "Active sessions: {} (will close on restart)",
                dto.active_session_count
            )
        },
    ];
    if dto.summary.is_msi_downgrade {
        lines.push(String::new());
        lines.push(
            "Warning: Target stable version is lower than the installed nightly MSI. Harbor will uninstall the current MSI and immediately install the target stable MSI in the same scope and directory while preserving ~/.harbor/config.toml."
                .to_owned(),
        );
    }
    if let Some(pinned) = dto.config_pinned_channel {
        lines.push(String::new());
        lines.push(format!(
            "Note: config.toml pins [update].channel = \"{}\". Future restarts will follow config.toml unless changed or set back to \"auto\".",
            channel_name(pinned)
        ));
    }
    let confirm_label = if dto.summary.is_msi_downgrade {
        "Downgrade & Restart"
    } else {
        "Download & Update"
    };
    (title, lines.join("\n"), confirm_label)
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum SearchTarget {
    Main,
    Scratchpad,
}

/// Frontend proxy owning `TerminalRenderPipeline`s and IPC transport without local PTYs.
pub(crate) struct RemoteSessionCoordinator {
    ipc: IpcSessionSlot,
    panes: RemotePaneRegistry,
    pub(crate) workspace_ui: WorkspaceUiController,
    ui_fonts: UiFontSettings,
    paste: PasteState,
    editor: EditorState,
    config_diagnostics: Vec<crate::diagnostics::DiagnosticConfigNotice>,
    search: RemoteSearchState,
    scratchpad_search: RemoteSearchState,
    file_drop: FileDropState,
    pending_update_confirmation: Option<(u64, u64)>,
}

fn font_settings_from_dto(config: &ConfigUpdateDto) -> FontSettings {
    FontSettings {
        family: config.font_family.clone(),
        size: config.font_size,
        fallback: config.font_fallback.clone(),
        ui: UiFontSettings {
            family: config.ui_font_family.clone(),
            size: config.ui_font_size,
            fallback: config.ui_font_fallback.clone(),
        },
    }
}

struct PasteState {
    confirmation: PasteConfirmationState,
    image_path: bool,
    clipboard_images_dir: PathBuf,
}

struct EditorState {
    settings: Option<harbor_config::EditorSettings>,
    snapshots_dir: PathBuf,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum SearchBusyState {
    #[default]
    Idle,
    Pending(Instant),
    Published,
}

#[derive(Default)]
struct RemoteSearchState {
    highlighted_sessions: HashSet<SessionIdDto>,
    busy: SearchBusyState,
    last_total: usize,
    last_active_index: Option<usize>,
    pending_navigation: bool,
}

impl RemoteSearchState {
    fn format_position(active_index: Option<usize>, total: usize) -> String {
        if total == 0 {
            "No Result".to_owned()
        } else {
            let idx = active_index.map_or_else(|| "—".to_owned(), |i| (i + 1).to_string());
            format!("{idx} / {total}")
        }
    }

    fn format_searching_label(active_index: Option<usize>, total: usize) -> String {
        if total > 0 {
            format!(
                "Searching… · {}",
                Self::format_position(active_index, total)
            )
        } else {
            "Searching…".to_owned()
        }
    }

    fn clear(&mut self) -> Vec<SessionIdDto> {
        let stale = self.highlighted_sessions.drain().collect();
        self.busy = SearchBusyState::Idle;
        self.last_total = 0;
        self.last_active_index = None;
        stale
    }

    /// Returns `(published_label, next_deadline)`. Transitions `Pending -> Published`
    /// once the delay elapses so repeated timer ticks do not re-publish `"Searching…"`.
    fn advance_busy_timer(&mut self, now: Instant) -> (Option<String>, Option<Instant>) {
        let SearchBusyState::Pending(since) = self.busy else {
            return (None, None);
        };
        let deadline = since + SEARCH_BUSY_DELAY;
        if now >= deadline {
            self.busy = SearchBusyState::Published;
            let label = Self::format_searching_label(self.last_active_index, self.last_total);
            (Some(label), None)
        } else {
            (None, Some(deadline))
        }
    }

    fn apply_matches(
        &mut self,
        status: SearchStatusDto,
        active_index: Option<usize>,
        total: usize,
        next_sessions: HashSet<SessionIdDto>,
        now: Instant,
    ) -> (Vec<SessionIdDto>, String) {
        let stale = self
            .highlighted_sessions
            .difference(&next_sessions)
            .copied()
            .collect();
        self.highlighted_sessions = next_sessions;
        self.last_total = total;
        self.last_active_index = active_index;

        let label = match status {
            SearchStatusDto::InvalidRegex => {
                self.busy = SearchBusyState::Idle;
                "Invalid regex".to_owned()
            }
            SearchStatusDto::RegexTooLarge => {
                self.busy = SearchBusyState::Idle;
                "Regex too large".to_owned()
            }
            SearchStatusDto::TooLong => {
                self.busy = SearchBusyState::Idle;
                "Query exceeds 128 UTF-8 bytes".to_owned()
            }
            SearchStatusDto::Searching => match self.busy {
                SearchBusyState::Published => Self::format_searching_label(active_index, total),
                SearchBusyState::Pending(since)
                    if now.saturating_duration_since(since) >= SEARCH_BUSY_DELAY =>
                {
                    self.busy = SearchBusyState::Published;
                    Self::format_searching_label(active_index, total)
                }
                SearchBusyState::Pending(_) => Self::format_position(active_index, total),
                SearchBusyState::Idle => {
                    self.busy = SearchBusyState::Pending(now);
                    Self::format_position(active_index, total)
                }
            },
            SearchStatusDto::Partial => {
                self.busy = SearchBusyState::Idle;
                if total == 0 {
                    "partial/limited · 0".to_owned()
                } else {
                    format!(
                        "partial/limited · {}",
                        Self::format_position(active_index, total)
                    )
                }
            }
            SearchStatusDto::Idle | SearchStatusDto::Complete => {
                self.busy = SearchBusyState::Idle;
                Self::format_position(active_index, total)
            }
        };
        (stale, label)
    }
}

/// Declarative host side effects returned by IPC message and command handlers.
#[derive(Default)]
pub(super) struct HostEffects {
    focus: Option<harbor_widget::FocusHandle>,
    invalidate_external: bool,
    notify_external_surface: bool,
    request_frame: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HostEffectStep {
    RequestFocus(harbor_widget::FocusHandle),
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

    fn focus_and_frame(focus: harbor_widget::FocusHandle) -> Self {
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
        let font_settings = font_settings_from_dto(&initial.config);
        let ui_fonts = font_settings.ui.clone();
        let paste_confirmation = PasteConfirmationState::new();
        let panes = RemotePaneRegistry::new(
            &gpu,
            format,
            font_settings,
            scale_factor,
            backdrop_available,
            ipc.writer_handle(),
            paste_confirmation.input_gate(),
        )?;

        let mut coordinator = Self {
            ipc,
            panes,
            workspace_ui: WorkspaceUiController::new(Vec::new(), None, logical_width),
            ui_fonts,
            paste: PasteState {
                confirmation: paste_confirmation,
                image_path: initial.config.paste_image_path,
                clipboard_images_dir,
            },
            editor: EditorState {
                settings: initial.config.editor.clone(),
                snapshots_dir: editor_snapshots_dir,
            },
            config_diagnostics: Vec::new(),
            search: RemoteSearchState::default(),
            scratchpad_search: RemoteSearchState::default(),
            file_drop: FileDropState::default(),
            pending_update_confirmation: None,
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
        self.paste.confirmation.is_blocked() || self.workspace_ui.confirmation_is_open()
    }

    pub(super) fn config_diagnostics_snapshot(
        &self,
    ) -> Vec<crate::diagnostics::DiagnosticConfigNotice> {
        self.config_diagnostics.clone()
    }

    pub(crate) fn detach_and_close(&mut self) {
        self.paste.confirmation.clear(&self.workspace_ui);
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

    pub(crate) fn idle_text_resource_deadline(&self, max_idle: Duration) -> Option<Instant> {
        self.panes.idle_text_resource_deadline(max_idle)
    }

    fn apply_workspace_snapshot(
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
        self.paste.confirmation.clear(&self.workspace_ui);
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
        let next_fonts = font_settings_from_dto(config);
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
                .map(|(_, m)| m.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            self.workspace_ui.publish_configuration_notice(
                harbor_app::notifications::ConfigurationNoticeSource::Reload,
                Some(text),
            );
        }
        resolved.keybindings
    }

    pub(crate) fn active_window_title(&self) -> String {
        self.panes.active_window_title()
    }

    pub(crate) fn active_progress_state(&self) -> harbor_terminal::events::ProgressState {
        self.panes.active_progress_state()
    }

    fn is_file_drop_blocked(&self) -> bool {
        self.paste.confirmation.is_blocked() || self.workspace_ui.popup_is_open()
    }

    pub(crate) fn clear_file_drop_highlight(&mut self) -> bool {
        self.file_drop.cancel(self.workspace_ui.pane_drag())
    }

    pub(crate) fn handle_hovered_file(&mut self, pos: Option<Point>) -> bool {
        let target = pos.and_then(|p| self.workspace_ui.pane_drag().pane_at_point(p));
        self.file_drop.hover(
            self.is_file_drop_blocked(),
            target,
            self.workspace_ui.pane_drag(),
        )
    }

    pub(crate) fn handle_hovered_file_cancelled(&mut self) -> bool {
        self.clear_file_drop_highlight()
    }

    pub(crate) fn handle_dropped_file(&mut self, pos: Option<Point>, path: PathBuf) -> bool {
        let target = pos.and_then(|p| self.workspace_ui.pane_drag().pane_at_point(p));
        self.file_drop.drop_file(
            self.is_file_drop_blocked(),
            target,
            path,
            self.workspace_ui.pane_drag(),
        )
    }

    pub(crate) fn flush_pending_file_drop(&mut self) -> bool {
        let Some(batch) = self.file_drop.take_batch() else {
            return false;
        };
        self.ipc.send(&ClientMessage::DropPaths {
            pane_id: batch.pane_id,
            paths: batch.paths,
        });
        true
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

    pub(crate) fn sync_pane_allocations(&mut self, host: &WinitWindowHost) -> Option<Instant> {
        self.panes
            .sync_pane_allocations(&self.workspace_ui, host, &self.ipc)
    }

    fn search_state_mut(&mut self, target: SearchTarget) -> &mut RemoteSearchState {
        match target {
            SearchTarget::Main => &mut self.search,
            SearchTarget::Scratchpad => &mut self.scratchpad_search,
        }
    }

    fn publish_search_status(&self, target: SearchTarget, label: &str) {
        match target {
            SearchTarget::Main => self.workspace_ui.publish_search_status(label),
            SearchTarget::Scratchpad => self.workspace_ui.scratchpad().publish_search_status(label),
        }
    }

    pub(crate) fn advance_timers(&mut self, now: Instant) -> (bool, Option<Instant>) {
        let mut changed = false;
        let mut earliest: Option<Instant> = None;

        for target in [SearchTarget::Main, SearchTarget::Scratchpad] {
            let (label, deadline) = self.search_state_mut(target).advance_busy_timer(now);
            if let Some(label) = label {
                self.publish_search_status(target, &label);
                changed = true;
            }
            if let Some(d) = deadline {
                earliest = Some(earliest.map_or(d, |cur| cur.min(d)));
            }
        }

        (changed, earliest)
    }

    pub(super) fn clear_search_highlights(&mut self, target: SearchTarget) {
        let cleared = self.search_state_mut(target).clear();
        for sid in cleared {
            self.panes.clear_highlight_spans(&sid);
        }
    }

    pub(super) fn cancel_scratchpad_search(&mut self) {
        self.clear_search_highlights(SearchTarget::Scratchpad);
        if let Some(sp_sid) = self.panes.scratchpad_session_id() {
            self.panes.clear_highlight_spans(&sp_sid);
            self.ipc.send(&ClientMessage::SearchQuery {
                session_id: sp_sid,
                query: None,
                options: SearchOptionsDto::default(),
                scope: SearchScopeDto::CurrentPane,
                step: None,
            });
        }
        self.workspace_ui.scratchpad().close_search();
    }

    fn apply_search_matches(
        &mut self,
        target: SearchTarget,
        status: SearchStatusDto,
        active_index: Option<usize>,
        total: usize,
        session_spans: Vec<SessionSearchSpansDto>,
        now: Instant,
    ) {
        let mut next_sessions = HashSet::with_capacity(session_spans.len());
        for entry in session_spans {
            next_sessions.insert(entry.session_id);
            self.panes
                .set_highlight_spans(&entry.session_id, entry.spans);
        }
        let (stale_sessions, label) = self.search_state_mut(target).apply_matches(
            status,
            active_index,
            total,
            next_sessions,
            now,
        );
        for stale in stale_sessions {
            self.panes.clear_highlight_spans(&stale);
        }
        self.publish_search_status(target, &label);
    }

    pub(super) fn send_current_search_query(
        &mut self,
        target: SearchTarget,
        step: Option<harbor_ipc::protocol::SearchStepDto>,
    ) {
        let (source, query, options, ipc_scope, fallback_session) = match target {
            SearchTarget::Main => {
                let Some((source, query)) = self.workspace_ui.search_query() else {
                    return;
                };
                let Some((options, scope)) = self.workspace_ui.search_options() else {
                    return;
                };
                (
                    source,
                    query,
                    options,
                    convert::search_scope_to_dto(scope),
                    self.panes.active_session_id(),
                )
            }
            SearchTarget::Scratchpad => {
                let Some((source, query)) = self.workspace_ui.scratchpad().search_query() else {
                    return;
                };
                let Some(options) = self.workspace_ui.scratchpad().search_options() else {
                    return;
                };
                (
                    source,
                    query,
                    options,
                    SearchScopeDto::CurrentPane,
                    self.panes.scratchpad_session_id(),
                )
            }
        };
        if query.is_empty() {
            self.clear_search_highlights(target);
            self.publish_search_status(target, "No Result");
        }
        let target_session = fallback_session.unwrap_or(SessionIdDto(source.0));
        self.ipc.send(&ClientMessage::SearchQuery {
            session_id: target_session,
            query: (!query.is_empty()).then_some(query),
            options: SearchOptionsDto {
                case_sensitive: options.case_sensitive,
                regex: options.regex,
            },
            scope: ipc_scope,
            step,
        });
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
                let preserve_search =
                    self.search.pending_navigation && self.workspace_ui.search_query().is_some();
                self.search.pending_navigation = false;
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
                if preserve_search && let Some(active) = self.panes.active_session_id() {
                    self.workspace_ui
                        .retarget_search_source(SessionId(active.0));
                }
                host.window().set_title(&self.active_window_title());
                let focus = if sp_sync.became_expanded {
                    Some(self.workspace_ui.scratchpad().focus_handle())
                } else if sp_sync.closed_or_lost {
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
                            effects = HostEffects::external_surface();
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
                    effects = HostEffects::frame();
                }
                HostEffectDto::UpdateNotice {
                    is_error: _,
                    message,
                } => {
                    self.workspace_ui.publish_configuration_notice(
                        harbor_app::notifications::ConfigurationNoticeSource::Update,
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
                            harbor_app::notifications::ConfigurationNoticeSource::Operation,
                            Some(err.to_string()),
                        );
                        effects = HostEffects::frame();
                    }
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
                                source: harbor_app::tab_manager::SessionId(draft.session_id.0),
                                launch: draft.launch,
                                project: draft.project,
                            });
                        effects = HostEffects::focus_and_frame(focus);
                    }
                }
                Err(err) => {
                    self.workspace_ui.publish_configuration_notice(
                        harbor_app::notifications::ConfigurationNoticeSource::QuickSave,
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
                let (title, preview, confirm_label) = format_update_confirmation(&dto);
                let req = harbor_app::confirmation::ConfirmationRequest::update(
                    title,
                    preview,
                    confirm_label,
                );
                let (ui_gen, focus) = self.workspace_ui.open_confirmation(req);
                self.pending_update_confirmation = Some((ui_gen, dto.generation));
                effects = HostEffects::focus_and_frame(focus);
            }
        }
        effects.apply(host, &mut wait);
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
        self.paste.confirmation.clear(&self.workspace_ui);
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
    fn file_drop_state_coalesces_batches_gates_modals_and_clears_highlights() {
        let drag = harbor_app::pane_drag::PaneDragController::new();
        let mut state = FileDropState::default();

        // 1. Hover sets highlight when unblocked, clears when blocked or outside panes.
        assert!(state.hover(false, Some(PaneId(2)), &drag));
        assert_eq!(*drag.file_drop_pane().read(), Some(PaneId(2)));
        assert!(state.hover(true, Some(PaneId(2)), &drag));
        assert_eq!(*drag.file_drop_pane().read(), None);
        assert!(state.hover(false, Some(PaneId(1)), &drag));
        assert!(state.hover(false, None, &drag));
        assert_eq!(*drag.file_drop_pane().read(), None);

        // 2. Modal-blocked and outside-pane drops produce no batch.
        assert!(!state.drop_file(true, Some(PaneId(2)), PathBuf::from(r"C:\a.txt"), &drag));
        assert_eq!(state.take_batch(), None);
        assert!(!state.drop_file(false, None, PathBuf::from(r"C:\a.txt"), &drag));
        assert_eq!(state.take_batch(), None);

        // 3. Same-pump multi-file drops coalesce onto the initial target pane and clear highlight.
        assert!(state.hover(false, Some(PaneId(2)), &drag));
        assert!(state.drop_file(false, Some(PaneId(2)), PathBuf::from(r"C:\a b.txt"), &drag));
        assert_eq!(*drag.file_drop_pane().read(), None);
        assert!(!state.drop_file(false, Some(PaneId(1)), PathBuf::from(r"C:\c.txt"), &drag));
        assert_eq!(
            state.take_batch(),
            Some(PendingFileDrop {
                pane_id: PaneIdDto(2),
                paths: vec![r"C:\a b.txt".to_owned(), r"C:\c.txt".to_owned()],
            })
        );
        assert_eq!(state.take_batch(), None);

        // 4. Cancel clears highlight and drops any pending batch.
        state.hover(false, Some(PaneId(3)), &drag);
        state.drop_file(false, Some(PaneId(3)), PathBuf::from(r"C:\d.txt"), &drag);
        state.hover(false, Some(PaneId(3)), &drag);
        assert!(state.cancel(&drag));
        assert_eq!(*drag.file_drop_pane().read(), None);
        assert_eq!(state.take_batch(), None);
    }

    #[test]
    fn system_font_reload_updates_text_metrics_without_gpu() {
        let small = harbor_terminal::render::load_system_fonts(&FontSettings {
            family: None,
            size: 12.0,
            ..FontSettings::default()
        })
        .expect("load 12pt fonts");
        let large = harbor_terminal::render::load_system_fonts(&FontSettings {
            family: None,
            size: 24.0,
            ..FontSettings::default()
        })
        .expect("load 24pt fonts");
        let m1 = harbor_terminal::render::TextMetrics::from_font_metrics(small.font_metrics());
        let m2 = harbor_terminal::render::TextMetrics::from_font_metrics(large.font_metrics());
        assert!(m2.line_height > m1.line_height);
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

    #[test]
    fn host_effects_apply_in_order_requests_focus_before_invalidate_external() {
        let focus = harbor_widget::FocusHandle::new();
        let mut steps = Vec::new();
        let effects = HostEffects {
            focus: Some(focus),
            invalidate_external: true,
            request_frame: true,
            ..HostEffects::default()
        };
        effects.apply_in_order(|step| steps.push(step));
        assert_eq!(
            steps,
            [
                HostEffectStep::RequestFocus(focus),
                HostEffectStep::InvalidateExternal,
                HostEffectStep::RequestFrame,
            ]
        );
    }

    #[test]
    fn remote_search_state_publishes_busy_status_once_per_delay_window() {
        let start = Instant::now();
        let mut search = RemoteSearchState::default();

        let (_, label) =
            search.apply_matches(SearchStatusDto::Searching, None, 0, HashSet::new(), start);
        assert_eq!(label, "No Result");
        assert_eq!(search.busy, SearchBusyState::Pending(start));

        let (busy, next_deadline) = search.advance_busy_timer(start + Duration::from_millis(50));
        assert_eq!(busy, None);
        assert_eq!(next_deadline, Some(start + SEARCH_BUSY_DELAY));

        let (busy, next_deadline) = search.advance_busy_timer(start + SEARCH_BUSY_DELAY);
        assert_eq!(busy.as_deref(), Some("Searching…"));
        assert_eq!(next_deadline, None);
        assert_eq!(search.busy, SearchBusyState::Published);

        // Subsequent timer ticks must not re-publish "Searching…".
        let (busy, next_deadline) = search.advance_busy_timer(start + Duration::from_secs(1));
        assert_eq!(busy, None);
        assert_eq!(next_deadline, None);

        // Completion resets the state to Idle.
        let (_, label) = search.apply_matches(
            SearchStatusDto::Complete,
            Some(0),
            2,
            HashSet::new(),
            start + Duration::from_secs(2),
        );
        assert_eq!(label, "1 / 2");
        assert_eq!(search.busy, SearchBusyState::Idle);
    }
}
