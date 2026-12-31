//! Remote pane GPU/font registry, topology projection, and allocation synchronization.

#[cfg(test)]
mod tests;
mod topology_sync;

use std::collections::HashMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use harbor_app::tab_model::SessionId;
use harbor_app::terminal_view::{RemoteTerminalHandle, TerminalWidgetBridge};
use harbor_app::workspace::WorkspaceUiController;
use harbor_config::{FontSettings, UnfocusedCursorStyle};
use harbor_ipc::protocol::{
    PaneGeometryDto, PaneNodeDto, PaneResizeDto, SessionIdDto, WorkspaceTopologyDto,
};
use harbor_terminal::TerminalSize;
use harbor_terminal::read_model::CellSpan;
use harbor_terminal::render::TerminalGpuAccess;
use harbor_widget::ext::ExternalDrawId;
use harbor_widget::prelude::Rect;
use harbor_widget::winit::SharedGpu;

use self::topology_sync::find_session_for_pane;
pub(super) use super::font_state::FontZoomAction;
use super::font_state::TerminalFontState;
use crate::ipc_client::IpcClient;
use crate::window_helpers::format_window_title;

pub(super) struct PaneAllocationSync {
    pub(super) geometries: Vec<PaneGeometryDto>,
    pub(super) resizes: Vec<PaneResizeDto>,
    pub(super) next_deadline: Option<Instant>,
}

pub(super) enum TerminalUpdateOutcome {
    MissingPane,
    Applied { missing_images: Vec<(u32, u64)> },
    NeedsFullSync(String),
}

struct RemotePaneEntry {
    draw_id: ExternalDrawId,
    bridge: TerminalWidgetBridge,
    remote: RemoteTerminalHandle,
    last_sent_size: Option<TerminalSize>,
    last_sent_at: Option<Instant>,
    pending_resize: Option<(TerminalSize, Instant)>,
    last_sent_geom: Option<(f32, (u32, u32), Rect)>,
}

pub(super) struct RemotePaneRegistry {
    device: wgpu::Device,
    queue: wgpu::Queue,
    format: wgpu::TextureFormat,
    fonts: TerminalFontState,
    unfocused_cursor: UnfocusedCursorStyle,
    backdrop_available: bool,
    topology: WorkspaceTopologyDto,
    panes: HashMap<SessionIdDto, RemotePaneEntry>,
    next_draw_id: u64,
    writer: Arc<Mutex<Option<IpcClient>>>,
    input_gate: Arc<AtomicBool>,
}

