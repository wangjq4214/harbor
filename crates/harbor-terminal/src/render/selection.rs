use crate::model::{DirtyRange, SelectionBounds, SelectionMode, TerminalSnapshot};
use harbor_config::Rgba;
use std::sync::Arc;

use super::gpu::{ColoredVertex, PackedColoredVertex, TerminalGpuAccess, VertexBuffer};
use crate::render::RenderViewport;

/// Display-space selection clamped to the visible rows and columns of a snapshot.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct VisibleSelection {
    pub start_row: usize,
    pub start_col: usize,
    pub end_row: usize,
    pub end_col: usize,
    pub cols: usize,
    pub mode: SelectionMode,
}

impl VisibleSelection {
    pub fn from_snapshot(snap: &TerminalSnapshot, bounds: SelectionBounds) -> Option<Self> {
        if snap.rows == 0 || snap.cols == 0 {
            return None;
        }
        let view_start =
            snap.history_start + (snap.scroll_count.saturating_sub(snap.view_offset)) as u64;
        let view_end = view_start + snap.rows as u64 - 1;
        let loop_start = bounds.start_row.max(view_start);
        let loop_end = bounds.end_row.min(view_end);
        if loop_start > loop_end {
            return None;
        }
        let start_row = (loop_start - view_start) as usize;
        let end_row = (loop_end - view_start) as usize;
        let max_col = snap.cols - 1;
        let (start_col, end_col) = match bounds.mode {
            SelectionMode::Linear => {
                let start_col = if loop_start == bounds.start_row {
                    bounds.start_col.min(max_col)
                } else {
                    0
                };
                let end_col = if loop_end == bounds.end_row {
                    bounds.end_col.min(max_col)
                } else {
                    max_col
                };
                if start_row == end_row && start_col > end_col {
                    return None;
                }
                (start_col, end_col)
            }
            SelectionMode::Block => {
                if bounds.start_col > max_col || bounds.start_col > bounds.end_col {
                    return None;
                }
                (bounds.start_col, bounds.end_col.min(max_col))
            }
        };
        Some(Self {
            start_row,
            start_col,
            end_row,
            end_col,
            cols: snap.cols,
            mode: bounds.mode,
        })
    }

    pub(super) fn row_col_range(&self, row: usize) -> Option<(usize, usize)> {
        if row < self.start_row || row > self.end_row || self.cols == 0 {
            return None;
        }
        let (col_start, col_end) = match self.mode {
            SelectionMode::Linear => {
                let col_start = if row == self.start_row {
                    self.start_col
                } else {
                    0
                };
                let col_end = if row == self.end_row {
                    self.end_col
                } else {
                    self.cols - 1
                };
                (col_start, col_end)
            }
            SelectionMode::Block => (self.start_col, self.end_col.min(self.cols - 1)),
        };
        (col_start <= col_end).then_some((col_start, col_end))
    }

    pub(super) fn contains(&self, row: usize, col: usize) -> bool {
        self.row_col_range(row)
            .is_some_and(|(start, end)| col >= start && col <= end)
    }

    /// Emits half-open `DirtyRange` entries for every display row whose selection
    /// coverage differs between `prev` and `next`.
    pub fn push_delta_dirty_ranges(
        prev: Option<Self>,
        next: Option<Self>,
        rows: usize,
        cols: usize,
        out: &mut Vec<DirtyRange>,
    ) {
        if prev == next || rows == 0 || cols == 0 {
            return;
        }
        let min_row = match (prev, next) {
            (Some(a), Some(b)) => a.start_row.min(b.start_row),
            (Some(a), None) => a.start_row,
            (None, Some(b)) => b.start_row,
            (None, None) => return,
        };
        let max_row = match (prev, next) {
            (Some(a), Some(b)) => a.end_row.max(b.end_row),
            (Some(a), None) => a.end_row,
            (None, Some(b)) => b.end_row,
            (None, None) => return,
        }
        .min(rows - 1);
        for row in min_row..=max_row {
            let prev_range = prev.and_then(|s| s.row_col_range(row));
            let next_range = next.and_then(|s| s.row_col_range(row));
            if prev_range == next_range {
                continue;
            }
            let (start_col, end_col) = match (prev_range, next_range) {
                (Some((s, e)), None) | (None, Some((s, e))) => (s, e + 1),
                (Some((s1, e1)), Some((s2, e2))) if s1 == s2 => (e1.min(e2) + 1, e1.max(e2) + 1),
                (Some((s1, e1)), Some((s2, e2))) if e1 == e2 => (s1.min(s2), s1.max(s2)),
                (Some((s1, e1)), Some((s2, e2))) => (s1.min(s2), e1.max(e2) + 1),
                (None, None) => continue,
            };
            let end_col = end_col.min(cols);
            if start_col < end_col {
                out.push(DirtyRange {
                    row,
                    start_col,
                    end_col,
                });
            }
        }
    }
}

