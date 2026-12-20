//! Root-level Component adapting widget paint and input to terminal boundaries.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use harbor_terminal::{
    DirtyRange, MouseTrackingMode, RenderTarget, RenderViewport, Terminal, TerminalEvent,
    TerminalFocusEvent, TerminalGpuAccess, TerminalRenderPipeline, TerminalSize, TerminalSnapshot,
    TextMetrics, implicit_url_at, osc8_hyperlink_at, visible_cell_at_position,
};
use harbor_widget::effects::{CursorShape, ImeEffect};
use harbor_widget::input::event::{
    FocusEvent, Key, KeyboardEvent, PointerBoundaryKind, PointerPhase, UiEvent,
};
use harbor_widget::input::event_ctx::EventHandled;
use harbor_widget::scene::primitive::{
    ExternalDrawContext, ExternalDrawFn, ExternalDrawId, ExternalImeFn, ExternalScheduleDemand,
    ExternalScheduleFn,
};
use harbor_widget::widgets::external_surface::{
    ExternalCursorFn, ExternalInputFn, ExternalSurface,
};

use harbor_widget::layout::{Point, Rect};
use harbor_widget::renderer::Viewport;

mod draw;
mod input_map;
mod remote;

#[cfg(test)]
use draw::needs_live_projection;
use draw::{
    dispatch_local_input, draw_local_projection, draw_remote_projection, ime_anchor_for_projection,
};
#[cfg(test)]
use input_map::forward_hyperlink_activation;
pub(crate) use input_map::{gate_suppresses_event, terminal_event_from_ui_event};
use input_map::{is_terminal_wheel, wakes_redraw_for_routed_input};
pub use remote::RemoteTerminalHandle;

/// Converts widget external-draw geometry into a terminal-owned [`RenderTarget`].
pub(crate) fn render_target_from_context(context: &ExternalDrawContext) -> RenderTarget {
    let (origin_x, origin_y, alloc_w, alloc_h) = context.physical_allocation();
    RenderTarget::new_with_scale(
        (origin_x, origin_y),
        (alloc_w, alloc_h),
        context.surface_size(),
        context.scale_factor(),
    )
}

/// Converts a final logical terminal-panel allocation into its render target and PTY grid.
///
/// Invalid or non-drawable geometry is rejected before `RenderViewport` applies its minimum
/// grid clamp, so minimizing a window cannot emit a synthetic resize.
pub fn terminal_target_and_size(
    logical_rect: Rect,
    scale_factor: f32,
    surface_size: (u32, u32),
    metrics: &TextMetrics,
) -> Option<(RenderTarget, TerminalSize)> {
    let coordinates = [
        logical_rect.min.x,
        logical_rect.min.y,
        logical_rect.max.x,
        logical_rect.max.y,
    ];
    if !coordinates.into_iter().all(f32::is_finite)
        || logical_rect.max.x <= logical_rect.min.x
        || logical_rect.max.y <= logical_rect.min.y
        || !scale_factor.is_finite()
        || scale_factor <= 0.0
        || surface_size.0 == 0
        || surface_size.1 == 0
        || !metrics.cell_width.is_finite()
        || metrics.cell_width <= 0.0
        || !metrics.line_height.is_finite()
        || metrics.line_height <= 0.0
    {
        return None;
    }

    let context = ExternalDrawContext::new(
        logical_rect,
        Viewport::new(surface_size.0, surface_size.1, scale_factor),
    );
    let target = render_target_from_context(&context);
    if target.allocation_size.0 == 0 || target.allocation_size.1 == 0 {
        return None;
    }
    let size = RenderViewport::from_target(target, metrics).compute_grid_size();
    // Reject unsupported PTY extents before acquiring a barrier or allocating a model.
    (size.rows <= i16::MAX as usize && size.cols <= i16::MAX as usize).then_some((target, size))
}

/// Converts a final logical terminal-panel allocation into its PTY grid.
///
/// Invalid or non-drawable geometry is rejected before `RenderViewport` applies its minimum
/// grid clamp, so minimizing a window cannot emit a synthetic resize.
pub fn terminal_size_from_allocation(
    logical_rect: Rect,
    scale_factor: f32,
    surface_size: (u32, u32),
    metrics: &TextMetrics,
) -> Option<TerminalSize> {
    terminal_target_and_size(logical_rect, scale_factor, surface_size, metrics)
        .map(|(_, size)| size)
}

