#[cfg(all(test, feature = "render-pipeline"))]
#[path = "../../../tests/support/gpu.rs"]
mod test_gpu;

mod command_tracker;
mod configuration;
mod content_anchor;
#[cfg(all(test, not(feature = "render-pipeline")))]
#[path = "terminal/core_tests.rs"]
mod core_tests;
#[path = "render/cursor_blink.rs"]
mod cursor_blink;
mod damage;

#[cfg(test)]
#[path = "terminal/engine_tests.rs"]
mod engine_tests;
pub mod graphics;
mod implicit_link;
pub mod input;
mod io;
#[path = "render/layout.rs"]
mod layout;
pub mod literal_search;
mod logical_content;
mod model;
mod normal_buf;
mod parser;
mod pointer;
mod primary_reflow;
pub mod read_model;
pub mod render;
mod resize;
mod revision;
mod screen;
mod scrollbar_geometry;
mod selection_model;
pub mod snapshot;
mod sticky_geometry;
#[cfg(all(test, feature = "render-pipeline"))]
#[path = "terminal/tests.rs"]
mod terminal_tests;
mod types;
mod update;

/// Terminal output side effects and semantic protocol status types.
pub mod events {
    pub use crate::types::{
        ClipboardDelivery, ClipboardWrite, CommandStatus, Osc7577Event, ProgramStatus,
        ProgramStatusKind, ProgressState, ShellIntegrationMarker, TerminalNotification,
        TerminalOutputEvent, WorkingDirectoryMetadata,
    };
}

/// Multi-session resize scheduling and atomic configuration transaction APIs.
pub mod host {
    pub use crate::configuration::{
        ConfigurationResize, ResizeGroupError, resize_configuration_group,
        resize_configuration_group_with_check,
    };
    pub use crate::io::ConfigurationBarrier;
    pub use crate::resize::{ResizeOutcome, ResizeStatus};
}

/// Low-level engine, parser, and link-inspection helpers for advanced embedders.
pub mod ext {
    pub use crate::implicit_link::{
        ImplicitUrlMatch, implicit_url_at, osc8_hyperlink_at, visible_cell_at_position,
    };
    pub use crate::model::{
        IMPLEMENTED_KITTY_KEYBOARD_FLAGS, KITTY_KEYBOARD_FLAG_DISAMBIGUATE,
        KITTY_KEYBOARD_FLAG_REPORT_ALL_KEYS, KITTY_KEYBOARD_FLAG_REPORT_ALTERNATES,
        KITTY_KEYBOARD_FLAG_REPORT_EVENTS, KITTY_KEYBOARD_FLAG_REPORT_TEXT,
        KITTY_KEYBOARD_FLAGS_MASK, safe_preview_line,
    };
    pub use crate::parser::TerminalParser;
    pub use crate::screen::{AltScreenAction, CharacterProtection, CursorStyleArg, Screen};
    pub use crate::scrollbar_geometry::is_scrollbar_thumb_hit;
}

/// Canonical facade for cooperative headless retained-content search.
pub mod search {
    pub use crate::literal_search::*;
}

/// Concise everyday imports for standalone, non-widget embedding.
pub mod prelude {
    pub use crate::events::TerminalOutputEvent;
    pub use crate::input::{
        Preedit, TerminalEvent, TerminalEventOutcome, TerminalFocusEvent, TerminalKey,
        TerminalKeyboardEvent, TerminalModifiers, TerminalPointerButton, TerminalPointerEvent,
        TerminalPointerPhase,
    };
    #[cfg(feature = "render-pipeline")]
    pub use crate::render::{
        RenderTarget, RenderViewport, TerminalGpuAccess, TerminalRenderPipeline,
    };
    pub use crate::{
        FrameDemand, Terminal, TerminalAppearance, TerminalBuilder, TerminalOptions, TerminalSize,
        TerminalUpdate,
    };
}

/// Internal helpers used by `examples/pty_io_bench.rs` to attach custom
/// reader/writer endpoints without spawning a real OS PTY.
#[doc(hidden)]
pub mod __bench {
    use std::io::{Read, Write};

    pub fn attach_custom_io<R, W>(
        terminal: crate::Terminal,
        reader: R,
        writer: W,
    ) -> anyhow::Result<crate::Terminal>
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        anyhow::ensure!(
            !terminal.io.has_session(),
            "terminal session already attached"
        );
        let io = crate::io::TerminalIo::try_new(reader, writer, None, || true)?;
        Ok(terminal.attach_io(io))
    }
}

// Layer 0 core root exports.
use events::{ClipboardDelivery, CommandStatus, ProgramStatus, ProgressState};
use harbor_pty::PtyEndpoints;
use harbor_text::TextMetrics;
use host::ConfigurationBarrier;
use input::{
    MouseTrackingMode, Preedit, TerminalEvent, TerminalEventOutcome, TerminalFocusEvent,
    TerminalKey, TerminalKeyboardEvent, TerminalPointerEvent,
};
pub use io::PtyWriteError;
use io::TerminalIo;
use layout::RenderViewport;
pub use model::{TerminalSize, TerminalSnapshot, UpdateDamage};
use pointer::PointerInteraction;
use render::CursorBlinkState;
use revision::Revisioned;
use screen::{Screen, SelectionBounds};
use std::io::{Read, Write};
use std::sync::Arc;
use std::time::Instant;
pub use types::{FrameDemand, TerminalAppearance};
use types::{RenderTarget, TerminalOutputEvent};
pub use update::{TerminalProjection, TerminalUpdate};

/// Builder-style configuration for constructing a [`Terminal`] without post-creation ordering traps.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerminalOptions {
    appearance: TerminalAppearance,
    history: harbor_config::HistoryLimits,
    cursor_shape: model::CursorShape,
    cursor_blink: bool,
    clipboard_delivery: events::ClipboardDelivery,
    backdrop_available: bool,
    host_driven_resize: bool,
}

impl Default for TerminalOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalOptions {
    /// Creates default terminal options matching [`Terminal::new_headless`].
    pub fn new() -> Self {
        Self {
            appearance: TerminalAppearance::from_palette(harbor_config::Palette::default()),
            history: harbor_config::HistoryLimits::default(),
            cursor_shape: model::CursorShape::Block,
            cursor_blink: true,
            clipboard_delivery: events::ClipboardDelivery::Latest,
            backdrop_available: false,
            host_driven_resize: false,
        }
    }

    pub const fn cursor_shape(mut self, shape: model::CursorShape) -> Self {
        self.cursor_shape = shape;
        self
    }

    pub const fn cursor_blink(mut self, blink: bool) -> Self {
        self.cursor_blink = blink;
        self
    }

    pub const fn appearance(mut self, appearance: TerminalAppearance) -> Self {
        self.appearance = appearance;
        self
    }

    pub const fn history(mut self, history: harbor_config::HistoryLimits) -> Self {
        self.history = history;
        self
    }

    pub const fn clipboard_delivery(mut self, delivery: events::ClipboardDelivery) -> Self {
        self.clipboard_delivery = delivery;
        self
    }

    pub const fn backdrop_available(mut self, available: bool) -> Self {
        self.backdrop_available = available;
        self
    }

    pub const fn host_driven_resize(mut self, enabled: bool) -> Self {
        self.host_driven_resize = enabled;
        self
    }
}

/// Fluent builder for constructing a [`Terminal`] with explicit size and startup policy.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TerminalBuilder {
    size: TerminalSize,
    options: TerminalOptions,
}

impl TerminalBuilder {
    /// Creates a builder targeting `size` with default startup options.
    pub fn new(size: TerminalSize) -> Self {
        Self {
            size,
            options: TerminalOptions::new(),
        }
    }

    pub const fn appearance(mut self, appearance: TerminalAppearance) -> Self {
        self.options = self.options.appearance(appearance);
        self
    }

