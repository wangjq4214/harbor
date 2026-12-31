use std::io::{Read, Write};
use std::time::Instant;

use harbor_pty::PtyEndpoints;
use harbor_text::TextMetrics;

use crate::events::ClipboardDelivery;
use crate::host::ConfigurationBarrier;
use crate::io::TerminalIo;
use crate::layout::RenderViewport;
use crate::model::TerminalSize;
use crate::pointer::PointerInteraction;
use crate::read_model;
use crate::render::CursorBlinkState;
use crate::screen::Screen;
use crate::types::TerminalOutputEvent;
use crate::update;

use super::{Terminal, TerminalBuilder, TerminalOptions};

impl Terminal {
    /// Release process/reader ownership once without requiring UI clones to drop.
    /// Unlike unmount/hide this is irreversible; content identity is not recycled.
    pub fn retire_session(&mut self) {
        self.cancel_resize();
        self.clear_preedit();
        self.copy_mode.exit();
        self.io.retire_session(&mut self.screen);
        self.screen.reset_agent_status();
        self.screen.clear_graphics();
    }

    pub fn launch_provenance(&self) -> Option<&harbor_pty::LaunchProvenance> {
        self.launch_provenance.as_ref()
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

    pub(crate) fn attach_io(mut self, mut io: TerminalIo) -> Self {
        // Host policy may be configured on the headless engine before session creation.
        // Carry it over before the newly queued PTY bytes are ever parsed.
        io.set_clipboard_delivery(self.io.clipboard_delivery());
        self.io = io;
        self.blink = CursorBlinkState::new(Instant::now()).into();
        self
    }

    /// Calculates the grid dimensions used by a rendered terminal at an explicit surface size.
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
            copy_mode: crate::copy_mode::CopyModeState::default(),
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

    pub(super) fn ingest_screen<R>(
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
        if self.screen.is_alt() && self.copy_mode.exit() {
            self.presentation.mark_ordinary_present();
        }
        result
    }

    /// Ingests PTY/parser work and resets blink when the cursor moved.
    pub(crate) fn ingest_and_blink<R>(
        &mut self,
        ingest: impl FnOnce(&mut TerminalIo, &mut Screen, &mut PointerInteraction) -> R,
    ) -> R {
        let before = self.cursor_pos();
        let result = self.ingest_screen(ingest);
        self.maybe_reset_blink(before, false);
        result
    }

    pub(super) fn cursor_pos(&self) -> (usize, usize) {
        (self.screen.cursor_x(), self.screen.cursor_y())
    }

    pub(super) fn maybe_reset_blink(&mut self, before: (usize, usize), input_wrote: bool) {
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

    /// Feeds UTF-8 text through the parser using a deterministic monotonic timestamp for OSC 133 timing.
    pub fn put_str_at(&mut self, text: &str, now: Instant) {
        self.put_bytes_at(text.as_bytes(), now);
    }

    /// Feeds raw PTY bytes through the parser using a deterministic monotonic timestamp for OSC 133 timing.
    pub fn put_bytes_at(&mut self, bytes: &[u8], now: Instant) {
        let prev = self.screen.command_timestamp_override.replace(now);
        self.put_bytes(bytes);
        self.screen.command_timestamp_override = prev;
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
}
