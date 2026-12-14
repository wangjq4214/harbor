//! Root-level Component adapting widget paint and input to terminal boundaries.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use harbor_terminal::{
    Preedit, RenderTarget, RenderViewport, Terminal, TerminalEvent, TerminalFocusEvent,
    TerminalGpuAccess, TerminalKey, TerminalKeyLocation, TerminalKeyMetadata,
    TerminalKeyboardEvent, TerminalModifiers, TerminalPointerButton, TerminalPointerEvent,
    TerminalPointerPhase, TerminalRenderPipeline, TerminalSize, TextMetrics,
};
use harbor_widget::effects::ImeEffect;
use harbor_widget::input::event::{
    FocusEvent, Key, KeyLocation, KeyMetadata, KeyboardEvent, Modifiers, PointerButton,
    PointerPhase, UiEvent,
};
use harbor_widget::input::event_ctx::EventHandled;
use harbor_widget::scene::primitive::{
    ExternalDrawContext, ExternalDrawFn, ExternalDrawId, ExternalDrawMode, ExternalImeFn,
    ExternalScheduleDemand, ExternalScheduleFn,
};
use harbor_widget::widgets::external_surface::{ExternalInputFn, ExternalSurface};

use harbor_widget::layout::{Point, Rect};
use harbor_widget::renderer::Viewport;
use harbor_widget::scene::primitive::Color;
use harbor_widget::{BorderRadius, BoxDecoration, BoxShadow, ClipBehavior, DecoratedBox};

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

/// Retained frames replay buffers unless their placement no longer matches the engine.
fn needs_live_projection(
    mode: ExternalDrawMode,
    terminal: &Terminal,
    viewport: RenderViewport,
    target: RenderTarget,
    metrics: &TextMetrics,
) -> bool {
    mode == ExternalDrawMode::Live
        || terminal.projection_requires_full_update()
        || terminal.retained_geometry_changed(viewport, target, metrics)
}

/// Maps a widget [`UiEvent`] onto the terminal-owned [`TerminalEvent`] vocabulary.
///
/// Pointer-boundary events are consumed by widget-level mouse regions and have no terminal
/// equivalent, so they are deliberately not bridged to the terminal engine.
pub(crate) fn terminal_event_from_ui_event(event: UiEvent) -> Option<TerminalEvent> {
    match event {
        UiEvent::Keyboard(KeyboardEvent::KeyDown {
            key,
            modifiers,
            metadata,
        }) => {
            let caps_lock = metadata.caps_lock;
            let num_lock = metadata.num_lock;
            Some(TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown {
                key: map_key(key),
                modifiers: map_modifiers_with_locks(modifiers, caps_lock, num_lock),
                metadata: map_key_metadata(metadata),
            }))
        }
        UiEvent::Keyboard(KeyboardEvent::KeyUp {
            key,
            modifiers,
            metadata,
        }) => {
            let caps_lock = metadata.caps_lock;
            let num_lock = metadata.num_lock;
            Some(TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyUp {
                key: map_key(key),
                modifiers: map_modifiers_with_locks(modifiers, caps_lock, num_lock),
                metadata: map_key_metadata(metadata),
            }))
        }
        UiEvent::ImePreedit(preedit) => Some(TerminalEvent::Preedit(Preedit::new(
            preedit.text,
            preedit.cursor_range,
        ))),
        UiEvent::Keyboard(KeyboardEvent::Ime(text)) => {
            Some(TerminalEvent::Keyboard(TerminalKeyboardEvent::Ime(text)))
        }
        UiEvent::Pointer(pointer) => Some(TerminalEvent::Pointer(
            TerminalPointerEvent::new(
                (pointer.position.x, pointer.position.y),
                map_pointer_phase(pointer.phase),
                map_pointer_button(pointer.button),
                pointer.pointer_id,
            )
            .with_modifiers(map_modifiers(pointer.modifiers)),
        )),
        UiEvent::PointerBoundary(_) => None,
        UiEvent::Clipboard { .. } => None,
        UiEvent::Focus(FocusEvent::Gained | FocusEvent::GainedVisible) => {
            Some(TerminalEvent::Focus(TerminalFocusEvent::Gained))
        }
        UiEvent::Focus(FocusEvent::Lost) => Some(TerminalEvent::Focus(TerminalFocusEvent::Lost)),
        UiEvent::Focus(FocusEvent::VisibilityChanged(_)) => None,
    }
}

