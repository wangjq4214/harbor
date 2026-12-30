//! Remote pane GPU/font registry, topology projection, and allocation synchronization.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Result;
use harbor_app::pane_layout::PaneLayout;
use harbor_app::tab_manager::{PaneBinding, PaneId, SessionId, TabGroupId, TabId, TabSnapshot};
use harbor_app::terminal_view::{
    RemoteTerminalHandle, TerminalWidgetBridge, terminal_target_and_size,
};
use harbor_app::workspace::WorkspaceUiController;
use harbor_config::{FONT_SIZE_MAX, FONT_SIZE_MIN, FontSettings, UnfocusedCursorStyle};
use harbor_ipc::protocol::{
    ClientMessage, PaneGeometryDto, PaneIdDto, PaneNodeDto, PaneResizeDto, SessionIdDto,
    SessionSnapshotDto, WorkspaceTopologyDto,
};
use harbor_terminal::input::TerminalEvent;
use harbor_terminal::read_model::CellSpan;
use harbor_terminal::render::{
    SharedTerminalRenderResources, TerminalGpuAccess, TerminalRenderPipeline, TextMetrics,
    load_system_fonts,
};
use harbor_terminal::{Terminal, TerminalProjection, TerminalSize};
use harbor_widget::SplitController;
use harbor_widget::scene::primitive::ExternalDrawId;
use harbor_widget::winit::{SharedGpu, WinitWindowHost};

use super::convert;
use super::ipc_slot::{IpcSessionSlot, send_via_slot};
use crate::ipc_client::IpcClient;
use crate::window_helpers::format_window_title;

const RESIZE_THROTTLE: Duration = Duration::from_millis(60);
const FONT_ZOOM_STEP: f32 = 1.0;
const MAX_PHYSICAL_FONT_SIZE: f32 = 512.0;

fn sanitize_scale_factor(scale_factor: f32) -> f32 {
    if scale_factor.is_finite() && scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    }
}

fn physical_font_size(logical_size: f32, scale_factor: f32) -> f32 {
    if !logical_size.is_finite() || logical_size <= 0.0 {
        return logical_size;
    }
    (logical_size * sanitize_scale_factor(scale_factor)).min(MAX_PHYSICAL_FONT_SIZE)
}

fn physical_font_settings(logical: &FontSettings, scale_factor: f32) -> FontSettings {
    let mut physical = logical.clone();
    physical.size = physical_font_size(logical.size, scale_factor);
    physical
}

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
    last_sent_at: Option<Instant>,
    pending_resize: Option<(TerminalSize, Instant)>,
    last_sent_geom: Option<(f32, (u32, u32), harbor_widget::layout::Rect)>,
}

fn plan_pane_resize(
    last_sent: &mut Option<TerminalSize>,
    last_sent_at: &mut Option<Instant>,
    pending: &mut Option<(TerminalSize, Instant)>,
    target: TerminalSize,
    now: Instant,
    flush_now: bool,
) -> (bool, Option<Instant>) {
    if last_sent.is_none() {
        *last_sent = Some(target);
        *last_sent_at = Some(now);
        *pending = None;
        return (true, None);
    }
    if *last_sent == Some(target) {
        *pending = None;
        return (false, None);
    }
    if flush_now || last_sent_at.is_none_or(|sent_at| now >= sent_at + RESIZE_THROTTLE) {
        *last_sent = Some(target);
        *last_sent_at = Some(now);
        *pending = None;
        return (true, None);
    }
    let deadline = last_sent_at.expect("checked above") + RESIZE_THROTTLE;
    *pending = Some((target, deadline));
    (false, Some(deadline))
}

fn same_terminal_fonts(a: &FontSettings, b: &FontSettings) -> bool {
    a.family == b.family && a.size == b.size && a.fallback == b.fallback
}

struct TerminalFontState {
    configured: FontSettings,
    effective: FontSettings,
    runtime_size: Option<f32>,
    scale_factor: f32,
    effective_physical_size: f32,
    shared_resources: SharedTerminalRenderResources,
}

impl TerminalFontState {
    fn new(
        gpu: TerminalGpuAccess<'_>,
        font_settings: FontSettings,
        scale_factor: f32,
    ) -> Result<Self> {
        let scale_factor = sanitize_scale_factor(scale_factor);
        let load_settings = physical_font_settings(&font_settings, scale_factor);
        let effective_physical_size = load_settings.size;
        let fonts = load_system_fonts(&load_settings)?;
        let metrics = TextMetrics::from_font_metrics(fonts.font_metrics());
        let shared_resources = SharedTerminalRenderResources::new(gpu, fonts, metrics)?;
        Ok(Self {
            configured: font_settings.clone(),
            effective: font_settings,
            runtime_size: None,
            scale_factor,
            effective_physical_size,
            shared_resources,
        })
    }

    fn metrics(&self) -> TextMetrics {
        self.shared_resources.metrics()
    }

    fn apply_config(&mut self, gpu: TerminalGpuAccess<'_>, next_fonts: FontSettings) -> bool {
        self.configured = next_fonts.clone();
        self.runtime_size = None;
        self.apply_effective(gpu, next_fonts, self.scale_factor)
    }