    pub const fn history(mut self, history: harbor_config::HistoryLimits) -> Self {
        self.options = self.options.history(history);
        self
    }

    pub const fn cursor_shape(mut self, shape: model::CursorShape) -> Self {
        self.options = self.options.cursor_shape(shape);
        self
    }

    pub const fn cursor_blink(mut self, blink: bool) -> Self {
        self.options = self.options.cursor_blink(blink);
        self
    }

    pub const fn clipboard_delivery(mut self, delivery: events::ClipboardDelivery) -> Self {
        self.options = self.options.clipboard_delivery(delivery);
        self
    }

    pub const fn backdrop_available(mut self, available: bool) -> Self {
        self.options = self.options.backdrop_available(available);
        self
    }

    pub const fn host_driven_resize(mut self, enabled: bool) -> Self {
        self.options = self.options.host_driven_resize(enabled);
        self
    }

    /// Builds a headless [`Terminal`] with all configured startup policies applied.
    pub fn build(self) -> Terminal {
        Terminal::with_options(self.size.rows, self.size.cols, self.options)
    }
}
/// GPU-independent terminal state, input, and PTY session.
pub struct Terminal {
    /// Screen (primary buffer; alt screen handled via `saved_primary`).
    pub(crate) screen: Screen,
    /// Stable for this engine/session instance, never a current-tab index.
    read_session: read_model::SessionId,
    /// PTY I/O and ANSI/VT parsing. None until initialized with PTY endpoints.
    pub(crate) io: TerminalIo,
    launch_provenance: Option<harbor_pty::LaunchProvenance>,
    /// Terminal-owned pointer and selection state.
    pub(crate) pointer: PointerInteraction,
    /// Host compositor fact: true when an acrylic backdrop is available.
    /// Drives the default-background tint alpha via `clear_rgba`.
    backdrop_available: bool,
    /// Terminal-owned transient IME composition presentation state.
    preedit: Option<Preedit>,
    /// Host keyboard focus, independent of the child application's DEC focus-reporting mode.
    focused: bool,
    /// GPU-independent cursor blink and redraw timing.
    blink: Revisioned<CursorBlinkState>,
    presentation: update::PresentationState,
    pub(crate) pending_resize: Option<TerminalSize>,
    /// Application-owned admission prevents drains/draws from doing an unbounded tab sweep.
    pub(crate) host_driven_resize: bool,
}

impl Terminal {
    /// Release process/reader ownership once without requiring UI clones to drop.
    /// Unlike unmount/hide this is irreversible; content identity is not recycled.
    pub fn retire_session(&mut self) {
        self.cancel_resize();
        self.clear_preedit();
        self.io.retire_session(&mut self.screen);
        self.screen.reset_agent_status();
        self.screen.clear_graphics();
    }

    pub fn launch_provenance(&self) -> Option<&harbor_pty::LaunchProvenance> {
        self.launch_provenance.as_ref()
    }

    pub fn projection_requires_full_update(&self) -> bool {
        self.presentation.requires_full_update()
    }
    /// Attaches the sole PTY session to a newly created headless engine.
    ///
    /// Construct fallible GPU resources first: if they fail, the intact endpoint
    /// bundle is dropped using its unstarted-session shutdown protocol.
    /// `wake` must only post a nonblocking host notification, without re-entering
    /// the terminal. It can run on the reader or the thread draining output.
    pub fn start_session_from_endpoints(
        self,
        endpoints: PtyEndpoints,
        wake: impl Fn() -> bool + Send + 'static,
    ) -> anyhow::Result<Self> {
        anyhow::ensure!(!self.io.has_session(), "terminal session already attached");
        let provenance = endpoints.launch_provenance().clone();
        let osc7577_token = endpoints.osc7577_token().cloned();
        let (pty_read, pty_write, pty_control) = endpoints.into_parts();
        let io = TerminalIo::try_new(pty_read, pty_write, Some(pty_control), wake)?;
        let mut terminal = self.attach_io(io);
        terminal.io.set_osc7577_token(osc7577_token);
        terminal.launch_provenance = Some(provenance);
        Ok(terminal)
    }

    fn attach_io(mut self, mut io: TerminalIo) -> Self {
        // Host policy may be configured on the headless engine before session creation.
        // Carry it over before the newly queued PTY bytes are ever parsed.
        io.set_clipboard_delivery(self.io.clipboard_delivery());
        self.io = io;
        self.blink = CursorBlinkState::new(Instant::now()).into();
        self
    }

    /// Calculates the grid dimensions used by a rendered terminal at an explicit surface size.
    #[cfg(feature = "render-pipeline")]
    pub fn terminal_size_for(surface_size: (u32, u32), metrics: &TextMetrics) -> TerminalSize {
        RenderViewport::with_surface(
            metrics.cell_width,
            metrics.line_height,
            surface_size,
            surface_size,
        )
        .compute_grid_size()
    }

    /// Returns a fluent [`TerminalBuilder`] targeting `size`.
    pub fn builder(size: TerminalSize) -> TerminalBuilder {
        TerminalBuilder {
            size,
            options: TerminalOptions::new(),
        }
    }

    /// Creates a headless Terminal without GPU or PTY resources using [`TerminalOptions`].
    pub fn with_options(rows: usize, cols: usize, options: TerminalOptions) -> Self {
        let mut io = TerminalIo::new_headless();
        io.set_clipboard_delivery(options.clipboard_delivery);
        Self {
            screen: Screen::with_palette_history_and_cursor(
                rows,
                cols,
                options.appearance.palette(),
                options.history,
                options.cursor_shape,
                options.cursor_blink,
            ),
            read_session: read_model::SessionId(read_model::fresh_identity()),
            io,
            launch_provenance: None,
            pointer: PointerInteraction::new(),
            backdrop_available: options.backdrop_available,
            preedit: None,
            focused: false,
            blink: CursorBlinkState::new(Instant::now()).into(),
            presentation: update::PresentationState::default(),
            pending_resize: None,
            host_driven_resize: options.host_driven_resize,
        }
    }

    /// Creates a headless Terminal without GPU or PTY resources (for parser tests).
    pub fn new_headless(rows: usize, cols: usize) -> Self {
        Self::with_options(rows, cols, TerminalOptions::default())
    }

    /// Creates a headless Terminal with test PTY endpoints (no GPU).
    /// The nonblocking, non-reentrant `wake` callback may run on the reader
    /// or the thread draining output.
    pub fn new_headless_with_io<R, W>(
        rows: usize,
        cols: usize,
        reader: R,
        writer: W,
        wake: impl Fn() -> bool + Send + 'static,
    ) -> Self
    where
        R: Read + Send + 'static,
        W: Write + Send + 'static,
    {
        let mut terminal = Self::new_headless(rows, cols);
        terminal.io = TerminalIo::new(reader, writer, None, wake);
        terminal
    }

    // ── render orchestration ──────────────────────────────────────────

    /// Returns the terminal-owned default clear color for the host environment.
    pub fn clear_rgba(&self, backdrop_available: bool) -> [f32; 4] {
        TerminalAppearance::from_palette(self.screen.active_palette())
            .clear_rgba(backdrop_available)
    }

    /// Records the host compositor backdrop fact for the default background.
    ///
    /// Set once at startup; the background layer rebuilds when the resolved
    /// tint changes on the next prepare.
    pub fn set_backdrop_available(&mut self, available: bool) {
        if self.backdrop_available != available {
            self.presentation.advance_revision();
            self.backdrop_available = available;
        }
    }

    /// Publish committed pane-local input geometry without drawing, draining, or resizing.
    pub fn set_input_geometry(
        &mut self,
        target: RenderTarget,
        metrics: &TextMetrics,
    ) -> RenderViewport {
        let viewport = RenderViewport::from_target(target, metrics);
        self.pointer.set_viewport(viewport);
        self.pointer.set_input_scale(target.scale_factor);
        viewport
    }

