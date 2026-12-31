use harbor_config::Palette;
use harbor_text::{FontStyle, GlyphAtlas, TextMetrics};

use crate::input::Preedit;
use crate::model::{Cell, TerminalSnapshot, is_selector};
use crate::render::RenderViewport;
use crate::snapshot::{CellAttrs, DirtyRange};

use super::super::gpu::{self, TerminalGpuAccess, TexturedInstance, TexturedVertex, UploadMode};
use super::Text;
use super::color::effective_glyph_color;

// Whole emoji units use SequenceLayer; ordinary text and bounded leading-glyph
// fallback retain the scalar R8 atlas. Model source/assigned width stay authoritative.

/// Suffix scalars painted as overlays and therefore needed in the scalar atlas.
pub(super) fn suffix_paint_chars(suffix: &str) -> impl Iterator<Item = char> + '_ {
    suffix.chars().filter(|&ch| {
        ch != '\u{200d}'
            && !is_selector(ch)
            && unicode_width::UnicodeWidthChar::width(ch) == Some(0)
    })
}

fn cell_font_style(cell: &Cell) -> FontStyle {
    if cell.attrs.contains(CellAttrs::ITALIC) && !crate::render::nerd_icons::contains(cell.ch) {
        FontStyle::ITALIC
    } else {
        FontStyle::REGULAR
    }
}

/// Scalars needed by both the initial atlas and incremental dirty uploads.
/// Borrow suffixes and yield directly into the collector without per-cell allocation.
pub(super) fn paint_styled_chars(cell: &Cell) -> impl Iterator<Item = (char, FontStyle)> + '_ {
    std::iter::once(cell)
        .filter(|cell| !cell.wide_continuation && !cell.attrs.contains(CellAttrs::CONCEAL))
        .flat_map(|cell| {
            let main_style = if cell.isolated_mark {
                FontStyle::REGULAR
            } else {
                cell_font_style(cell)
            };
            [
                cell.isolated_mark
                    .then_some(('\u{25cc}', FontStyle::REGULAR)),
                (cell.ch != ' ' && !crate::render::box_drawing::is_procedural(cell.ch))
                    .then_some((cell.ch, main_style)),
            ]
            .into_iter()
            .flatten()
            .chain(suffix_paint_chars(cell.suffix()).map(|ch| (ch, FontStyle::REGULAR)))
        })
}

#[cfg(test)]
pub(super) fn paint_chars(cell: &Cell) -> impl Iterator<Item = char> + '_ {
    paint_styled_chars(cell).map(|(ch, _)| ch)
}

impl Text {
    pub(super) fn collect_all_styled_chars(snap: &TerminalSnapshot) -> Vec<(char, FontStyle)> {
        let mut chars: Vec<(char, FontStyle)> =
            snap.cells.iter().flat_map(paint_styled_chars).collect();
        chars.sort_unstable();
        chars.dedup();
        chars
    }

    fn collect_uncached_dirty_styled_chars_into(
        snap: &TerminalSnapshot,
        dirty_ranges: &[DirtyRange],
        atlas: &GlyphAtlas,
        out: &mut Vec<(char, FontStyle)>,
    ) {
        out.clear();
        for range in dirty_ranges {
            let row_cells = snap.row(range.row);
            for cell in &row_cells[range.start_col..range.end_col] {
                if cell.wide_continuation || cell.attrs.contains(CellAttrs::CONCEAL) {
                    continue;
                }
                if (0x21..=0x7e).contains(&(cell.ch as u32))
                    && cell.suffix().is_empty()
                    && !cell.isolated_mark
                {
                    let style = cell_font_style(cell);
                    if atlas.glyph_by_char_styled(cell.ch, style).is_none() {
                        out.push((cell.ch, style));
                    }
                    continue;
                }
                out.extend(paint_styled_chars(cell));
            }
        }
        if out.len() > 1 {
            out.sort_unstable();
            out.dedup();
        }
    }

