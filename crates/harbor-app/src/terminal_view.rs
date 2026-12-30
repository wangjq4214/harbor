//! Root-level Component adapting widget paint and input to remote terminal projections.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use harbor_terminal::ext::{
    implicit_url_at, is_scrollbar_thumb_hit, osc8_hyperlink_at, visible_cell_at_position,
};
use harbor_terminal::input::{
    InputModes, MouseEncoding, MouseTrackingMode, TerminalEvent, TerminalFocusEvent,
    TerminalModifiers, TerminalPointerButton, TerminalPointerEvent, TerminalPointerPhase,
};
use harbor_terminal::render::{
    RenderTarget, RenderViewport, TerminalGpuAccess, TerminalRenderPipeline, TextMetrics,
    VisibleSelection,
};
use harbor_terminal::snapshot::DirtyRange;
use harbor_terminal::{TerminalSize, TerminalSnapshot};
use harbor_widget::effects::{CursorShape, ImeEffect};
use harbor_widget::ext::{
    EventCtx, EventHandled, ExternalCursorFn, ExternalDamageFn, ExternalDrawContext,
    ExternalDrawFn, ExternalDrawId, ExternalImeFn, ExternalInputFn, ExternalScheduleDemand,
    ExternalScheduleFn, ExternalSurface, ExternalUnmountFn, FocusEvent, Key, KeyboardEvent,
    PointerBoundaryKind, PointerPhase, ScissorRect, UiEvent, Viewport,
};
use harbor_widget::layout::{Point, Rect, Size};

mod draw;
mod input_map;
mod remote;

use draw::{RemoteDrawInput, draw_remote_projection};
use input_map::wakes_redraw_for_routed_input;
pub(crate) use input_map::{gate_suppresses_event, terminal_event_from_ui_event};
pub use remote::RemoteTerminalHandle;