    /// Advances the GPU-independent engine for a live host draw. A failed PTY resize
    /// leaves the old grid intact so a subsequent draw can retry it.
    pub fn prepare_render_frame(
        &mut self,
        target: RenderTarget,
        metrics: &TextMetrics,
        now: Instant,
    ) -> (RenderViewport, bool) {
        let viewport = self.set_input_geometry(target, metrics);
        // Managed terminals take geometry intent only from their allocation owner.
        let grid_changed =
            !self.host_driven_resize && self.resize_if_changed(viewport.compute_grid_size());
        self.ingest_and_blink(|io, screen, pointer| io.drain(screen, pointer));
        let _ = self.pointer.tick(&mut self.screen, now);
        (viewport, grid_changed)
    }

    /// Engine-owned cursor-blink phase for the current renderer projection.
    pub fn blink_visible_at(&self, now: Instant) -> bool {
        !self.focused || self.blink.phase_visible(now)
    }

    /// Whether this terminal currently holds input focus.
    pub fn is_focused(&self) -> bool {
        self.focused
    }
    /// Whether retained projection or logical pointer mapping needs a live frame.
    /// A scale-only DPI change keeps physical geometry but changes input coordinates.
    pub fn retained_geometry_changed(
        &self,
        current_viewport: RenderViewport,
        target: RenderTarget,
        metrics: &TextMetrics,
    ) -> bool {
        target.scale_factor != self.pointer.input_scale()
            || retain_geometry_changed(
                current_viewport,
                TerminalSize {
                    rows: self.screen.rows(),
                    cols: self.screen.cols(),
                },
                target,
                metrics,
            )
    }

    /// Host-neutral frame demand from ingested PTY, Cursor blink, and screen cursor flags.
    ///
    /// The engine owns blink timing even without a GPU renderer.
    pub fn frame_demand(&mut self, now: Instant) -> FrameDemand {
        let drained = self.drain_pty();
        let mut demand = self.current_frame_demand(now);
        demand.redraw_now |= demand.ordinary_present_eligible && drained;
        demand
    }

    /// Scheduling policy shared by live polling and read-only renderer updates.
    fn current_frame_demand(&self, now: Instant) -> FrameDemand {
        let ordinary_present_eligible = self.screen.ordinary_present_eligible();
        let mut demand = FrameDemand {
            redraw_now: ordinary_present_eligible
                && (self.blink.pending_redraw() || self.presentation.has_pending_redraw()),
            deadline: (self.focused && self.screen.cursor_visible() && self.screen.cursor_blink())
                .then(|| self.blink.next_deadline(now)),
            ordinary_present_eligible,
        };
        if let Some(deadline) = self.pointer.auto_scroll_deadline() {
            demand.redraw_now |= deadline <= now;
            demand.deadline = Some(demand.deadline.map_or(deadline, |d| d.min(deadline)));
        }
        if let Some(deadline) = self.resize_deadline() {
            demand.deadline = Some(demand.deadline.map_or(deadline, |d| d.min(deadline)));
        }
        demand
    }

    fn ingest_screen<R>(
        &mut self,
        ingest: impl FnOnce(&mut TerminalIo, &mut Screen, &mut PointerInteraction) -> R,
    ) -> R {
        let was_eligible = self.screen.ordinary_present_eligible();
        let before_graphics = self.screen.graphics_revisions();
        let before_command_tracker = self.screen.command_tracker_revision();
        let result = ingest(&mut self.io, &mut self.screen, &mut self.pointer);
        if (!was_eligible && self.screen.ordinary_present_eligible())
            || self.screen.graphics_revisions() != before_graphics
            || self.screen.command_tracker_revision() != before_command_tracker
        {
            self.presentation.mark_ordinary_present();
        }
        result
    }

    /// Ingests PTY/parser work and resets blink when the cursor moved.
    fn ingest_and_blink<R>(
        &mut self,
        ingest: impl FnOnce(&mut TerminalIo, &mut Screen, &mut PointerInteraction) -> R,
    ) -> R {
        let before = self.cursor_pos();
        let result = self.ingest_screen(ingest);
        self.maybe_reset_blink(before, false);
        result
    }

    fn cursor_pos(&self) -> (usize, usize) {
        (self.screen.cursor_x(), self.screen.cursor_y())
    }

    fn maybe_reset_blink(&mut self, before: (usize, usize), input_wrote: bool) {
        if !(input_wrote || before != self.cursor_pos()) {
            return;
        }
        self.blink.reset(Instant::now());
    }

    // ── resize ────────────────────────────────────────────────────────

    /// Resizes the terminal grid and forwards changed dimensions to its PTY.
    pub fn resize(&mut self, rows: usize, cols: usize) {
        self.resize_if_changed(TerminalSize { rows, cols });
    }

    // ── I/O delegation ────────────────────────────────────────────────

    pub fn put_str(&mut self, text: &str) {
        self.put_bytes(text.as_bytes());
    }

    /// Feeds raw PTY bytes through the streaming parser.
    pub fn put_bytes(&mut self, bytes: &[u8]) {
        self.ingest_and_blink(|io, screen, pointer| io.feed_pty_output(screen, pointer, bytes));
    }

    /// Feeds raw PTY bytes into the terminal parser, snapping to bottom first.
    pub fn process_output(&mut self, output: &[u8]) {
        self.ingest_and_blink(|io, screen, pointer| {
            io.feed_pty_output_snapped(screen, pointer, output)
        });
    }

    /// Parses a bounded batch of reader-thread output in FIFO order.
    /// Returns whether any bytes were parsed; additional output may remain queued.
    pub fn drain_pty(&mut self) -> bool {
        let parsed = self.ingest_and_blink(|io, screen, pointer| io.drain(screen, pointer));
        if !self.host_driven_resize
            && let Err(error) = self.finish_pending_resize()
        {
            tracing::error!(%error, "asynchronous terminal resize failed");
        }
        parsed
    }

    /// Drives pending reader acquisition without waiting, including for hidden sessions.
    /// Hosts must schedule this deadline even when ordinary presentation is suppressed.
    pub fn resize_deadline(&self) -> Option<Instant> {
        self.io.resize_deadline()
    }

    /// Begin application-coordinated acquisition without retaining a Terminal borrow.
    /// Keep the returned lease until every group member is ready and committed/rejected.
    pub fn begin_configuration_resize(&mut self) -> anyhow::Result<ConfigurationBarrier> {
        self.pending_resize = None;
        self.io.begin_configuration_barrier()
    }
    /// Whether host output handling should drive resize progress even without a draw.
    pub fn resize_pending(&self) -> bool {
        self.pending_resize.is_some() || self.io.configuration_barrier_active()
    }

    /// Independently observe shell-process exit even if ConPTY keeps its output pipe open.
    /// This does not retire the reader or impose a Host close/restart policy.
    pub fn shell_process_exited(&self) -> bool {
        self.io.shell_process_exited()
    }

    /// Returns the observed shell process exit code once the child has terminated.
    pub fn shell_exit_code(&self) -> Option<u32> {
        self.io.shell_exit_code()
    }
    /// Whether reader EOF/disconnection is observed or the reader has already finished.
    /// Checks reader completion even before UI output draining. Headless terminals remain open.
    pub fn is_session_closed(&self) -> bool {
        self.io.is_session_closed()
    }

    /// Monotonic byte offset of parsed output in this session's input stream.
    /// Hosts can compare a raw-reader observation with parser progress before publication.
    /// Direct `process_output`/`put_bytes` feeds also advance this offset; do not mix streams.
    pub fn parsed_output_bytes(&self) -> u64 {
        self.io.parsed_output_bytes()
    }