fn map_key(key: Key) -> TerminalKey {
    match key {
        Key::Tab => TerminalKey::Tab,
        Key::Enter => TerminalKey::Enter,
        Key::Space => TerminalKey::Space,
        Key::Escape => TerminalKey::Escape,
        Key::Backspace => TerminalKey::Backspace,
        Key::Insert => TerminalKey::Insert,
        Key::Delete => TerminalKey::Delete,
        Key::F1 => TerminalKey::F1,
        Key::F2 => TerminalKey::F2,
        Key::F3 => TerminalKey::F3,
        Key::F4 => TerminalKey::F4,
        Key::F5 => TerminalKey::F5,
        Key::F6 => TerminalKey::F6,
        Key::F7 => TerminalKey::F7,
        Key::F8 => TerminalKey::F8,
        Key::F9 => TerminalKey::F9,
        Key::F10 => TerminalKey::F10,
        Key::F11 => TerminalKey::F11,
        Key::F12 => TerminalKey::F12,
        Key::ArrowUp => TerminalKey::ArrowUp,
        Key::ArrowDown => TerminalKey::ArrowDown,
        Key::ArrowLeft => TerminalKey::ArrowLeft,
        Key::ArrowRight => TerminalKey::ArrowRight,
        Key::Home => TerminalKey::Home,
        Key::End => TerminalKey::End,
        Key::PageUp => TerminalKey::PageUp,
        Key::PageDown => TerminalKey::PageDown,
        Key::NumpadCharacter(c) => TerminalKey::NumpadCharacter(c),
        Key::NumpadEnter => TerminalKey::NumpadEnter,
        Key::Character(c) => TerminalKey::Character(c),
        Key::CapsLock => TerminalKey::CapsLock,
        Key::NumLock => TerminalKey::NumLock,
        Key::ScrollLock => TerminalKey::ScrollLock,
        Key::PrintScreen => TerminalKey::PrintScreen,
        Key::Pause => TerminalKey::Pause,
        Key::Menu => TerminalKey::Menu,
        Key::ShiftLeft => TerminalKey::ShiftLeft,
        Key::ShiftRight => TerminalKey::ShiftRight,
        Key::ControlLeft => TerminalKey::ControlLeft,
        Key::ControlRight => TerminalKey::ControlRight,
        Key::AltLeft => TerminalKey::AltLeft,
        Key::AltRight => TerminalKey::AltRight,
        Key::SuperLeft => TerminalKey::SuperLeft,
        Key::SuperRight => TerminalKey::SuperRight,
    }
}

fn map_key_location(location: KeyLocation) -> TerminalKeyLocation {
    match location {
        KeyLocation::Standard => TerminalKeyLocation::Standard,
        KeyLocation::Left => TerminalKeyLocation::Left,
        KeyLocation::Right => TerminalKeyLocation::Right,
        KeyLocation::Numpad => TerminalKeyLocation::Numpad,
    }
}

fn map_key_metadata(metadata: KeyMetadata) -> TerminalKeyMetadata {
    TerminalKeyMetadata {
        repeat: metadata.repeat,
        location: map_key_location(metadata.location),
        unshifted_key: metadata.unshifted_key,
        shifted_key: metadata.shifted_key,
        base_layout_key: metadata.base_layout_key,
        text: metadata.text,
    }
}

fn map_modifiers(modifiers: Modifiers) -> TerminalModifiers {
    map_modifiers_with_locks(modifiers, false, false)
}

fn map_modifiers_with_locks(
    modifiers: Modifiers,
    caps_lock: bool,
    num_lock: bool,
) -> TerminalModifiers {
    TerminalModifiers {
        shift: modifiers.shift,
        ctrl: modifiers.ctrl,
        alt: modifiers.alt,
        meta: modifiers.meta,
        caps_lock,
        num_lock,
    }
}

fn map_pointer_phase(phase: PointerPhase) -> TerminalPointerPhase {
    match phase {
        PointerPhase::Down => TerminalPointerPhase::Down,
        PointerPhase::Move => TerminalPointerPhase::Move,
        PointerPhase::Up => TerminalPointerPhase::Up,
        PointerPhase::Cancel => TerminalPointerPhase::Cancel,
        PointerPhase::WheelLine { dx, dy } => TerminalPointerPhase::WheelLine { dx, dy },
        PointerPhase::WheelPixel { dx, dy } => TerminalPointerPhase::WheelPixel { dx, dy },
    }
}

