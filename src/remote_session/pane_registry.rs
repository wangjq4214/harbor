//! Remote pane GPU/font registry, topology projection, and allocation synchronization.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use harbor_app::pane_layout::PaneLayout;
use harbor_app::tab_manager::{
    PaneBinding, PaneId, RailItem, SessionId, TabGroupId, TabGroupSnapshot, TabId, TabSnapshot,
};
use harbor_app::terminal_view::{
    RemoteTerminalHandle, TerminalWidgetBridge, terminal_target_and_size,
};
use harbor_app::workspace::WorkspaceUiController;
use harbor_config::{FONT_SIZE_MAX, FONT_SIZE_MIN, FontSettings};
use harbor_ipc::protocol::{
    ClientMessage, PaneGeometryDto, PaneIdDto, PaneNodeDto, PaneResizeDto, RailItemDto,
    SessionIdDto, SessionSnapshotDto, SplitAxisDto, WorkspaceTopologyDto,
};
use harbor_terminal::{
    SharedTerminalRenderResources, Terminal, TerminalEvent, TerminalGpuAccess, TerminalProjection,
    TerminalRenderPipeline, TerminalSize, TextMetrics, load_system_fonts, read_model::CellSpan,
};
use harbor_widget::scene::primitive::ExternalDrawId;
use harbor_widget::winit::{SharedGpu, WinitWindowHost};
use harbor_widget::{SplitAxis, SplitController};

use super::ipc_slot::{IpcSessionSlot, send_via_slot};
use crate::ipc_client::IpcClient;
use crate::window_helpers::format_window_title;

const RESIZE_DEBOUNCE: Duration = Duration::from_millis(65);
const FONT_ZOOM_STEP: f32 = 2.0;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum FontZoomAction {
    In,
    Out,
    Reset,
}

pub(super) fn next_zoom_font_size(
    current: f32,
    baseline: f32,
    action: FontZoomAction,
) -> Option<f32> {
    let target = match action {
        FontZoomAction::In => (current + FONT_ZOOM_STEP).clamp(FONT_SIZE_MIN, FONT_SIZE_MAX),
        FontZoomAction::Out => (current - FONT_ZOOM_STEP).clamp(FONT_SIZE_MIN, FONT_SIZE_MAX),
        FontZoomAction::Reset => baseline.clamp(FONT_SIZE_MIN, FONT_SIZE_MAX),
    };
    ((target - current).abs() > f32::EPSILON).then_some(target)
}

pub(super) struct RemotePaneEntry {
    pub(super) draw_id: ExternalDrawId,
    pub(super) bridge: TerminalWidgetBridge,
    pub(super) remote: RemoteTerminalHandle,
    last_sent_size: Option<TerminalSize>,
    pending_resize: Option<(TerminalSize, Instant)>,
    last_sent_geom: Option<(f32, (u32, u32), harbor_widget::layout::Rect)>,
}

fn plan_pane_resize(
    last_sent: &mut Option<TerminalSize>,
    pending: &mut Option<(TerminalSize, Instant)>,
    target: TerminalSize,
    now: Instant,
) -> (bool, Option<Instant>) {
    if last_sent.is_none() {
        *last_sent = Some(target);
        *pending = None;
        return (true, None);
    }
    if *last_sent == Some(target) {
        *pending = None;
        return (false, None);
    }
    if let Some((pending_size, deadline)) = *pending
        && pending_size == target
    {
        if now >= deadline {
            *last_sent = Some(target);
            *pending = None;
            return (true, None);
        }
        return (false, Some(deadline));
    }
    let deadline = now + RESIZE_DEBOUNCE;
    *pending = Some((target, deadline));
    (false, Some(deadline))
}

struct TerminalFontState {
    configured: FontSettings,
    effective: FontSettings,
    runtime_size: Option<f32>,
    shared_resources: SharedTerminalRenderResources,
}