// ── Selection (outer — GPU) ──────────────────────────────────────

pub struct Selection {
    pipeline: Arc<wgpu::RenderPipeline>,
    quads: VertexBuffer<PackedColoredVertex>,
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

    /// Builds solid-color quad vertices for all cells covered by the visible selection.
    fn build_vertices_from_visible(
        &self,
        visible: VisibleSelection,
        viewport: &RenderViewport,
    ) -> Vec<ColoredVertex> {
        build_selection_vertices_from_visible(self.color, visible, viewport)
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
        let visible = snap.and_then(|snap| {
            self.bounds
                .and_then(|bounds| VisibleSelection::from_snapshot(snap, bounds))
        });
        self.prepare_with_visible(gpu, snap, visible, viewport);
    }

    pub(super) fn prepare_with_visible(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: Option<&TerminalSnapshot>,
        visible: Option<VisibleSelection>,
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

        if let Some(visible) = visible {
            let verts: Vec<PackedColoredVertex> = self
                .build_vertices_from_visible(visible, viewport)
                .into_iter()
                .map(PackedColoredVertex::from_colored_vertex)
                .collect();
            self.quads.write(gpu, &verts);
        } else {
            self.quads.clear();
        }
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass) {
        self.quads.draw(pass, &self.pipeline, None);
    }
}