fn map_pointer_button(button: PointerButton) -> TerminalPointerButton {
    match button {
        PointerButton::Left => TerminalPointerButton::Left,
        PointerButton::Right => TerminalPointerButton::Right,
        PointerButton::Middle => TerminalPointerButton::Middle,
    }
}

fn forward_hyperlink_activation(uri: Option<String>, callback: &(dyn Fn(String) + Send + Sync)) {
    if let Some(uri) = uri {
        callback(uri);
    }
}

fn is_terminal_wheel(event: &UiEvent) -> bool {
    matches!(
        event,
        UiEvent::Pointer(pointer)
            if matches!(
                pointer.phase,
                PointerPhase::WheelLine { .. } | PointerPhase::WheelPixel { .. }
            )
    )
}

/// Returns true when the Host gate should suppress delivery of this event.
pub(crate) fn gate_suppresses_event(gate_active: bool, event: &UiEvent) -> bool {
    gate_active
        && !is_terminal_wheel(event)
        && !matches!(event, UiEvent::Focus(FocusEvent::Lost))
        && !matches!(event, UiEvent::Pointer(pointer) if pointer.phase == PointerPhase::Cancel)
        && !matches!(event, UiEvent::ImePreedit(preedit) if preedit.text.is_empty())
}

fn wakes_redraw_for_routed_input(event: &UiEvent) -> bool {
    matches!(event, UiEvent::Keyboard(KeyboardEvent::KeyDown { .. }))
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

/// Shared remote projection handle updated by the frontend IPC client without local PTYs.
#[derive(Clone)]
pub struct RemoteTerminalHandle {
    state: Arc<Mutex<RemoteTerminalState>>,
}

struct RemoteTerminalState {
    projection: Option<(u64, harbor_terminal::TerminalProjection, bool)>,
    last_prepared_update_id: Option<u64>,
    last_viewport: Option<(RenderViewport, f32)>,
    dirty: bool,
    highlight_spans: Vec<harbor_terminal::read_model::CellSpan>,
    input_geometry: Option<(RenderTarget, TextMetrics)>,
}

impl RemoteTerminalHandle {
    fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(RemoteTerminalState {
                projection: None,
                last_prepared_update_id: None,
                last_viewport: None,
                dirty: false,
                highlight_spans: Vec::new(),
                input_geometry: None,
            })),
        }
    }

    /// Stores the latest server-issued projection and marks the bridge dirty for redraw.
    pub fn apply_projection(
        &self,
        update_id: u64,
        projection: harbor_terminal::TerminalProjection,
        blink_visible: bool,
    ) {
        if let Ok(mut state) = self.state.lock() {
            state.projection = Some((update_id, projection, blink_visible));
            state.dirty = true;
        }
    }

    /// Returns the latest client-cached snapshot for incremental delta reconstruction.
    pub fn latest_snapshot(&self) -> Option<Arc<harbor_terminal::TerminalSnapshot>> {
        self.state.lock().ok().and_then(|s| {
            s.projection
                .as_ref()
                .map(|(_, p, _)| Arc::clone(&p.snapshot))
        })
    }

    /// Updates search highlight spans projected by the server.
    pub fn set_highlight_spans(&self, spans: Vec<harbor_terminal::read_model::CellSpan>) {
        if let Ok(mut state) = self.state.lock() {
            state.highlight_spans = spans;
            state.dirty = true;
        }
    }

    /// Updates pane-local input geometry observed from the latest widget allocation.
    pub fn set_input_geometry(&self, target: RenderTarget, metrics: &TextMetrics) {
        if let Ok(mut state) = self.state.lock() {
            state.input_geometry = Some((target, *metrics));
        }
    }

    pub fn has_selection(&self) -> bool {
        self.state.lock().ok().is_some_and(|s| {
            s.projection
                .as_ref()
                .is_some_and(|(_, p, _)| p.selection.is_some())
        })
    }

    pub fn is_alt_screen(&self) -> bool {
        self.state.lock().ok().is_some_and(|s| {
            s.projection
                .as_ref()
                .is_some_and(|(_, p, _)| p.snapshot.is_alt)
        })
    }

    pub fn input_modes(&self) -> harbor_terminal::InputModes {
        self.state
            .lock()
            .ok()
            .and_then(|s| {
                s.projection
                    .as_ref()
                    .map(|(_, p, _)| p.snapshot.input_modes)
            })
            .unwrap_or_default()
    }
}

