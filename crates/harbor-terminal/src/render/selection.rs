use crate::model::{SelectionBounds, TerminalSnapshot};
use harbor_config::Rgba;
use std::sync::Arc;

use super::gpu::{ColoredVertex, TerminalGpuAccess, VertexBuffer};
use crate::render::RenderViewport;

// ── Selection (outer — GPU) ──────────────────────────────────────

pub struct Selection {
    pipeline: Arc<wgpu::RenderPipeline>,
    quads: VertexBuffer<ColoredVertex>,
    /// Current terminal-owned selection bounds.
    bounds: Option<SelectionBounds>,
    /// Last projection inputs used for the vertex upload.
    last_projection: Option<(u64, usize, usize, usize, usize, RenderViewport)>,
    /// Selection color, applied when the quads are rebuilt.
    color: Rgba,
    /// Whether the retained quads need rebuilding before the next draw.
    dirty: bool,
}

impl Selection {
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn new(
        gpu: TerminalGpuAccess<'_>,
        pipeline: Arc<wgpu::RenderPipeline>,
        color: Rgba,
    ) -> Self {
        let quads = VertexBuffer::new(gpu.device());
        Self {
            pipeline,
            quads,
            bounds: None,
            last_projection: None,
            color,
            dirty: true,
        }
    }

    /// Builds solid-color quad vertices for all cells covered by the selection.
    fn build_vertices(
        &self,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
        bounds: SelectionBounds,
    ) -> Vec<ColoredVertex> {
        build_selection_vertices(self.color, snap, viewport, bounds)
    }

    pub fn invalidate_projection(&mut self) {
        self.dirty = true;
    }

    pub(crate) fn set_color(&mut self, color: Rgba) {
        if self.color != color {
            self.color = color;
            self.dirty = true;
        }
    }

    pub fn set_bounds(&mut self, bounds: Option<SelectionBounds>) {
        if self.bounds != bounds {
            self.bounds = bounds;
            self.dirty = true;
        }
    }

    pub fn prepare(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: Option<&TerminalSnapshot>,
        viewport: &RenderViewport,
    ) {
        let Some(snap) = snap else {
            self.quads.clear();
            self.last_projection = None;
            self.dirty = false;
            return;
        };
        let projection = (
            snap.history_start,
            snap.scroll_count,
            snap.view_offset,
            snap.rows,
            snap.cols,
            *viewport,
        );
        if self.last_projection != Some(projection) {
            self.last_projection = Some(projection);
            self.dirty = true;
        }
        if !self.dirty {
            return;
        }
        self.dirty = false;

        if let Some(bounds) = self.bounds {
            let verts = self.build_vertices(snap, viewport, bounds);
            self.quads.write(gpu, &verts);
        } else {
            self.quads.clear();
        }
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass) {
        self.quads.draw(pass, &self.pipeline, None);
    }
}

