use crate::model::TerminalSnapshot;
use harbor_config::Rgba;
use harbor_text::TextMetrics;

use std::sync::Arc;

use super::gpu::{self, ColoredVertex, TerminalGpuAccess};
use crate::render::RenderViewport;
use crate::snapshot::CursorShape;

// ── Cursor ──────────────────────────────────────────────────────

/// Snapshot of cursor state used to detect position/width/shape changes.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct LastCursorState {
    x: usize,
    y: usize,
    width_cells: u8,
    shape: CursorShape,
}

/// Resolves the rendered `(start_col, width_cells)` for the cursor quad.
fn cursor_cell_span(snap: &TerminalSnapshot, shape: CursorShape) -> (usize, u8) {
    if matches!(shape, CursorShape::Bar) || snap.cursor_y >= snap.rows || snap.cursor_x >= snap.cols
    {
        return (snap.cursor_x, 1);
    }

    let cell_at = |col: usize| {
        snap.cursor_y
            .checked_mul(snap.cols)?
            .checked_add(col)
            .and_then(|idx| snap.cells.get(idx))
    };

    let Some(cell) = cell_at(snap.cursor_x) else {
        return (snap.cursor_x, 1);
    };

    if cell.wide_continuation {
        if snap.cursor_x > 0
            && cell_at(snap.cursor_x - 1).is_some_and(|lead| lead.grid_width() >= 2)
        {
            let start_col = snap.cursor_x - 1;
            let span = 2usize.min(snap.cols - start_col) as u8;
            (start_col, span)
        } else {
            (snap.cursor_x, 1)
        }
    } else if cell.grid_width() >= 2 {
        let span = 2usize.min(snap.cols - snap.cursor_x) as u8;
        (snap.cursor_x, span)
    } else {
        (snap.cursor_x, 1)
    }
}

fn should_render_cursor(
    snap: &TerminalSnapshot,
    blink_visible: bool,
    preedit_active: bool,
    focused: bool,
) -> bool {
    focused && !preedit_active && snap.cursor_visible && (!snap.cursor_blink || blink_visible)
}

/// Concrete GPU cursor projection; blink timing belongs to the engine.
pub struct Cursor {
    /// wgpu render pipeline for the solid-color cursor quad.
    pipeline: Arc<wgpu::RenderPipeline>,
    /// Pre-allocated 6-vertex quad buffer (rewritten when cursor position or
    /// visibility changes).
    vertex_buffer: wgpu::Buffer,
    /// A cached visible, in-bounds quad; None means there is nothing to draw.
    /// Invalidation leaves the previous quad drawable until the next prepare.
    last_cursor: Option<LastCursorState>,
    color: Rgba,
    /// Set true when window size, metrics, or color change.
    dirty: bool,
}

impl Cursor {
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn new(gpu: TerminalGpuAccess<'_>, _metrics: TextMetrics, color: Rgba) -> Self {
        let pipeline = Arc::new(gpu::create_colored_quad_pipeline(
            gpu.device(),
            gpu.format(),
            "cursor pipeline",
        ));
        Self::new_with_pipeline(gpu, pipeline, color)
    }

    pub(super) fn new_with_pipeline(
        gpu: TerminalGpuAccess<'_>,
        pipeline: Arc<wgpu::RenderPipeline>,
        color: Rgba,
    ) -> Self {
        let vertex_buffer =
            gpu::create_colored_vertex_buffer(gpu.device(), &[ColoredVertex::default(); 6]);
        Self {
            pipeline,
            vertex_buffer,
            last_cursor: None,
            color,
            dirty: true,
        }
    }

    pub(crate) fn set_color(&mut self, color: Rgba) {
        self.color = color;
        self.dirty = true;
    }

    pub fn commit_frame(&mut self) {
        self.dirty = false;
    }

    pub fn prepare(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: Option<&TerminalSnapshot>,
        viewport: &RenderViewport,
        preedit_active: bool,
        blink_visible: bool,
    ) {
        self.prepare_with_focus(gpu, snap, viewport, preedit_active, blink_visible, true);
    }