    #[cfg(test)]
    pub(super) fn build_range_vertices(
        &self,
        range: &DirtyRange,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
    ) -> Vec<TexturedVertex> {
        let state = self.shared.inner.borrow();
        let ctx = TextPassContext {
            metrics: &self.metrics,
            palette: &self.palette,
            selection: self.selection,
            block_cursor: self.block_cursor,
            sequences: &self.sequences,
            preedit_spans: &self.preedit_spans,
            atlas: &state.scalar_atlas,
            snap,
            viewport,
        };
        let mut instances = Vec::with_capacity(range.end_col - range.start_col);
        let mut cell_non_empty = vec![false; snap.rows * snap.cols];
        let mut row_glyph_counts = vec![0u16; snap.rows];
        Self::append_range_instances_with_atlas(
            &ctx,
            range,
            range.row,
            &mut instances,
            &mut cell_non_empty,
            &mut row_glyph_counts,
        );
        let y_shift = range.row as f32 * viewport.line_height;
        instances_to_vertices_with_y(&instances, viewport, y_shift)
    }

    fn append_range_instances_with_atlas(
        ctx: &TextPassContext<'_>,
        range: &DirtyRange,
        phys_row: usize,
        instances: &mut Vec<TexturedInstance>,
        cell_non_empty: &mut [bool],
        row_glyph_counts: &mut [u16],
    ) {
        let TextPassContext {
            metrics,
            palette,
            selection,
            block_cursor,
            sequences,
            preedit_spans,
            atlas,
            snap,
            viewport,
        } = *ctx;
        let (ox, _oy) = viewport.allocation_origin;
        instances.reserve(range.end_col - range.start_col);
        let row_cells = snap.row(range.row);
        let has_tiles = sequences.has_tiles();
        let has_emojis = sequences.has_emojis();
        let display_row_base = range.row * snap.cols;
        let phys_row_base = phys_row * snap.cols;
        let mut update_occupancy = |col: usize, non_empty: bool| {
            let idx = phys_row_base + col;
            let prev = cell_non_empty[idx];
            if prev != non_empty {
                cell_non_empty[idx] = non_empty;
                if non_empty {
                    row_glyph_counts[phys_row] = row_glyph_counts[phys_row].saturating_add(1);
                } else {
                    row_glyph_counts[phys_row] = row_glyph_counts[phys_row].saturating_sub(1);
                }
            }
        };
        for (offset, cell) in row_cells[range.start_col..range.end_col].iter().enumerate() {
            let col = range.start_col + offset;
            let idx = display_row_base + col;
            let selected = selection.is_some_and(|selection| selection.contains(range.row, col));
            let cursor_ink = block_cursor
                .filter(|cover| cover.contains(range.row, col))
                .map(|cover| cover.fg_ink);
            if (has_tiles && sequences.is_suppressed(idx))
                || crate::layout::preedit_spans_cover_cell(
                    preedit_spans,
                    range.row,
                    col,
                    cell.grid_width(),
                )
            {
                instances.push(TexturedInstance::default());
                update_occupancy(col, false);
                continue;
            }
            let is_ascii_ordinary =
                (0x21..=0x7e).contains(&(cell.ch as u32)) && cell.suffix().is_empty();
            if cell.ch != ' '
                && (is_ascii_ordinary || !crate::render::box_drawing::is_procedural(cell.ch))
                && !cell.isolated_mark
                && !cell.wide_continuation
                && !cell.attrs.contains(CellAttrs::CONCEAL)
                && let Some(glyph) = {
                    let style = cell_font_style(cell);
                    atlas
                        .glyph_by_char_styled(cell.ch, style)
                        .or_else(|| atlas.glyph_by_char(cell.ch))
                }
                && glyph.width > 0
                && glyph.height > 0
            {
                let (cell_x, _cell_y) = viewport.cell_pos(range.row, col);
                let local_x = cell_x - ox;
                // Row-0-relative y: GLYPH_INSTANCE_SHADER adds `display_row * line_height`
                // so scrollback / full-screen scrolling rotates `ring_head` in O(1).
                let local_y = viewport.padding;
                let baseline = local_y + metrics.ascent.ceil();
                let is_emoji = has_emojis && sequences.is_emoji_cell(idx);
                let is_icon =
                    !is_ascii_ordinary && !is_emoji && crate::render::nerd_icons::contains(cell.ch);
                if is_emoji || is_icon {
                    let bounds = harbor_text::TileBounds {
                        left: glyph.bearing_x,
                        top: metrics.ascent.ceil() as i32 - glyph.bearing_y - glyph.height as i32,
                        width: glyph.width,
                        height: glyph.height,
                    };
                    let uv = [glyph.uv.left, glyph.uv.top, glyph.uv.right, glyph.uv.bottom];
                    let color = cursor_ink.unwrap_or_else(|| {
                        effective_glyph_color(palette, cell.fg, cell.bg, cell.attrs, selected)
                    });
                    let inst = if is_icon {
                        let left = local_x + bounds.left as f32;
                        let top = local_y + bounds.top as f32;
                        Some(TexturedInstance::from_local_rect(
                            left,
                            top,
                            left + bounds.width as f32,
                            top + bounds.height as f32,
                            uv,
                            color,
                        ))
                    } else {
                        crate::render::sequence::fitted_local_instance(
                            bounds,
                            uv,
                            [
                                local_x,
                                local_y,
                                viewport.cell_width
                                    * usize::from(cell.grid_width()).min(snap.cols - col) as f32,
                                viewport.line_height,
                            ],
                            color,
                        )
                    };
                    if let Some(inst) = inst {
                        instances.push(inst);
                        update_occupancy(col, true);
                    } else {
                        instances.push(TexturedInstance::default());
                        update_occupancy(col, false);
                    }
                    continue;
                }
                let color = cursor_ink.unwrap_or_else(|| {
                    effective_glyph_color(palette, cell.fg, cell.bg, cell.attrs, selected)
                });
                instances.push(ordinary_glyph_instance(glyph, local_x, baseline, color));
                update_occupancy(col, true);
                continue;
            }
            instances.push(TexturedInstance::default());
            update_occupancy(col, false);
        }
    }