/// Invokes `draw` only when the Runtime-supplied id matches the bridge-owned id.
pub(crate) fn dispatch_matched_draw(
    owned_id: impl Into<ExternalDrawId>,
    invoked_id: impl Into<ExternalDrawId>,
    context: &ExternalDrawContext,
    draw: impl FnOnce(RenderTarget),
) {
    let owned_id = owned_id.into();
    let invoked_id = invoked_id.into();
    if invoked_id != owned_id {
        return;
    }
    draw(render_target_from_context(context));
}

/// CPU cell projection is independent of the renderer's pixel/GPU highlight cache.
/// All inputs read by project_content_ranges are qualified here; publication invalidates
/// the key so even different proofs for identical logical positions are revalidated.
#[derive(Default)]
struct DecorationProjection {
    ranges: Vec<harbor_terminal::read_model::ContentRange>,
    key: Option<DecorationProjectionKey>,
    spans: Vec<harbor_terminal::read_model::CellSpan>,
    #[cfg(test)]
    projections: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct DecorationProjectionKey {
    version: harbor_terminal::read_model::ContentVersion,
    history_start: u64,
    scroll_count: usize,
    view_offset: usize,
    rows: usize,
    cols: usize,
}

impl DecorationProjection {
    fn set_ranges(&mut self, ranges: Vec<harbor_terminal::read_model::ContentRange>) {
        self.ranges = ranges;
        self.key = None;
    }

    fn project(&mut self, terminal: &Terminal) -> &[harbor_terminal::read_model::CellSpan] {
        let screen = terminal.screen();
        let key = DecorationProjectionKey {
            version: terminal.content_version(),
            history_start: screen.history_start(),
            scroll_count: screen.scroll_count(),
            view_offset: screen.view_offset(),
            rows: screen.rows(),
            cols: screen.cols(),
        };
        if self.key != Some(key) {
            self.spans = terminal.project_content_ranges(&self.ranges);
            self.key = Some(key);
            #[cfg(test)]
            {
                self.projections += 1;
            }
        }
        &self.spans
    }
}

#[derive(Clone)]
enum BridgeBackend {
    Local {
        terminal: Arc<Mutex<Terminal>>,
        decorations: Arc<Mutex<DecorationProjection>>,
        activate_hyperlink: Arc<dyn Fn(String) + Send + Sync>,
    },
    Remote {
        handle: RemoteTerminalHandle,
        on_event: Arc<dyn Fn(TerminalEvent) + Send + Sync>,
        on_ack: Arc<dyn Fn(u64) + Send + Sync>,
        on_request_sync: Arc<dyn Fn() + Send + Sync>,
    },
}

/// Tracks transient link-hover feedback (pointer cursor and hover underline spans)
/// independently of terminal screen attributes.
#[derive(Default)]
struct TerminalHoverState {
    last_position: Option<(f32, f32)>,
    ctrl_held: bool,
    pointer_down: bool,
    cursor: Option<CursorShape>,
    underline_spans: Vec<DirtyRange>,
}

impl TerminalHoverState {
    fn clear_feedback(&mut self) -> bool {
        self.cursor = None;
        if self.underline_spans.is_empty() {
            false
        } else {
            self.underline_spans.clear();
            true
        }
    }

    fn clear_all(&mut self) -> bool {
        self.last_position = None;
        self.ctrl_held = false;
        self.pointer_down = false;
        self.clear_feedback()
    }