    /// Set bounded pending clipboard retention; authorization remains the host's responsibility.
    pub fn set_clipboard_delivery(&mut self, delivery: ClipboardDelivery) {
        self.io.set_clipboard_delivery(delivery);
    }

    /// Installs or clears the per-session OSC 7577 authentication token.
    pub fn set_osc7577_token(&mut self, token: Option<harbor_pty::Osc7577Token>) {
        self.io.set_osc7577_token(token);
    }

    /// Inspects `pid` if and only if it belongs to this terminal's PTY job.
    pub fn inspect_job_process(&self, pid: u32) -> Option<harbor_pty::ProcessSnapshot> {
        self.io.inspect_job_process(pid)
    }

    /// Returns executable basenames of live processes in this terminal's PTY job, newest-first.
    pub fn live_job_process_names(&self) -> Vec<String> {
        self.io.live_job_process_names()
    }

    /// Drains parser side effects exactly once in FIFO order.
    pub fn drain_output_events(&mut self) -> Vec<TerminalOutputEvent> {
        self.io.drain_output_events()
    }

    /// Enqueues bytes onto the terminal's non-blocking PTY writer queue.
    pub fn write_pty(&mut self, bytes: &[u8]) -> anyhow::Result<()> {
        self.io.write_pty(bytes)
    }

    #[doc(hidden)]
    pub fn wait_for_pty_writer_idle(&self, timeout: std::time::Duration) -> bool {
        self.io.wait_for_writer_idle(timeout)
    }

    #[cfg(test)]
    pub(crate) fn flush_pty_writer_for_test(&self) -> bool {
        self.io.flush_writer_for_test()
    }

    /// Drains new output, encodes a terminal event using current modes, and writes it to the PTY.
    pub fn handle_event(&mut self, event: TerminalEvent) -> anyhow::Result<()> {
        let _ = self.handle_event_with_outcome(event)?;
        Ok(())
    }

    /// Handles an event and returns host-facing interaction effects.
    pub fn handle_event_with_outcome(
        &mut self,
        event: TerminalEvent,
    ) -> anyhow::Result<TerminalEventOutcome> {
        let before = self.cursor_pos();
        let mut outcome = TerminalEventOutcome::default();

        match &event {
            TerminalEvent::Preedit(next) => {
                let had_preedit = self.preedit.is_some();
                if next.is_empty() {
                    outcome.redraw = self.clear_preedit();
                } else {
                    if !had_preedit {
                        self.screen.scroll_to_bottom();
                        self.io.set_suppress_scroll_snap(false);
                    }
                    outcome.redraw = self.preedit.as_ref() != Some(next);
                    self.presentation.mark_preedit_redraw(outcome.redraw);
                    self.preedit = Some(next.clone());
                }
                return Ok(outcome);
            }
            TerminalEvent::Pointer(pointer) => {
                return self.handle_pointer_sample(*pointer, before);
            }
            TerminalEvent::Keyboard(TerminalKeyboardEvent::Ime(_)) => {
                outcome.redraw = self.clear_preedit();
            }
            TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyUp {
                key: TerminalKey::Character(_),
                modifiers,
                ..
            }) if self.preedit.is_some()
                && !modifiers.ctrl
                && !modifiers.alt
                && !modifiers.meta =>
            {
                return Ok(outcome);
            }
            TerminalEvent::Keyboard(TerminalKeyboardEvent::KeyDown { key, .. })
                if !key.is_modifier_or_lock() =>
            {
                outcome = if *key == TerminalKey::Escape {
                    self.pointer.clear_selection_outcome()
                } else {
                    self.pointer.on_key_press_outcome()
                };
                self.clear_scroll_snap_on_release(&outcome);
                // Esc belongs to local cancellation only when it actually canceled state.
                // Otherwise full-screen applications must receive its terminal encoding.
                if *key == TerminalKey::Escape
                    && (outcome.redraw || outcome.release_pointer.is_some())
                {
                    self.maybe_reset_blink(before, false);
                    return Ok(outcome);
                }
            }
            TerminalEvent::Focus(focus) => {
                let focused = *focus == TerminalFocusEvent::Gained;
                if !focused {
                    outcome = self.pointer.cancel();
                    outcome.redraw |= self.clear_preedit();
                    self.io.set_suppress_scroll_snap(false);
                }
                if self.focused != focused {
                    self.focused = focused;
                    self.blink.reset(Instant::now());
                    outcome.redraw = true;
                }
            }
            _ => {}
        }