    pub(super) fn append_all_instances_with_atlas(
        ctx: &TextPassContext<'_>,
        instances: &mut Vec<TexturedInstance>,
        cell_non_empty: &mut [bool],
        row_glyph_counts: &mut [u16],
    ) {
        instances.reserve(ctx.snap.rows * ctx.snap.cols);
        for row in 0..ctx.snap.rows {
            Self::append_range_instances_with_atlas(
                ctx,
                &DirtyRange {
                    row,
                    start_col: 0,
                    end_col: ctx.snap.cols,
                },
                row,
                instances,
                cell_non_empty,
                row_glyph_counts,
            );
        }
    }

    #[cfg(test)]
    pub(super) fn build_all_vertices(
        &self,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
    ) -> Vec<TexturedVertex> {
        let state = self.shared.inner.borrow();
        let ctx = TextPassContext {
            metrics: &self.metrics,
            palette: &self.palette,
            selection: self.selection,
            block_cursor: self.block_cursor,
            sequences: &self.sequences,
            preedit_spans: &self.preedit_spans,
            atlas: &state.scalar_atlas,
            snap,
            viewport,
        };
        let mut instances = Vec::with_capacity(snap.rows * snap.cols);
        let mut cell_non_empty = vec![false; snap.rows * snap.cols];
        let mut row_glyph_counts = vec![0u16; snap.rows];
        Self::append_all_instances_with_atlas(
            &ctx,
            &mut instances,
            &mut cell_non_empty,
            &mut row_glyph_counts,
        );
        let mut verts = Vec::with_capacity(instances.len() * 6);
        let surface = viewport.surface_dimensions();
        for (i, inst) in instances.iter().enumerate() {
            let row = i.checked_div(snap.cols).unwrap_or(0);
            let origin = (
                viewport.allocation_origin.0,
                viewport.allocation_origin.1 + row as f32 * viewport.line_height,
            );
            verts.extend_from_slice(&instance_to_quad(inst, origin, surface));
        }
        verts
    }