    fn set_feedback(
        &mut self,
        cursor: Option<CursorShape>,
        underline_spans: Vec<DirtyRange>,
    ) -> bool {
        self.cursor = cursor;
        if self.underline_spans != underline_spans {
            self.underline_spans = underline_spans;
            true
        } else {
            false
        }
    }
}

fn evaluate_hover(
    snapshot: &TerminalSnapshot,
    viewport: RenderViewport,
    input_scale: f32,
    position: (f32, f32),
    ctrl_held: bool,
) -> (Option<CursorShape>, Vec<DirtyRange>) {
    if snapshot.input_modes.mouse_tracking != MouseTrackingMode::Disabled {
        return (None, Vec::new());
    }
    let Some((row, col)) = visible_cell_at_position(
        position,
        input_scale,
        snapshot.rows,
        snapshot.cols,
        &viewport,
    ) else {
        return (None, Vec::new());
    };
    if osc8_hyperlink_at(snapshot, row, col).is_some() {
        return (Some(CursorShape::Pointer), Vec::new());
    }
    if ctrl_held && let Some(matched) = implicit_url_at(snapshot, row, col) {
        return (Some(CursorShape::Pointer), matched.spans);
    }
    (None, Vec::new())
}

fn evaluate_hover_for_backend(
    backend: &BridgeBackend,
    renderer: &Mutex<Option<TerminalRenderPipeline>>,
    position: (f32, f32),
    ctrl_held: bool,
) -> (Option<CursorShape>, Vec<DirtyRange>) {
    match backend {
        BridgeBackend::Local { terminal, .. } => {
            let Ok(renderer_guard) = renderer.lock() else {
                return (None, Vec::new());
            };
            let Some(pipeline) = renderer_guard.as_ref() else {
                return (None, Vec::new());
            };
            let viewport = pipeline.viewport();
            let scale = pipeline.raster_scale();
            drop(renderer_guard);
            let Ok(term) = terminal.lock() else {
                return (None, Vec::new());
            };
            let snapshot = term.screen().terminal_snapshot();
            evaluate_hover(&snapshot, viewport, scale, position, ctrl_held)
        }
        BridgeBackend::Remote { handle, .. } => {
            let Ok(state) = handle.state.lock() else {
                return (None, Vec::new());
            };
            let (Some((_, proj, _)), Some((viewport, scale))) =
                (state.projection.as_ref(), state.last_viewport)
            else {
                return (None, Vec::new());
            };
            evaluate_hover(&proj.snapshot, viewport, scale, position, ctrl_held)
        }
    }
}

/// Component that owns the widget draw id and embeds a shared [`Terminal`] or remote projection via [`ExternalSurface`].
#[derive(Clone)]
pub struct TerminalWidgetBridge {
    retired: Arc<AtomicBool>,
    #[cfg(any(test, feature = "test-support"))]
    alt_screen_queries: Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(any(test, feature = "test-support"))]
    activity: Arc<[std::sync::atomic::AtomicUsize; 2]>,
    draw_id: ExternalDrawId,
    backend: BridgeBackend,
    handler: Arc<ExternalDrawFn<'static>>,
    schedule: Arc<ExternalScheduleFn>,
    ime: Arc<ExternalImeFn>,
    on_input: Arc<ExternalInputFn>,
    on_unmount: Arc<harbor_widget::widgets::external_surface::ExternalUnmountFn>,
    cursor: Arc<ExternalCursorFn>,
    hover: Arc<Mutex<TerminalHoverState>>,
    renderer: Arc<Mutex<Option<TerminalRenderPipeline>>>,
}

impl TerminalWidgetBridge {
    /// Host transaction access; the renderer remains shared with this bridge's draw/IME providers.
    pub fn renderer(&self) -> Arc<Mutex<Option<TerminalRenderPipeline>>> {
        Arc::clone(&self.renderer)
    }

    /// Attaches or replaces the GPU render pipeline used by this bridge's draw and IME providers.
    pub fn attach_renderer(&self, renderer: TerminalRenderPipeline) {
        if let Ok(mut guard) = self.renderer.lock() {
            *guard = Some(renderer);
        }
    }

    /// Detaches and drops any attached GPU render pipeline, returning whether one was present.
    pub fn detach_renderer(&self) -> bool {
        self.renderer
            .lock()
            .map(|mut guard| guard.take().is_some())
            .unwrap_or(false)
    }

    /// Reports whether a GPU render pipeline is currently attached to this bridge.
    pub fn has_renderer(&self) -> bool {
        self.renderer
            .lock()
            .map(|guard| guard.is_some())
            .unwrap_or(false)
    }
    pub fn new(
        draw_id: impl Into<ExternalDrawId>,
        terminal: Arc<Mutex<Terminal>>,
        gate_active: Arc<AtomicBool>,
    ) -> Self {
        #[allow(clippy::arc_with_non_send_sync)]
        let bridge = Self::from_backend(
            draw_id.into(),
            BridgeBackend::Local {
                terminal,
                decorations: Arc::new(Mutex::new(DecorationProjection::default())),
                activate_hyperlink: Arc::new(|_| {}),
            },
            Arc::new(Mutex::new(None)),
            gate_active,
        );
        bridge
    }