        let wrote =
            self.ingest_screen(|io, screen, pointer| io.handle_event(screen, pointer, event))?;
        self.maybe_reset_blink(before, wrote);
        Ok(outcome)
    }

    /// Routes one pointer sample: VT reporting, local selection/scrollbar, or both.
    ///
    /// Queued output is parsed first so routing and coordinate units agree; local
    /// pointer intent then preserves a browsed viewport instead of snapping it.
    fn sync_scroll_snap_for_pointer(&mut self) {
        let local_pointer = self.pointer.has_viewport()
            && self.screen.input_modes().mouse_tracking == MouseTrackingMode::Disabled;
        if local_pointer {
            // Preserve the review position while applying local pointer intent; queued
            // output must not snap it before hit testing.
            self.io.set_suppress_scroll_snap(true);
        } else {
            self.sync_scroll_snap_after_pointer();
        }
    }

    fn sync_scroll_snap_after_pointer(&mut self) {
        if !self.pointer.has_active_pointer() && self.screen.view_offset() == 0 {
            self.io.set_suppress_scroll_snap(false);
        }
    }

    fn handle_pointer_sample(
        &mut self,
        pointer: TerminalPointerEvent,
        before: (usize, usize),
    ) -> anyhow::Result<TerminalEventOutcome> {
        self.sync_scroll_snap_for_pointer();
        self.ingest_screen(|io, screen, pointer| io.drain(screen, pointer));
        let modes = self.screen.input_modes();
        match self
            .pointer
            .route_sample(&mut self.screen, pointer, Instant::now())
        {
            pointer::PointerAction::ForwardMouse { outcome, reported } => {
                self.sync_scroll_snap_after_pointer();
                let wrote = if let Some(reported) = reported {
                    self.io.write_mouse_event(reported, modes)?
                } else {
                    false
                };
                self.maybe_reset_blink(before, wrote);
                Ok(outcome)
            }
            pointer::PointerAction::Local(outcome) => {
                self.sync_scroll_snap_after_pointer();
                self.maybe_reset_blink(before, false);
                Ok(outcome)
            }
        }
    }

    /// When true, `process_output` skips the scroll-to-bottom snap.
    pub fn set_suppress_scroll_snap(&mut self, suppress: bool) {
        self.io.set_suppress_scroll_snap(suppress);
    }

    // ── screen access ─────────────────────────────────────────────────

    /// Returns the renderable screen snapshot owned by this terminal.
    pub fn screen(&self) -> &Screen {
        &self.screen
    }

    /// Returns the current GPU-independent terminal state for the UI/update contract.
    pub fn snapshot(&self) -> TerminalSnapshot {
        self.screen.terminal_snapshot()
    }

    /// Returns the monotonic image inventory revision for this session.
    pub fn image_inventory_revision(&self) -> u64 {
        self.screen.image_inventory_revision()
    }

    /// Returns `(image_id, image_revision)` pairs currently retained in this session's store.
    pub fn image_revisions(&self) -> Vec<(u32, u64)> {
        self.screen.image_revisions()
    }

    /// Returns a shared decoded RGBA image by `image_id` if present in the session store.
    pub fn image_data(&self, image_id: u32) -> Option<Arc<graphics::DecodedImage>> {
        self.screen.image_data(image_id)
    }

    /// Reads a complete engine projection without consuming damage or pending redraw.
    /// The first projection and projections after `invalidate_update` require a full upload.
    /// Call `acknowledge_update` only once the renderer has prepared this exact state.
    pub fn read_update(&self, now: Instant) -> TerminalUpdate {
        let snapshot = self.presentation.project_snapshot(&self.screen);
        let full_upload = self.presentation.requires_full_update();
        let damage = if full_upload {
            UpdateDamage::FullUpload
        } else {
            UpdateDamage::Ranges(snapshot.dirty_ranges.clone())
        };
        let image_placements: Arc<[graphics::ImagePlacementDescriptor]> =
            self.screen.image_placement_descriptors().into();
        let image_inventory_revision = self.screen.image_inventory_revision();
        let scrollbar_marks: Arc<[snapshot::ScrollbarCommandMark]> =
            self.screen.scrollbar_marks().into();
        let sticky_prompt = self.screen.sticky_prompt_header().map(Arc::new);
        TerminalUpdate {
            acknowledgement: update::Acknowledgement {
                snapshot: snapshot.clone(),
                revisions: self.mutation_revisions(),
                session: self.read_session,
                presentation: self.presentation.presentation_revision(),
                full_upload,
            },
            projection: TerminalProjection {
                snapshot,
                damage,
                selection: self.pointer.bounds(),
                preedit: self.preedit.clone(),
                appearance: TerminalAppearance::from_palette(self.screen.active_palette()),
                backdrop_available: self.backdrop_available,
                frame_demand: self.current_frame_demand(now),
                image_placements,
                image_inventory_revision,
                scrollbar_marks,
                sticky_prompt,
            },
            projection_epoch: self.presentation.projection_epoch(),
        }
    }

    /// Acknowledge only an authentic update with current mutation/projection provenance.
    /// No grid-cell comparison is performed, including for A -> B -> A mutations.
    /// Returns false on intervening changes, so a later read can replay them.
    pub fn acknowledge_update(&mut self, update: &TerminalUpdate) -> bool {
        if self.presentation.projection_epoch() != update.projection_epoch {
            return false;
        }
        if update.acknowledgement.session != self.read_session
            || update.acknowledgement.revisions != self.mutation_revisions()
            || update.acknowledgement.presentation != self.presentation.presentation_revision()
            || !Arc::ptr_eq(&update.acknowledgement.snapshot, &update.snapshot)
            || !update.acknowledgement.matches_damage(&update.damage)
            || self.pointer.bounds() != update.selection
            || self.preedit != update.preedit
            || TerminalAppearance::from_palette(self.screen.active_palette()) != update.appearance
            || self.backdrop_available != update.backdrop_available
        {
            return false;
        }
        self.screen.clear_dirty();
        self.blink.take_pending_redraw();
        self.presentation.acknowledge_applied();
        true
    }

    fn mutation_revisions(&self) -> update::MutationRevisions {
        update::MutationRevisions {
            screen: self.screen.mutation_revisions(),
            graphics: self.screen.graphics_revisions(),
            command_tracker: self.screen.command_tracker_revision(),
            selection: self.pointer.mutation_revision(),
            blink: self.blink.stamp(),
        }
    }

    /// Request a full reconstruction when a renderer's retained projection is uncertain.
    pub fn invalidate_update(&mut self) {
        self.presentation.invalidate();
    }

    /// Clears transient IME composition without affecting terminal protocol state.
    pub fn clear_preedit(&mut self) -> bool {
        let cleared = self.preedit.take().is_some();
        if cleared {
            self.presentation.mark_preedit_redraw(true);
            self.blink.reset(Instant::now());
        }
        cleared
    }

    /// Returns the current transient IME composition, if one is active.
    pub fn preedit(&self) -> Option<&Preedit> {
        self.preedit.as_ref()
    }

    /// Computes the IME anchor using metrics owned by a separately hosted renderer.
    ///
    /// When no non-empty preedit is active, falls back to the live cursor cell so
    /// hosts can keep the platform IME candidate area synchronized before composition begins.
    pub fn ime_candidate_position_with_metrics(
        &self,
        target: RenderTarget,
        metrics: &TextMetrics,
    ) -> Option<(f32, f32)> {
        let viewport = RenderViewport::from_target(target, metrics);
        Some(crate::layout::ime_anchor_position(
            self.preedit.as_ref(),
            (self.screen.cursor_x(), self.screen.cursor_y()),
            self.screen.rows(),
            self.screen.cols(),
            &viewport,
        ))
    }

    /// Parses one bounded batch of PTY output before returning the current snapshot.
    pub fn drain_and_snapshot(&mut self) -> TerminalSnapshot {
        self.ingest_and_blink(|io, screen, pointer| io.drain(screen, pointer));
        self.snapshot()
    }

    /// Mutable screen access for tests.
    #[cfg(test)]
    pub fn screen_mut(&mut self) -> &mut Screen {
        &mut self.screen
    }

    pub fn row_text(&self, row: usize) -> String {
        self.screen.row_text(row)
    }

    fn clear_scroll_snap_on_release(&mut self, outcome: &TerminalEventOutcome) {
        if outcome.release_pointer.is_some() {
            self.io.set_suppress_scroll_snap(false);
        }
    }

    /// Returns whether copying the current selection would produce non-empty text.
    pub fn has_non_empty_selection(&self) -> bool {
        self.pointer.has_non_empty_selection()
    }

    /// Returns selected text, or an empty string when no non-empty selection exists.
    pub fn selection_text(&self) -> String {
        self.pointer
            .bounds()
            .map(|bounds| self.screen.selected_text(bounds))
            .unwrap_or_default()
    }

    /// Copies the current selection and clears all terminal-owned selection state.
    ///
    /// The host remains responsible for applying the returned clipboard and pointer effects.
    pub fn command_copy_selection(&mut self) -> TerminalEventOutcome {
        let text = self.selection_text();
        let mut outcome = self.pointer.clear_selection_outcome();
        self.clear_scroll_snap_on_release(&outcome);
        outcome.clipboard_text = Some(text);
        outcome
    }

    // ── shell integration workflows ───────────────────────────────────

    /// Returns the latest primary-buffer command execution/exit status observed via OSC 133.
    pub fn latest_command_status(&self) -> Option<CommandStatus> {
        self.screen.latest_command_status()
    }

    /// Returns the current `OSC 9;4` progress state.
    pub fn progress_state(&self) -> ProgressState {
        self.screen.progress_state()
    }

    /// Returns the current `OSC 7501` program status.
    pub fn program_status(&self) -> Option<&ProgramStatus> {
        self.screen.program_status()
    }

    fn navigate_command(&mut self, nav: impl FnOnce(&mut Screen) -> bool) -> bool {
        let changed = nav(&mut self.screen);
        if changed {
            self.io
                .set_suppress_scroll_snap(self.screen.view_offset() > 0);
        }
        changed
    }

    fn resolve_command_output_text(
        &self,
    ) -> Option<(selection_model::GenPos, selection_model::GenPos, String)> {
        let user_selection = (!self.pointer.is_command_output_selection())
            .then(|| self.pointer.bounds())
            .flatten();
        let (start, end) = self.screen.resolve_command_output_range(user_selection)?;
        let (start_pos, end_pos) = if start <= end {
            (start, end)
        } else {
            (end, start)
        };
        let text = self.screen.selected_text(SelectionBounds {
            start_row: start_pos.generation,
            start_col: start_pos.col,
            end_row: end_pos.generation,
            end_col: end_pos.col,
        });
        (!text.is_empty()).then_some((start_pos, end_pos, text))
    }

    /// Navigates focus to the previous retained primary-buffer prompt and scrolls to reveal it.
    pub fn previous_prompt(&mut self) -> bool {
        self.navigate_command(Screen::previous_prompt)
    }

    /// Navigates focus to the next retained primary-buffer prompt and scrolls to reveal it.
    pub fn next_prompt(&mut self) -> bool {
        self.navigate_command(Screen::next_prompt)
    }

    /// Navigates focus to the previous failed primary-buffer command and scrolls to reveal it.
    pub fn previous_failed_command(&mut self) -> bool {
        self.navigate_command(Screen::previous_failed_command)
    }

    /// Navigates focus to the next failed primary-buffer command and scrolls to reveal it.
    pub fn next_failed_command(&mut self) -> bool {
        self.navigate_command(Screen::next_failed_command)
    }

    /// Resolves the target command's output (navigated/selected first, else latest),
    /// selects/highlights it in the viewport, and returns its reflow-normalized text.
    pub fn select_and_extract_command_output(&mut self) -> Option<String> {
        let (start_pos, end_pos, text) = self.resolve_command_output_text()?;
        if !self.pointer.select_range(&self.screen, start_pos, end_pos) {
            return None;
        }
        Some(text)
    }

    /// Captures plain UTF-8 text from the visible viewport without mutating selection or `view_offset`.
    pub fn capture_visible_text(&self) -> String {
        self.screen.capture_visible_text()
    }

    /// Captures the last `lines` physical rows (including retained primary scrollback)
    /// without mutating selection or `view_offset`.
    pub fn capture_tail_lines(&self, lines: usize) -> String {
        self.screen.capture_tail_lines(lines)
    }

    /// Captures the latest retained `OSC 133` command output without mutating selection,
    /// prompt navigation focus, or `view_offset`.
    pub fn capture_latest_command_output(&self) -> Option<String> {
        self.screen.capture_latest_command_output()
    }

    /// Reads the target `OSC 133` command output (navigated/selected first, else latest)
    /// without mutating selection, prompt navigation focus, or `view_offset`. Falls back
    /// to the current visible viewport when no tracked command output is available, output
    /// is empty/evicted, or the alternate screen is active. Returns `None` when empty.
    pub fn capture_command_output_or_screen(&self) -> Option<String> {
        if !self.screen.is_alt()
            && let Some((_, _, text)) = self.resolve_command_output_text()
        {
            return Some(text);
        }
        let visible = self.screen.capture_visible_text();
        let trimmed = trim_trailing_blank_lines(&visible);
        (!trimmed.is_empty()).then(|| trimmed.to_owned())
    }

    // ── viewport scroll ───────────────────────────────────────────────

    #[cfg(test)]
    pub(crate) fn scroll_viewport_up(&mut self, n: usize) {
        self.screen.scroll_up(n);
    }

    #[cfg(all(test, feature = "render-pipeline"))]
    pub(crate) fn scroll_viewport_down(&mut self, n: usize) {
        self.screen.scroll_down(n);
    }

    #[cfg(test)]
    pub(crate) fn scroll_viewport_to_top(&mut self) {
        let scroll_count = self.screen.scroll_count();
        self.screen.scroll_up(scroll_count);
    }

    #[cfg(test)]
    pub(crate) fn scroll_viewport_to_bottom(&mut self) {
        self.screen.scroll_to_bottom();
    }

    pub fn is_alt_screen(&self) -> bool {
        self.screen.is_alt()
    }

    /// Scrolls up by `lines` rows in primary-screen history.
    pub fn command_scroll_up(&mut self, lines: usize) -> TerminalEventOutcome {
        self.command_scroll(|screen| screen.scroll_up(lines))
    }

    /// Scrolls down by `lines` rows toward live primary-screen content.
    pub fn command_scroll_down(&mut self, lines: usize) -> TerminalEventOutcome {
        self.command_scroll(|screen| screen.scroll_down(lines))
    }

    /// Scrolls one primary-screen page toward older history.
    pub fn command_page_up(&mut self) -> TerminalEventOutcome {
        self.command_scroll(|screen| screen.scroll_up(screen.rows()))
    }

    /// Scrolls one primary-screen page toward live content.
    pub fn command_page_down(&mut self) -> TerminalEventOutcome {
        self.command_scroll(|screen| screen.scroll_down(screen.rows()))
    }

    /// Scrolls to the oldest retained primary-screen history.
    pub fn command_scroll_to_top(&mut self) -> TerminalEventOutcome {
        self.command_scroll(|screen| screen.scroll_up(screen.scroll_count()))
    }

    /// Returns the primary-screen viewport to live content.
    pub fn command_scroll_to_bottom(&mut self) -> TerminalEventOutcome {
        self.command_scroll(Screen::scroll_to_bottom)
    }

    /// Clears primary scrollback history while keeping the live screen and cursor intact.
    /// Returns `false` when the alternate screen is active or scrollback is already empty.
    pub fn clear_scrollback(&mut self) -> bool {
        if self.screen.is_alt() || self.screen.scroll_count() == 0 {
            return false;
        }
        with_anchor_reconciliation(
            &mut self.screen,
            &mut self.pointer,
            "clear_scrollback",
            |screen| screen.erase_display(3),
        );
        self.io.set_suppress_scroll_snap(false);
        true
    }

    /// Performs a safe hard reset (`RIS` + parser/selection/preedit/dynamic-color reset)
    /// while keeping the PTY child process and `launch_provenance` intact.
    pub fn hard_reset(&mut self) {
        self.screen.reset_display();
        self.screen.reset_all_dynamic_colors();
        self.io.reset_parser();
        self.io.set_suppress_scroll_snap(false);
        self.pointer.clear();
        let _ = self.clear_preedit();
        self.presentation.invalidate();
    }

    fn command_scroll(&mut self, operation: impl FnOnce(&mut Screen)) -> TerminalEventOutcome {
        self.drain_pty();
        if self.screen.is_alt() {
            return TerminalEventOutcome::default();
        }
        let mut outcome = self.pointer.on_key_press_outcome();
        self.clear_scroll_snap_on_release(&outcome);
        let before = self.screen.view_offset();
        operation(&mut self.screen);
        outcome.redraw |= before != self.screen.view_offset();
        outcome
    }
}