    pub(super) fn sync_viewport_and_metrics(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
    ) -> bool {
        self.viewport_uniform.sync_uniform(
            gpu,
            gpu::ViewportUniform::from_viewport_ext(
                viewport,
                snap.rows as u32,
                snap.cols as u32,
                self.ring_head as u32,
                false,
                gpu.format().is_srgb(),
            ),
        );
        let metrics_key = (
            viewport.cell_width.to_bits(),
            viewport.line_height.to_bits(),
            viewport.padding.to_bits(),
        );
        if metrics_key != self.last_cell_metrics {
            self.last_cell_metrics = metrics_key;
            self.dirty = true;
        }
        let resized = snap.rows != self.rows || snap.cols != self.cols;
        if resized {
            self.combined_damage = Vec::new();
        }
        resized
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn rasterize_frame_chars(
        dirty: &mut bool,
        last_scalar_revision: &mut u64,
        gpu: TerminalGpuAccess<'_>,
        state: &mut crate::render::shared::SharedRenderState,
        snap: &TerminalSnapshot,
        dirty_ranges: &[DirtyRange],
        preedit: Option<&Preedit>,
        full_scan: bool,
        scalar_rev_changed: bool,
    ) -> bool {
        let requested = &mut state.requested_chars;
        requested.clear();
        if full_scan {
            *requested = Self::collect_all_styled_chars(snap);
        } else {
            Self::collect_uncached_dirty_styled_chars_into(
                snap,
                dirty_ranges,
                &state.scalar_atlas,
                requested,
            );
        }
        if let Some(preedit) = preedit {
            requested.extend(preedit.text.chars().map(|ch| (ch, FontStyle::REGULAR)));
        }
        let result =
            state
                .scalar_atlas
                .rasterize_styled_with_active(&state.fonts, requested, || {
                    // Only pressure recovery needs the whole unchanged projection.
                    let mut active = Self::collect_all_styled_chars(snap);
                    if let Some(preedit) = preedit {
                        active.extend(preedit.text.chars().map(|ch| (ch, FontStyle::REGULAR)));
                    }
                    active
                });
        let scalar_changed = scalar_rev_changed || result.evicted || !result.new_keys.is_empty();
        Self::apply_rasterize_result_with(
            dirty,
            gpu,
            &state.scalar_atlas,
            &mut state.scalar_gpu,
            result,
        );
        *last_scalar_revision = state.scalar_atlas.revision();
        scalar_changed
    }

    pub(super) fn update_preedit_damage(
        preedit_spans: &mut Vec<crate::layout::PreeditSpan>,
        combined_damage: &mut Vec<DirtyRange>,
        next_spans: &[crate::layout::PreeditSpan],
        snap: &TerminalSnapshot,
        dirty_ranges: &[DirtyRange],
    ) -> bool {
        let mut preedit_delta = Vec::new();
        if preedit_spans.as_slice() != next_spans {
            crate::layout::push_preedit_delta_dirty_ranges(
                preedit_spans,
                next_spans,
                snap.rows,
                snap.cols,
                &mut preedit_delta,
            );
            // Skip GPU buffer uploads when preedit only enters/leaves blank cells.
            preedit_delta.retain(|r| {
                snap.row(r.row)[r.start_col..r.end_col].iter().any(|cell| {
                    cell.ch != ' '
                        || cell.isolated_mark
                        || !cell.suffix().is_empty()
                        || cell.wide_continuation
                })
            });
            preedit_spans.clear();
            preedit_spans.extend_from_slice(next_spans);
        }
        let has_preedit_delta = !preedit_delta.is_empty();
        if has_preedit_delta {
            merge_dirty_ranges(combined_damage, dirty_ranges, preedit_delta);
        }
        has_preedit_delta
    }

    pub(super) fn merge_combined_damage(
        combined_damage: &mut Vec<DirtyRange>,
        dirty_ranges: &[DirtyRange],
        has_preedit_delta: bool,
        extra: Vec<DirtyRange>,
    ) -> bool {
        if has_preedit_delta || !extra.is_empty() {
            if !has_preedit_delta {
                combined_damage.clear();
                combined_damage.extend_from_slice(dirty_ranges);
            }
            extend_merged_dirty_ranges(combined_damage, extra);
            true
        } else {
            false
        }
    }

    pub(super) fn ensure_instance_buffer_capacity(
        instance_buffer: &mut wgpu::Buffer,
        rows: usize,
        cols: usize,
        gpu: TerminalGpuAccess<'_>,
        snap: &TerminalSnapshot,
    ) {
        tracing::trace!(rows = snap.rows, cols = snap.cols, "text layer resize");
        let new_cap = snap
            .rows
            .checked_mul(snap.cols)
            .expect("text instance count overflow");
        let old_cap = rows
            .checked_mul(cols)
            .expect("text instance count overflow");
        if new_cap > old_cap {
            let placeholder =
                gpu::create_sized_instance_buffer::<TexturedInstance>(gpu.device(), 0);
            let old_buffer = std::mem::replace(instance_buffer, placeholder);
            drop(old_buffer);
            *instance_buffer =
                gpu::create_sized_instance_buffer::<TexturedInstance>(gpu.device(), new_cap);
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn upload_text_instances(
        gpu: TerminalGpuAccess<'_>,
        instance_buffer: &wgpu::Buffer,
        text_ctx: &TextPassContext<'_>,
        instances: &mut Vec<TexturedInstance>,
        cell_non_empty: &mut Vec<bool>,
        row_glyph_counts: &mut Vec<u16>,
        ring_head: usize,
        dirty_ranges: &[DirtyRange],
        resized: bool,
        plan: gpu::UploadPlan,
    ) {
        let snap = text_ctx.snap;
        if resized || plan.mode == UploadMode::Full {
            if !resized {
                tracing::trace!("rebuilding text draw batch (full)");
            }
            let total_cells = snap.rows * snap.cols;
            if cell_non_empty.len() != total_cells {
                cell_non_empty.resize(total_cells, false);
            }
            cell_non_empty.fill(false);
            if row_glyph_counts.len() != snap.rows {
                row_glyph_counts.resize(snap.rows, 0);
            }
            row_glyph_counts.fill(0);
            Self::append_all_instances_with_atlas(
                text_ctx,
                instances,
                cell_non_empty,
                row_glyph_counts,
            );
            if resized {
                debug_assert_eq!(plan.mode, UploadMode::Full);
            }
            gpu.write_buffer(instance_buffer, 0, bytemuck::cast_slice(instances));
            #[cfg(test)]
            {
                crate::render::observations::record_text_upload(
                    0,
                    std::mem::size_of_val(instances.as_slice()),
                );
            }
        } else {
            tracing::trace!("rebuilding text draw batch (incremental)");
            for range in dirty_ranges {
                let phys_row = if snap.rows > 0 {
                    (ring_head + range.row) % snap.rows
                } else {
                    range.row
                };
                instances.clear();
                Self::append_range_instances_with_atlas(
                    text_ctx,
                    range,
                    phys_row,
                    instances,
                    cell_non_empty,
                    row_glyph_counts,
                );
                let offset = (phys_row * snap.cols + range.start_col)
                    * std::mem::size_of::<TexturedInstance>();
                gpu.write_buffer(
                    instance_buffer,
                    offset as u64,
                    bytemuck::cast_slice(instances),
                );
                #[cfg(test)]
                {
                    crate::render::observations::record_text_upload(
                        offset,
                        std::mem::size_of_val(instances.as_slice()),
                    );
                }
            }
        }
    }
}

/// Position and bounds shared by all extra glyphs painted over one grid cell.
pub(super) struct OverlayCell {
    pub(super) x: f32,
    pub(super) baseline: f32,
    pub(super) color: [f32; 4],
    pub(super) surface: (f32, f32),
    pub(super) width: u8,
}

/// Appends one actual atlas glyph quad at the originating grid cell.
pub(super) fn append_overlay_glyph(
    atlas: &GlyphAtlas,
    metrics: &TextMetrics,
    vertices: &mut Vec<TexturedVertex>,
    ch: char,
    cell: &OverlayCell,
    center: bool,
) {
    let Some(glyph) = atlas.glyph_by_char(ch) else {
        return;
    };
    if glyph.width == 0 || glyph.height == 0 {
        return;
    }
    let left = if center {
        cell.x + (metrics.cell_width * cell.width as f32 - glyph.width as f32) * 0.5
    } else {
        cell.x + glyph.bearing_x as f32
    };
    let bottom = cell.baseline - glyph.bearing_y as f32;
    let top = bottom - glyph.height as f32;
    let right = left + glyph.width as f32;
    vertices.extend_from_slice(&TexturedVertex::from_pixel_rect(
        [left, top, right, bottom],
        [glyph.uv.left, glyph.uv.top, glyph.uv.right, glyph.uv.bottom],
        cell.color,
        cell.surface,
    ));
}

#[cfg(test)]
pub(super) fn instance_to_quad(
    inst: &TexturedInstance,
    origin: (f32, f32),
    surface: (f32, f32),
) -> [TexturedVertex; 6] {
    if inst.color == [0; 4] {
        return [TexturedVertex {
            color: [0.0; 4],
            ..Default::default()
        }; 6];
    }
    let rect = [
        inst.rect[0] + origin.0,
        inst.rect[1] + origin.1,
        inst.rect[2] + origin.0,
        inst.rect[3] + origin.1,
    ];
    let uv = inst.uv_rect.map(|v| f32::from(v) / 65535.0);
    let color = inst.color.map(|c| f32::from(c) / 255.0);
    TexturedVertex::from_pixel_rect(rect, uv, color, surface)
}

#[cfg(test)]
fn instances_to_vertices_with_y(
    instances: &[TexturedInstance],
    viewport: &RenderViewport,
    y_shift: f32,
) -> Vec<TexturedVertex> {
    let surface = viewport.surface_dimensions();
    let origin = (
        viewport.allocation_origin.0,
        viewport.allocation_origin.1 + y_shift,
    );
    let mut verts = Vec::with_capacity(instances.len() * 6);
    for inst in instances {
        verts.extend_from_slice(&instance_to_quad(inst, origin, surface));
    }
    verts
}

pub(super) fn extend_merged_dirty_ranges(combined: &mut Vec<DirtyRange>, extra: Vec<DirtyRange>) {
    for range in extra {
        if let Some(existing) = combined.iter_mut().find(|r| r.row == range.row) {
            existing.start_col = existing.start_col.min(range.start_col);
            existing.end_col = existing.end_col.max(range.end_col);
        } else {
            combined.push(range);
        }
    }
}

fn merge_dirty_ranges(combined: &mut Vec<DirtyRange>, base: &[DirtyRange], extra: Vec<DirtyRange>) {
    combined.clear();
    combined.extend_from_slice(base);
    extend_merged_dirty_ranges(combined, extra);
}

/// Merges occupied rows into draw bands, skipping leading/trailing blank rows
/// and interior blank gaps of at least 4 consecutive empty rows.
pub(super) fn compute_active_row_bands(row_glyph_counts: &[u16]) -> Vec<(usize, usize)> {
    const MIN_SPLIT_GAP: usize = 4;
    let mut bands = Vec::new();
    let mut row = 0usize;
    while row < row_glyph_counts.len() {
        while row < row_glyph_counts.len() && row_glyph_counts[row] == 0 {
            row += 1;
        }
        if row >= row_glyph_counts.len() {
            break;
        }
        let start = row;
        let mut end = row + 1;
        row += 1;
        while row < row_glyph_counts.len() {
            if row_glyph_counts[row] > 0 {
                end = row + 1;
                row += 1;
            } else {
                let gap_start = row;
                while row < row_glyph_counts.len() && row_glyph_counts[row] == 0 {
                    row += 1;
                }
                if row < row_glyph_counts.len() && row - gap_start < MIN_SPLIT_GAP {
                    end = row + 1;
                    row += 1;
                } else {
                    break;
                }
            }
        }
        bands.push((start, end));
    }
    bands
}

pub(super) fn ordinary_glyph_instance(
    glyph: &harbor_text::AtlasGlyph,
    cell_x: f32,
    baseline: f32,
    color: [f32; 4],
) -> TexturedInstance {
    let glyph_left = cell_x + glyph.bearing_x as f32;
    let glyph_bottom = baseline - glyph.bearing_y as f32;
    let glyph_top = glyph_bottom - glyph.height as f32;
    let glyph_right = glyph_left + glyph.width as f32;

    TexturedInstance::from_local_rect(
        glyph_left,
        glyph_top,
        glyph_right,
        glyph_bottom,
        [glyph.uv.left, glyph.uv.top, glyph.uv.right, glyph.uv.bottom],
        color,
    )
}

pub(super) struct TextPassContext<'a> {
    pub(super) metrics: &'a TextMetrics,
    pub(super) palette: &'a Palette,
    pub(super) selection: Option<crate::render::selection::VisibleSelection>,
    pub(super) block_cursor: Option<crate::render::cursor::BlockCursorCover>,
    pub(super) sequences: &'a crate::render::sequence::SequenceLayer,
    pub(super) preedit_spans: &'a [crate::layout::PreeditSpan],
    pub(super) atlas: &'a GlyphAtlas,
    pub(super) snap: &'a TerminalSnapshot,
    pub(super) viewport: &'a RenderViewport,
}

/// GPU atlas upload decision derived from a CPU [`harbor_text::RasterizeResult`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum AtlasGpuSync {
    /// No new tiles — skip upload.
    None,
    /// Ordinary additions — upload only new glyph tiles.
    Incremental,
    /// Eviction repack — full texture upload and vertex rebuild.
    FullWithVertexRebuild,
}

pub(super) fn atlas_gpu_sync(result: &harbor_text::RasterizeResult) -> AtlasGpuSync {
    if result.new_keys.is_empty() {
        AtlasGpuSync::None
    } else if result.evicted {
        AtlasGpuSync::FullWithVertexRebuild
    } else {
        AtlasGpuSync::Incremental
    }
}