    /// Product bridge with one concrete GPU projection for this session.
    /// The widget clones only share this renderer; they never own another session.
    pub fn new_rendered_with_hyperlink_activation(
        draw_id: impl Into<ExternalDrawId>,
        terminal: Arc<Mutex<Terminal>>,
        renderer: TerminalRenderPipeline,
        gate_active: Arc<AtomicBool>,
        activate_hyperlink: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Self {
        #[allow(clippy::arc_with_non_send_sync)]
        let renderer = Arc::new(Mutex::new(Some(renderer)));
        Self::from_backend(
            draw_id.into(),
            BridgeBackend::Local {
                terminal,
                decorations: Arc::new(Mutex::new(DecorationProjection::default())),
                activate_hyperlink,
            },
            renderer,
            gate_active,
        )
    }

    /// Creates a remote-projection bridge backed by IPC snapshots/deltas without a local PTY.
    pub fn new_remote(
        draw_id: impl Into<ExternalDrawId>,
        renderer: Option<TerminalRenderPipeline>,
        gate_active: Arc<AtomicBool>,
        on_remote_event: Arc<dyn Fn(TerminalEvent) + Send + Sync>,
        on_ack: Arc<dyn Fn(u64) + Send + Sync>,
        on_request_sync: Arc<dyn Fn() + Send + Sync>,
    ) -> (Self, RemoteTerminalHandle) {
        let remote = RemoteTerminalHandle::new();
        #[allow(clippy::arc_with_non_send_sync)]
        let renderer = Arc::new(Mutex::new(renderer));
        let bridge = Self::from_backend(
            draw_id.into(),
            BridgeBackend::Remote {
                handle: remote.clone(),
                on_event: on_remote_event,
                on_ack,
                on_request_sync,
            },
            renderer,
            gate_active,
        );
        (bridge, remote)
    }

    fn from_backend(
        draw_id: ExternalDrawId,
        backend: BridgeBackend,
        renderer: Arc<Mutex<Option<TerminalRenderPipeline>>>,
        gate_active: Arc<AtomicBool>,
    ) -> Self {
        let retired = Arc::new(AtomicBool::new(false));
        let hover = Arc::new(Mutex::new(TerminalHoverState::default()));
        #[cfg(any(test, feature = "test-support"))]
        let activity: Arc<[std::sync::atomic::AtomicUsize; 2]> = Arc::default();
        #[cfg(any(test, feature = "test-support"))]
        let draw_activity = activity.clone();
        #[cfg(any(test, feature = "test-support"))]
        let schedule_activity = activity.clone();

        let draw_retired = Arc::clone(&retired);
        let draw_backend = backend.clone();
        let draw_renderer = renderer.clone();
        let draw_hover = Arc::clone(&hover);
        // ExternalDrawFn is UI-thread local; both resources have this tab's lifetime.
        #[allow(clippy::arc_with_non_send_sync)]
        let handler: Arc<ExternalDrawFn<'static>> =
            Arc::new(move |id, context, external_gpu, pass, mode| {
                if draw_retired.load(Ordering::Acquire) {
                    return;
                }
                #[cfg(any(test, feature = "test-support"))]
                draw_activity[0].fetch_add(1, Ordering::Relaxed);
                dispatch_matched_draw(draw_id, id, context, |target| {
                    let Ok(mut renderer_guard) = draw_renderer.lock() else {
                        return;
                    };
                    let Some(renderer) = renderer_guard.as_mut() else {
                        // Headless bridges and inactive-tab bridges have no GPU pipeline attached.
                        return;
                    };
                    let hover_underline = draw_hover
                        .lock()
                        .map(|h| h.underline_spans.clone())
                        .unwrap_or_default();
                    let gpu = TerminalGpuAccess::new(
                        external_gpu.device(),
                        external_gpu.queue(),
                        external_gpu.target_format(),
                    );
                    match &draw_backend {
                        BridgeBackend::Local {
                            terminal,
                            decorations,
                            ..
                        } => draw_local_projection(
                            terminal,
                            decorations,
                            &hover_underline,
                            renderer,
                            gpu,
                            target,
                            pass,
                            mode,
                        ),
                        BridgeBackend::Remote {
                            handle,
                            on_ack,
                            on_request_sync,
                            ..
                        } => draw_remote_projection(
                            handle,
                            &hover_underline,
                            on_ack.as_ref(),
                            on_request_sync.as_ref(),
                            renderer,
                            gpu,
                            target,
                            pass,
                            mode,
                        ),
                    }
                });
            });

        let schedule_retired = Arc::clone(&retired);
        let schedule_backend = backend.clone();
        #[allow(clippy::arc_with_non_send_sync)]
        let schedule: Arc<ExternalScheduleFn> = Arc::new(move |id, now| {
            if schedule_retired.load(Ordering::Acquire) || id != draw_id {
                return ExternalScheduleDemand::empty();
            }
            #[cfg(any(test, feature = "test-support"))]
            schedule_activity[1].fetch_add(1, Ordering::Relaxed);
            match &schedule_backend {
                BridgeBackend::Local { terminal, .. } => {
                    schedule_demand_for_terminal(draw_id, id, terminal, now)
                }
                BridgeBackend::Remote { handle, .. } => handle
                    .state
                    .lock()
                    .map(|state| state.schedule_demand(now))
                    .unwrap_or_else(|_| ExternalScheduleDemand::empty()),
            }
        });

        let ime_retired = Arc::clone(&retired);
        let ime_backend = backend.clone();
        let ime_renderer = renderer.clone();
        #[allow(clippy::arc_with_non_send_sync)]
        let ime: Arc<ExternalImeFn> = Arc::new(move |id, context| {
            if ime_retired.load(Ordering::Acquire) || id != draw_id {
                return None;
            }
            let target = render_target_from_context(context);
            let mut effect = ImeEffect::set_allowed(true);
            let position = (|| {
                let mut renderer_guard = ime_renderer.lock().ok()?;
                let renderer = renderer_guard.as_mut()?;
                renderer.sync_shared_fonts();
                match &ime_backend {
                    BridgeBackend::Local { terminal, .. } => {
                        let term = terminal.lock().ok()?;
                        term.ime_candidate_position_with_metrics(target, renderer.metrics())
                    }
                    BridgeBackend::Remote { handle, .. } => {
                        let state = handle.state.lock().ok()?;
                        let (_, proj, _) = state.projection.as_ref()?;
                        let preedit = proj.preedit.as_ref()?;
                        let viewport = RenderViewport::from_target(target, renderer.metrics());
                        Some(ime_anchor_for_projection(
                            preedit,
                            (proj.snapshot.cursor_x, proj.snapshot.cursor_y),
                            proj.snapshot.rows,
                            proj.snapshot.cols,
                            &viewport,
                        ))
                    }
                }
            })();
            if let Some((x, y)) = position {
                effect.position =
                    Some(Point::new(x / target.scale_factor, y / target.scale_factor));
            }
            Some(effect)
        });

        let input_retired = Arc::clone(&retired);
        let input_backend = backend.clone();
        let input_hover = Arc::clone(&hover);
        let input_renderer = Arc::clone(&renderer);
        #[allow(clippy::arc_with_non_send_sync)]
        let on_input: Arc<ExternalInputFn> = Arc::new(move |event, ctx| {
            if input_retired.load(Ordering::Acquire)
                || gate_suppresses_event(gate_active.load(Ordering::Acquire), event)
            {
                return EventHandled::Handled;
            }
            if let UiEvent::PointerBoundary(boundary) = event {
                if boundary.kind == PointerBoundaryKind::Leave {
                    let underline_changed = input_hover.lock().is_ok_and(|mut h| {
                        h.last_position = None;
                        h.pointer_down = false;
                        h.clear_feedback()
                    });
                    if underline_changed {
                        if let BridgeBackend::Remote { handle, .. } = &input_backend {
                            handle.mark_dirty();
                        }
                        ctx.invalidate_paint();
                    }
                }
                return EventHandled::Handled;
            }

            let hover_underline_changed = match event {
                UiEvent::Pointer(p) => {
                    let Ok(mut h) = input_hover.lock() else {
                        return EventHandled::Ignored;
                    };
                    h.ctrl_held = p.modifiers.ctrl;
                    match p.phase {
                        PointerPhase::Down => {
                            h.pointer_down = true;
                            h.last_position = Some((p.position.x, p.position.y));
                            h.clear_feedback()
                        }
                        PointerPhase::Cancel => {
                            h.pointer_down = false;
                            h.clear_feedback()
                        }
                        PointerPhase::Up => {
                            h.pointer_down = false;
                            h.last_position = Some((p.position.x, p.position.y));
                            let ctrl = h.ctrl_held;
                            drop(h);
                            let (cursor, spans) = evaluate_hover_for_backend(
                                &input_backend,
                                &input_renderer,
                                (p.position.x, p.position.y),
                                ctrl,
                            );
                            input_hover
                                .lock()
                                .is_ok_and(|mut h| h.set_feedback(cursor, spans))
                        }
                        PointerPhase::Move => {
                            h.last_position = Some((p.position.x, p.position.y));
                            if h.pointer_down {
                                h.clear_feedback()
                            } else {
                                let ctrl = h.ctrl_held;
                                drop(h);
                                let (cursor, spans) = evaluate_hover_for_backend(
                                    &input_backend,
                                    &input_renderer,
                                    (p.position.x, p.position.y),
                                    ctrl,
                                );
                                input_hover
                                    .lock()
                                    .is_ok_and(|mut h| h.set_feedback(cursor, spans))
                            }
                        }
                        PointerPhase::WheelLine { .. } | PointerPhase::WheelPixel { .. } => {
                            h.clear_feedback()
                        }
                    }
                }
                UiEvent::Keyboard(KeyboardEvent::KeyDown { key, modifiers, .. }) => {
                    let is_ctrl_key = matches!(key, Key::ControlLeft | Key::ControlRight);
                    let next_ctrl = modifiers.ctrl || is_ctrl_key;
                    let Ok(mut h) = input_hover.lock() else {
                        return EventHandled::Ignored;
                    };
                    if h.ctrl_held != next_ctrl || is_ctrl_key {
                        h.ctrl_held = next_ctrl;
                        if !h.pointer_down
                            && let Some(pos) = h.last_position
                        {
                            drop(h);
                            let (cursor, spans) = evaluate_hover_for_backend(
                                &input_backend,
                                &input_renderer,
                                pos,
                                next_ctrl,
                            );
                            input_hover
                                .lock()
                                .is_ok_and(|mut h| h.set_feedback(cursor, spans))
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                }
                UiEvent::Keyboard(KeyboardEvent::KeyUp { key, modifiers, .. }) => {
                    let is_ctrl_key = matches!(key, Key::ControlLeft | Key::ControlRight);
                    let next_ctrl = if is_ctrl_key { false } else { modifiers.ctrl };
                    let Ok(mut h) = input_hover.lock() else {
                        return EventHandled::Ignored;
                    };
                    if h.ctrl_held != next_ctrl || is_ctrl_key {
                        h.ctrl_held = next_ctrl;
                        if !h.pointer_down
                            && let Some(pos) = h.last_position
                        {
                            drop(h);
                            let (cursor, spans) = evaluate_hover_for_backend(
                                &input_backend,
                                &input_renderer,
                                pos,
                                next_ctrl,
                            );
                            input_hover
                                .lock()
                                .is_ok_and(|mut h| h.set_feedback(cursor, spans))
                        } else {
                            false
                        }
                    } else {
                        false
                    }
                }
                UiEvent::Focus(FocusEvent::Lost) => {
                    input_hover.lock().is_ok_and(|mut h| h.clear_all())
                }
                _ => false,
            };

            let wheel = is_terminal_wheel(event);
            let key_wakes = wakes_redraw_for_routed_input(event);
            let Some(mapped) = terminal_event_from_ui_event(event.clone()) else {
                if hover_underline_changed {
                    if let BridgeBackend::Remote { handle, .. } = &input_backend {
                        handle.mark_dirty();
                    }
                    ctx.invalidate_paint();
                }
                return EventHandled::Ignored;
            };

            let invalidate = match &input_backend {
                BridgeBackend::Local {
                    terminal,
                    activate_hyperlink,
                    ..
                } => dispatch_local_input(
                    terminal,
                    activate_hyperlink.as_ref(),
                    mapped,
                    wheel,
                    key_wakes,
                    ctx,
                ),
                BridgeBackend::Remote {
                    handle, on_event, ..
                } => {
                    let blink_redraw = handle.on_local_event(&mapped, std::time::Instant::now());
                    on_event(mapped);
                    key_wakes || blink_redraw
                }
            };
            if invalidate || hover_underline_changed {
                if hover_underline_changed
                    && let BridgeBackend::Remote { handle, .. } = &input_backend
                {
                    handle.mark_dirty();
                }
                ctx.invalidate_paint();
            }
            EventHandled::Handled
        });

        let cursor_hover = Arc::clone(&hover);
        let cursor_retired = Arc::clone(&retired);
        #[allow(clippy::arc_with_non_send_sync)]
        let cursor: Arc<ExternalCursorFn> = Arc::new(move || {
            if cursor_retired.load(Ordering::Acquire) {
                return None;
            }
            cursor_hover.lock().ok().and_then(|h| h.cursor)
        });

        let unmount_backend = backend.clone();
        let unmount_hover = Arc::clone(&hover);
        #[allow(clippy::arc_with_non_send_sync)]
        let on_unmount: Arc<harbor_widget::widgets::external_surface::ExternalUnmountFn> =
            Arc::new(move || {
                if let Ok(mut h) = unmount_hover.lock() {
                    h.clear_all();
                }
                let lost = TerminalEvent::Focus(TerminalFocusEvent::Lost);
                match &unmount_backend {
                    BridgeBackend::Local { terminal, .. } => {
                        if let Ok(mut term) = terminal.lock() {
                            let _ = term.handle_event_with_outcome(lost);
                        }
                    }
                    BridgeBackend::Remote {
                        handle, on_event, ..
                    } => {
                        let _ = handle.on_local_event(&lost, std::time::Instant::now());
                        on_event(lost);
                    }
                }
            });

        Self {
            retired,
            #[cfg(any(test, feature = "test-support"))]
            alt_screen_queries: Arc::default(),
            #[cfg(any(test, feature = "test-support"))]
            activity,
            draw_id,
            backend,
            handler,
            schedule,
            ime,
            on_input,
            on_unmount,
            cursor,
            hover,
            renderer,
        }
    }

    #[cfg(test)]
    fn decorations(&self) -> &Arc<Mutex<DecorationProjection>> {
        match &self.backend {
            BridgeBackend::Local { decorations, .. } => decorations,
            BridgeBackend::Remote { .. } => panic!("remote bridge has no local decorations"),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn decoration_ranges(&self) -> Vec<harbor_terminal::read_model::ContentRange> {
        match &self.backend {
            BridgeBackend::Local { decorations, .. } => decorations.lock().unwrap().ranges.clone(),
            BridgeBackend::Remote { .. } => Vec::new(),
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn alt_screen_queries(&self) -> usize {
        self.alt_screen_queries.load(Ordering::Relaxed)
    }
    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn activity(&self) -> (usize, usize) {
        (
            self.activity[0].load(Ordering::Relaxed),
            self.activity[1].load(Ordering::Relaxed),
        )
    }
    /// Application-published proven ranges, never physical coordinates or query policy.
    pub fn set_decorations(&self, ranges: Vec<harbor_terminal::read_model::ContentRange>) {
        if let BridgeBackend::Local { decorations, .. } = &self.backend {
            decorations
                .lock()
                .expect("decoration lock")
                .set_ranges(ranges);
        }
    }

    pub(crate) fn shares_registration(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.retired, &other.retired)
    }
    pub(crate) fn is_bound_to(&self, terminal: &Arc<Mutex<Terminal>>) -> bool {
        match &self.backend {
            BridgeBackend::Local {
                terminal: bound, ..
            } => Arc::ptr_eq(bound, terminal),
            BridgeBackend::Remote { .. } => false,
        }
    }

    /// Revokes all retained callbacks; unmount alone deliberately does not do this.
    pub fn retire(&self) {
        self.retired.store(true, Ordering::Release);
        if let Ok(mut h) = self.hover.lock() {
            h.clear_all();
        }
        self.set_decorations(Vec::new());
        if let BridgeBackend::Remote { handle, .. } = &self.backend {
            handle.clear_images();
        }
        self.detach_renderer();
    }

    /// Advance one Host-admitted resize for an unpublished allocation.
    pub(crate) fn advance_allocation_resize(
        &self,
        allocation: Option<Rect>,
        scale: f32,
        surface: (u32, u32),
        metrics: &TextMetrics,
    ) -> anyhow::Result<bool> {
        let BridgeBackend::Local { terminal, .. } = &self.backend else {
            return Ok(false);
        };
        let mut terminal = terminal
            .lock()
            .map_err(|_| anyhow::anyhow!("terminal lock unavailable"))?;
        terminal.use_host_resize_scheduling();
        if let Some(size) =
            allocation.and_then(|rect| terminal_size_from_allocation(rect, scale, surface, metrics))
        {
            let _ = terminal.request_resize(size)?;
        }
        Ok(terminal.advance_resize()?.committed())
    }
    /// Widget-facing external draw identifier owned by this bridge.
    pub fn draw_id(&self) -> ExternalDrawId {
        self.draw_id
    }

    /// Reports whether the active selection would produce non-empty copied text.
    pub fn has_non_empty_selection(&self) -> bool {
        if self.retired.load(Ordering::Acquire) {
            return false;
        }
        match &self.backend {
            BridgeBackend::Remote { handle, .. } => handle.has_selection(),
            BridgeBackend::Local { terminal, .. } => terminal
                .lock()
                .is_ok_and(|terminal| terminal.has_non_empty_selection()),
        }
    }

    /// Reports whether terminal input currently targets the alternate screen.
    pub fn is_alt_screen(&self) -> bool {
        #[cfg(any(test, feature = "test-support"))]
        self.alt_screen_queries.fetch_add(1, Ordering::Relaxed);
        if self.retired.load(Ordering::Acquire) {
            return false;
        }
        match &self.backend {
            BridgeBackend::Remote { handle, .. } => handle.is_alt_screen(),
            BridgeBackend::Local { terminal, .. } => terminal.lock().is_ok_and(|mut terminal| {
                // Preserve fresh mode ingestion without copying the visible grid.
                terminal.drain_pty();
                terminal.is_alt_screen()
            }),
        }
    }
}

/// Creates the leaf widget that renders a terminal bridge without an extra component wrapper.
pub fn terminal_widget(bridge: TerminalWidgetBridge) -> ExternalSurface {
    ExternalSurface::new(bridge.draw_id())
        .on_draw(Arc::clone(&bridge.handler))
        .schedule_with(Arc::clone(&bridge.schedule))
        .ime_with(Arc::clone(&bridge.ime))
        .on_input(Arc::clone(&bridge.on_input))
        .on_unmount(Arc::clone(&bridge.on_unmount))
        .cursor_with(Arc::clone(&bridge.cursor))
}

/// Attach product focus intent without making the generic surface interpret pane IDs.
#[doc(hidden)]
pub fn terminal_widget_with_focus(
    bridge: TerminalWidgetBridge,
    focused: impl Fn() + 'static,
    geometry: impl Fn() -> Option<(RenderTarget, TextMetrics)> + 'static,
) -> ExternalSurface {
    let input = bridge.on_input.clone();
    let retired = bridge.retired.clone();
    let backend = bridge.backend.clone();
    #[allow(clippy::arc_with_non_send_sync)]
    let handler: Arc<ExternalInputFn> = Arc::new(move |event, ctx| {
        if !retired.load(Ordering::Acquire)
            && matches!(
                event,
                UiEvent::Focus(FocusEvent::Gained | FocusEvent::GainedVisible)
            )
        {
            focused();
        }
        // Runtime commits layout before dispatch. Refresh from that exact pane
        // observation so the first click after a split/drag need not wait for draw.
        if !retired.load(Ordering::Acquire)
            && let Some((target, metrics)) = geometry()
            && let BridgeBackend::Local { terminal, .. } = &backend
            && let Ok(mut terminal) = terminal.lock()
        {
            terminal.set_input_geometry(target, &metrics);
        }
        input(event, ctx)
    });
    terminal_widget(bridge).on_input(handler)
}

/// Maps terminal Frame Demand into the widget schedule contract for a matched id.
pub(crate) fn schedule_demand_for_terminal(
    owned_id: impl Into<ExternalDrawId>,
    invoked_id: impl Into<ExternalDrawId>,
    terminal: &Mutex<Terminal>,
    now: std::time::Instant,
) -> ExternalScheduleDemand {
    let owned_id = owned_id.into();
    let invoked_id = invoked_id.into();
    if invoked_id != owned_id {
        return ExternalScheduleDemand::empty();
    }
    let Ok(mut term) = terminal.lock() else {
        return ExternalScheduleDemand::empty();
    };
    let demand = term.frame_demand(now);
    ExternalScheduleDemand {
        redraw_now: demand.redraw_now,
        deadline: demand.deadline,
        ordinary_present_eligible: demand.ordinary_present_eligible,
    }
}

#[cfg(test)]
mod tests;