fn retain_geometry_changed(
    current_viewport: RenderViewport,
    current_grid: TerminalSize,
    target: RenderTarget,
    metrics: &TextMetrics,
) -> bool {
    let viewport = RenderViewport::from_target(target, metrics);
    let grid = viewport.compute_grid_size();
    viewport != current_viewport || grid != current_grid
}
#[inline]
pub(crate) fn with_anchor_reconciliation<R>(
    screen: &mut Screen,
    pointer: &mut pointer::PointerInteraction,
    context: &'static str,
    f: impl FnOnce(&mut Screen) -> R,
) -> R {
    screen.set_external_anchor_interest(pointer.has_selection_state());
    let before_projection = screen
        .tracks_content_anchors()
        .then(|| screen.content_projection().ok())
        .flatten();
    let result = f(screen);
    if screen.tracks_content_anchors() {
        match screen.finish_anchor_mutations(before_projection.as_ref()) {
            Ok((mutations, projection)) => {
                pointer.reconcile_selection(&mutations, &projection);
            }
            Err(error) => {
                tracing::error!(
                    generation = error.generation,
                    column = error.column,
                    kind = ?error.kind,
                    context,
                    "content anchor reconciliation failed"
                );
                pointer.clear();
            }
        }
    } else {
        screen.discard_anchor_mutations();
    }
    result
}

fn trim_trailing_blank_lines(text: &str) -> &str {
    let mut end = text.len();
    while end > 0 {
        let line_start = text[..end].rfind('\n').map_or(0, |idx| idx + 1);
        if text[line_start..end].trim().is_empty() {
            end = if line_start == 0 { 0 } else { line_start - 1 };
        } else {
            break;
        }
    }
    &text[..end]
}

#[cfg(test)]
mod retain_geometry_tests {
    use super::*;
    use harbor_text::TextMetrics;