impl TerminalFontState {
    fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        font_settings: FontSettings,
    ) -> Result<Self> {
        let fonts = load_system_fonts(&font_settings)?;
        let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
        let gpu = TerminalGpuAccess::new(device, queue, format);
        let shared_resources = SharedTerminalRenderResources::new(gpu, fonts, metrics)?;
        Ok(Self {
            configured: font_settings.clone(),
            effective: font_settings,
            runtime_size: None,
            shared_resources,
        })
    }

    fn metrics(&self) -> TextMetrics {
        self.shared_resources.metrics()
    }

    fn apply_config(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        next_fonts: FontSettings,
    ) -> bool {
        self.configured = next_fonts.clone();
        self.runtime_size = None;
        self.apply_effective(device, queue, format, next_fonts)
    }

    fn apply_zoom(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        action: FontZoomAction,
    ) -> bool {
        let Some(target_size) =
            next_zoom_font_size(self.effective.size, self.configured.size, action)
        else {
            if matches!(action, FontZoomAction::Reset) {
                self.runtime_size = None;
            }
            return false;
        };
        let next_fonts = FontSettings {
            family: self.configured.family.clone(),
            size: target_size,
        };
        if !self.apply_effective(device, queue, format, next_fonts) {
            return false;
        }
        self.runtime_size = match action {
            FontZoomAction::Reset => None,
            FontZoomAction::In | FontZoomAction::Out => Some(target_size),
        };
        true
    }

    fn apply_effective(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        next_fonts: FontSettings,
    ) -> bool {
        if next_fonts == self.effective {
            return false;
        }
        let fonts = match load_system_fonts(&next_fonts) {
            Ok(fonts) => fonts,
            Err(err) => {
                tracing::warn!(%err, "failed to load updated terminal fonts");
                return false;
            }
        };
        let gpu = TerminalGpuAccess::new(device, queue, format);
        let candidate = match self.shared_resources.prepare_font_swap(gpu, fonts) {
            Ok(candidate) => candidate,
            Err(err) => {
                tracing::warn!(%err, "failed to prepare updated shared terminal fonts");
                return false;
            }
        };
        self.shared_resources.commit_font_swap(candidate);
        self.effective = next_fonts;
        true
    }
}

pub(super) struct RemotePaneRegistry {
    device: wgpu::Device,
    queue: wgpu::Queue,
    format: wgpu::TextureFormat,
    fonts: TerminalFontState,
    backdrop_available: bool,
    topology: WorkspaceTopologyDto,
    panes: HashMap<SessionIdDto, RemotePaneEntry>,
    next_draw_id: u64,
    writer: Arc<Mutex<Option<IpcClient>>>,
    input_gate: Arc<AtomicBool>,
}