fn build_selection_vertices(
    color: Rgba,
    snap: &TerminalSnapshot,
    viewport: &RenderViewport,
    bounds: SelectionBounds,
) -> Vec<ColoredVertex> {
    let (surf_w, surf_h) = viewport.surface_dimensions();
    let sg = bounds.start_row;
    let sc = bounds.start_col;
    let eg = bounds.end_row;
    let ec = bounds.end_col;

    let history_start = snap.history_start;
    let scroll_count = snap.scroll_count;
    let view_offset = snap.view_offset;
    let rows = snap.rows;
    let cols = snap.cols;

    let view_start = history_start + (scroll_count.saturating_sub(view_offset)) as u64;
    let view_end = view_start + rows as u64 - 1;

    let loop_start = sg.max(view_start);
    let loop_end = eg.min(view_end);

    let mut verts = if loop_start <= loop_end {
        let visible_rows = (loop_end - loop_start + 1) as usize;
        Vec::with_capacity(visible_rows * cols * 6)
    } else {
        return Vec::new();
    };

    for g in loop_start..=loop_end {
        let display_row = (g - view_start) as usize;
        let col_start = if g == sg { sc } else { 0 };
        let col_end = if g == eg { ec } else { cols.saturating_sub(1) };

        for col in col_start..=col_end {
            let (left, top, right, bottom) = viewport.cell_bounds(display_row, col);
            let quad = ColoredVertex::from_pixel_rect(
                left,
                top,
                right,
                bottom,
                color.components(),
                surf_w,
                surf_h,
            );
            verts.extend_from_slice(&quad);
        }
    }
    verts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Terminal;

    fn viewport() -> RenderViewport {
        RenderViewport {
            cell_width: 10.0,
            line_height: 20.0,
            padding: 0.0,
            allocation_origin: (0.0, 0.0),
            allocation_size: (80, 60),
            surface_size: (80, 60),
        }
    }

    #[test]
    fn single_row_selection_emits_exact_cell_quads_and_color() {
        let terminal = Terminal::new_headless(3, 8);
        let snap = terminal.screen().terminal_snapshot();
        let color = Rgba::from_rgba8(0x20, 0x40, 0x80, 0xaa);

        let verts = build_selection_vertices(
            color,
            &snap,
            &viewport(),
            SelectionBounds {
                start_row: 1,
                start_col: 2,
                end_row: 1,
                end_col: 4,
            },
        );

        assert_eq!(verts.len(), 3 * 6);
        assert!(verts.iter().all(|v| v.color == color.components()));
        // Col 2 on row 1: x in [20, 30] / 80 -> [-0.5, -0.25], y in [20, 40] / 60 -> [1/3, -1/3].
        assert!((verts[0].position[0] - (-0.5)).abs() < 1e-5);
        assert!((verts[0].position[1] - (1.0 / 3.0)).abs() < 1e-5);
        assert!((verts[2].position[0] - (-0.25)).abs() < 1e-5);
        assert!((verts[2].position[1] - (-1.0 / 3.0)).abs() < 1e-5);
    }

    #[test]
    fn multi_row_selection_spans_start_tail_middle_full_and_end_head() {
        let terminal = Terminal::new_headless(3, 8);
        let snap = terminal.screen().terminal_snapshot();
        let color = Rgba::from_rgb8(0xff, 0xff, 0xff);

        // Row 0 cols 5..=7 (3 cells), Row 1 cols 0..=7 (8 cells), Row 2 cols 0..=2 (3 cells) => 14 cells.
        let verts = build_selection_vertices(
            color,
            &snap,
            &viewport(),
            SelectionBounds {
                start_row: 0,
                start_col: 5,
                end_row: 2,
                end_col: 2,
            },
        );

        assert_eq!(verts.len(), 14 * 6);
    }

    #[test]
    fn scrollback_view_offset_clamps_partial_selection_and_omits_offscreen_selection() {
        let mut terminal = Terminal::new_headless(3, 8);
        for i in 0..6 {
            terminal.put_str(&format!("row{i}\r\n"));
        }
        terminal.scroll_viewport_up(2);
        let snap = terminal.screen().terminal_snapshot();
        let view_start = snap.history_start + (snap.scroll_count - snap.view_offset) as u64;
        assert!(view_start > 0);

        // Selection starts 1 row above viewport and ends on the second visible row.
        // Only visible rows [view_start, view_start + 1] should emit quads: 8 + 3 = 11 cells.
        let partial = build_selection_vertices(
            Rgba::from_rgb8(1, 2, 3),
            &snap,
            &viewport(),
            SelectionBounds {
                start_row: view_start - 1,
                start_col: 4,
                end_row: view_start + 1,
                end_col: 2,
            },
        );
        assert_eq!(partial.len(), (8 + 3) * 6);

        // Selection strictly above visible viewport yields zero vertices.
        let above = build_selection_vertices(
            Rgba::from_rgb8(1, 2, 3),
            &snap,
            &viewport(),
            SelectionBounds {
                start_row: 0,
                start_col: 0,
                end_row: view_start - 1,
                end_col: 7,
            },
        );
        assert!(above.is_empty());

        // Selection strictly below visible viewport yields zero vertices.
        let below = build_selection_vertices(
            Rgba::from_rgb8(1, 2, 3),
            &snap,
            &viewport(),
            SelectionBounds {
                start_row: view_start + snap.rows as u64,
                start_col: 0,
                end_row: view_start + snap.rows as u64 + 1,
                end_col: 3,
            },
        );
        assert!(below.is_empty());
    }
}