    pub fn prepare_with_focus(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: Option<&TerminalSnapshot>,
        viewport: &RenderViewport,
        preedit_active: bool,
        blink_visible: bool,
        focused: bool,
    ) {
        let Some(snap) = snap else {
            self.last_cursor = None;
            return;
        };

        let visible = should_render_cursor(snap, blink_visible, preedit_active, focused);
        let (render_col, width_cells) = cursor_cell_span(snap, snap.cursor_shape);
        let state = LastCursorState {
            x: render_col,
            y: snap.cursor_y,
            width_cells,
            shape: snap.cursor_shape,
        };

        // Keep the original cache check ahead of the bounds/viewport checks:
        // those inputs only take effect after invalidation or a state change.
        if !self.dirty && visible && self.last_cursor == Some(state) {
            return;
        }

        if visible && snap.cursor_x < snap.cols && snap.cursor_y < snap.rows {
            let (surf_w, surf_h) = viewport.surface_dimensions();
            let (cell_x, cell_y) = viewport.cell_pos(state.y, state.x);
            let cursor_width = viewport.cell_width * f32::from(state.width_cells);

            let (left, top, right, bottom) = match state.shape {
                CursorShape::Block => (
                    cell_x,
                    cell_y,
                    cell_x + cursor_width,
                    cell_y + viewport.line_height,
                ),
                CursorShape::Underline => {
                    let thickness = (viewport.line_height * 0.1).max(2.0);
                    (
                        cell_x,
                        cell_y + viewport.line_height - thickness,
                        cell_x + cursor_width,
                        cell_y + viewport.line_height,
                    )
                }
                CursorShape::Bar => {
                    let thickness = (viewport.cell_width * 0.15).max(2.0);
                    (
                        cell_x,
                        cell_y,
                        cell_x + thickness,
                        cell_y + viewport.line_height,
                    )
                }
            };

            let vertices = ColoredVertex::from_pixel_rect(
                left,
                top,
                right,
                bottom,
                self.color.components(),
                surf_w,
                surf_h,
            );
            gpu.write_buffer(&self.vertex_buffer, 0, bytemuck::cast_slice(&vertices));
            self.last_cursor = Some(state);
        } else {
            self.last_cursor = None;
        }
        self.commit_frame();
    }

    /// Sets the pipeline and issues the draw call if a quad is cached.
    pub fn draw(&self, pass: &mut wgpu::RenderPass) {
        if self.last_cursor.is_none() {
            return;
        }

        pass.set_pipeline(&self.pipeline);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.draw(0..6, 0..1);
    }

    pub fn invalidate_projection(&mut self) {
        self.dirty = true;
    }
}

#[cfg(test)]
#[path = "cursor_tests/gpu.rs"]
mod cursor_gpu_tests;

#[cfg(test)]
mod tests {
    use super::{CursorShape, cursor_cell_span, should_render_cursor};
    use crate::render::CursorBlinkState;
    use crate::{FrameDemand, Terminal};
    use harbor_config::BLINK_INTERVAL_MS;
    use std::time::{Duration, Instant};

    fn demand_from_blink(
        mut terminal: Terminal,
        blink: &CursorBlinkState,
        now: Instant,
    ) -> FrameDemand {
        terminal
            .handle_event(crate::input::TerminalEvent::Focus(
                crate::input::TerminalFocusEvent::Gained,
            ))
            .unwrap();
        // Acknowledge setup output, then install a controlled blink clock.
        // Exercise the engine's real scheduling policy, not a test-side formula.
        let update = terminal.read_update(now);
        assert!(terminal.acknowledge_update(&update));
        terminal.blink = blink.clone().into();
        terminal.frame_demand(now)
    }