    fn sample_metrics() -> TextMetrics {
        TextMetrics {
            cell_width: 10.0,
            line_height: 20.0,
            ascent: 16.0,
            underline_position: 16.0,
            underline_thickness: 2.0,
            strikethrough_position: 10.0,
            strikethrough_thickness: 2.0,
        }
    }

    #[test]
    fn should_keep_retain_valid_when_viewport_and_grid_match() {
        let metrics = sample_metrics();
        let target = RenderTarget::new((0.0, 0.0), (800, 600), (800, 600));
        let viewport = RenderViewport::from_target(target, &metrics);
        let grid = viewport.compute_grid_size();

        assert!(!retain_geometry_changed(viewport, grid, target, &metrics));
    }

    #[test]
    fn should_invalidate_retain_when_allocation_changes() {
        let metrics = sample_metrics();
        let committed = RenderTarget::new((0.0, 0.0), (800, 600), (800, 600));
        let resized = RenderTarget::new((0.0, 0.0), (400, 300), (400, 300));
        let viewport = RenderViewport::from_target(committed, &metrics);
        let grid = viewport.compute_grid_size();

        assert!(retain_geometry_changed(viewport, grid, resized, &metrics));
    }

    #[test]
    fn should_invalidate_retain_when_grid_mismatches_viewport() {
        let metrics = sample_metrics();
        let target = RenderTarget::new((0.0, 0.0), (800, 600), (800, 600));
        let viewport = RenderViewport::from_target(target, &metrics);
        let grid = viewport.compute_grid_size();
        let stale_grid = TerminalSize {
            rows: grid.rows + 1,
            cols: grid.cols,
        };

        assert!(retain_geometry_changed(
            viewport, stale_grid, target, &metrics
        ));
    }

    #[test]
    fn terminal_options_applies_all_startup_policies() {
        let appearance = TerminalAppearance::new([0.1, 0.2, 0.3, 0.4]);
        let history = harbor_config::HistoryLimits {
            max_rows: 16,
            max_bytes: 512,
        };
        let options = TerminalOptions::new()
            .appearance(appearance)
            .history(history)
            .clipboard_delivery(events::ClipboardDelivery::Discard)
            .backdrop_available(true)
            .host_driven_resize(true);
        let terminal = Terminal::with_options(4, 12, options);

        assert_eq!(terminal.clear_rgba(true), appearance.clear_rgba(true));
        assert_eq!(terminal.screen().history_limits(), history);
        assert_eq!(
            terminal.io.clipboard_delivery(),
            events::ClipboardDelivery::Discard
        );
        assert!(terminal.backdrop_available);
        assert!(terminal.host_driven_resize);
    }

    #[test]
    fn terminal_builder_applies_all_startup_policies() {
        let appearance = TerminalAppearance::new([0.2, 0.3, 0.4, 0.5]);
        let history = harbor_config::HistoryLimits {
            max_rows: 32,
            max_bytes: 1024,
        };
        let terminal = Terminal::builder(TerminalSize { rows: 6, cols: 14 })
            .appearance(appearance)
            .history(history)
            .clipboard_delivery(events::ClipboardDelivery::Discard)
            .backdrop_available(true)
            .host_driven_resize(true)
            .build();

        assert_eq!(terminal.screen().rows(), 6);
        assert_eq!(terminal.screen().cols(), 14);
        assert_eq!(terminal.clear_rgba(true), appearance.clear_rgba(true));
        assert_eq!(terminal.screen().history_limits(), history);
        assert_eq!(
            terminal.io.clipboard_delivery(),
            events::ClipboardDelivery::Discard
        );
        assert!(terminal.backdrop_available);
        assert!(terminal.host_driven_resize);
    }

    #[test]
    fn command_scroll_up_and_down_track_redraw_and_guard_alt_screen() {
        let mut terminal = Terminal::new_headless(2, 8);
        terminal.put_bytes(b"l0\r\nl1\r\nl2\r\nl3\r\nl4");
        terminal.io.set_suppress_scroll_snap(true);

        let up = terminal.command_scroll_up(2);
        assert!(up.redraw);
        assert_eq!(terminal.screen().view_offset(), 2);

        let down = terminal.command_scroll_down(1);
        assert!(down.redraw);
        assert_eq!(terminal.screen().view_offset(), 1);

        let down_rest = terminal.command_scroll_down(5);
        assert!(down_rest.redraw);
        assert_eq!(terminal.screen().view_offset(), 0);

        let noop = terminal.command_scroll_down(1);
        assert!(!noop.redraw);

        // Alternate screen ignores viewport scrolling commands safely.
        terminal.put_bytes(b"\x1b[?1049h");
        assert!(terminal.is_alt_screen());
        assert_eq!(
            terminal.command_scroll_up(2),
            TerminalEventOutcome::default()
        );
        assert_eq!(
            terminal.command_scroll_down(2),
            TerminalEventOutcome::default()
        );
    }

    #[test]
    fn scrollbar_mark_click_jumps_focuses_and_suppresses_scroll_snap() {
        let mut terminal = Terminal::new_headless(4, 20);
        for i in 0..30 {
            let code = if i == 4 { 1 } else { 0 };
            terminal.put_str(&format!(
                "\x1b]133;A\x07$ \x1b]133;B\x07c{i}\x1b]133;C\x07\r\nout-{i}\r\n\x1b]133;D;{code}\x07"
            ));
        }
        let viewport = RenderViewport::with_surface(10.0, 20.0, (400, 600), (400, 600));
        terminal.pointer.set_viewport(viewport);

        let snap = terminal.snapshot();
        let marks = terminal.screen.scrollbar_mark_targets();
        let (_, fail_mark) = marks
            .iter()
            .copied()
            .find(|(_, m)| m.kind == snapshot::CommandMarkKind::Fail)
            .expect("fail mark must exist");
        let rect = scrollbar_geometry::compute_mark_rect_metrics(
            scrollbar_geometry::ScrollbarMetrics::from_snapshot(&snap),
            &viewport,
            fail_mark.generation,
        )
        .expect("fail mark rect must exist");
        let click_pos = ((rect[0] + rect[2]) * 0.5, (rect[1] + rect[3]) * 0.5);

        terminal
            .handle_event(TerminalEvent::Pointer(TerminalPointerEvent::new(
                click_pos,
                input::TerminalPointerPhase::Down,
                input::TerminalPointerButton::Left,
                42,
            )))
            .unwrap();
        assert!(terminal.screen().view_offset() > 0);
        assert_eq!(
            terminal.select_and_extract_command_output().as_deref(),
            Some("out-4")
        );

        // OSC 133;D arriving with no visible cell change still marks ordinary_present.
        let now = Instant::now();
        let first = terminal.read_update(now);
        assert!(terminal.acknowledge_update(&first));
        terminal.put_bytes(b"\x1b]133;D;0\x07");
        let after = terminal.read_update(now);
        assert!(after.frame_demand.redraw_now);
    }