fn build_selection_vertices_from_visible(
    color: Rgba,
    visible: VisibleSelection,
    viewport: &RenderViewport,
) -> Vec<ColoredVertex> {
    let (surf_w, surf_h) = viewport.surface_dimensions();
    let visible_rows = visible.end_row - visible.start_row + 1;
    let mut verts = Vec::with_capacity(visible_rows * 6);

    for display_row in visible.start_row..=visible.end_row {
        let Some((col_start, col_end)) = visible.row_col_range(display_row) else {
            continue;
        };
        let (left, top, _, bottom) = viewport.cell_bounds(display_row, col_start);
        let (_, _, right, _) = viewport.cell_bounds(display_row, col_end);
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
    verts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Terminal;

    fn build_selection_vertices(
        color: Rgba,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
        bounds: SelectionBounds,
    ) -> Vec<ColoredVertex> {
        let Some(visible) = VisibleSelection::from_snapshot(snap, bounds) else {
            return Vec::new();
        };
        build_selection_vertices_from_visible(color, visible, viewport)
    }

    fn viewport() -> RenderViewport {
        RenderViewport {
            cell_width: 10.0,
            line_height: 20.0,
            padding: 0.0,
            scale_factor: 1.0,
            allocation_origin: (0.0, 0.0),
            allocation_size: (80, 60),
            surface_size: (80, 60),
            rounded_clip: None,
            rounded_clip_hard_edge: false,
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
                mode: crate::model::SelectionMode::Linear,
            },
        );

        assert_eq!(verts.len(), 6);
        assert!(verts.iter().all(|v| v.color == color.components()));
        // Cols 2..=4 on row 1: x in [20, 50] / 80 -> [-0.5, 0.25], y in [20, 40] / 60 -> [1/3, -1/3].
        assert!((verts[0].position[0] - (-0.5)).abs() < 1e-5);
        assert!((verts[0].position[1] - (1.0 / 3.0)).abs() < 1e-5);
        assert!((verts[2].position[0] - 0.25).abs() < 1e-5);
        assert!((verts[2].position[1] - (-1.0 / 3.0)).abs() < 1e-5);
    }

    #[test]
    fn multi_row_selection_spans_start_tail_middle_full_and_end_head() {
        let terminal = Terminal::new_headless(3, 8);
        let snap = terminal.screen().terminal_snapshot();
        let color = Rgba::from_rgb8(0xff, 0xff, 0xff);

        // 3 coalesced row spans: Row 0 cols 5..=7, Row 1 cols 0..=7, Row 2 cols 0..=2.
        let verts = build_selection_vertices(
            color,
            &snap,
            &viewport(),
            SelectionBounds {
                start_row: 0,
                start_col: 5,
                end_row: 2,
                end_col: 2,
                mode: crate::model::SelectionMode::Linear,
            },
        );

        assert_eq!(verts.len(), 3 * 6);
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
        // Only visible rows [view_start, view_start + 1] should emit coalesced row quads: 2 rows.
        let partial = build_selection_vertices(
            Rgba::from_rgb8(1, 2, 3),
            &snap,
            &viewport(),
            SelectionBounds {
                start_row: view_start - 1,
                start_col: 4,
                end_row: view_start + 1,
                end_col: 2,
                mode: crate::model::SelectionMode::Linear,
            },
        );
        assert_eq!(partial.len(), 2 * 6);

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
                mode: crate::model::SelectionMode::Linear,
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
                mode: crate::model::SelectionMode::Linear,
            },
        );
        assert!(below.is_empty());
    }

    #[test]
    fn visible_selection_delta_ranges_emit_only_changed_spans() {
        let prev = Some(VisibleSelection {
            start_row: 1,
            start_col: 2,
            end_row: 2,
            end_col: 4,
            cols: 8,
            mode: SelectionMode::Linear,
        });
        let next = Some(VisibleSelection {
            start_row: 1,
            start_col: 2,
            end_row: 2,
            end_col: 6,
            cols: 8,
            mode: SelectionMode::Linear,
        });
        let mut out = Vec::new();
        VisibleSelection::push_delta_dirty_ranges(prev, next, 4, 8, &mut out);
        // Row 1 unchanged (2..=7 in both); row 2 grew from 0..=4 to 0..=6 -> half-open [5, 7).
        assert_eq!(
            out,
            vec![DirtyRange {
                row: 2,
                start_col: 5,
                end_col: 7,
            }]
        );

        let mut cleared = Vec::new();
        VisibleSelection::push_delta_dirty_ranges(next, None, 4, 8, &mut cleared);
        assert_eq!(
            cleared,
            vec![
                DirtyRange {
                    row: 1,
                    start_col: 2,
                    end_col: 8,
                },
                DirtyRange {
                    row: 2,
                    start_col: 0,
                    end_col: 7,
                },
            ]
        );
    }

    #[test]
    fn block_visible_selection_emits_uniform_row_ranges_clamps_and_deltas() {
        let terminal = Terminal::new_headless(4, 8);
        let snap = terminal.screen().terminal_snapshot();
        let color = Rgba::from_rgb8(0x10, 0x20, 0x30);

        let visible =
            VisibleSelection::from_snapshot(&snap, SelectionBounds::block(1, 2, 3, 5)).unwrap();
        assert_eq!(visible.row_col_range(0), None);
        assert_eq!(visible.row_col_range(1), Some((2, 5)));
        assert_eq!(visible.row_col_range(2), Some((2, 5)));
        assert_eq!(visible.row_col_range(3), Some((2, 5)));
        assert!(visible.contains(2, 2));
        assert!(visible.contains(2, 5));
        assert!(!visible.contains(2, 1));
        assert!(!visible.contains(2, 6));

        let verts = build_selection_vertices_from_visible(color, visible, &viewport());
        assert_eq!(verts.len(), 3 * 6);

        // Starting past the last visible column returns None rather than clamping to max_col.
        assert_eq!(
            VisibleSelection::from_snapshot(&snap, SelectionBounds::block(0, 8, 2, 10)),
            None
        );

        // Right-edge overflow clamps end_col to cols - 1.
        let clamped =
            VisibleSelection::from_snapshot(&snap, SelectionBounds::block(0, 5, 1, 20)).unwrap();
        assert_eq!(clamped.row_col_range(0), Some((5, 7)));
        assert_eq!(clamped.row_col_range(1), Some((5, 7)));

        // Delta dirty ranges emit only newly covered columns on each row.
        let wider =
            VisibleSelection::from_snapshot(&snap, SelectionBounds::block(1, 2, 3, 7)).unwrap();
        let mut out = Vec::new();
        VisibleSelection::push_delta_dirty_ranges(Some(visible), Some(wider), 4, 8, &mut out);
        assert_eq!(
            out,
            vec![
                DirtyRange {
                    row: 1,
                    start_col: 6,
                    end_col: 8,
                },
                DirtyRange {
                    row: 2,
                    start_col: 6,
                    end_col: 8,
                },
                DirtyRange {
                    row: 3,
                    start_col: 6,
                    end_col: 8,
                },
            ]
        );
    }
}