    #[test]
    fn preedit_and_dectcem_control_rendered_cursor_visibility() {
        let mut terminal = Terminal::new_headless(3, 3);
        assert!(should_render_cursor(
            &terminal.snapshot(),
            true,
            false,
            true
        ));
        assert!(!should_render_cursor(
            &terminal.snapshot(),
            false,
            false,
            true
        ));
        assert!(!should_render_cursor(
            &terminal.snapshot(),
            true,
            true,
            true
        ));
        assert!(!should_render_cursor(
            &terminal.snapshot(),
            false,
            true,
            true
        ));
        assert!(!should_render_cursor(
            &terminal.snapshot(),
            true,
            false,
            false
        ));

        terminal.put_bytes(b"\x1b[2 q");
        assert!(should_render_cursor(
            &terminal.snapshot(),
            false,
            false,
            true
        ));
        assert!(!should_render_cursor(
            &terminal.snapshot(),
            false,
            true,
            true
        ));
        assert!(!should_render_cursor(
            &terminal.snapshot(),
            true,
            false,
            false
        ));
        assert!(!should_render_cursor(
            &terminal.snapshot(),
            false,
            false,
            false
        ));

        terminal.put_bytes(b"\x1b[?25l");
        assert!(!should_render_cursor(
            &terminal.snapshot(),
            true,
            false,
            true
        ));
        assert!(!should_render_cursor(
            &terminal.snapshot(),
            true,
            true,
            true
        ));

        terminal.put_bytes(b"\x1b[?25h");
        assert!(should_render_cursor(
            &terminal.snapshot(),
            true,
            false,
            true
        ));
    }

    #[test]
    fn should_include_deadline_when_cursor_visible_and_blinking() {
        // Arrange
        let terminal = Terminal::new_headless(3, 3);
        let t0 = Instant::now();
        let blink = CursorBlinkState::new(t0);

        // Act
        let demand = demand_from_blink(terminal, &blink, t0);

        // Assert
        assert!(!demand.redraw_now);
        assert_eq!(
            demand.deadline,
            Some(t0 + Duration::from_millis(BLINK_INTERVAL_MS))
        );
        assert!(demand.ordinary_present_eligible);
    }

    #[test]
    fn should_omit_deadline_when_cursor_style_is_steady() {
        // Arrange
        let mut terminal = Terminal::new_headless(3, 3);
        let t0 = Instant::now();
        let blink = CursorBlinkState::new(t0);
        terminal.put_bytes(b"\x1b[2 q"); // steady block

        // Act
        let demand = demand_from_blink(terminal, &blink, t0);

        // Assert
        assert!(demand.deadline.is_none());
        assert!(!demand.redraw_now);
    }

    #[test]
    fn should_omit_deadline_when_dectcem_hides_cursor() {
        // Arrange
        let mut terminal = Terminal::new_headless(3, 3);
        let t0 = Instant::now();
        let blink = CursorBlinkState::new(t0);
        terminal.put_bytes(b"\x1b[0 q"); // blinking block
        terminal.put_bytes(b"\x1b[?25l");

        // Act
        let demand = demand_from_blink(terminal, &blink, t0);

        // Assert
        assert!(demand.deadline.is_none());
        assert!(!demand.redraw_now);
    }

    #[test]
    fn should_mark_redraw_and_restart_deadline_when_reset_from_hidden_phase() {
        // Arrange
        let t0 = Instant::now();
        let mut blink = CursorBlinkState::new(t0);
        let hidden_at = t0 + Duration::from_millis(BLINK_INTERVAL_MS);
        blink.reset(hidden_at);
        let terminal = Terminal::new_headless(3, 3);

        // Act
        let demand = demand_from_blink(terminal, &blink, hidden_at);

        // Assert
        assert!(demand.redraw_now);
        assert_eq!(
            demand.deadline,
            Some(hidden_at + Duration::from_millis(BLINK_INTERVAL_MS))
        );
        assert!(blink.phase_visible(hidden_at));
    }

    #[test]
    fn should_gate_draw_visibility_with_same_phase_as_frame_demand() {
        // Arrange — prepare uses should_render_cursor(snap, blink.phase_visible(now))
        let mut terminal = Terminal::new_headless(3, 3);
        let t0 = Instant::now();
        let blink = CursorBlinkState::new(t0);
        let hidden_at = t0 + Duration::from_millis(BLINK_INTERVAL_MS);
        let snap = terminal.snapshot();

        // Act + Assert — blinking visible phase
        assert!(should_render_cursor(
            &snap,
            blink.phase_visible(t0),
            false,
            true
        ));
        // blinking hidden phase
        assert!(!should_render_cursor(
            &snap,
            blink.phase_visible(hidden_at),
            false,
            true
        ));
        // unfocused hides even in visible phase
        assert!(!should_render_cursor(
            &snap,
            blink.phase_visible(t0),
            false,
            false
        ));
        terminal.put_bytes(b"\x1b[2 q"); // steady: draw even when phase would be hidden
        let steady = terminal.snapshot();
        assert!(should_render_cursor(
            &steady,
            blink.phase_visible(hidden_at),
            false,
            true
        ));
        // unfocused hides steady cursors as well
        assert!(!should_render_cursor(
            &steady,
            blink.phase_visible(hidden_at),
            false,
            false
        ));
    }