/// Converts widget external-draw geometry into a terminal-owned [`RenderTarget`].
pub(crate) fn render_target_from_context(context: &ExternalDrawContext) -> RenderTarget {
    let (origin_x, origin_y, alloc_w, alloc_h) = context.physical_allocation();
    let (rounded_clip, rounded_clip_hard_edge) = match context.rounded_clip() {
        Some(c) => (Some((c.rect, c.radii)), c.hard_edge),
        None => (None, false),
    };
    RenderTarget::new_with_scale(
        (origin_x, origin_y),
        (alloc_w, alloc_h),
        context.surface_size(),
        context.scale_factor(),
    )
    .with_rounded_clip(rounded_clip)
    .with_rounded_clip_hard_edge(rounded_clip_hard_edge)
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

#[derive(Clone)]
struct RemoteBackend {
    handle: RemoteTerminalHandle,
    on_event: Arc<dyn Fn(TerminalEvent) + Send + Sync>,
    on_ack: Arc<dyn Fn(u64) + Send + Sync>,
    on_request_sync: Arc<dyn Fn() + Send + Sync>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct SentPointerMove {
    pointer_id: u64,
    cell: (usize, usize),
    modifiers: TerminalModifiers,
    button: TerminalPointerButton,
    view_offset: usize,
    scroll_count: usize,
    history_start: u64,
    mouse_tracking: MouseTrackingMode,
    mouse_encoding: MouseEncoding,
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct RemoteMoveContext {
    rows: usize,
    cols: usize,
    view_offset: usize,
    scroll_count: usize,
    history_start: u64,
    input_modes: InputModes,
    viewport: RenderViewport,
    scale: f32,
}

fn remote_move_context(handle: &RemoteTerminalHandle) -> Option<RemoteMoveContext> {
    let state = handle.state.lock().ok()?;
    let (Some((_, proj, _)), Some((viewport, scale))) =
        (state.projection.as_ref(), state.last_viewport)
    else {
        return None;
    };
    Some(RemoteMoveContext {
        rows: proj.snapshot.rows,
        cols: proj.snapshot.cols,
        view_offset: proj.snapshot.view_offset,
        scroll_count: proj.snapshot.scroll_count,
        history_start: proj.snapshot.history_start,
        input_modes: proj.snapshot.input_modes,
        viewport,
        scale,
    })
}

/// Tracks transient link-hover feedback (pointer cursor and hover underline spans)
/// independently of terminal screen attributes, plus client-side pointer-move filtering.
#[derive(Default)]
struct TerminalHoverState {
    last_position: Option<(f32, f32)>,
    ctrl_held: bool,
    pointer_down: bool,
    captured_pointer: Option<u64>,
    scrollbar_drag: bool,
    last_sent_move: Option<SentPointerMove>,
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
        self.captured_pointer = None;
        self.scrollbar_drag = false;
        self.last_sent_move = None;
        self.clear_feedback()
    }

    fn should_forward_pointer_move(
        &mut self,
        move_ctx: Option<RemoteMoveContext>,
        pointer: TerminalPointerEvent,
    ) -> bool {
        let Some(ctx) = move_ctx else {
            self.last_sent_move = None;
            return true;
        };
        let dragging = self.captured_pointer.is_some() || self.pointer_down;
        let mouse_tracking = ctx.input_modes.mouse_tracking;
        let mouse_encoding = ctx.input_modes.mouse_encoding();
        let suppressed = match mouse_tracking {
            MouseTrackingMode::Disabled => !dragging,
            MouseTrackingMode::Button => true,
            MouseTrackingMode::ButtonMotion => !dragging,
            MouseTrackingMode::AnyMotion => false,
        };
        if suppressed {
            self.last_sent_move = None;
            return false;
        }
        if (mouse_tracking != MouseTrackingMode::Disabled
            && mouse_encoding == MouseEncoding::SgrPixel)
            || (mouse_tracking == MouseTrackingMode::Disabled && self.scrollbar_drag)
        {
            self.last_sent_move = None;
            return true;
        }
        let Some(cell) = visible_cell_at_position(
            pointer.position,
            ctx.scale,
            ctx.rows,
            ctx.cols,
            &ctx.viewport,
        ) else {
            self.last_sent_move = None;
            return true;
        };
        let key = SentPointerMove {
            pointer_id: pointer.pointer_id,
            cell,
            modifiers: pointer.modifiers,
            button: pointer.button,
            view_offset: ctx.view_offset,
            scroll_count: ctx.scroll_count,
            history_start: ctx.history_start,
            mouse_tracking,
            mouse_encoding,
        };
        if self.last_sent_move == Some(key) {
            return false;
        }
        self.last_sent_move = Some(key);
        true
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
    sticky_rows: usize,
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
    if row < sticky_rows {
        return (None, Vec::new());
    }
    if osc8_hyperlink_at(snapshot, row, col).is_some() {
        return (Some(CursorShape::Pointer), Vec::new());
    }
    if ctrl_held && let Some(matched) = implicit_url_at(snapshot, row, col) {
        let visible_spans = matched
            .spans
            .into_iter()
            .filter(|span| span.row >= sticky_rows)
            .collect();
        return (Some(CursorShape::Pointer), visible_spans);
    }
    (None, Vec::new())
}

fn evaluate_remote_hover(
    handle: &RemoteTerminalHandle,
    position: (f32, f32),
    ctrl_held: bool,
) -> (Option<CursorShape>, Vec<DirtyRange>) {
    let Ok(state) = handle.state.lock() else {
        return (None, Vec::new());
    };
    let (Some((_, proj, _)), Some((viewport, scale))) =
        (state.projection.as_ref(), state.last_viewport)
    else {
        return (None, Vec::new());
    };
    let sticky_rows = proj.sticky_prompt.as_ref().map_or(0, |h| h.row_count());
    evaluate_hover(
        &proj.snapshot,
        sticky_rows,
        viewport,
        scale,
        position,
        ctrl_held,
    )
}

fn recompute_hover(
    hover: &Mutex<TerminalHoverState>,
    handle: &RemoteTerminalHandle,
    position: (f32, f32),
    ctrl_held: bool,
) -> bool {
    let (cursor, spans) = evaluate_remote_hover(handle, position, ctrl_held);
    hover
        .lock()
        .is_ok_and(|mut h| h.set_feedback(cursor, spans))
}

fn update_hover_for_event(
    hover: &Mutex<TerminalHoverState>,
    handle: &RemoteTerminalHandle,
    event: &UiEvent,
) -> Option<bool> {
    let changed = match event {
        UiEvent::Pointer(p) => {
            let Ok(mut h) = hover.lock() else {
                return None;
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
                    recompute_hover(hover, handle, (p.position.x, p.position.y), ctrl)
                }
                PointerPhase::Move => {
                    h.last_position = Some((p.position.x, p.position.y));
                    if h.pointer_down {
                        h.clear_feedback()
                    } else {
                        let ctrl = h.ctrl_held;
                        drop(h);
                        recompute_hover(hover, handle, (p.position.x, p.position.y), ctrl)
                    }
                }
                PointerPhase::WheelLine { .. } | PointerPhase::WheelPixel { .. } => {
                    h.clear_feedback()
                }
            }
        }
        UiEvent::Keyboard(KeyboardEvent::KeyDown { key, modifiers, .. })
        | UiEvent::Keyboard(KeyboardEvent::KeyUp { key, modifiers, .. }) => {
            let is_ctrl_key = matches!(key, Key::ControlLeft | Key::ControlRight);
            let is_down = matches!(event, UiEvent::Keyboard(KeyboardEvent::KeyDown { .. }));
            let next_ctrl = if is_ctrl_key { is_down } else { modifiers.ctrl };
            let Ok(mut h) = hover.lock() else {
                return None;
            };
            if h.ctrl_held != next_ctrl || is_ctrl_key {
                h.ctrl_held = next_ctrl;
                if !h.pointer_down
                    && let Some(pos) = h.last_position
                {
                    drop(h);
                    recompute_hover(hover, handle, pos, next_ctrl)
                } else {
                    false
                }
            } else {
                false
            }
        }
        UiEvent::Focus(FocusEvent::Lost) => hover.lock().is_ok_and(|mut h| h.clear_all()),
        _ => false,
    };
    Some(changed)
}

fn notify_hover_change(handle: &RemoteTerminalHandle, ctx: &mut EventCtx) {
    handle.mark_dirty();
    ctx.invalidate_paint();
}

/// Component that owns the widget draw id and embeds a remote terminal projection via [`ExternalSurface`].
#[derive(Clone)]
pub struct TerminalWidgetBridge {
    retired: Arc<AtomicBool>,
    #[cfg(any(test, feature = "test-support"))]
    alt_screen_queries: Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(any(test, feature = "test-support"))]
    activity: Arc<[std::sync::atomic::AtomicUsize; 2]>,
    draw_id: ExternalDrawId,
    backend: RemoteBackend,
    handler: Arc<ExternalDrawFn<'static>>,
    schedule: Arc<ExternalScheduleFn>,
    ime: Arc<ExternalImeFn>,
    damage: Arc<ExternalDamageFn>,
    on_input: Arc<ExternalInputFn>,
    on_unmount: Arc<ExternalUnmountFn>,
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

    /// Creates a remote-projection bridge backed by IPC snapshots/deltas without a local PTY.
    pub fn new_remote(
        draw_id: impl Into<ExternalDrawId>,
        renderer: Option<TerminalRenderPipeline>,
        gate_active: Arc<AtomicBool>,
        on_remote_event: Arc<dyn Fn(TerminalEvent) + Send + Sync>,
        on_ack: Arc<dyn Fn(u64) + Send + Sync>,
        on_request_sync: Arc<dyn Fn() + Send + Sync>,
    ) -> (Self, RemoteTerminalHandle) {
        let handle = RemoteTerminalHandle::new();
        let backend = RemoteBackend {
            handle: handle.clone(),
            on_event: on_remote_event,
            on_ack,
            on_request_sync,
        };
        #[allow(clippy::arc_with_non_send_sync)]
        let renderer = Arc::new(Mutex::new(renderer));
        let bridge = Self::from_backend(draw_id.into(), backend, renderer, gate_active);
        (bridge, handle)
    }

    fn from_backend(
        draw_id: ExternalDrawId,
        backend: RemoteBackend,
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
                    draw_remote_projection(
                        RemoteDrawInput {
                            remote: &draw_backend.handle,
                            hover_underline: &hover_underline,
                            on_ack: draw_backend.on_ack.as_ref(),
                            on_request_sync: draw_backend.on_request_sync.as_ref(),
                        },
                        renderer,
                        gpu,
                        target,
                        pass,
                        mode,
                    );
                });
            });

        let schedule_retired = Arc::clone(&retired);
        let schedule_handle = backend.handle.clone();
        #[allow(clippy::arc_with_non_send_sync)]
        let schedule: Arc<ExternalScheduleFn> = Arc::new(move |id, now| {
            if schedule_retired.load(Ordering::Acquire) || id != draw_id {
                return ExternalScheduleDemand::empty();
            }
            #[cfg(any(test, feature = "test-support"))]
            schedule_activity[1].fetch_add(1, Ordering::Relaxed);
            schedule_handle
                .state
                .lock()
                .map(|state| state.schedule_demand(now))
                .unwrap_or_else(|_| ExternalScheduleDemand::empty())
        });

        let ime_retired = Arc::clone(&retired);
        let ime_handle = backend.handle.clone();
        let ime_renderer = renderer.clone();
        #[allow(clippy::arc_with_non_send_sync)]
        let ime: Arc<ExternalImeFn> = Arc::new(move |id, context| {
            if ime_retired.load(Ordering::Acquire) || id != draw_id {
                return None;
            }
            let target = render_target_from_context(context);
            let mut effect = ImeEffect::set_allowed(true);
            let area = (|| {
                if target.allocation_size.0 == 0
                    || target.allocation_size.1 == 0
                    || !target.scale_factor.is_finite()
                    || target.scale_factor <= 0.0
                {
                    return None;
                }
                let mut renderer_guard = ime_renderer.lock().ok()?;
                let renderer = renderer_guard.as_mut()?;
                renderer.sync_shared_fonts();
                let metrics = *renderer.metrics();
                let state = ime_handle.state.lock().ok()?;
                let (_, proj, _) = state.projection.as_ref()?;
                let viewport = RenderViewport::from_target(target, &metrics);
                let (x, y) = harbor_terminal::render::ime_anchor_position(
                    proj.preedit.as_ref(),
                    (proj.snapshot.cursor_x, proj.snapshot.cursor_y),
                    proj.snapshot.rows,
                    proj.snapshot.cols,
                    &viewport,
                );
                let position = Point::new(x / target.scale_factor, y / target.scale_factor);
                let size = Size::new(
                    (metrics.cell_width / target.scale_factor).max(1.0),
                    (metrics.line_height / target.scale_factor).max(1.0),
                );
                Some((position, size))
            })();
            if let Some((position, size)) = area {
                effect.position = Some(position);
                effect.size = Some(size);
            }
            Some(effect)
        });

        let damage_retired = Arc::clone(&retired);
        let damage_handle = backend.handle.clone();
        let damage_renderer = renderer.clone();
        #[allow(clippy::arc_with_non_send_sync)]
        let damage: Arc<ExternalDamageFn> = Arc::new(move |id, context| {
            if damage_retired.load(Ordering::Acquire) || id != draw_id {
                return None;
            }
            let full = context.scissor_rect();
            if full.is_empty() {
                return None;
            }
            let target = render_target_from_context(context);
            let Ok(renderer_guard) = damage_renderer.try_lock() else {
                return Some(full);
            };
            let renderer = renderer_guard.as_ref()?;
            let Ok(state) = damage_handle.state.try_lock() else {
                return Some(full);
            };
            let &(update_id, ref projection, _) = state.projection.as_ref()?;
            let blink_visible = state.blink_visible_at(std::time::Instant::now());
            let metrics = *renderer.metrics();
            let viewport = RenderViewport::from_target(target, &metrics);
            let grid_changed = renderer.grid_size()
                != (TerminalSize {
                    rows: projection.snapshot.rows,
                    cols: projection.snapshot.cols,
                });
            let viewport_changed = state.last_viewport != Some((viewport, target.scale_factor));
            let scale_changed = renderer.raster_scale() != target.scale_factor;
            let blink_changed = state.last_blink_visible != Some(blink_visible);
            let focused_changed = state.last_focused != Some(state.focused);
            let update_changed = state.last_prepared_update_id != Some(update_id);
            let next_visible_selection = projection
                .selection
                .and_then(|bounds| VisibleSelection::from_snapshot(&projection.snapshot, bounds));
            let selection_changed = next_visible_selection != state.last_visible_selection;
            let has_overlay =
                projection.preedit.is_some() || !projection.image_placements.is_empty();
            let overlay_active = has_overlay || state.last_had_overlay;
            if !update_changed
                && !grid_changed
                && !viewport_changed
                && !scale_changed
                && !blink_changed
                && !focused_changed
                && !state.dirty
                && !state.aux_dirty
                && !renderer.has_pending_decoration_update()
            {
                return None;
            }
            if grid_changed
                || viewport_changed
                || scale_changed
                || focused_changed
                || state.aux_dirty
                || state.unprepared_updates > 1
                || renderer.has_pending_decoration_update()
                || overlay_active
                || (state.dirty && !update_changed)
            {
                return Some(full);
            }
            let mut dirty_box: Option<ScissorRect> = None;
            let mut expand_row = |row: usize, start_col: usize, end_col: usize| {
                let x0 = (target.allocation_origin.0
                    + viewport.padding
                    + start_col as f32 * viewport.cell_width)
                    .floor()
                    .max(0.0) as u32;
                let y0 = (target.allocation_origin.1
                    + viewport.padding
                    + row as f32 * viewport.line_height)
                    .floor()
                    .max(0.0) as u32;
                let x1 = (target.allocation_origin.0
                    + viewport.padding
                    + end_col.max(start_col + 1) as f32 * viewport.cell_width)
                    .ceil()
                    .max(0.0) as u32;
                let y1 = (target.allocation_origin.1
                    + viewport.padding
                    + (row + 1) as f32 * viewport.line_height)
                    .ceil()
                    .max(0.0) as u32;
                let rect = ScissorRect::new(x0, y0, x1.saturating_sub(x0), y1.saturating_sub(y0))
                    .intersect(&full);
                if !rect.is_empty() {
                    dirty_box = Some(match dirty_box {
                        Some(prev) => prev.union(&rect),
                        None => rect,
                    });
                }
            };
            let max_row = projection.snapshot.rows.saturating_sub(1);
            let max_col = projection.snapshot.cols.saturating_sub(1);
            let cursor = (
                projection.snapshot.cursor_x.min(max_col),
                projection.snapshot.cursor_y.min(max_row),
            );
            let cursor_moved = state.last_cursor != Some(cursor);
            if blink_changed || cursor_moved {
                expand_row(cursor.1, cursor.0, cursor.0 + 1);
                if let Some((old_cx, old_cy)) = state.last_cursor
                    && (old_cx, old_cy) != cursor
                {
                    let ox = old_cx.min(max_col);
                    let oy = old_cy.min(max_row);
                    expand_row(oy, ox, ox + 1);
                }
            }
            if update_changed {
                match &projection.damage {
                    harbor_terminal::UpdateDamage::Ranges(ranges) => {
                        for r in ranges {
                            if r.start_col < r.end_col {
                                expand_row(r.row, r.start_col, r.end_col);
                            }
                        }
                    }
                    harbor_terminal::UpdateDamage::FullUpload => return Some(full),
                }
            }
            if selection_changed {
                let mut sel_ranges = Vec::new();
                VisibleSelection::push_delta_dirty_ranges(
                    state.last_visible_selection,
                    next_visible_selection,
                    projection.snapshot.rows,
                    projection.snapshot.cols,
                    &mut sel_ranges,
                );
                for r in sel_ranges {
                    if r.start_col < r.end_col {
                        expand_row(r.row, r.start_col, r.end_col);
                    }
                }
            }
            dirty_box
        });

        let input_retired = Arc::clone(&retired);
        let input_backend = backend.clone();
        let input_hover = Arc::clone(&hover);
        #[allow(clippy::arc_with_non_send_sync)]
        let on_input: Arc<ExternalInputFn> = Arc::new(move |event, ctx| {
            if input_retired.load(Ordering::Acquire)
                || gate_suppresses_event(gate_active.load(Ordering::Acquire), event)
            {
                return EventHandled::Handled;
            }
            if let UiEvent::PointerBoundary(boundary) = event {
                if boundary.kind == PointerBoundaryKind::Leave
                    && input_hover.lock().is_ok_and(|mut h| {
                        h.last_position = None;
                        h.pointer_down = false;
                        h.last_sent_move = None;
                        h.clear_feedback()
                    })
                {
                    notify_hover_change(&input_backend.handle, ctx);
                }
                return EventHandled::Handled;
            }

            if let UiEvent::Focus(FocusEvent::Lost) = event
                && let Some(pointer_id) = input_hover
                    .lock()
                    .ok()
                    .and_then(|mut h| h.captured_pointer.take())
            {
                ctx.release_pointer(pointer_id);
            }

            let Some(hover_underline_changed) =
                update_hover_for_event(&input_hover, &input_backend.handle, event)
            else {
                return EventHandled::Ignored;
            };

            let key_wakes = wakes_redraw_for_routed_input(event);
            let Some(mapped) = terminal_event_from_ui_event(event.clone()) else {
                if hover_underline_changed {
                    notify_hover_change(&input_backend.handle, ctx);
                }
                return EventHandled::Ignored;
            };

            if let UiEvent::Pointer(p) = event {
                match p.phase {
                    PointerPhase::Down => {
                        let is_scrollbar = matches!(
                            mapped,
                            TerminalEvent::Pointer(pe) if pe.button == TerminalPointerButton::Left
                        ) && input_backend.handle.state.lock().ok().is_some_and(
                            |state| {
                                let (Some((_, proj, _)), Some((viewport, scale))) =
                                    (state.projection.as_ref(), state.last_viewport)
                                else {
                                    return false;
                                };
                                proj.snapshot.input_modes.mouse_tracking
                                    == MouseTrackingMode::Disabled
                                    && is_scrollbar_thumb_hit(
                                        &proj.snapshot,
                                        &viewport,
                                        scale,
                                        (p.position.x, p.position.y),
                                    )
                            },
                        );
                        if let Ok(mut h) = input_hover.lock() {
                            h.captured_pointer = Some(p.pointer_id);
                            h.scrollbar_drag = is_scrollbar;
                            h.last_sent_move = None;
                        }
                        ctx.capture_pointer(p.pointer_id);
                    }
                    PointerPhase::Up | PointerPhase::Cancel => {
                        if let Ok(mut h) = input_hover.lock() {
                            if h.captured_pointer == Some(p.pointer_id) {
                                h.captured_pointer = None;
                            }
                            h.scrollbar_drag = false;
                            h.last_sent_move = None;
                        }
                        ctx.release_pointer(p.pointer_id);
                    }
                    PointerPhase::WheelLine { .. } | PointerPhase::WheelPixel { .. } => {
                        if let Ok(mut h) = input_hover.lock() {
                            h.last_sent_move = None;
                        }
                    }
                    PointerPhase::Move => {}
                }
            }

            if let TerminalEvent::Pointer(pointer_ev) = mapped
                && pointer_ev.phase == TerminalPointerPhase::Move
            {
                let move_ctx = remote_move_context(&input_backend.handle);
                let forward = input_hover
                    .lock()
                    .is_ok_and(|mut h| h.should_forward_pointer_move(move_ctx, pointer_ev));
                if !forward {
                    if hover_underline_changed {
                        notify_hover_change(&input_backend.handle, ctx);
                    }
                    return EventHandled::Handled;
                }
            }

            let blink_redraw = input_backend
                .handle
                .on_local_event(&mapped, std::time::Instant::now());
            (input_backend.on_event)(mapped);
            if hover_underline_changed {
                notify_hover_change(&input_backend.handle, ctx);
            } else if key_wakes || blink_redraw {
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
        let on_unmount: Arc<ExternalUnmountFn> = Arc::new(move || {
            if let Ok(mut h) = unmount_hover.lock() {
                h.clear_all();
            }
            let lost = TerminalEvent::Focus(TerminalFocusEvent::Lost);
            let _ = unmount_backend
                .handle
                .on_local_event(&lost, std::time::Instant::now());
            (unmount_backend.on_event)(lost);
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
            damage,
            on_input,
            on_unmount,
            cursor,
            hover,
            renderer,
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

    /// Revokes all retained callbacks; unmount alone deliberately does not do this.
    pub fn retire(&self) {
        self.retired.store(true, Ordering::Release);
        if let Ok(mut h) = self.hover.lock() {
            h.clear_all();
        }
        self.backend.handle.clear_images();
        self.detach_renderer();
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
        self.backend.handle.has_selection()
    }

    /// Reports whether terminal input currently targets the alternate screen.
    pub fn is_alt_screen(&self) -> bool {
        #[cfg(any(test, feature = "test-support"))]
        self.alt_screen_queries.fetch_add(1, Ordering::Relaxed);
        if self.retired.load(Ordering::Acquire) {
            return false;
        }
        self.backend.handle.is_alt_screen()
    }

    /// Extracts up to the last `max_lines` non-empty visible terminal rows for lightweight previews.
    pub fn preview_lines(&self, max_lines: usize, max_chars: usize) -> Vec<String> {
        if self.retired.load(Ordering::Acquire) || max_lines == 0 || max_chars == 0 {
            return Vec::new();
        }
        let Some(snapshot) = self.backend.handle.latest_snapshot() else {
            return Vec::new();
        };
        let mut lines = Vec::new();
        for row in 0..snapshot.rows {
            let line: String = snapshot
                .row(row)
                .iter()
                .map(|cell| cell.ch)
                .filter(|ch| *ch != '\0' && !ch.is_control())
                .collect();
            let trimmed = line.trim_end();
            if trimmed.is_empty() {
                continue;
            }
            let truncated = if trimmed.chars().count() > max_chars {
                if max_chars <= 1 {
                    trimmed.chars().take(max_chars).collect()
                } else {
                    let mut s: String = trimmed.chars().take(max_chars - 1).collect();
                    s.push('…');
                    s
                }
            } else {
                trimmed.to_owned()
            };
            lines.push(truncated);
        }
        let start = lines.len().saturating_sub(max_lines);
        lines.split_off(start)
    }
}

/// Creates the leaf widget that renders a terminal bridge without an extra component wrapper.
pub fn terminal_widget(bridge: TerminalWidgetBridge) -> ExternalSurface {
    ExternalSurface::new(bridge.draw_id())
        .on_draw(Arc::clone(&bridge.handler))
        .schedule_with(Arc::clone(&bridge.schedule))
        .ime_with(Arc::clone(&bridge.ime))
        .damage_with(Arc::clone(&bridge.damage))
        .on_input(Arc::clone(&bridge.on_input))
        .on_unmount(Arc::clone(&bridge.on_unmount))
        .cursor_with(Arc::clone(&bridge.cursor))
        .self_clipped_rounded_corners(true)
}

/// Attach product focus intent without making the generic surface interpret pane IDs.
#[doc(hidden)]
pub fn terminal_widget_with_focus(
    bridge: TerminalWidgetBridge,
    focused: impl Fn() + 'static,
) -> ExternalSurface {
    let input = bridge.on_input.clone();
    let retired = bridge.retired.clone();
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
        input(event, ctx)
    });
    terminal_widget(bridge).on_input(handler)
}

#[cfg(test)]
mod tests;