impl RemotePaneRegistry {
    pub(super) fn new(
        gpu: &SharedGpu,
        format: wgpu::TextureFormat,
        font_settings: FontSettings,
        initial_scale_factor: f32,
        backdrop_available: bool,
        writer: Arc<Mutex<Option<IpcClient>>>,
        input_gate: Arc<AtomicBool>,
    ) -> Result<Self> {
        Self::from_device_queue(
            gpu.device().clone(),
            gpu.queue().clone(),
            format,
            font_settings,
            initial_scale_factor,
            backdrop_available,
            writer,
            input_gate,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn from_device_queue(
        device: wgpu::Device,
        queue: wgpu::Queue,
        format: wgpu::TextureFormat,
        font_settings: FontSettings,
        initial_scale_factor: f32,
        backdrop_available: bool,
        writer: Arc<Mutex<Option<IpcClient>>>,
        input_gate: Arc<AtomicBool>,
    ) -> Result<Self> {
        let gpu = TerminalGpuAccess::new(&device, &queue, format);
        let fonts = TerminalFontState::new(gpu, font_settings, initial_scale_factor)?;
        Ok(Self {
            device,
            queue,
            format,
            fonts,
            unfocused_cursor: UnfocusedCursorStyle::default(),
            backdrop_available,
            topology: WorkspaceTopologyDto {
                groups: Vec::new(),
                rail_order: Vec::new(),
                tabs: Vec::new(),
                active_tab: None,
                scratchpad: None,
            },
            panes: HashMap::new(),
            next_draw_id: 1,
            writer,
            input_gate,
        })
    }

    pub(super) fn gpu_access(&self) -> TerminalGpuAccess<'_> {
        TerminalGpuAccess::new(&self.device, &self.queue, self.format)
    }

    pub(super) fn is_remote_ssh_session(&self, session_id: SessionIdDto) -> bool {
        fn walk(node: &PaneNodeDto, target: SessionIdDto) -> bool {
            match node {
                PaneNodeDto::Leaf {
                    session_id,
                    is_remote_ssh,
                    ..
                } => *session_id == target && *is_remote_ssh,
                PaneNodeDto::Split { first, second, .. } => {
                    walk(first, target) || walk(second, target)
                }
            }
        }
        self.topology
            .tabs
            .iter()
            .any(|tab| walk(&tab.tree, session_id))
    }

    pub(super) fn backdrop_available(&self) -> bool {
        self.backdrop_available
    }

    pub(super) fn set_backdrop_available(&mut self, available: bool) -> bool {
        if self.backdrop_available == available {
            return false;
        }
        self.backdrop_available = available;
        true
    }

    pub(super) fn alloc_draw_id(&mut self) -> ExternalDrawId {
        let id = ExternalDrawId::new(self.next_draw_id);
        self.next_draw_id += 1;
        id
    }

    fn invalidate_panes_for_font_change(&mut self) {
        for entry in self.panes.values_mut() {
            entry.last_sent_size = None;
            entry.last_sent_at = None;
            entry.pending_resize = None;
            entry.last_sent_geom = None;
            if entry.bridge.has_renderer() {
                entry.remote.mark_dirty();
            }
        }
    }

    pub(super) fn apply_config(&mut self, next_fonts: FontSettings) {
        let gpu = TerminalGpuAccess::new(&self.device, &self.queue, self.format);
        if self.fonts.apply_config(gpu, next_fonts) {
            self.invalidate_panes_for_font_change();
        }
    }

    pub(super) fn set_unfocused_cursor_style(&mut self, style: UnfocusedCursorStyle) {
        if self.unfocused_cursor == style {
            return;
        }
        self.unfocused_cursor = style;
        for entry in self.panes.values() {
            let renderer = entry.bridge.renderer();
            if let Ok(mut guard) = renderer.lock()
                && let Some(pipeline) = guard.as_mut()
            {
                pipeline.set_unfocused_cursor_style(style);
                entry.remote.mark_dirty();
            }
        }
    }

    pub(super) fn apply_font_zoom(&mut self, action: FontZoomAction) -> bool {
        let gpu = TerminalGpuAccess::new(&self.device, &self.queue, self.format);
        let changed = self.fonts.apply_zoom(gpu, action);
        if changed {
            self.invalidate_panes_for_font_change();
        }
        changed
    }

    pub(super) fn sync_scale_factor(&mut self, scale_factor: f32) -> bool {
        let gpu = TerminalGpuAccess::new(&self.device, &self.queue, self.format);
        let changed = self.fonts.apply_scale_factor(gpu, scale_factor);
        if changed {
            self.invalidate_panes_for_font_change();
        }
        changed
    }

    fn active_tab(&self) -> Option<&harbor_ipc::protocol::TabSummaryDto> {
        let active = self.topology.active_tab?;
        self.topology.tabs.iter().find(|t| t.id == active)
    }

    pub(super) fn active_session_id(&self) -> Option<SessionIdDto> {
        let tab = self.active_tab()?;
        find_session_for_pane(&tab.tree, tab.focused_pane)
    }

    pub(super) fn scratchpad_session_id(&self) -> Option<SessionIdDto> {
        self.topology.scratchpad.as_ref().map(|s| s.session_id)
    }

    pub(super) fn target_terminal_session_id(
        &self,
        workspace_ui: &WorkspaceUiController,
    ) -> Option<SessionIdDto> {
        if workspace_ui.scratchpad().is_expanded()
            && let Some(sid) = self.scratchpad_session_id()
        {
            return Some(sid);
        }
        self.active_session_id()
    }

    pub(super) fn active_window_title(&self) -> String {
        if let Some(tab) = self.active_tab() {
            return format_window_title(&tab.title);
        }
        "Harbor".to_owned()
    }

    pub(super) fn active_progress_state(&self) -> harbor_terminal::events::ProgressState {
        self.active_tab()
            .map(|tab| tab.progress)
            .unwrap_or(harbor_terminal::events::ProgressState::Hidden)
    }

    pub(super) fn is_session_live(&self, id: SessionId) -> bool {
        self.active_session_id()
            .is_some_and(|active| active.0 == id.0 && self.panes.contains_key(&active))
    }

    pub(super) fn has_selection(&self, id: &SessionIdDto) -> bool {
        self.panes
            .get(id)
            .is_some_and(|entry| entry.remote.has_selection())
    }

    pub(super) fn input_modes(&self, id: &SessionIdDto) -> harbor_terminal::input::InputModes {
        self.panes
            .get(id)
            .map(|entry| entry.remote.input_modes())
            .unwrap_or_default()
    }

    pub(super) fn apply_terminal_update(
        &self,
        session_id: SessionIdDto,
        update_id: u64,
        projection: harbor_ipc::protocol::TerminalProjectionDto,
        now: Instant,
    ) -> TerminalUpdateOutcome {
        let Some(entry) = self.panes.get(&session_id) else {
            return TerminalUpdateOutcome::MissingPane;
        };
        let prev = entry.remote.latest_snapshot();
        match harbor_ipc::protocol::TerminalProjectionDto::into_projection(
            projection,
            prev.as_deref(),
            now,
        ) {
            Ok((proj, blink)) => {
                let missing_images = entry
                    .remote
                    .take_missing_image_requests(&proj.image_placements);
                entry.remote.apply_projection(update_id, proj, blink);
                TerminalUpdateOutcome::Applied { missing_images }
            }
            Err(err) => TerminalUpdateOutcome::NeedsFullSync(err.to_string()),
        }
    }

    pub(super) fn set_highlight_spans(
        &self,
        session_id: &SessionIdDto,
        spans: Vec<(u64, usize, usize)>,
    ) {
        if let Some(entry) = self.panes.get(session_id) {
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
    }

    pub(super) fn clear_highlight_spans(&self, session_id: &SessionIdDto) {
        if let Some(entry) = self.panes.get(session_id) {
            entry.remote.set_highlight_spans(Vec::new());
        }
    }

    pub(super) fn quick_select_capture(
        &self,
        session_id: SessionIdDto,
    ) -> Option<(Arc<harbor_terminal::TerminalSnapshot>, Rect, usize)> {
        let entry = self.panes.get(&session_id)?;
        let proj = entry.remote.latest_projection()?;
        let sticky_rows = proj.sticky_prompt.as_ref().map_or(0, |h| h.row_count());
        let (_, _, pane_rect) = entry.last_sent_geom?;
        Some((proj.snapshot, pane_rect, sticky_rows))
    }

    pub(super) fn copy_mode_capture(
        &self,
        session_id: SessionIdDto,
    ) -> Option<(
        Arc<harbor_terminal::TerminalSnapshot>,
        Rect,
        Option<harbor_terminal::snapshot::CopyModeProjection>,
    )> {
        let entry = self.panes.get(&session_id)?;
        let proj = entry.remote.latest_projection()?;
        let (_, _, pane_rect) = entry.last_sent_geom?;
        Some((proj.snapshot, pane_rect, proj.copy_mode))
    }

    pub(super) fn set_quick_select_overlay(
        &self,
        session_id: SessionIdDto,
        spans: Vec<CellSpan>,
        cells: Vec<harbor_terminal::ext::QuickSelectHintCell>,
    ) {
        if let Some(entry) = self.panes.get(&session_id) {
            entry.remote.set_quick_select_overlay(spans, cells);
        }
    }

    pub(super) fn clear_all_quick_select_overlays(&self) {
        for entry in self.panes.values() {
            entry
                .remote
                .set_quick_select_overlay(Vec::new(), Vec::new());
        }
    }

    pub(super) fn apply_image_data(
        &self,
        session_id: SessionIdDto,
        image_id: u32,
        image_revision: u64,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> bool {
        let Some(entry) = self.panes.get(&session_id) else {
            return false;
        };
        entry
            .remote
            .upsert_image(image_id, image_revision, width, height, rgba)
    }

    pub(super) fn evict_images(&self, session_id: SessionIdDto, image_ids: &[u32]) -> bool {
        let Some(entry) = self.panes.get(&session_id) else {
            return false;
        };
        entry.remote.evict_images(image_ids)
    }

    pub(super) fn clear_all_images(&self) {
        for entry in self.panes.values() {
            entry.remote.clear_images();
            entry.bridge.detach_renderer();
        }
    }

    pub(super) fn trim_image_cache(&self, max_bytes: usize) -> usize {
        self.fonts.shared_resources.trim_image_cache(max_bytes)
    }

    pub(super) fn trim_idle_text_resources(&self, now: Instant, max_idle: Duration) -> bool {
        self.fonts
            .shared_resources
            .trim_idle_resources(now, max_idle)
    }

    pub(super) fn idle_text_resource_deadline(&self, max_idle: Duration) -> Option<Instant> {
        self.fonts.shared_resources.idle_resource_deadline(max_idle)
    }

    pub(super) fn collect_missing_image_requests(&self) -> Vec<(SessionIdDto, u32, u64)> {
        let mut requests = Vec::new();
        for (&session_id, entry) in &self.panes {
            if let Some(proj) = entry.remote.latest_projection() {
                for (image_id, image_revision) in entry
                    .remote
                    .take_missing_image_requests(&proj.image_placements)
                {
                    requests.push((session_id, image_id, image_revision));
                }
            }
        }
        requests
    }
}