    #[test]
    fn cursor_cell_span_handles_narrow_wide_continuation_and_bounds() {
        let mut terminal = Terminal::new_headless(2, 6);
        terminal.put_str("a中b");
        let mut snap = terminal.snapshot();

        // Narrow ASCII cell at col 0.
        snap.cursor_y = 0;
        snap.cursor_x = 0;
        assert_eq!(cursor_cell_span(&snap, CursorShape::Block), (0, 1));
        assert_eq!(cursor_cell_span(&snap, CursorShape::Underline), (0, 1));
        assert_eq!(cursor_cell_span(&snap, CursorShape::Bar), (0, 1));

        // Wide leading cell ('中') at col 1.
        snap.cursor_x = 1;
        assert_eq!(cursor_cell_span(&snap, CursorShape::Block), (1, 2));
        assert_eq!(cursor_cell_span(&snap, CursorShape::Underline), (1, 2));
        assert_eq!(cursor_cell_span(&snap, CursorShape::Bar), (1, 1));

        // Wide continuation cell at col 2 snaps left for Block/Underline, stays for Bar.
        snap.cursor_x = 2;
        assert_eq!(cursor_cell_span(&snap, CursorShape::Block), (1, 2));
        assert_eq!(cursor_cell_span(&snap, CursorShape::Underline), (1, 2));
        assert_eq!(cursor_cell_span(&snap, CursorShape::Bar), (2, 1));

        // Isolated continuation at col 0 falls back safely to (0, 1).
        let mut orphan_col0 = snap.clone();
        orphan_col0.cells.row_mut(0, 6)[0].wide_continuation = true;
        orphan_col0.cursor_x = 0;
        assert_eq!(cursor_cell_span(&orphan_col0, CursorShape::Block), (0, 1));
        assert_eq!(
            cursor_cell_span(&orphan_col0, CursorShape::Underline),
            (0, 1)
        );
        assert_eq!(cursor_cell_span(&orphan_col0, CursorShape::Bar), (0, 1));

        // Isolated continuation without a wide left neighbor falls back safely to (cursor_x, 1).
        let mut orphan_mid = snap.clone();
        orphan_mid.cells.row_mut(0, 6)[4].wide_continuation = true;
        orphan_mid.cursor_x = 4;
        assert_eq!(cursor_cell_span(&orphan_mid, CursorShape::Block), (4, 1));
        assert_eq!(
            cursor_cell_span(&orphan_mid, CursorShape::Underline),
            (4, 1)
        );

        // Wide cell at the last column clamps to 1 cell.
        let mut right_edge = snap.clone();
        right_edge.cells.row_mut(0, 6)[5].ch = '界';
        right_edge.cells.row_mut(0, 6)[5].width = 2;
        right_edge.cursor_x = 5;
        assert_eq!(cursor_cell_span(&right_edge, CursorShape::Block), (5, 1));
        assert_eq!(
            cursor_cell_span(&right_edge, CursorShape::Underline),
            (5, 1)
        );
        assert_eq!(cursor_cell_span(&right_edge, CursorShape::Bar), (5, 1));

        // Out-of-bounds cursor returns (cursor_x, 1) without panicking.
        let mut oob_col = snap.clone();
        oob_col.cursor_x = oob_col.cols;
        assert_eq!(cursor_cell_span(&oob_col, CursorShape::Block), (6, 1));
        let mut oob_row = snap.clone();
        oob_row.cursor_y = oob_row.rows;
        assert_eq!(cursor_cell_span(&oob_row, CursorShape::Block), (2, 1));
    }
}
