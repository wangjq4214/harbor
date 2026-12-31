//! Workspace topology projection, lazy renderer visibility, and pane allocation sync.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use harbor_app::pane::layout::PaneLayout;
use harbor_app::tab_model::{PaneBinding, PaneId, SessionId, TabGroupId, TabId, TabSnapshot};
use harbor_app::terminal_view::{TerminalWidgetBridge, terminal_target_and_size};
use harbor_app::workspace::WorkspaceUiController;
use harbor_ipc::protocol::{
    ClientMessage, PaneGeometryDto, PaneIdDto, PaneNodeDto, PaneResizeDto, SessionIdDto,
    SessionSnapshotDto, WorkspaceTopologyDto,
};
use harbor_terminal::input::TerminalEvent;
use harbor_terminal::render::TerminalRenderPipeline;
use harbor_terminal::{Terminal, TerminalProjection, TerminalSize};
use harbor_widget::ext::ExternalDrawId;
use harbor_widget::prelude::SplitController;
use harbor_widget::winit::WinitWindowHost;

use super::super::convert;
use super::super::ipc_slot::send_via_slot;
use super::{PaneAllocationSync, RemotePaneEntry, RemotePaneRegistry};

pub(super) const RESIZE_THROTTLE: Duration = Duration::from_millis(60);

pub(super) fn plan_pane_resize(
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

impl RemotePaneRegistry {
    pub(in crate::remote_session) fn apply_workspace_snapshot(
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

    pub(in crate::remote_session) fn apply_topology_changed(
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

    pub(in crate::remote_session) fn sync_renderer_visibility(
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
                command_duration_ms: tab.command_duration_ms,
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

    pub(in crate::remote_session) fn sync_pane_allocations(
        &mut self,
        workspace_ui: &WorkspaceUiController,
        host: &WinitWindowHost,
    ) -> PaneAllocationSync {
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
                geometries.push(PaneGeometryDto::from_render_geometry(sid, target, &metrics));
            }
        }

        for (sid, entry) in &mut self.panes {
            if !visible_sids.contains(sid) {
                entry.pending_resize = None;
            }
        }

        PaneAllocationSync {
            geometries,
            resizes,
            next_deadline: earliest_deadline,
        }
    }
}

fn default_projection(backdrop_available: bool) -> TerminalProjection {
    let mut terminal = Terminal::new_headless(24, 80);
    terminal.set_backdrop_available(backdrop_available);
    terminal.read_update(Instant::now()).projection().clone()
}

pub(super) fn collect_active_tab_session_ids(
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

pub(super) fn find_session_for_pane(node: &PaneNodeDto, target: PaneIdDto) -> Option<SessionIdDto> {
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