impl RemotePaneRegistry {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        gpu: &SharedGpu,
        format: wgpu::TextureFormat,
        font_settings: FontSettings,
        backdrop_available: bool,
        topology: WorkspaceTopologyDto,
        writer: Arc<Mutex<Option<IpcClient>>>,
        input_gate: Arc<AtomicBool>,
    ) -> Result<Self> {
        Self::from_device_queue(
            gpu.device().clone(),
            gpu.queue().clone(),
            format,
            font_settings,
            backdrop_available,
            topology,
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
        backdrop_available: bool,
        topology: WorkspaceTopologyDto,
        writer: Arc<Mutex<Option<IpcClient>>>,
        input_gate: Arc<AtomicBool>,
    ) -> Result<Self> {
        let fonts = TerminalFontState::new(&device, &queue, format, font_settings)?;
        Ok(Self {
            device,
            queue,
            format,
            fonts,
            backdrop_available,
            topology,
            panes: HashMap::new(),
            next_draw_id: 1,
            writer,
            input_gate,
        })
    }

    #[cfg(test)]
    pub(super) fn metrics(&self) -> TextMetrics {
        self.fonts.metrics()
    }

    #[cfg(test)]
    pub(super) fn font_size(&self) -> f32 {
        self.fonts.effective.size
    }

    #[cfg(test)]
    pub(super) fn runtime_font_size(&self) -> Option<f32> {
        self.fonts.runtime_size
    }

    #[cfg(test)]
    pub(super) fn attached_renderer_count(&self) -> usize {
        self.panes
            .values()
            .filter(|entry| entry.bridge.has_renderer())
            .count()
    }

    #[cfg(test)]
    pub(super) fn has_renderer(&self, session_id: SessionIdDto) -> bool {
        self.panes
            .get(&session_id)
            .is_some_and(|entry| entry.bridge.has_renderer())
    }

    #[cfg(test)]
    pub(super) fn shared_resources(&self) -> &SharedTerminalRenderResources {
        &self.fonts.shared_resources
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

    fn alloc_draw_id(&mut self) -> ExternalDrawId {
        let id = ExternalDrawId::new(self.next_draw_id);
        self.next_draw_id += 1;
        id
    }

    fn invalidate_panes_for_font_change(&mut self) {
        for entry in self.panes.values_mut() {
            entry.last_sent_size = None;
            entry.pending_resize = None;
            entry.last_sent_geom = None;
            if entry.bridge.has_renderer() {
                entry.remote.mark_dirty();
            }
        }
    }

    pub(super) fn apply_config(&mut self, next_fonts: FontSettings) {
        if self
            .fonts
            .apply_config(&self.device, &self.queue, self.format, next_fonts)
        {
            self.invalidate_panes_for_font_change();
        }
    }

    pub(super) fn apply_font_zoom(&mut self, action: FontZoomAction) -> bool {
        let changed = self
            .fonts
            .apply_zoom(&self.device, &self.queue, self.format, action);
        if changed {
            self.invalidate_panes_for_font_change();
        }
        changed
    }

    pub(super) fn apply_workspace_snapshot(
        &mut self,
        topology: WorkspaceTopologyDto,
        sessions: Vec<SessionSnapshotDto>,
        surface_size: (u32, u32),
        logical_width: f64,
        workspace_ui: &WorkspaceUiController,
    ) -> Result<harbor_app::scratchpad::ScratchpadSyncOutcome> {
        let now = Instant::now();
        let mut session_map: HashMap<SessionIdDto, SessionSnapshotDto> =
            sessions.into_iter().map(|s| (s.session_id, s)).collect();

        let live_ids = collect_topology_session_ids(&topology);
        self.retain_live_panes(&live_ids);

        for sid in &live_ids {
            let initial = session_map.remove(sid).and_then(|s| {
                let update_id = s.update_id;
                s.projection
                    .into_projection(None, now)
                    .ok()
                    .map(|(p, blink)| (update_id, p, blink))
            });
            self.ensure_pane_entry(*sid, initial);
        }

        self.topology = topology;
        self.sync_active_tab_renderers(surface_size);
        let sync_outcome = self.sync_ui_from_topology(workspace_ui, logical_width, now);
        Ok(sync_outcome)
    }

    pub(super) fn apply_topology_changed(
        &mut self,
        topology: WorkspaceTopologyDto,
        surface_size: (u32, u32),
        logical_width: f64,
        workspace_ui: &WorkspaceUiController,
    ) -> harbor_app::scratchpad::ScratchpadSyncOutcome {
        let live_ids = collect_topology_session_ids(&topology);
        self.retain_live_panes(&live_ids);
        for sid in &live_ids {
            self.ensure_pane_entry(*sid, None);
        }
        self.topology = topology;
        self.sync_active_tab_renderers(surface_size);
        self.sync_ui_from_topology(workspace_ui, logical_width, Instant::now())
    }

    fn retain_live_panes(&mut self, live_ids: &[SessionIdDto]) {
        self.panes.retain(|sid, entry| {
            let keep = live_ids.contains(sid);
            if !keep {
                entry.remote.clear_images();
                entry.bridge.retire();
            }
            keep
        });
    }

    fn sync_active_tab_renderers(&mut self, surface_size: (u32, u32)) {
        let active_ids = collect_active_tab_session_ids(&self.topology);

        // Detach inactive tab pipelines first so their vertex buffers and shared cache entries drop
        // before newly activated panes allocate pipelines.
        for (sid, entry) in &self.panes {
            if !active_ids.contains(sid) {
                entry.bridge.detach_renderer();
            }
        }

        let gpu = TerminalGpuAccess::new(&self.device, &self.queue, self.format);
        let init_size = (surface_size.0.max(1), surface_size.1.max(1));
        for sid in active_ids {
            let Some(entry) = self.panes.get(&sid) else {
                continue;
            };
            if entry.bridge.has_renderer() {
                continue;
            }
            let init_proj = entry
                .remote
                .latest_projection()
                .unwrap_or_else(|| default_projection(self.backdrop_available));
            match TerminalRenderPipeline::new_with_shared(
                gpu,
                init_size,
                self.fonts.shared_resources.clone(),
                &init_proj,
            ) {
                Ok(renderer) => {
                    entry.bridge.attach_renderer(renderer);
                    entry.remote.mark_dirty();
                }
                Err(err) => {
                    tracing::warn!(
                        ?sid,
                        %err,
                        "failed to lazily attach shared terminal render pipeline"
                    );
                }
            }
        }
    }

    fn ensure_pane_entry(
        &mut self,
        session_id: SessionIdDto,
        initial: Option<(u64, TerminalProjection, bool)>,
    ) {
        if let Some(entry) = self.panes.get(&session_id) {
            if let Some((update_id, proj, blink)) = initial {
                entry.remote.apply_projection(update_id, proj, blink);
            }
            return;
        }

        let draw_id = self.alloc_draw_id();
        let (init_update_id, init_proj, init_blink) =
            initial.unwrap_or_else(|| (0, default_projection(self.backdrop_available), true));

        let event_ipc = Arc::clone(&self.writer);
        let on_event = Arc::new(move |event: TerminalEvent| {
            send_via_slot(
                &event_ipc,
                &ClientMessage::TerminalInput { session_id, event },
            );
        });

        let ack_ipc = Arc::clone(&self.writer);
        let on_ack = Arc::new(move |update_id: u64| {
            if update_id == 0 {
                return;
            }
            send_via_slot(
                &ack_ipc,
                &ClientMessage::AcknowledgeUpdate {
                    session_id,
                    update_id,
                },
            );
        });

        let sync_ipc = Arc::clone(&self.writer);
        let on_sync = Arc::new(move || {
            send_via_slot(&sync_ipc, &ClientMessage::RequestFullSync { session_id });
        });

        let (bridge, remote) = TerminalWidgetBridge::new_remote(
            draw_id,
            None,
            Arc::clone(&self.input_gate),
            on_event,
            on_ack,
            on_sync,
        );
        if init_update_id > 0 {
            remote.apply_projection(init_update_id, init_proj, init_blink);
        } else {
            remote.apply_projection(0, init_proj, init_blink);
            send_via_slot(&self.writer, &ClientMessage::RequestFullSync { session_id });
        }

        self.panes.insert(
            session_id,
            RemotePaneEntry {
                draw_id,
                bridge,
                remote,
                last_sent_size: None,
                pending_resize: None,
                last_sent_geom: None,
            },
        );
    }

    fn sync_ui_from_topology(
        &self,
        workspace_ui: &WorkspaceUiController,
        logical_width: f64,
        now: Instant,
    ) -> harbor_app::scratchpad::ScratchpadSyncOutcome {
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
                active_layout = build_pane_layout(
                    TabId(tab.id.0),
                    &tab.tree,
                    tab.maximized_pane,
                    &self.panes,
                    Vec::new(),
                );
            }
            let tree_sessions = collect_tree_sessions(&tab.tree);
            for sid in &tree_sessions {
                live_sessions.push(SessionId(sid.0));
            }
            snapshots.push(TabSnapshot {
                id: TabId(tab.id.0),
                group_id: tab.group_id.map(|gid| TabGroupId(gid.0)),
                binding,
                title: tab.title.clone(),
                working_directory: None,
                shell_integration: None,
                command_status: tab.command_status,
                progress: tab.progress,
                program_status: tab.program_status,
                needs_attention: tab.needs_attention,
                unread: tab.unread,
                draw_id,
                active,
                pane_count: tree_sessions.len(),
                maximized: tab.maximized_pane.is_some(),
                broadcast_input: tab.broadcast_input,
            });
        }

        let groups = self
            .topology
            .groups
            .iter()
            .map(|group| TabGroupSnapshot {
                id: TabGroupId(group.id.0),
                name: group.name.clone(),
                default_directory: group.default_directory.clone(),
                collapsed: group.collapsed,
                persistent: group.persistent,
            })
            .collect();

        let rail_order = self
            .topology
            .rail_order
            .iter()
            .map(|item| match item {
                RailItemDto::Tab(id) => RailItem::Tab(TabId(id.0)),
                RailItemDto::Group(id) => RailItem::Group(TabGroupId(id.0)),
            })
            .collect();

        workspace_ui.sync_remote_panes(
            snapshots,
            groups,
            rail_order,
            active_bridge,
            active_layout,
            &live_sessions,
            logical_width,
        );

        if let Some(sp) = &self.topology.scratchpad {
            let meta = harbor_app::scratchpad::ScratchpadMetadata {
                session_id: SessionId(sp.session_id.0),
                title: sp.title.clone(),
                unread: sp.unread,
                needs_attention: sp.needs_attention,
            };
            let bridge = self.panes.get(&sp.session_id).map(|p| p.bridge.clone());
            workspace_ui
                .scratchpad()
                .sync_session(Some(meta), bridge, now)
        } else {
            workspace_ui.scratchpad().sync_session(None, None, now)
        }
    }

    pub(super) fn sync_pane_allocations(
        &mut self,
        workspace_ui: &WorkspaceUiController,
        host: &WinitWindowHost,
        ipc: &IpcSessionSlot,
    ) -> Option<Instant> {
        let now = Instant::now();
        let viewport = host.viewport();
        let scale = viewport.scale_factor;
        let surface = viewport.physical_size;
        let metrics = self.fonts.metrics();
        workspace_ui.publish_pane_input_metrics(scale, surface, metrics);

        let allocations = workspace_ui.pane_allocations();
        let mut visible_sids = HashSet::with_capacity(allocations.len());
        let mut resizes = Vec::new();
        let mut geometries = Vec::new();
        let mut earliest_deadline: Option<Instant> = None;

        for (sid, rect) in allocations
            .into_iter()
            .map(|alloc| (SessionIdDto(alloc.binding.session.0), alloc.rect))
            .chain(
                workspace_ui
                    .scratchpad()
                    .is_expanded()
                    .then(|| {
                        let sp_sid = self.scratchpad_session_id()?;
                        let (draw_id, rect) = workspace_ui.scratchpad().terminal_allocation()?;
                        let entry = self.panes.get(&sp_sid)?;
                        (entry.draw_id == draw_id).then_some((sp_sid, rect))
                    })
                    .flatten(),
            )
        {
            visible_sids.insert(sid);
            let Some(entry) = self.panes.get_mut(&sid) else {
                continue;
            };
            let Some((target, size)) = terminal_target_and_size(rect, scale, surface, &metrics)
            else {
                continue;
            };
            let (should_send, deadline) = plan_pane_resize(
                &mut entry.last_sent_size,
                &mut entry.pending_resize,
                size,
                now,
            );
            if should_send {
                resizes.push(PaneResizeDto {
                    session_id: sid,
                    rows: size.rows,
                    cols: size.cols,
                });
            }
            if let Some(deadline) = deadline {
                earliest_deadline = Some(earliest_deadline.map_or(deadline, |d| d.min(deadline)));
            }
            let geom_key = (scale, surface, rect);
            if entry.last_sent_geom != Some(geom_key) {
                entry.last_sent_geom = Some(geom_key);
                geometries.push(PaneGeometryDto {
                    session_id: sid,
                    allocation_origin: target.allocation_origin,
                    allocation_size: target.allocation_size,
                    surface_size: target.surface_size,
                    scale_factor: target.scale_factor,
                    cell_width: metrics.cell_width,
                    line_height: metrics.line_height,
                    ascent: metrics.ascent,
                    underline_position: metrics.underline_position,
                    underline_thickness: metrics.underline_thickness,
                    strikethrough_position: metrics.strikethrough_position,
                    strikethrough_thickness: metrics.strikethrough_thickness,
                });
            }
        }

        for (sid, entry) in &mut self.panes {
            if !visible_sids.contains(sid) {
                entry.pending_resize = None;
            }
        }

        if !geometries.is_empty() {
            ipc.send(&ClientMessage::SetPaneGeometry(geometries));
        }
        if !resizes.is_empty() {
            ipc.send(&ClientMessage::ResizePanes(resizes));
        }
        earliest_deadline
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

    pub(super) fn active_progress_state(&self) -> harbor_terminal::ProgressState {
        self.active_tab()
            .map(|tab| tab.progress)
            .unwrap_or(harbor_terminal::ProgressState::Hidden)
    }

    pub(super) fn is_session_live(&self, id: SessionId) -> bool {
        self.active_session_id()
            .is_some_and(|active| active.0 == id.0 && self.panes.contains_key(&active))
    }

    pub(super) fn get(&self, id: &SessionIdDto) -> Option<&RemotePaneEntry> {
        self.panes.get(id)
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

fn default_projection(backdrop_available: bool) -> TerminalProjection {
    let mut terminal = Terminal::new_headless(24, 80);
    terminal.set_backdrop_available(backdrop_available);
    terminal.read_update(Instant::now()).projection().clone()
}

fn collect_active_tab_session_ids(topology: &WorkspaceTopologyDto) -> HashSet<SessionIdDto> {
    let mut ids: HashSet<SessionIdDto> = topology
        .active_tab
        .and_then(|active_tab| topology.tabs.iter().find(|tab| tab.id == active_tab))
        .map(|tab| collect_tree_sessions(&tab.tree).into_iter().collect())
        .unwrap_or_default();
    if let Some(sp) = &topology.scratchpad {
        ids.insert(sp.session_id);
    }
    ids
}

fn collect_topology_session_ids(topology: &WorkspaceTopologyDto) -> Vec<SessionIdDto> {
    let mut ids = Vec::new();
    for tab in &topology.tabs {
        ids.extend(collect_tree_sessions(&tab.tree));
    }
    if let Some(sp) = &topology.scratchpad {
        ids.push(sp.session_id);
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
            ..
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
    path: Vec<bool>,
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
            ..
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
            let mut first_path = path.clone();
            first_path.push(false);
            let mut second_path = path.clone();
            second_path.push(true);
            let first = build_pane_layout(tab_id, first, None, panes, first_path)?;
            let second = build_pane_layout(tab_id, second, None, panes, second_path)?;
            let axis = match axis {
                SplitAxisDto::Horizontal => SplitAxis::Horizontal,
                SplitAxisDto::Vertical => SplitAxis::Vertical,
            };
            Some(PaneLayout::Split {
                path,
                axis,
                ratio: SplitController::new(*ratio),
                first: Box::new(first),
                second: Box::new(second),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sz(cols: usize) -> TerminalSize {
        TerminalSize { rows: 24, cols }
    }

    #[test]
    fn plan_pane_resize_sends_initial_immediately_and_debounces_rapid_drag() {
        let t0 = Instant::now();
        let mut last_sent = None;
        let mut pending = None;

        // Initial size dispatches immediately without waiting for debounce.
        assert_eq!(
            plan_pane_resize(&mut last_sent, &mut pending, sz(80), t0),
            (true, None)
        );
        assert_eq!(last_sent, Some(sz(80)));
        assert!(pending.is_none());

        // Continuous width drag extends deadline without emitting intermediate resizes.
        let (send, d1) = plan_pane_resize(
            &mut last_sent,
            &mut pending,
            sz(75),
            t0 + Duration::from_millis(10),
        );
        assert!(!send);
        let d1 = d1.expect("expected debounce deadline");

        let (send, d2) = plan_pane_resize(
            &mut last_sent,
            &mut pending,
            sz(70),
            t0 + Duration::from_millis(30),
        );
        assert!(!send);
        let d2 = d2.expect("expected extended deadline");
        assert!(d2 > d1);

        let (send, d3) = plan_pane_resize(
            &mut last_sent,
            &mut pending,
            sz(60),
            t0 + Duration::from_millis(50),
        );
        assert!(!send);
        let d3 = d3.expect("expected extended deadline");
        assert!(d3 > d2);

        // Before deadline expires, still held.
        assert_eq!(
            plan_pane_resize(
                &mut last_sent,
                &mut pending,
                sz(60),
                d3 - Duration::from_millis(1),
            ),
            (false, Some(d3))
        );
        assert_eq!(last_sent, Some(sz(80)));

        // Once deadline elapses, emits only the final target size.
        assert_eq!(
            plan_pane_resize(&mut last_sent, &mut pending, sz(60), d3),
            (true, None)
        );
        assert_eq!(last_sent, Some(sz(60)));
        assert!(pending.is_none());

        // Dragging away and returning to last_sent before debounce elapses cancels pending.
        let (send, d4) = plan_pane_resize(
            &mut last_sent,
            &mut pending,
            sz(55),
            d3 + Duration::from_millis(10),
        );
        assert!(!send);
        assert!(d4.is_some());
        assert_eq!(
            plan_pane_resize(
                &mut last_sent,
                &mut pending,
                sz(60),
                d3 + Duration::from_millis(20),
            ),
            (false, None)
        );
        assert!(pending.is_none());
    }
}