    fn apply_zoom(&mut self, gpu: TerminalGpuAccess<'_>, action: FontZoomAction) -> bool {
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
            fallback: self.configured.fallback.clone(),
            ui: self.configured.ui.clone(),
        };
        if !self.apply_effective(gpu, next_fonts, self.scale_factor) {
            return false;
        }
        self.runtime_size = match action {
            FontZoomAction::Reset => None,
            FontZoomAction::In | FontZoomAction::Out => Some(target_size),
        };
        true
    }

    fn apply_scale_factor(&mut self, gpu: TerminalGpuAccess<'_>, next_scale: f32) -> bool {
        if !next_scale.is_finite() || next_scale <= 0.0 {
            return false;
        }
        self.apply_effective(gpu, self.effective.clone(), next_scale)
    }

    fn apply_effective(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        next_fonts: FontSettings,
        next_scale: f32,
    ) -> bool {
        let next_scale = sanitize_scale_factor(next_scale);
        if same_terminal_fonts(&next_fonts, &self.effective)
            && (next_scale - self.scale_factor).abs() <= f32::EPSILON
        {
            self.effective.ui = next_fonts.ui;
            return false;
        }
        let load_settings = physical_font_settings(&next_fonts, next_scale);
        let next_physical_size = load_settings.size;
        let fonts = match load_system_fonts(&load_settings) {
            Ok(fonts) => fonts,
            Err(err) => {
                tracing::warn!(%err, "failed to load updated terminal fonts");
                return false;
            }
        };
        let candidate = match self.shared_resources.prepare_font_swap(gpu, fonts) {
            Ok(candidate) => candidate,
            Err(err) => {
                tracing::warn!(%err, "failed to prepare updated shared terminal fonts");
                return false;
            }
        };
        self.shared_resources.commit_font_swap(candidate);
        self.effective = next_fonts;
        self.scale_factor = next_scale;
        self.effective_physical_size = next_physical_size;
        true
    }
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
    fn from_device_queue(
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

    fn gpu_access(&self) -> TerminalGpuAccess<'_> {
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

    fn alloc_draw_id(&mut self) -> ExternalDrawId {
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

    pub(super) fn apply_workspace_snapshot(
        &mut self,
        topology: WorkspaceTopologyDto,
        sessions: Vec<SessionSnapshotDto>,
        surface_size: (u32, u32),
        logical_width: f64,
        workspace_ui: &WorkspaceUiController,
    ) -> harbor_app::scratchpad::ScratchpadSyncOutcome {
        let now = Instant::now();
        let mut session_map: HashMap<SessionIdDto, SessionSnapshotDto> =
            sessions.into_iter().map(|s| (s.session_id, s)).collect();
        self.apply_topology_update(
            topology,
            |sid| {
                session_map.remove(&sid).and_then(|s| {
                    let update_id = s.update_id;
                    s.projection
                        .into_projection(None, now)
                        .ok()
                        .map(|(p, blink)| (update_id, p, blink))
                })
            },
            surface_size,
            logical_width,
            workspace_ui,
            now,
        )
    }

    pub(super) fn apply_topology_changed(
        &mut self,
        topology: WorkspaceTopologyDto,
        surface_size: (u32, u32),
        logical_width: f64,
        workspace_ui: &WorkspaceUiController,
    ) -> harbor_app::scratchpad::ScratchpadSyncOutcome {
        self.apply_topology_update(
            topology,
            |_| None,
            surface_size,
            logical_width,
            workspace_ui,
            Instant::now(),
        )
    }

    fn apply_topology_update(
        &mut self,
        topology: WorkspaceTopologyDto,
        mut initial_for: impl FnMut(SessionIdDto) -> Option<(u64, TerminalProjection, bool)>,
        surface_size: (u32, u32),
        logical_width: f64,
        workspace_ui: &WorkspaceUiController,
        now: Instant,
    ) -> harbor_app::scratchpad::ScratchpadSyncOutcome {
        let live_ids = collect_topology_session_ids(&topology);
        self.retain_live_panes(&live_ids);
        for sid in &live_ids {
            self.ensure_pane_entry(*sid, initial_for(*sid));
        }
        self.topology = topology;
        // Sync UI first so newly created server scratchpad state updates `is_expanded()`
        // before deciding whether to attach its GPU render pipeline.
        let outcome = self.sync_ui_from_topology(workspace_ui, logical_width, now);
        self.sync_active_tab_renderers(surface_size, workspace_ui.scratchpad().is_expanded());
        outcome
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

    pub(super) fn sync_renderer_visibility(
        &mut self,
        surface_size: (u32, u32),
        workspace_ui: &WorkspaceUiController,
    ) {
        self.sync_active_tab_renderers(surface_size, workspace_ui.scratchpad().is_expanded());
    }

    fn sync_active_tab_renderers(&mut self, surface_size: (u32, u32), scratchpad_expanded: bool) {
        let surface_drawable = surface_size.0 > 0 && surface_size.1 > 0;
        let active_ids =
            collect_active_tab_session_ids(&self.topology, scratchpad_expanded, surface_drawable);

        // Detach inactive/hidden/occluded/minimized pane pipelines first so their vertex buffers
        // and shared cache entries drop before newly activated panes allocate pipelines.
        let mut any_detached = false;
        for (sid, entry) in &self.panes {
            if !active_ids.contains(sid) {
                any_detached |= entry.bridge.detach_renderer();
            }
        }
        if any_detached && !surface_drawable {
            let _ = self.device.poll(wgpu::PollType::Poll);
        }
        if !surface_drawable {
            return;
        }

        let gpu = self.gpu_access();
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
                Ok(mut renderer) => {
                    renderer.set_unfocused_cursor_style(self.unfocused_cursor);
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
        remote.apply_projection(init_update_id, init_proj, init_blink);
        if init_update_id == 0 {
            send_via_slot(&self.writer, &ClientMessage::RequestFullSync { session_id });
        }

        self.panes.insert(
            session_id,
            RemotePaneEntry {
                draw_id,
                bridge,
                remote,
                last_sent_size: None,
                last_sent_at: None,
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
            .map(convert::group_snapshot_from_dto)
            .collect();

        let rail_order = self
            .topology
            .rail_order
            .iter()
            .map(convert::rail_item_from_dto)
            .collect();

        workspace_ui.sync_remote_panes(harbor_app::workspace::RemotePanesSync {
            snapshots,
            groups,
            rail_order,
            active_bridge,
            layout: active_layout,
            live_sessions: &live_sessions,
            logical_width,
        });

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
        let _ = self.sync_scale_factor(scale);
        self.sync_active_tab_renderers(surface, workspace_ui.scratchpad().is_expanded());
        let metrics = self.fonts.metrics();
        workspace_ui.publish_pane_input_metrics(scale, surface, metrics);

        let allocations = workspace_ui.pane_allocations();
        let flush_now = workspace_ui.take_split_drag_flush();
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
                &mut entry.last_sent_at,
                &mut entry.pending_resize,
                size,
                now,
                flush_now,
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

    pub(super) fn active_progress_state(&self) -> harbor_terminal::events::ProgressState {
        self.active_tab()
            .map(|tab| tab.progress)
            .unwrap_or(harbor_terminal::events::ProgressState::Hidden)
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

fn default_projection(backdrop_available: bool) -> TerminalProjection {
    let mut terminal = Terminal::new_headless(24, 80);
    terminal.set_backdrop_available(backdrop_available);
    terminal.read_update(Instant::now()).projection().clone()
}

fn collect_active_tab_session_ids(
    topology: &WorkspaceTopologyDto,
    scratchpad_expanded: bool,
    surface_drawable: bool,
) -> HashSet<SessionIdDto> {
    if !surface_drawable {
        return HashSet::new();
    }
    let mut ids: HashSet<SessionIdDto> = topology
        .active_tab
        .and_then(|active_tab| topology.tabs.iter().find(|tab| tab.id == active_tab))
        .map(|tab| {
            if let Some(max_pane) = tab.maximized_pane
                && let Some(sid) = find_session_for_pane(&tab.tree, max_pane)
            {
                std::iter::once(sid).collect()
            } else {
                collect_tree_sessions(&tab.tree).into_iter().collect()
            }
        })
        .unwrap_or_default();
    if scratchpad_expanded && let Some(sp) = &topology.scratchpad {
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
            let axis = convert::split_axis_from_dto(*axis);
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
    fn plan_pane_resize_throttles_drag_flushes_on_release_and_dispatches_discrete_immediately() {
        let t0 = Instant::now();
        let mut last_sent = None;
        let mut last_sent_at = None;
        let mut pending = None;

        // Initial size dispatches immediately without waiting.
        assert_eq!(
            plan_pane_resize(
                &mut last_sent,
                &mut last_sent_at,
                &mut pending,
                sz(80),
                t0,
                false,
            ),
            (true, None)
        );
        assert_eq!(last_sent, Some(sz(80)));
        assert_eq!(last_sent_at, Some(t0));
        assert!(pending.is_none());

        // Continuous drag coalesces with latest-target-wins against a fixed throttle deadline.
        let (send, d1) = plan_pane_resize(
            &mut last_sent,
            &mut last_sent_at,
            &mut pending,
            sz(75),
            t0 + Duration::from_millis(10),
            false,
        );
        assert!(!send);
        let d1 = d1.expect("expected throttle deadline");
        assert_eq!(d1, t0 + RESIZE_THROTTLE);

        let (send, d2) = plan_pane_resize(
            &mut last_sent,
            &mut last_sent_at,
            &mut pending,
            sz(70),
            t0 + Duration::from_millis(30),
            false,
        );
        assert!(!send);
        assert_eq!(d2, Some(d1));

        let (send, d3) = plan_pane_resize(
            &mut last_sent,
            &mut last_sent_at,
            &mut pending,
            sz(60),
            t0 + Duration::from_millis(50),
            false,
        );
        assert!(!send);
        assert_eq!(d3, Some(d1));

        // Before deadline expires, still held at last sent size.
        assert_eq!(
            plan_pane_resize(
                &mut last_sent,
                &mut last_sent_at,
                &mut pending,
                sz(60),
                d1 - Duration::from_millis(1),
                false,
            ),
            (false, Some(d1))
        );
        assert_eq!(last_sent, Some(sz(80)));

        // Once throttle deadline elapses, emits only the latest target size.
        assert_eq!(
            plan_pane_resize(
                &mut last_sent,
                &mut last_sent_at,
                &mut pending,
                sz(60),
                d1,
                false,
            ),
            (true, None)
        );
        assert_eq!(last_sent, Some(sz(60)));
        assert_eq!(last_sent_at, Some(d1));
        assert!(pending.is_none());

        // Release flush emits immediately without waiting for the throttle window.
        let (send, deadline) = plan_pane_resize(
            &mut last_sent,
            &mut last_sent_at,
            &mut pending,
            sz(55),
            d1 + Duration::from_millis(10),
            false,
        );
        assert!(!send);
        assert_eq!(deadline, Some(d1 + RESIZE_THROTTLE));
        assert_eq!(
            plan_pane_resize(
                &mut last_sent,
                &mut last_sent_at,
                &mut pending,
                sz(52),
                d1 + Duration::from_millis(15),
                true,
            ),
            (true, None)
        );
        assert_eq!(last_sent, Some(sz(52)));
        assert!(pending.is_none());

        // Discrete non-drag resize after idle dispatches immediately with zero debounce.
        let t_idle = d1 + Duration::from_millis(200);
        assert_eq!(
            plan_pane_resize(
                &mut last_sent,
                &mut last_sent_at,
                &mut pending,
                sz(120),
                t_idle,
                false,
            ),
            (true, None)
        );
        assert_eq!(last_sent, Some(sz(120)));
        assert_eq!(last_sent_at, Some(t_idle));

        // Dragging away and returning to last_sent before deadline elapses cancels pending.
        let (send, d4) = plan_pane_resize(
            &mut last_sent,
            &mut last_sent_at,
            &mut pending,
            sz(100),
            t_idle + Duration::from_millis(10),
            false,
        );
        assert!(!send);
        assert!(d4.is_some());
        assert_eq!(
            plan_pane_resize(
                &mut last_sent,
                &mut last_sent_at,
                &mut pending,
                sz(120),
                t_idle + Duration::from_millis(20),
                false,
            ),
            (false, None)
        );
        assert!(pending.is_none());
    }

    #[test]
    fn next_zoom_font_size_steps_clamps_and_resets() {
        assert_eq!(
            next_zoom_font_size(16.0, 16.0, FontZoomAction::In),
            Some(17.0)
        );
        assert_eq!(
            next_zoom_font_size(16.0, 16.0, FontZoomAction::Out),
            Some(15.0)
        );
        assert_eq!(
            next_zoom_font_size(143.5, 16.0, FontZoomAction::In),
            Some(144.0)
        );
        assert_eq!(next_zoom_font_size(144.0, 16.0, FontZoomAction::In), None);
        assert_eq!(
            next_zoom_font_size(6.5, 16.0, FontZoomAction::Out),
            Some(6.0)
        );
        assert_eq!(next_zoom_font_size(6.0, 16.0, FontZoomAction::Out), None);
        assert_eq!(
            next_zoom_font_size(20.0, 16.0, FontZoomAction::Reset),
            Some(16.0)
        );
        assert_eq!(next_zoom_font_size(16.0, 16.0, FontZoomAction::Reset), None);
    }

    #[test]
    fn pane_target_and_size_stay_consistent_across_dpi_scales() {
        let logical_rect = harbor_widget::layout::Rect::from_min_size(
            harbor_widget::layout::Point::new(0.0, 0.0),
            harbor_widget::layout::Size::new(800.0, 600.0),
        );
        let base_metrics = TextMetrics {
            cell_width: 10.0,
            line_height: 20.0,
            ascent: 16.0,
            underline_position: 17.0,
            underline_thickness: 1.5,
            strikethrough_position: 9.0,
            strikethrough_thickness: 1.5,
        };

        let (_, size_1x) =
            terminal_target_and_size(logical_rect, 1.0, (800, 600), &base_metrics).unwrap();
        let metrics_1_5x = TextMetrics {
            cell_width: base_metrics.cell_width * 1.5,
            line_height: base_metrics.line_height * 1.5,
            ..base_metrics
        };
        let (target_1_5x, size_1_5x) =
            terminal_target_and_size(logical_rect, 1.5, (1200, 900), &metrics_1_5x).unwrap();
        let metrics_2x = TextMetrics {
            cell_width: base_metrics.cell_width * 2.0,
            line_height: base_metrics.line_height * 2.0,
            ..base_metrics
        };
        let (target_2x, size_2x) =
            terminal_target_and_size(logical_rect, 2.0, (1600, 1200), &metrics_2x).unwrap();

        assert_eq!(size_1_5x, size_1x);
        assert_eq!(size_2x, size_1x);
        assert_eq!(target_1_5x.scale_factor, 1.5);
        assert_eq!(target_2x.scale_factor, 2.0);
        assert_eq!(target_2x.allocation_size, (1600, 1200));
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
                ..FontSettings::default()
            },
            1.0,
            false,
            Default::default(),
            Default::default(),
        )
        .expect("init remote pane registry");

        let before = registry.fonts.metrics();
        registry.apply_config(FontSettings {
            family: None,
            size: 24.0,
            ..FontSettings::default()
        });
        let after = registry.fonts.metrics();
        assert!(
            after.line_height > before.line_height,
            "font reload must update text metrics: before={}, after={}",
            before.line_height,
            after.line_height
        );
    }

    #[test]
    #[ignore = "gpu: run the matching explicit test recipe"]
    fn gpu_remote_pane_registry_runtime_zoom_updates_metrics_and_clears_on_config_reload() {
        let (device, queue) = crate::test_gpu::device();
        let baseline = FontSettings {
            family: None,
            size: 16.0,
            ..FontSettings::default()
        };
        let mut registry = RemotePaneRegistry::from_device_queue(
            device,
            queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            baseline.clone(),
            1.0,
            false,
            Default::default(),
            Default::default(),
        )
        .expect("init remote pane registry");

        let base_metrics = registry.fonts.metrics();
        assert!(registry.apply_font_zoom(FontZoomAction::In));
        assert_eq!(registry.fonts.effective.size, 17.0);
        assert_eq!(registry.fonts.runtime_size, Some(17.0));
        assert!(registry.fonts.metrics().line_height > base_metrics.line_height);

        // Reloading config (even with identical baseline font.size) clears runtime zoom override.
        registry.apply_config(baseline.clone());
        assert_eq!(registry.fonts.effective.size, 16.0);
        assert_eq!(registry.fonts.runtime_size, None);
        assert_eq!(
            registry.fonts.metrics().line_height,
            base_metrics.line_height
        );

        // Zoom out and explicit reset also restore baseline.
        assert!(registry.apply_font_zoom(FontZoomAction::Out));
        assert_eq!(registry.fonts.effective.size, 15.0);
        assert!(registry.apply_font_zoom(FontZoomAction::Reset));
        assert_eq!(registry.fonts.effective.size, 16.0);
        assert_eq!(registry.fonts.runtime_size, None);
        assert!(!registry.apply_font_zoom(FontZoomAction::Reset));
    }

    #[test]
    #[ignore = "gpu: run the matching explicit test recipe"]
    fn gpu_remote_pane_registry_dpi_transitions_and_zoom_interaction() {
        let (device, queue) = crate::test_gpu::device();
        let baseline = FontSettings {
            family: None,
            size: 16.0,
            ..FontSettings::default()
        };
        // Startup on a 1.5x monitor immediately loads 1.5x physical size.
        let mut registry = RemotePaneRegistry::from_device_queue(
            device,
            queue,
            wgpu::TextureFormat::Bgra8UnormSrgb,
            baseline.clone(),
            1.5,
            false,
            Default::default(),
            Default::default(),
        )
        .expect("init remote pane registry at 1.5x");
        assert_eq!(registry.fonts.scale_factor, 1.5);
        assert_eq!(registry.fonts.effective.size, 16.0);
        assert_eq!(registry.fonts.effective_physical_size, 24.0);
        let metrics_1_5x = registry.fonts.metrics();

        // Transition 1.5 -> 2.0 -> 1.0 -> 1.5.
        assert!(registry.sync_scale_factor(2.0));
        assert_eq!(registry.fonts.scale_factor, 2.0);
        assert_eq!(registry.fonts.effective_physical_size, 32.0);
        let metrics_2x = registry.fonts.metrics();
        assert!(metrics_2x.line_height > metrics_1_5x.line_height);

        assert!(registry.sync_scale_factor(1.0));
        assert_eq!(registry.fonts.scale_factor, 1.0);
        assert_eq!(registry.fonts.effective_physical_size, 16.0);
        let metrics_1x = registry.fonts.metrics();
        assert!(metrics_1x.line_height < metrics_1_5x.line_height);

        assert!(registry.sync_scale_factor(1.5));
        assert_eq!(
            registry.fonts.metrics().line_height,
            metrics_1_5x.line_height
        );

        // No-op and invalid scale factors must not mutate state or bump revision.
        let rev_before = registry.fonts.shared_resources.font_revision();
        assert!(!registry.sync_scale_factor(1.5));
        for invalid in [0.0, -1.5, f32::NAN, f32::INFINITY] {
            assert!(!registry.sync_scale_factor(invalid));
        }
        assert_eq!(registry.fonts.scale_factor, 1.5);
        assert_eq!(registry.fonts.shared_resources.font_revision(), rev_before);

        // Zoom at 1.0x, then transition to 2.0x: logical zoom persists, physical size doubles.
        assert!(registry.sync_scale_factor(1.0));
        assert!(registry.apply_font_zoom(FontZoomAction::In));
        assert_eq!(registry.fonts.effective.size, 17.0);
        assert_eq!(registry.fonts.runtime_size, Some(17.0));
        assert_eq!(registry.fonts.effective_physical_size, 17.0);

        assert!(registry.sync_scale_factor(2.0));
        assert_eq!(registry.fonts.effective.size, 17.0);
        assert_eq!(registry.fonts.runtime_size, Some(17.0));
        assert_eq!(registry.fonts.effective_physical_size, 34.0);
        assert!(registry.fonts.metrics().line_height > metrics_2x.line_height);

        // Reset at 2.0x restores configured logical baseline at 2.0x physical size.
        assert!(registry.apply_font_zoom(FontZoomAction::Reset));
        assert_eq!(registry.fonts.effective.size, 16.0);
        assert_eq!(registry.fonts.runtime_size, None);
        assert_eq!(registry.fonts.effective_physical_size, 32.0);
        assert_eq!(registry.fonts.metrics().line_height, metrics_2x.line_height);

        // Live config reload at 2.0x applies new configured size at 2.0x scale and clears zoom.
        assert!(registry.apply_font_zoom(FontZoomAction::Out));
        assert_eq!(registry.fonts.effective.size, 15.0);
        registry.apply_config(FontSettings {
            family: None,
            size: 18.0,
            ..FontSettings::default()
        });
        assert_eq!(registry.fonts.effective.size, 18.0);
        assert_eq!(registry.fonts.runtime_size, None);
        assert_eq!(registry.fonts.scale_factor, 2.0);
        assert_eq!(registry.fonts.effective_physical_size, 36.0);
    }

    mod gpu {
        use super::*;
        use harbor_ipc::protocol::{
            PaneIdDto, PaneNodeDto, ScratchpadSummaryDto, SessionSnapshotDto, SplitAxisDto,
            TabIdDto, TabSummaryDto, TerminalProjectionDto, WorkspaceTopologyDto,
        };
        use harbor_terminal::Terminal;

        fn attached_renderer_count(registry: &RemotePaneRegistry) -> usize {
            registry
                .panes
                .values()
                .filter(|entry| entry.bridge.has_renderer())
                .count()
        }

        fn has_renderer(registry: &RemotePaneRegistry, session_id: SessionIdDto) -> bool {
            registry
                .panes
                .get(&session_id)
                .is_some_and(|entry| entry.bridge.has_renderer())
        }

        fn leaf(pane: u64, session: u64) -> PaneNodeDto {
            PaneNodeDto::Leaf {
                pane_id: PaneIdDto(pane),
                session_id: SessionIdDto(session),
                is_remote_ssh: false,
            }
        }

        fn split(first: PaneNodeDto, second: PaneNodeDto) -> PaneNodeDto {
            PaneNodeDto::Split {
                axis: SplitAxisDto::Vertical,
                ratio: 0.5,
                first: Box::new(first),
                second: Box::new(second),
            }
        }

        fn tab(id: u64, focused: u64, tree: PaneNodeDto) -> TabSummaryDto {
            TabSummaryDto {
                id: TabIdDto(id),
                group_id: None,
                title: format!("Tab {id}"),
                focused_pane: PaneIdDto(focused),
                maximized_pane: None,
                unread: false,
                command_status: None,
                progress: harbor_terminal::events::ProgressState::Hidden,
                program_status: None,
                needs_attention: false,
                broadcast_input: false,
                tree,
            }
        }

        fn session_snapshot(id: u64, text: &str) -> SessionSnapshotDto {
            let mut term = Terminal::new_headless(8, 24);
            term.put_str(text);
            let now = Instant::now();
            let update = term.read_update(now);
            SessionSnapshotDto {
                session_id: SessionIdDto(id),
                update_id: 1,
                projection: TerminalProjectionDto::from_projection(update.projection(), true, now),
            }
        }

        #[test]
        #[ignore = "gpu: run the matching explicit test recipe"]
        fn remote_pane_registry_lazy_attaches_only_active_tab_and_detaches_on_switch() {
            let (device, queue) = crate::test_gpu::device();
            let topology = WorkspaceTopologyDto {
                groups: Vec::new(),
                rail_order: Vec::new(),
                tabs: vec![
                    tab(1, 1, split(leaf(1, 1), leaf(2, 2))),
                    tab(2, 3, split(leaf(3, 3), split(leaf(4, 4), leaf(5, 5)))),
                    tab(3, 6, split(leaf(6, 6), split(leaf(7, 7), leaf(8, 8)))),
                ],
                active_tab: Some(TabIdDto(1)),
                scratchpad: None,
            };
            let mut registry = RemotePaneRegistry::from_device_queue(
                device,
                queue,
                wgpu::TextureFormat::Bgra8UnormSrgb,
                FontSettings {
                    family: None,
                    size: 14.0,
                    ..FontSettings::default()
                },
                1.0,
                false,
                Default::default(),
                Default::default(),
            )
            .expect("init remote pane registry");

            let sessions = (1..=8)
                .map(|id| session_snapshot(id, &format!("pane-{id}")))
                .collect();
            let ui = WorkspaceUiController::new(Vec::new(), None, 800.0);
            registry.apply_workspace_snapshot(topology.clone(), sessions, (800, 600), 800.0, &ui);

            // Only active tab (Tab 1: sessions 1, 2) gets GPU render pipelines.
            assert_eq!(attached_renderer_count(&registry), 2);
            for sid in [1, 2] {
                assert!(has_renderer(&registry, SessionIdDto(sid)));
            }
            for sid in 3..=8 {
                assert!(!has_renderer(&registry, SessionIdDto(sid)));
            }

            // Adding a pane to an inactive tab must not instantiate a GPU pipeline.
            let mut with_extra_inactive = topology.clone();
            with_extra_inactive.tabs[2].tree =
                split(split(leaf(6, 6), leaf(7, 7)), split(leaf(8, 8), leaf(9, 9)));
            registry.apply_topology_changed(with_extra_inactive.clone(), (800, 600), 800.0, &ui);
            assert_eq!(attached_renderer_count(&registry), 2);
            assert!(!has_renderer(&registry, SessionIdDto(9)));

            // Switching to Tab 2 detaches Tab 1 pipelines and lazily attaches Tab 2's 3 panes.
            let mut tab2_active = with_extra_inactive;
            tab2_active.active_tab = Some(TabIdDto(2));
            registry.apply_topology_changed(tab2_active.clone(), (800, 600), 800.0, &ui);
            assert_eq!(attached_renderer_count(&registry), 3);
            for sid in [1, 2, 6, 7, 8, 9] {
                assert!(!has_renderer(&registry, SessionIdDto(sid)));
            }
            for sid in [3, 4, 5] {
                assert!(has_renderer(&registry, SessionIdDto(sid)));
            }

            // Switching back to Tab 1 re-attaches cleanly while preserving cached projections.
            let mut tab1_active = tab2_active;
            tab1_active.active_tab = Some(TabIdDto(1));
            registry.apply_topology_changed(tab1_active, (800, 600), 800.0, &ui);
            assert_eq!(attached_renderer_count(&registry), 2);
            for sid in [1, 2] {
                assert!(has_renderer(&registry, SessionIdDto(sid)));
                let entry = registry.get(&SessionIdDto(sid)).expect("pane exists");
                assert!(entry.remote.latest_projection().is_some());
            }
            for sid in 3..=9 {
                assert!(!has_renderer(&registry, SessionIdDto(sid)));
            }
        }

        #[test]
        #[ignore = "gpu: run the matching explicit test recipe"]
        fn remote_pane_registry_single_swap_font_zoom_and_reload_updates_active_panes() {
            let (device, queue) = crate::test_gpu::device();
            let topology = WorkspaceTopologyDto {
                groups: Vec::new(),
                rail_order: Vec::new(),
                tabs: vec![
                    tab(1, 1, split(leaf(1, 1), leaf(2, 2))),
                    tab(2, 3, leaf(3, 3)),
                ],
                active_tab: Some(TabIdDto(1)),
                scratchpad: None,
            };
            let mut registry = RemotePaneRegistry::from_device_queue(
                device,
                queue,
                wgpu::TextureFormat::Bgra8UnormSrgb,
                FontSettings {
                    family: None,
                    size: 14.0,
                    ..FontSettings::default()
                },
                1.0,
                false,
                Default::default(),
                Default::default(),
            )
            .expect("init remote pane registry");

            let sessions = vec![
                session_snapshot(1, "active-1"),
                session_snapshot(2, "active-2"),
                session_snapshot(3, "inactive-3"),
            ];
            let ui = WorkspaceUiController::new(Vec::new(), None, 800.0);
            registry.apply_workspace_snapshot(topology, sessions, (800, 600), 800.0, &ui);

            let rev0 = registry.fonts.shared_resources.font_revision();
            let m0 = registry.fonts.metrics();

            // Font zoom performs a single atomic swap on shared resources.
            assert!(registry.apply_font_zoom(FontZoomAction::In));
            assert_eq!(registry.fonts.shared_resources.font_revision(), rev0 + 1);
            assert!(registry.fonts.metrics().line_height > m0.line_height);
            assert_eq!(attached_renderer_count(&registry), 2);
            assert!(!has_renderer(&registry, SessionIdDto(3)));

            // Config reload also performs a single atomic swap and clears zoom override.
            registry.apply_config(FontSettings {
                family: None,
                size: 20.0,
                ..FontSettings::default()
            });
            assert_eq!(registry.fonts.shared_resources.font_revision(), rev0 + 2);
            assert_eq!(registry.fonts.effective.size, 20.0);
            assert_eq!(registry.fonts.runtime_size, None);
            assert_eq!(attached_renderer_count(&registry), 2);
            assert!(!has_renderer(&registry, SessionIdDto(3)));

            // Invalid font reload preserves prior shared resources, metrics, and active font size.
            let metrics_20 = registry.fonts.metrics();
            registry.apply_config(FontSettings {
                family: None,
                size: 0.0,
                ..FontSettings::default()
            });
            assert_eq!(registry.fonts.shared_resources.font_revision(), rev0 + 2);
            assert_eq!(registry.fonts.effective.size, 20.0);
            assert_eq!(registry.fonts.metrics().line_height, metrics_20.line_height);

            // UI-only font changes do not rebuild terminal FontBook or bump font_revision.
            registry.apply_config(FontSettings {
                family: None,
                size: 20.0,
                fallback: Vec::new(),
                ui: harbor_config::UiFontSettings {
                    family: Some("Segoe UI".to_owned()),
                    size: 18.0,
                    fallback: vec!["Microsoft YaHei".to_owned()],
                },
            });
            assert_eq!(registry.fonts.shared_resources.font_revision(), rev0 + 2);
            assert_eq!(registry.fonts.effective.ui.size, 18.0);

            // Terminal fallback and UI font settings survive font zoom.
            registry.apply_config(FontSettings {
                family: None,
                size: 20.0,
                fallback: vec!["Microsoft YaHei".to_owned()],
                ui: harbor_config::UiFontSettings {
                    family: None,
                    size: 16.0,
                    fallback: vec!["Microsoft YaHei".to_owned()],
                },
            });
            assert_eq!(registry.fonts.shared_resources.font_revision(), rev0 + 3);
            assert!(registry.apply_font_zoom(FontZoomAction::In));
            assert_eq!(registry.fonts.effective.fallback, vec!["Microsoft YaHei"]);
            assert_eq!(registry.fonts.effective.ui.size, 16.0);
        }

        #[test]
        #[ignore = "gpu: run the matching explicit test recipe"]
        fn remote_pane_registry_retains_scratchpad_bridge_across_tab_switch_and_promote() {
            let (device, queue) = crate::test_gpu::device();
            let base_topology = WorkspaceTopologyDto {
                groups: Vec::new(),
                rail_order: Vec::new(),
                tabs: vec![tab(1, 1, leaf(1, 1)), tab(2, 2, leaf(2, 2))],
                active_tab: Some(TabIdDto(1)),
                scratchpad: Some(ScratchpadSummaryDto {
                    session_id: SessionIdDto(90),
                    title: "scratch".to_owned(),
                    unread: false,
                    command_status: None,
                    progress: harbor_terminal::events::ProgressState::Hidden,
                    program_status: None,
                    needs_attention: false,
                }),
            };
            let mut registry = RemotePaneRegistry::from_device_queue(
                device,
                queue,
                wgpu::TextureFormat::Bgra8UnormSrgb,
                FontSettings {
                    family: None,
                    size: 14.0,
                    ..FontSettings::default()
                },
                1.0,
                false,
                Default::default(),
                Default::default(),
            )
            .expect("init remote pane registry");

            let sessions = vec![
                session_snapshot(1, "tab-1"),
                session_snapshot(2, "tab-2"),
                session_snapshot(90, "scratchpad"),
            ];
            let ui = WorkspaceUiController::new(Vec::new(), None, 800.0);
            // Hot reattach with existing server scratchpad starts minimized with live bridge,
            // but no GPU render pipeline until expanded.
            let sync = registry.apply_workspace_snapshot(
                base_topology.clone(),
                sessions,
                (800, 600),
                800.0,
                &ui,
            );
            assert!(!sync.became_expanded);
            assert!(ui.scratchpad().is_minimized());
            assert!(!has_renderer(&registry, SessionIdDto(90)));
            let original_draw_id = registry.get(&SessionIdDto(90)).unwrap().draw_id;

            // Expand scratchpad, sync visibility, switch tabs, and verify draw_id and bridge survive.
            assert!(ui.scratchpad().expand());
            registry.sync_renderer_visibility((800, 600), &ui);
            assert!(has_renderer(&registry, SessionIdDto(90)));
            let mut tab2_active = base_topology.clone();
            tab2_active.active_tab = Some(TabIdDto(2));
            registry.apply_topology_changed(tab2_active.clone(), (800, 600), 800.0, &ui);
            assert!(ui.scratchpad().is_expanded());
            assert_eq!(
                registry.get(&SessionIdDto(90)).unwrap().draw_id,
                original_draw_id
            );
            assert!(has_renderer(&registry, SessionIdDto(90)));

            // Minimizing the scratchpad releases its GPU pipeline while keeping its bridge.
            assert!(ui.scratchpad().minimize(Instant::now()));
            registry.sync_renderer_visibility((800, 600), &ui);
            assert!(!has_renderer(&registry, SessionIdDto(90)));

            // Re-expand before promoting to tab 3.
            assert!(ui.scratchpad().expand());
            registry.sync_renderer_visibility((800, 600), &ui);
            assert!(has_renderer(&registry, SessionIdDto(90)));

            // Promote to tab 3: exact draw_id & renderer stay attached without recreating bridge,
            // and controller transitions to Closed.
            let mut promoted = tab2_active;
            promoted.scratchpad = None;
            promoted.tabs.push(tab(3, 3, leaf(3, 90)));
            promoted.active_tab = Some(TabIdDto(3));
            let promo_sync = registry.apply_topology_changed(promoted, (800, 600), 800.0, &ui);
            assert!(promo_sync.closed_or_lost);
            assert!(!ui.scratchpad().has_live_session());
            assert_eq!(
                registry.get(&SessionIdDto(90)).unwrap().draw_id,
                original_draw_id
            );
            assert!(has_renderer(&registry, SessionIdDto(90)));
        }

        #[test]
        fn active_session_ids_exclude_minimized_window_occluded_splits_and_hidden_scratchpad() {
            let mut split_tab = tab(1, 1, split(leaf(1, 1), leaf(2, 2)));
            split_tab.maximized_pane = Some(PaneIdDto(1));
            let mut topology = WorkspaceTopologyDto {
                active_tab: Some(TabIdDto(1)),
                groups: Vec::new(),
                tabs: vec![split_tab],
                rail_order: Vec::new(),
                scratchpad: Some(ScratchpadSummaryDto {
                    session_id: SessionIdDto(90),
                    title: "scratch".to_owned(),
                    unread: false,
                    command_status: None,
                    progress: harbor_terminal::events::ProgressState::Hidden,
                    program_status: None,
                    needs_attention: false,
                }),
            };

            // Minimized 0x0 window detaches everything.
            assert!(collect_active_tab_session_ids(&topology, true, false).is_empty());
            assert!(collect_active_tab_session_ids(&topology, false, false).is_empty());

            // Maximized pane excludes occluded split sibling (2) and hidden scratchpad (90).
            assert_eq!(
                collect_active_tab_session_ids(&topology, false, true),
                HashSet::from([SessionIdDto(1)])
            );
            // Expanding scratchpad includes only maximized pane (1) + scratchpad (90).
            assert_eq!(
                collect_active_tab_session_ids(&topology, true, true),
                HashSet::from([SessionIdDto(1), SessionIdDto(90)])
            );
            // Unmaximizing attaches sibling pane (2) again.
            topology.tabs[0].maximized_pane = None;
            assert_eq!(
                collect_active_tab_session_ids(&topology, false, true),
                HashSet::from([SessionIdDto(1), SessionIdDto(2)])
            );
        }
    }
}