/// Component that owns the widget draw id and embeds a shared [`Terminal`] or remote projection via [`ExternalSurface`].
#[derive(Clone)]
pub struct TerminalWidgetBridge {
    retired: Arc<AtomicBool>,
    decorations: Arc<Mutex<DecorationProjection>>,
    #[cfg(any(test, feature = "test-support"))]
    alt_screen_queries: Arc<std::sync::atomic::AtomicUsize>,
    #[cfg(any(test, feature = "test-support"))]
    activity: Arc<[std::sync::atomic::AtomicUsize; 2]>,
    draw_id: ExternalDrawId,
    terminal: Option<Arc<Mutex<Terminal>>>,
    remote: Option<RemoteTerminalHandle>,
    handler: Arc<ExternalDrawFn<'static>>,
    schedule: Arc<ExternalScheduleFn>,
    ime: Arc<ExternalImeFn>,
    on_input: Arc<ExternalInputFn>,
    on_unmount: Arc<harbor_widget::widgets::external_surface::ExternalUnmountFn>,
    renderer: Option<Arc<Mutex<TerminalRenderPipeline>>>,
}

impl TerminalWidgetBridge {
    /// Host transaction access; the renderer remains shared with this bridge's draw/IME providers.
    pub fn renderer(&self) -> Option<Arc<Mutex<TerminalRenderPipeline>>> {
        self.renderer.clone()
    }
    pub fn new(
        draw_id: impl Into<ExternalDrawId>,
        terminal: Arc<Mutex<Terminal>>,
        gate_active: Arc<AtomicBool>,
    ) -> Self {
        Self::new_internal(
            draw_id.into(),
            terminal,
            None,
            gate_active,
            Arc::new(|_| {}),
        )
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
        let renderer = Arc::new(Mutex::new(renderer));
        Self::new_internal(
            draw_id.into(),
            terminal,
            Some(renderer),
            gate_active,
            activate_hyperlink,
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
        let draw_id = draw_id.into();
        let retired = Arc::new(AtomicBool::new(false));
        let remote = RemoteTerminalHandle::new();
        #[allow(clippy::arc_with_non_send_sync)]
        let renderer = renderer.map(|r| Arc::new(Mutex::new(r)));
        let decorations = Arc::new(Mutex::new(DecorationProjection::default()));
        #[cfg(any(test, feature = "test-support"))]
        let activity: Arc<[std::sync::atomic::AtomicUsize; 2]> = Arc::default();
        #[cfg(any(test, feature = "test-support"))]
        let draw_activity = activity.clone();
        #[cfg(any(test, feature = "test-support"))]
        let schedule_activity = activity.clone();

        let draw_retired = Arc::clone(&retired);
        let draw_remote = remote.clone();
        let draw_renderer = renderer.clone();
        let draw_ack = Arc::clone(&on_ack);
        let draw_sync = Arc::clone(&on_request_sync);
        #[allow(clippy::arc_with_non_send_sync)]
        let handler: Arc<ExternalDrawFn<'static>> =
            Arc::new(move |id, context, external_gpu, pass, mode| {
                if draw_retired.load(Ordering::Acquire) {
                    return;
                }
                #[cfg(any(test, feature = "test-support"))]
                draw_activity[0].fetch_add(1, Ordering::Relaxed);
                dispatch_matched_draw(draw_id, id, context, |target| {
                    let Some(renderer) = &draw_renderer else {
                        return;
                    };
                    let Ok(mut state) = draw_remote.state.lock() else {
                        return;
                    };
                    let Ok(mut renderer) = renderer.lock() else {
                        return;
                    };
                    let gpu = TerminalGpuAccess::new(
                        external_gpu.device(),
                        external_gpu.queue(),
                        external_gpu.target_format(),
                    );
                    let Some((update_id, ref projection, blink_visible)) = state.projection else {
                        return;
                    };
                    if renderer.raster_scale() != target.scale_factor {
                        match renderer.sync_raster_scale(gpu, target.scale_factor, projection) {
                            Ok(true) => draw_sync(),
                            Ok(false) => {}
                            Err(error) => {
                                tracing::warn!(%error, "remote terminal DPI preparation failed");
                                return;
                            }
                        }
                    }
                    let metrics = *renderer.metrics();
                    let viewport = RenderViewport::from_target(target, &metrics);
                    let grid_changed = renderer.grid_size()
                        != (TerminalSize {
                            rows: projection.snapshot.rows,
                            cols: projection.snapshot.cols,
                        });
                    let viewport_changed =
                        state.last_viewport != Some((viewport, target.scale_factor));
                    let needs_prepare = mode == ExternalDrawMode::Live
                        || state.last_prepared_update_id != Some(update_id)
                        || grid_changed
                        || viewport_changed
                        || state.dirty;

                    let prepared_update_id = if needs_prepare {
                        if !renderer.sync_viewport(viewport, grid_changed)
                            || !renderer.prepare(gpu, projection, blink_visible)
                        {
                            tracing::warn!("remote terminal projection preparation rejected");
                            return;
                        }
                        state.last_prepared_update_id = Some(update_id);
                        state.last_viewport = Some((viewport, target.scale_factor));
                        state.dirty = false;
                        Some(update_id)
                    } else {
                        None
                    };
                    renderer.prepare_highlights(gpu, &state.highlight_spans);
                    renderer.draw(pass);
                    if let Some(ack_id) = prepared_update_id {
                        draw_ack(ack_id);
                    }
                });
            });

        let schedule_retired = Arc::clone(&retired);
        let schedule_remote = remote.clone();
        #[allow(clippy::arc_with_non_send_sync)]
        let schedule: Arc<ExternalScheduleFn> = Arc::new(move |id, _now| {
            if schedule_retired.load(Ordering::Acquire) || id != draw_id {
                return ExternalScheduleDemand::empty();
            }
            #[cfg(any(test, feature = "test-support"))]
            schedule_activity[1].fetch_add(1, Ordering::Relaxed);
            let Ok(state) = schedule_remote.state.lock() else {
                return ExternalScheduleDemand::empty();
            };
            if let Some((_, ref proj, _)) = state.projection {
                ExternalScheduleDemand {
                    redraw_now: state.dirty || proj.frame_demand.redraw_now,
                    deadline: proj.frame_demand.deadline,
                    ordinary_present_eligible: proj.frame_demand.ordinary_present_eligible,
                }
            } else {
                ExternalScheduleDemand::empty()
            }
        });

        let ime_retired = Arc::clone(&retired);
        let ime_remote = remote.clone();
        let ime_renderer = renderer.clone();
        #[allow(clippy::arc_with_non_send_sync)]
        let ime: Arc<ExternalImeFn> = Arc::new(move |id, context| {
            if ime_retired.load(Ordering::Acquire) || id != draw_id {
                return None;
            }
            let target = render_target_from_context(context);
            let mut effect = ImeEffect::set_allowed(true);
            let position = ime_renderer.as_ref().and_then(|renderer| {
                let state = ime_remote.state.lock().ok()?;
                let (_, proj, _) = state.projection.as_ref()?;
                let preedit = proj.preedit.as_ref()?;
                let renderer = renderer.lock().ok()?;
                let viewport = RenderViewport::from_target(target, renderer.metrics());
                let rows = proj.snapshot.rows;
                let cols = proj.snapshot.cols;
                let layout = crate::terminal_view::ime_anchor_for_projection(
                    preedit,
                    (proj.snapshot.cursor_x, proj.snapshot.cursor_y),
                    rows,
                    cols,
                    &viewport,
                );
                Some(layout)
            });
            if let Some((x, y)) = position {
                effect.position =
                    Some(Point::new(x / target.scale_factor, y / target.scale_factor));
            }
            Some(effect)
        });

        let input_retired = Arc::clone(&retired);
        let input_event_cb = Arc::clone(&on_remote_event);
        #[allow(clippy::arc_with_non_send_sync)]
        let on_input: Arc<ExternalInputFn> = Arc::new(move |event, ctx| {
            if input_retired.load(Ordering::Acquire)
                || gate_suppresses_event(gate_active.load(Ordering::Acquire), event)
            {
                return EventHandled::Handled;
            }
            let key_wakes = wakes_redraw_for_routed_input(event);
            let Some(mapped) = terminal_event_from_ui_event(event.clone()) else {
                return EventHandled::Ignored;
            };
            input_event_cb(mapped);
            if key_wakes {
                ctx.invalidate_paint();
            }
            EventHandled::Handled
        });

        let unmount_cb = Arc::clone(&on_remote_event);
        #[allow(clippy::arc_with_non_send_sync)]
        let on_unmount: Arc<harbor_widget::widgets::external_surface::ExternalUnmountFn> =
            Arc::new(move || {
                unmount_cb(TerminalEvent::Focus(TerminalFocusEvent::Lost));
            });

        let bridge = Self {
            retired,
            decorations,
            #[cfg(any(test, feature = "test-support"))]
            alt_screen_queries: Arc::default(),
            #[cfg(any(test, feature = "test-support"))]
            activity,
            draw_id,
            terminal: None,
            remote: Some(remote.clone()),
            handler,
            schedule,
            ime,
            on_input,
            on_unmount,
            renderer,
        };
        (bridge, remote)
    }

    fn new_internal(
        draw_id: ExternalDrawId,
        terminal: Arc<Mutex<Terminal>>,
        renderer: Option<Arc<Mutex<TerminalRenderPipeline>>>,
        gate_active: Arc<AtomicBool>,
        activate_hyperlink: Arc<dyn Fn(String) + Send + Sync>,
    ) -> Self {
        let retired = Arc::new(AtomicBool::new(false));
        #[cfg(any(test, feature = "test-support"))]
        let activity: Arc<[std::sync::atomic::AtomicUsize; 2]> = Arc::default();
        #[cfg(any(test, feature = "test-support"))]
        let draw_activity = activity.clone();
        #[cfg(any(test, feature = "test-support"))]
        let schedule_activity = activity.clone();
        let draw_retired = Arc::clone(&retired);
        let decorations = Arc::new(Mutex::new(DecorationProjection::default()));
        let draw_decorations = Arc::clone(&decorations);
        let draw_terminal = Arc::clone(&terminal);
        let draw_renderer = renderer.clone();
        // ExternalDrawFn is UI-thread local; both resources have this tab's lifetime.
        #[allow(clippy::arc_with_non_send_sync)]
        let handler: Arc<ExternalDrawFn<'static>> = Arc::new(
            move |id, context, external_gpu, pass, mode| {
                if draw_retired.load(Ordering::Acquire) {
                    return;
                }
                #[cfg(any(test, feature = "test-support"))]
                draw_activity[0].fetch_add(1, Ordering::Relaxed);
                dispatch_matched_draw(draw_id, id, context, |target| {
                    let Some(renderer) = &draw_renderer else {
                        // Headless bridges used by tests and the HMR host have no GPU projection.
                        return;
                    };
                    if let Ok(mut term) = draw_terminal.lock() {
                        let Ok(mut renderer) = renderer.lock() else {
                            return;
                        };
                        let gpu = TerminalGpuAccess::new(
                            external_gpu.device(),
                            external_gpu.queue(),
                            external_gpu.target_format(),
                        );
                        if renderer.raster_scale() != target.scale_factor {
                            let resource_update = term.read_update(std::time::Instant::now());
                            match renderer.sync_raster_scale(
                                gpu,
                                target.scale_factor,
                                &resource_update,
                            ) {
                                Ok(true) => term.invalidate_update(),
                                Ok(false) => {}
                                Err(error) => {
                                    tracing::warn!(%error, "terminal DPI resource preparation failed; update retained");
                                    return;
                                }
                            }
                        }
                        let metrics = *renderer.metrics();
                        // A draw before admission can already install the new viewport
                        // with an old grid. Compare the prepared projection as well.
                        let projection_grid_changed = renderer.grid_size()
                            != (TerminalSize {
                                rows: term.screen().rows(),
                                cols: term.screen().cols(),
                            });
                        let live_update = if needs_live_projection(
                            mode,
                            &term,
                            renderer.viewport(),
                            target,
                            &metrics,
                        ) || projection_grid_changed
                        {
                            let now = std::time::Instant::now();
                            let (viewport, grid_changed) =
                                term.prepare_render_frame(target, &metrics, now);
                            let update = term.read_update(now);
                            if !renderer.sync_viewport(viewport, grid_changed)
                                || !renderer.prepare(gpu, &update, term.blink_visible_at(now))
                            {
                                tracing::warn!(
                                    "terminal projection preparation rejected; update retained"
                                );
                                return;
                            }
                            Some(update)
                        } else {
                            None
                        };
                        let mut decorations = draw_decorations.lock().expect("decoration lock");
                        renderer.prepare_highlights(gpu, decorations.project(&term));
                        renderer.draw(pass);
                        if let Some(update) = live_update {
                            term.acknowledge_update(&update);
                        }
                    }
                });
            },
        );

        let schedule_retired = Arc::clone(&retired);
        let schedule_terminal = Arc::clone(&terminal);
        #[allow(clippy::arc_with_non_send_sync)]
        let schedule: Arc<ExternalScheduleFn> = Arc::new(move |id, now| {
            if schedule_retired.load(Ordering::Acquire) {
                return ExternalScheduleDemand::empty();
            }
            #[cfg(any(test, feature = "test-support"))]
            schedule_activity[1].fetch_add(1, Ordering::Relaxed);
            schedule_demand_for_terminal(draw_id, id, &schedule_terminal, now)
        });

        let ime_retired = Arc::clone(&retired);
        let ime_terminal = Arc::clone(&terminal);
        let ime_renderer = renderer.clone();
        #[allow(clippy::arc_with_non_send_sync)]
        let ime: Arc<ExternalImeFn> = Arc::new(move |id, context| {
            if ime_retired.load(Ordering::Acquire) || id != draw_id {
                return None;
            }
            let target = render_target_from_context(context);
            let mut effect = ImeEffect::set_allowed(true);
            let position = ime_renderer.as_ref().and_then(|renderer| {
                let term = ime_terminal.lock().ok()?;
                let renderer = renderer.lock().ok()?;
                term.ime_candidate_position_with_metrics(target, renderer.metrics())
            });
            if let Some((x, y)) = position {
                effect.position =
                    Some(Point::new(x / target.scale_factor, y / target.scale_factor));
            }
            Some(effect)
        });

        let input_retired = Arc::clone(&retired);
        let input_terminal = Arc::clone(&terminal);
        #[allow(clippy::arc_with_non_send_sync)]
        let on_input: Arc<ExternalInputFn> = Arc::new(move |event, ctx| {
            if input_retired.load(Ordering::Acquire)
                || gate_suppresses_event(gate_active.load(Ordering::Acquire), event)
            {
                return EventHandled::Handled;
            }

            let wheel = is_terminal_wheel(event);
            let key_wakes = wakes_redraw_for_routed_input(event);
            let Some(mapped) = terminal_event_from_ui_event(event.clone()) else {
                return EventHandled::Ignored;
            };

            if let Ok(mut term) = input_terminal.lock() {
                let offset_before = wheel.then(|| term.screen().view_offset());
                match term.handle_event_with_outcome(mapped) {
                    Ok(outcome) => {
                        if let Some(pointer_id) = outcome.capture_pointer {
                            ctx.capture_pointer(pointer_id);
                        }
                        if let Some(pointer_id) = outcome.release_pointer {
                            ctx.release_pointer(pointer_id);
                        }
                        if let Some(text) = outcome.clipboard_text {
                            ctx.write_clipboard(text);
                        }
                        forward_hyperlink_activation(
                            outcome.hyperlink_activation,
                            activate_hyperlink.as_ref(),
                        );
                        let offset_moved = offset_before
                            .is_some_and(|before| before != term.screen().view_offset());
                        if key_wakes || offset_moved || outcome.redraw {
                            ctx.invalidate_paint();
                        }
                    }
                    Err(error) => {
                        tracing::warn!(
                            error = %format_args!("{error:#}"),
                            "failed to write terminal input"
                        );
                    }
                }
            }
            EventHandled::Handled
        });

        let unmount_terminal = Arc::clone(&terminal);
        #[allow(clippy::arc_with_non_send_sync)]
        let on_unmount: Arc<harbor_widget::widgets::external_surface::ExternalUnmountFn> =
            Arc::new(move || {
                if let Ok(mut term) = unmount_terminal.lock() {
                    let _ = term
                        .handle_event_with_outcome(TerminalEvent::Focus(TerminalFocusEvent::Lost));
                }
            });

        Self {
            retired,
            decorations,
            #[cfg(any(test, feature = "test-support"))]
            alt_screen_queries: Arc::default(),
            #[cfg(any(test, feature = "test-support"))]
            activity,
            draw_id,
            renderer,
            terminal: Some(terminal),
            remote: None,
            handler,
            schedule,
            ime,
            on_input,
            on_unmount,
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    #[doc(hidden)]
    pub fn decoration_ranges(&self) -> Vec<harbor_terminal::read_model::ContentRange> {
        self.decorations.lock().unwrap().ranges.clone()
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
        self.decorations
            .lock()
            .expect("decoration lock")
            .set_ranges(ranges);
    }

    pub(crate) fn shares_registration(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.retired, &other.retired)
    }
    pub(crate) fn is_bound_to(&self, terminal: &Arc<Mutex<Terminal>>) -> bool {
        self.terminal
            .as_ref()
            .is_some_and(|bound| Arc::ptr_eq(bound, terminal))
    }

    /// Revokes all retained callbacks; unmount alone deliberately does not do this.
    pub fn retire(&self) {
        self.retired.store(true, Ordering::Release);
        self.set_decorations(Vec::new());
    }

    /// Advance one Host-admitted resize for an unpublished allocation.
    pub(crate) fn advance_allocation_resize(
        &self,
        allocation: Option<Rect>,
        scale: f32,
        surface: (u32, u32),
        metrics: &TextMetrics,
    ) -> anyhow::Result<bool> {
        let Some(terminal) = &self.terminal else {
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
        if let Some(remote) = &self.remote {
            return remote.has_selection();
        }
        self.terminal.as_ref().is_some_and(|t| {
            t.lock()
                .is_ok_and(|terminal| terminal.has_non_empty_selection())
        })
    }

    /// Reports whether terminal input currently targets the alternate screen.
    pub fn is_alt_screen(&self) -> bool {
        #[cfg(any(test, feature = "test-support"))]
        self.alt_screen_queries.fetch_add(1, Ordering::Relaxed);
        if self.retired.load(Ordering::Acquire) {
            return false;
        }
        if let Some(remote) = &self.remote {
            return remote.is_alt_screen();
        }
        self.terminal.as_ref().is_some_and(|t| {
            t.lock().is_ok_and(|mut terminal| {
                // Preserve fresh mode ingestion without copying the visible grid.
                terminal.drain_pty();
                terminal.is_alt_screen()
            })
        })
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
}

/// Attach product focus intent without making the generic surface interpret pane IDs.
pub(crate) fn terminal_widget_with_focus(
    bridge: TerminalWidgetBridge,
    focused: impl Fn() + 'static,
    geometry: impl Fn() -> Option<(RenderTarget, TextMetrics)> + 'static,
) -> ExternalSurface {
    let input = bridge.on_input.clone();
    let retired = bridge.retired.clone();
    let terminal = bridge.terminal.clone();
    let remote = bridge.remote.clone();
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
        {
            if let Some(terminal) = &terminal
                && let Ok(mut terminal) = terminal.lock()
            {
                terminal.set_input_geometry(target, &metrics);
            }
            if let Some(remote) = &remote {
                remote.set_input_geometry(target, &metrics);
            }
        }
        input(event, ctx)
    });
    terminal_widget(bridge).on_input(handler)
}

fn ime_anchor_for_projection(
    preedit: &Preedit,
    cursor: (usize, usize),
    rows: usize,
    cols: usize,
    viewport: &RenderViewport,
) -> (f32, f32) {
    let layout = harbor_terminal::layout::layout_preedit(preedit, cursor, rows, cols);
    let (row, col) = layout.caret;
    let (mut x, mut y) = viewport.cell_pos(row, col.min(cols));
    let max_x = viewport.allocation_origin.0 + viewport.allocation_size.0 as f32;
    let max_y = viewport.allocation_origin.1 + viewport.allocation_size.1 as f32;
    x = x.clamp(viewport.allocation_origin.0, max_x);
    y = y.clamp(viewport.allocation_origin.1, max_y);
    (x, y)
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

/// Product appearance for the main Harbor terminal.
pub struct TerminalDecorationPreset;

impl TerminalDecorationPreset {
    pub fn decoration() -> BoxDecoration {
        let shadow = BoxShadow::new()
            .try_color(Color {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.10,
            })
            .expect("product shadow color is finite")
            .try_offset(Point::new(0.0, 1.0))
            .expect("product shadow offset is finite")
            .try_blur_radius(1.0)
            .expect("product shadow blur is finite and non-negative");
        BoxDecoration::new()
            .border_radius(
                BorderRadius::all(8.0).expect("product radius is finite and non-negative"),
            )
            .shadow(shadow)
    }

    pub fn container() -> DecoratedBox {
        DecoratedBox::new(Self::decoration()).clip_behavior(ClipBehavior::AntiAlias)
    }
}

#[cfg(test)]
mod tests;