    #[test]
    fn scrollbar_marks_respect_alt_screen_reflow_clear_ris_and_vt_mouse() {
        let mut terminal = Terminal::new_headless(4, 20);
        for i in 0..20 {
            let code = if i == 3 { 2 } else { 0 };
            terminal.put_str(&format!(
                "\x1b]133;A\x07$ \x1b]133;B\x07cmd-{i}\x1b]133;C\x07\r\nout-{i}\r\n\x1b]133;D;{code}\x07"
            ));
        }
        let initial_marks = terminal.screen.scrollbar_marks();
        assert!(!initial_marks.is_empty());
        assert!(
            initial_marks
                .iter()
                .any(|m| m.kind == snapshot::CommandMarkKind::Fail)
        );

        // Alternate screen hides marks and blocks failed navigation; exiting restores them.
        terminal.put_bytes(b"\x1b[?1049h");
        assert!(terminal.is_alt_screen());
        assert!(terminal.screen.scrollbar_marks().is_empty());
        assert!(!terminal.previous_failed_command());
        assert!(!terminal.next_failed_command());
        terminal.put_bytes(b"\x1b[?1049l");
        assert!(!terminal.is_alt_screen());
        assert_eq!(terminal.screen.scrollbar_marks(), initial_marks);

        // Resize / reflow keeps valid projected marks.
        terminal.resize_if_changed(TerminalSize { rows: 6, cols: 12 });
        let reflowed_marks = terminal.screen.scrollbar_marks();
        assert!(!reflowed_marks.is_empty());
        assert!(
            reflowed_marks
                .iter()
                .any(|m| m.kind == snapshot::CommandMarkKind::Fail)
        );

        // VT mouse tracking forwards pointer events rather than jumping on mark clicks.
        let viewport = RenderViewport::with_surface(10.0, 20.0, (400, 600), (400, 600));
        terminal.pointer.set_viewport(viewport);
        terminal.put_bytes(b"\x1b[?1000h");
        let snap = terminal.snapshot();
        let fail_mark = reflowed_marks
            .iter()
            .find(|m| m.kind == snapshot::CommandMarkKind::Fail)
            .copied()
            .unwrap();
        let rect = scrollbar_geometry::compute_mark_rect_metrics(
            scrollbar_geometry::ScrollbarMetrics::from_snapshot(&snap),
            &viewport,
            fail_mark.generation,
        )
        .unwrap();
        let click_pos = ((rect[0] + rect[2]) * 0.5, (rect[1] + rect[3]) * 0.5);
        let mouse_res = terminal.handle_event(TerminalEvent::Pointer(TerminalPointerEvent::new(
            click_pos,
            input::TerminalPointerPhase::Down,
            input::TerminalPointerButton::Left,
            99,
        )));
        // Headless terminal has no PTY: returning Err proves the click was forwarded to VT mouse reporting.
        assert!(mouse_res.is_err());
        assert_eq!(terminal.screen().view_offset(), 0);
        terminal.put_bytes(b"\x1b[?1000l");

        // ClearScrollback clears stale marks cleanly.
        assert!(terminal.clear_scrollback());
        assert!(terminal.screen.scrollbar_marks().is_empty());

        // Rebuild marks, then verify hard_reset (RIS) clears them.
        for i in 0..12 {
            terminal.put_str(&format!(
                "\x1b]133;A\x07$ \x1b]133;B\x07r{i}\x1b]133;C\x07\r\no{i}\r\n\x1b]133;D;1\x07"
            ));
        }
        assert!(!terminal.screen.scrollbar_marks().is_empty());
        terminal.hard_reset();
        assert!(terminal.screen.scrollbar_marks().is_empty());
        assert!(!terminal.previous_failed_command());
    }

    #[test]
    fn sticky_prompt_click_jumps_focuses_respects_scrollbar_vt_mouse_and_lifecycle() {
        let mut terminal = Terminal::new_headless(6, 30);
        terminal.put_str("\x1b]133;A\x07\x1b[32m$ \x1b[0m\x1b]133;B\x07long-cmd\r\n\x1b]133;C\x07");
        for i in 0..12 {
            terminal.put_str(&format!(
                "\x1b]8;;https://example.com/{i}\x07out-{i}\x1b]8;;\x07\r\n"
            ));
        }
        terminal.put_str("\x1b]133;D;0\x07");
        assert!(terminal.read_update(Instant::now()).sticky_prompt.is_none());

        let viewport = RenderViewport::with_surface(10.0, 20.0, (400, 140), (400, 140));
        terminal.pointer.set_viewport(viewport);
        terminal.command_scroll_up(6);
        let scrolled_offset = terminal.screen().view_offset();
        assert!(scrolled_offset > 0);
        let update = terminal.read_update(Instant::now());
        let header = update.sticky_prompt.as_ref().expect("active sticky header");
        assert_eq!(header.row_count(), 1);

        // Scrollbar hit takes precedence over sticky header at the right edge.
        let sb_thumb = scrollbar_geometry::compute_thumb_rect(&update.snapshot, &viewport).unwrap();
        let right_click = ((sb_thumb[0] + sb_thumb[2]) * 0.5, viewport.padding + 2.0);
        let sb_outcome = terminal
            .handle_event_with_outcome(TerminalEvent::Pointer(TerminalPointerEvent::new(
                right_click,
                input::TerminalPointerPhase::Down,
                input::TerminalPointerButton::Left,
                1,
            )))
            .unwrap();
        assert!(sb_outcome.capture_pointer.is_some() || terminal.screen().view_offset() != 0);
        let _ = terminal.handle_event(TerminalEvent::Pointer(TerminalPointerEvent::new(
            right_click,
            input::TerminalPointerPhase::Up,
            input::TerminalPointerButton::Left,
            1,
        )));

        // Re-position into output and wheel over header scrolls normally.
        terminal.screen.scroll_to_bottom();
        terminal.command_scroll_up(6);
        let before_wheel = terminal.screen().view_offset();
        let _ = terminal
            .handle_event(TerminalEvent::Pointer(TerminalPointerEvent::new(
                (20.0, viewport.padding + 4.0),
                input::TerminalPointerPhase::WheelLine { dx: 0.0, dy: 1.0 },
                input::TerminalPointerButton::None,
                2,
            )))
            .unwrap();
        assert!(terminal.screen().view_offset() >= before_wheel);

        // Re-enter output and verify left-click on sticky header jumps, focuses, suppresses selection/link.
        terminal.screen.scroll_to_bottom();
        terminal.command_scroll_up(6);
        let down = terminal
            .handle_event_with_outcome(TerminalEvent::Pointer(TerminalPointerEvent::new(
                (30.0, viewport.padding + 5.0),
                input::TerminalPointerPhase::Down,
                input::TerminalPointerButton::Left,
                3,
            )))
            .unwrap();
        assert!(down.redraw);
        assert!(down.capture_pointer.is_none());
        assert!(down.hyperlink_activation.is_none());
        assert!(terminal.pointer.bounds().is_none());
        assert!(terminal.screen().view_offset() > 0);
        // Shared focused_command_id targets this command for output extraction.
        assert!(terminal.screen.resolve_command_output_range(None).is_some());

        // Alternate screen hides sticky header; exiting restores it.
        terminal.command_scroll_up(6);
        terminal.put_bytes(b"\x1b[?1049h");
        assert!(terminal.read_update(Instant::now()).sticky_prompt.is_none());
        terminal.put_bytes(b"\x1b[?1049l");

        // VT mouse tracking takes precedence over sticky header click.
        terminal.command_scroll_up(6);
        terminal.put_bytes(b"\x1b[?1000h");
        let vt_res = terminal.handle_event(TerminalEvent::Pointer(TerminalPointerEvent::new(
            (30.0, viewport.padding + 5.0),
            input::TerminalPointerPhase::Down,
            input::TerminalPointerButton::Left,
            4,
        )));
        assert!(vt_res.is_err());
        terminal.put_bytes(b"\x1b[?1000l");

        // ClearScrollback & hard_reset clear sticky header.
        assert!(terminal.clear_scrollback());
        assert!(terminal.read_update(Instant::now()).sticky_prompt.is_none());
        terminal.put_str("\x1b]133;A\x07$ \x1b]133;B\x07cmd2\r\n\x1b]133;C\x07");
        for i in 0..12 {
            terminal.put_str(&format!("line-{i}\r\n"));
        }
        terminal.put_str("\x1b]133;D;0\x07");
        terminal.command_scroll_up(6);
        assert!(terminal.read_update(Instant::now()).sticky_prompt.is_some());
        terminal.hard_reset();
        assert!(terminal.read_update(Instant::now()).sticky_prompt.is_none());
    }
}
