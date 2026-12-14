//! Root-level Component adapting widget paint and input to terminal boundaries.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use harbor_terminal::graphics::{
    DecodedImage, ImagePlacementDescriptor, MAX_DECODED_RGBA_BYTES, MAX_IMAGE_DIMENSION,
};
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
    images: HashMap<u32, (u64, Arc<DecodedImage>)>,
    requested_images: HashSet<(u32, u64)>,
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
                images: HashMap::new(),
                requested_images: HashSet::new(),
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

    /// Returns a cloned copy of the latest projection, if any.
    pub fn latest_projection(&self) -> Option<harbor_terminal::TerminalProjection> {
        self.state
            .lock()
            .ok()
            .and_then(|s| s.projection.as_ref().map(|(_, p, _)| p.clone()))
    }

    /// Marks the bridge dirty so the next draw re-prepares against current renderer state.
    pub fn mark_dirty(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.dirty = true;
        }
    }

    /// Updates search highlight spans projected by the server.
    pub fn set_highlight_spans(&self, spans: Vec<harbor_terminal::read_model::CellSpan>) {
        if let Ok(mut state) = self.state.lock() {
            state.highlight_spans = spans;
            state.dirty = true;
        }
    }

    /// Inserts or updates a validated decoded RGBA image for this remote session.
    pub fn upsert_image(
        &self,
        image_id: u32,
        image_revision: u64,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> bool {
        if width == 0 || height == 0 || width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION
        {
            return false;
        }
        let Some(expected) = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
        else {
            return false;
        };
        if rgba.len() != expected || rgba.len() > MAX_DECODED_RGBA_BYTES {
            return false;
        }
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state
            .images
            .get(&image_id)
            .is_some_and(|(existing_rev, _)| *existing_rev > image_revision)
        {
            return false;
        }
        state.images.insert(
            image_id,
            (
                image_revision,
                Arc::new(DecodedImage {
                    width,
                    height,
                    rgba,
                }),
            ),
        );
        state.requested_images.remove(&(image_id, image_revision));
        state.dirty = true;
        true
    }

    /// Evicts cached images removed by the server `ImageStore`.
    pub fn evict_images(&self, image_ids: &[u32]) -> bool {
        if image_ids.is_empty() {
            return false;
        }
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        let mut changed = false;
        for id in image_ids {
            changed |= state.images.remove(id).is_some();
            state.requested_images.retain(|(req_id, _)| req_id != id);
        }
        if changed {
            state.dirty = true;
        }
        changed
    }

    /// Releases all cached remote images (e.g. on detach or pane close).
    pub fn clear_images(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.images.clear();
            state.requested_images.clear();
            state.dirty = true;
        }
    }

    /// Returns a cached decoded image if its revision matches `image_revision`.
    pub fn image_data(&self, image_id: u32, image_revision: u64) -> Option<Arc<DecodedImage>> {
        self.state.lock().ok().and_then(|state| {
            state
                .images
                .get(&image_id)
                .filter(|(rev, _)| *rev == image_revision)
                .map(|(_, img)| Arc::clone(img))
        })
    }

    /// Returns deduplicated `(image_id, image_revision)` pairs needed for `descriptors`.
    pub fn take_missing_image_requests(
        &self,
        descriptors: &[ImagePlacementDescriptor],
    ) -> Vec<(u32, u64)> {
        if descriptors.is_empty() {
            return Vec::new();
        }
        let Ok(mut state) = self.state.lock() else {
            return Vec::new();
        };
        let mut missing = Vec::new();
        for desc in descriptors {
            let have_fresh = state
                .images
                .get(&desc.image_id)
                .is_some_and(|(rev, _)| *rev >= desc.image_revision);
            if !have_fresh
                && state
                    .requested_images
                    .insert((desc.image_id, desc.image_revision))
            {
                missing.push((desc.image_id, desc.image_revision));
            }
        }
        missing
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
        Self::from_backend(
            draw_id.into(),
            BridgeBackend::Local {
                terminal,
                decorations: Arc::new(Mutex::new(DecorationProjection::default())),
                activate_hyperlink: Arc::new(|_| {}),
            },
            None,
            gate_active,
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
        Self::from_backend(
            draw_id.into(),
            BridgeBackend::Local {
                terminal,
                decorations: Arc::new(Mutex::new(DecorationProjection::default())),
                activate_hyperlink,
            },
            Some(renderer),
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
        let renderer = renderer.map(|r| Arc::new(Mutex::new(r)));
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
        renderer: Option<Arc<Mutex<TerminalRenderPipeline>>>,
        gate_active: Arc<AtomicBool>,
    ) -> Self {
        let retired = Arc::new(AtomicBool::new(false));
        #[cfg(any(test, feature = "test-support"))]
        let activity: Arc<[std::sync::atomic::AtomicUsize; 2]> = Arc::default();
        #[cfg(any(test, feature = "test-support"))]
        let draw_activity = activity.clone();
        #[cfg(any(test, feature = "test-support"))]
        let schedule_activity = activity.clone();

        let draw_retired = Arc::clone(&retired);
        let draw_backend = backend.clone();
        let draw_renderer = renderer.clone();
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
                    let Some(renderer) = &draw_renderer else {
                        // Headless bridges used by tests and the HMR host have no GPU projection.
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
                    match &draw_backend {
                        BridgeBackend::Local {
                            terminal,
                            decorations,
                            ..
                        } => draw_local_projection(
                            terminal,
                            decorations,
                            &mut renderer,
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
                            on_ack.as_ref(),
                            on_request_sync.as_ref(),
                            &mut renderer,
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
                BridgeBackend::Remote { handle, .. } => {
                    let Ok(state) = handle.state.lock() else {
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
                }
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
            let position = ime_renderer.as_ref().and_then(|renderer| {
                let renderer = renderer.lock().ok()?;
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
            });
            if let Some((x, y)) = position {
                effect.position =
                    Some(Point::new(x / target.scale_factor, y / target.scale_factor));
            }
            Some(effect)
        });

        let input_retired = Arc::clone(&retired);
        let input_backend = backend.clone();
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
                BridgeBackend::Remote { on_event, .. } => {
                    on_event(mapped);
                    key_wakes
                }
            };
            if invalidate {
                ctx.invalidate_paint();
            }
            EventHandled::Handled
        });

        let unmount_backend = backend.clone();
        #[allow(clippy::arc_with_non_send_sync)]
        let on_unmount: Arc<harbor_widget::widgets::external_surface::ExternalUnmountFn> =
            Arc::new(move || {
                let lost = TerminalEvent::Focus(TerminalFocusEvent::Lost);
                match &unmount_backend {
                    BridgeBackend::Local { terminal, .. } => {
                        if let Ok(mut term) = terminal.lock() {
                            let _ = term.handle_event_with_outcome(lost);
                        }
                    }
                    BridgeBackend::Remote { on_event, .. } => on_event(lost),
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
        self.set_decorations(Vec::new());
        if let BridgeBackend::Remote { handle, .. } = &self.backend {
            handle.clear_images();
        }
        if let Some(renderer) = &self.renderer
            && let Ok(mut renderer) = renderer.lock()
        {
            renderer.clear_images();
        }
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

fn draw_local_projection<'pass>(
    terminal: &Mutex<Terminal>,
    decorations: &Mutex<DecorationProjection>,
    renderer: &mut TerminalRenderPipeline,
    gpu: TerminalGpuAccess<'_>,
    target: RenderTarget,
    pass: &mut wgpu::RenderPass<'pass>,
    mode: ExternalDrawMode,
) {
    let Ok(mut term) = terminal.lock() else {
        return;
    };
    if renderer.raster_scale() != target.scale_factor {
        let resource_update = term.read_update(std::time::Instant::now());
        match renderer.sync_raster_scale(gpu, target.scale_factor, &resource_update) {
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
    let live_update = if needs_live_projection(mode, &term, renderer.viewport(), target, &metrics)
        || projection_grid_changed
    {
        let now = std::time::Instant::now();
        let (viewport, grid_changed) = term.prepare_render_frame(target, &metrics, now);
        let update = term.read_update(now);
        if !renderer.sync_viewport(viewport, grid_changed || projection_grid_changed)
            || !renderer.prepare(gpu, &update, term.blink_visible_at(now))
        {
            tracing::warn!("terminal projection preparation rejected; update retained");
            return;
        }
        renderer.retain_images(|id, _rev| term.image_data(id).is_some());
        renderer.prepare_images(gpu, &update.image_placements, |id, _rev| {
            term.image_data(id)
        });
        Some(update)
    } else {
        None
    };
    let mut decorations = decorations.lock().expect("decoration lock");
    renderer.prepare_highlights(gpu, decorations.project(&term));
    renderer.draw(pass);
    if let Some(update) = live_update {
        term.acknowledge_update(&update);
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_remote_projection<'pass>(
    remote: &RemoteTerminalHandle,
    on_ack: &(dyn Fn(u64) + Send + Sync),
    on_request_sync: &(dyn Fn() + Send + Sync),
    renderer: &mut TerminalRenderPipeline,
    gpu: TerminalGpuAccess<'_>,
    target: RenderTarget,
    pass: &mut wgpu::RenderPass<'pass>,
    mode: ExternalDrawMode,
) {
    let Ok(mut state) = remote.state.lock() else {
        return;
    };
    let Some((update_id, ref projection, blink_visible)) = state.projection else {
        return;
    };
    if renderer.raster_scale() != target.scale_factor {
        match renderer.sync_raster_scale(gpu, target.scale_factor, projection) {
            Ok(true) => on_request_sync(),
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
    let viewport_changed = state.last_viewport != Some((viewport, target.scale_factor));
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
        renderer.retain_images(|id, rev| {
            state
                .images
                .get(&id)
                .is_some_and(|(cached_rev, _)| *cached_rev == rev)
        });
        renderer.prepare_images(gpu, &projection.image_placements, |id, rev| {
            state
                .images
                .get(&id)
                .filter(|(cached_rev, _)| *cached_rev == rev)
                .map(|(_, img)| Arc::clone(img))
        });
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
        on_ack(ack_id);
    }
}

fn dispatch_local_input(
    terminal: &Mutex<Terminal>,
    activate_hyperlink: &(dyn Fn(String) + Send + Sync),
    mapped: TerminalEvent,
    wheel: bool,
    key_wakes: bool,
    ctx: &mut harbor_widget::input::event_ctx::EventCtx,
) -> bool {
    let Ok(mut term) = terminal.lock() else {
        return false;
    };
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
            forward_hyperlink_activation(outcome.hyperlink_activation, activate_hyperlink);
            let offset_moved =
                offset_before.is_some_and(|before| before != term.screen().view_offset());
            key_wakes || offset_moved || outcome.redraw
        }
        Err(error) => {
            tracing::warn!(
                error = %format_args!("{error:#}"),
                "failed to write terminal input"
            );
            false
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

#[cfg(test)]
mod tests;
