//! Whole-unit terminal projection, fitted geometry and lazy GPU composition.
use super::{
    color_atlas::ColorAtlas,
    gpu::{self, ColoredVertex, TerminalGpuAccess, TexturedVertex, VertexBuffer},
    selection::VisibleSelection,
    text::effective_glyph_color,
};
use crate::model::{Cell, TerminalSnapshot};
use crate::{CellAttrs, RenderViewport};
use harbor_config::Palette;
use harbor_text::{
    FontBook, FontSize, GlyphAtlas, PresentationIntent, SEQUENCE_MAX_UTF16, SequenceRequest,
    SequenceStyle, TileBounds, UnitKind, classify_unit,
};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(test)]
mod allocation_tests;
/// Classify source, never width. ASCII ordinary cells need no allocated String.
pub(super) fn emoji_candidate(cell: &Cell) -> bool {
    if cell.wide_continuation || cell.isolated_mark || cell.attrs.contains(CellAttrs::CONCEAL) {
        return false;
    }
    if cell.ch.is_ascii() && cell.suffix().is_empty() {
        return false;
    }
    let mut encoded = [0; 4];
    let first = cell.ch.encode_utf8(&mut encoded);
    let suffix = cell.suffix();
    if suffix.is_empty() {
        classify_unit(first, PresentationIntent::Auto) == UnitKind::Emoji
    } else {
        // Classification depends on the lead and selector/join/keycap presence.
        // Inspect the complete suffix without copying an arbitrarily long source.
        let mut source = [0u8; 16];
        let mut len = first.len();
        source[..len].copy_from_slice(first.as_bytes());
        for marker in ['\u{fe0e}', '\u{fe0f}', '\u{200d}', '\u{20e3}'] {
            if suffix.contains(marker) {
                len += marker.encode_utf8(&mut source[len..]).len();
            }
        }
        classify_unit(
            std::str::from_utf8(&source[..len]).unwrap(),
            PresentationIntent::Auto,
        ) == UnitKind::Emoji
    }
}

/// Uniform downscale, retain native origin/bearings when they fit, translate ink
/// back inside the assigned cell, then final-clip and correct UVs. No advance.
pub(super) fn fitted_quad(
    bounds: TileBounds,
    uv: [f32; 4],
    cell: [f32; 4],
    surface: (f32, f32),
    color: [f32; 4],
) -> Option<[TexturedVertex; 6]> {
    let [cx, cy, cw, ch] = cell;
    if bounds.width == 0 || bounds.height == 0 || cw <= 0.0 || ch <= 0.0 {
        return None;
    }
    let scale = (cw / bounds.width as f32)
        .min(ch / bounds.height as f32)
        .min(1.0);
    let (w, h) = (bounds.width as f32 * scale, bounds.height as f32 * scale);
    let left = (cx + bounds.left as f32 * scale).clamp(cx, (cx + cw - w).max(cx));
    let top = (cy + bounds.top as f32 * scale).clamp(cy, (cy + ch - h).max(cy));
    let right = left + w;
    let bottom = top + h;
    let [l, t, r, b] = [
        left.max(cx),
        top.max(cy),
        right.min(cx + cw),
        bottom.min(cy + ch),
    ];
    if l >= r || t >= b {
        return None;
    }
    let u = |x: f32| uv[0] + (uv[2] - uv[0]) * (x - left) / w;
    let v = |y: f32| uv[1] + (uv[3] - uv[1]) * (y - top) / h;
    Some(TexturedVertex::from_pixel_rect(
        l,
        t,
        r,
        b,
        u(l),
        v(t),
        u(r),
        v(b),
        color,
        surface.0,
        surface.1,
    ))
}

fn usable_scalar(atlas: &GlyphAtlas, ch: char) -> bool {
    atlas.glyph_by_char(ch).is_some_and(|g| {
        g.width > 0
            && g.height > 0
            && (0..g.height).any(|row| {
                let start = ((g.atlas_y + row) * atlas.side() + g.atlas_x) as usize;
                atlas.pixels()[start..start + g.width as usize]
                    .iter()
                    .any(|&a| a != 0)
            })
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Resolved {
    Tile(TileBounds, u32, u32),
    Scalar,
    Missing,
}

struct Candidate {
    col: usize,
    ch: char,
    width: u8,
    color: [f32; 4],
    request: Option<SequenceRequest>,
    resolved: Option<Resolved>,
}

impl Candidate {
    fn same_request(&self, col: usize, cell: &Cell, color: [f32; 4]) -> bool {
        self.col == col
            && self.ch == cell.ch
            && self.color == color
            && self.request.as_ref().map_or_else(
                || {
                    cell.ch.len_utf16() + cell.suffix().chars().map(char::len_utf16).sum::<usize>()
                        > SEQUENCE_MAX_UTF16
                },
                |r| {
                    let mut encoded = [0; 4];
                    r.source
                        .strip_prefix(cell.ch.encode_utf8(&mut encoded) as &str)
                        == Some(cell.suffix())
                        && r.style.bold == cell.attrs.contains(CellAttrs::BOLD)
                        && r.style.italic == cell.attrs.contains(CellAttrs::ITALIC)
                },
            )
    }

    fn tile(&self, atlas: &ColorAtlas) -> Option<Resolved> {
        self.request
            .as_ref()
            .and_then(|r| atlas.entries.get(r))
            .filter(|e| matches!(e.outcome, super::color_atlas::CachedOutcome::Complete(_)))
            .and_then(|e| e.tile.as_ref().zip(e.placement))
            .map(|(tile, p)| Resolved::Tile(tile.bounds, p.x, p.y))
    }
}

#[derive(Default)]
struct SequenceRow {
    cells: Vec<Candidate>,
    vertices: Vec<TexturedVertex>,
    missing: Vec<ColoredVertex>,
    suppressed: HashSet<usize>,
    quads: Option<VertexBuffer<TexturedVertex>>,
    cues: Option<VertexBuffer<ColoredVertex>>,
}

#[derive(Clone, PartialEq)]
struct ProjectionKey {
    rows: usize,
    cols: usize,
    viewport: RenderViewport,
    palette: Palette,
    scale: f32,
    generation: harbor_text::PresentationGeneration,
}
/// At most one viewport's flags/lookups and one row's construction scratch.
/// Cleared at use and reset on grid changes; keys never accumulate across frames.
#[derive(Default)]
struct SequenceScratch {
    touched: Vec<bool>,
    cells: Vec<Candidate>,
    vertices: Vec<TexturedVertex>,
    missing: Vec<ColoredVertex>,
    suppressed: HashSet<usize>,
    usability: HashMap<char, bool>,
}

static NEXT_SEQUENCE_OWNER: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
pub(super) struct SharedColorAtlas {
    pub atlas: ColorAtlas,
    pub gpu: Option<ColorGpu>,
}

pub(super) struct SequenceLayer {
    owner_id: u64,
    pub color: Rc<RefCell<SharedColorAtlas>>,
    last_color_revision: u64,
    pub emoji_cells: HashSet<usize>,
    pub tile_cells: HashSet<usize>,
    rows: Vec<SequenceRow>,
    key: Option<ProjectionKey>,
    scratch: SequenceScratch,
    missing: Option<MissingGpu>,
    colored_pipeline: Option<Arc<wgpu::RenderPipeline>>,
    selection: Option<VisibleSelection>,
}

impl Default for SequenceLayer {
    fn default() -> Self {
        Self {
            owner_id: NEXT_SEQUENCE_OWNER.fetch_add(1, Ordering::Relaxed),
            color: Rc::new(RefCell::new(SharedColorAtlas::default())),
            last_color_revision: 0,
            emoji_cells: HashSet::new(),
            tile_cells: HashSet::new(),
            rows: Vec::new(),
            key: None,
            scratch: SequenceScratch::default(),
            missing: None,
            colored_pipeline: None,
            selection: None,
        }
    }
}

impl Drop for SequenceLayer {
    fn drop(&mut self) {
        self.color.borrow_mut().atlas.release_owner(self.owner_id);
    }
}

impl SequenceLayer {
    pub(super) fn new_shared(
        color: Rc<RefCell<SharedColorAtlas>>,
        colored_pipeline: Arc<wgpu::RenderPipeline>,
    ) -> Self {
        let last_color_revision = color.borrow().atlas.revision;
        Self {
            owner_id: NEXT_SEQUENCE_OWNER.fetch_add(1, Ordering::Relaxed),
            color,
            last_color_revision,
            emoji_cells: HashSet::new(),
            tile_cells: HashSet::new(),
            rows: Vec::new(),
            key: None,
            scratch: SequenceScratch::default(),
            missing: None,
            colored_pipeline: Some(colored_pipeline),
            selection: None,
        }
    }

    pub(super) fn set_selection(&mut self, selection: Option<VisibleSelection>) {
        self.selection = selection;
    }

    #[cfg(test)]
    pub(super) fn sync_atlas_for_test<'a>(
        &mut self,
        requests: impl IntoIterator<Item = &'a SequenceRequest>,
        generation: harbor_text::PresentationGeneration,
        present: impl FnMut(&SequenceRequest) -> harbor_text::SequencePresentation,
    ) -> super::color_atlas::AtlasChanges {
        self.color
            .borrow_mut()
            .atlas
            .sync_owner(self.owner_id, requests, generation, present)
    }
}

#[cfg(test)]
fn sequence_request(
    cell: &Cell,
    fonts: &FontBook,
    palette: &Palette,
    scale: f32,
) -> Option<SequenceRequest> {
    sequence_request_with_selection(cell, fonts, palette, scale, false)
}

fn sequence_request_with_selection(
    cell: &Cell,
    fonts: &FontBook,
    palette: &Palette,
    scale: f32,
    selected: bool,
) -> Option<SequenceRequest> {
    if cell.ch.len_utf16() + cell.suffix().chars().map(char::len_utf16).sum::<usize>()
        > SEQUENCE_MAX_UTF16
    {
        return None;
    }
    // Font size is physical pixels; convert to DIP without scaling it twice.
    let mut request = SequenceRequest::new(
        cell.raw_text(),
        FontSize::new(fonts.size() / scale).unwrap(),
        FontSize::new(96.0 * scale).unwrap(),
    );
    request.style = SequenceStyle {
        bold: cell.attrs.contains(CellAttrs::BOLD),
        italic: cell.attrs.contains(CellAttrs::ITALIC),
    };
    request.foreground = effective_glyph_color(palette, cell.fg, cell.bg, cell.attrs, selected)
        .map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
    Some(request)
}

impl SequenceLayer {
    #[cfg(test)]
    pub fn atlas_generation_changed(&self, fonts: &FontBook) -> bool {
        self.key
            .as_ref()
            .is_none_or(|k| k.generation != fonts.presentation_generation())
    }
    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    fn prepare(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        fonts: &FontBook,
        scalar: &GlyphAtlas,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
        palette: &Palette,
        scale: f32,
    ) {
        self.prepare_with_dirty(
            gpu,
            fonts,
            scalar,
            snap,
            viewport,
            palette,
            scale,
            &[],
            true,
            true,
        );
    }

    /// Content damage is borrowed, never consumed. Returns extra scalar suppression damage.
    #[allow(clippy::too_many_arguments)]
    pub fn prepare_with_dirty(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        fonts: &FontBook,
        scalar: &GlyphAtlas,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
        palette: &Palette,
        scale: f32,
        dirty: &[crate::model::DirtyRange],
        force_full: bool,
        scalar_changed: bool,
    ) -> Vec<crate::model::DirtyRange> {
        #[cfg(test)]
        {
            super::observations::reset_sequence();
        }
        let key = ProjectionKey {
            rows: snap.rows,
            cols: snap.cols,
            viewport: *viewport,
            palette: *palette,
            scale,
            generation: fonts.presentation_generation(),
        };
        let color_rev_changed = self.last_color_revision != self.color.borrow().atlas.revision;
        let full = force_full || self.key.as_ref() != Some(&key) || color_rev_changed;
        if !full && dirty.is_empty() && !scalar_changed {
            return Vec::new();
        }
        if self.rows.len() != snap.rows || self.key.as_ref().is_some_and(|k| k.cols != snap.cols) {
            self.rows = (0..snap.rows).map(|_| SequenceRow::default()).collect();
            self.emoji_cells = HashSet::new();
            self.tile_cells = HashSet::new();
            self.scratch = SequenceScratch::default();
        }
        let scratch = &mut self.scratch;
        let touched = &mut scratch.touched;
        touched.resize(snap.rows, false);
        touched.fill(full);
        for range in dirty {
            if range.start_col < range.end_col && range.row < snap.rows {
                touched[range.row] = true;
            }
        }
        for (row, changed) in touched.iter_mut().enumerate() {
            if !*changed {
                continue;
            }
            let retained = &mut self.rows[row];
            let cells = &mut scratch.cells;
            cells.clear();
            let mut same = !full;
            for col in 0..snap.cols {
                #[cfg(test)]
                {
                    super::observations::record_sequence(|work| work.classified_cells += 1);
                }
                let cell = snap.cell(row, col);
                if emoji_candidate(cell) {
                    let selected = self
                        .selection
                        .is_some_and(|selection| selection.contains(row, col));
                    let color =
                        effective_glyph_color(palette, cell.fg, cell.bg, cell.attrs, selected);
                    let old = retained.cells.get_mut(cells.len());
                    let reuse = !full
                        && old
                            .as_ref()
                            .is_some_and(|c| c.same_request(col, cell, color));
                    same &= reuse && old.as_ref().is_some_and(|c| c.width == cell.grid_width());
                    let (request, resolved) = if reuse {
                        let old = old.unwrap();
                        (old.request.take(), old.resolved)
                    } else {
                        (
                            sequence_request_with_selection(cell, fonts, palette, scale, selected),
                            None,
                        )
                    };
                    cells.push(Candidate {
                        col,
                        ch: cell.ch,
                        width: cell.grid_width(),
                        color,
                        request,
                        resolved,
                    });
                }
            }
            same &= cells.len() == retained.cells.len();
            *changed = full || !same;
            if !same {
                for cell in &retained.cells {
                    self.emoji_cells.remove(&(row * snap.cols + cell.col));
                }
                for cell in cells.iter() {
                    self.emoji_cells.insert(row * snap.cols + cell.col);
                }
            }
            std::mem::swap(&mut retained.cells, cells);
            cells.clear();
        }
        // Pending damage can be replayed before acknowledgement. Identical
        // candidates keep both resolved dependencies and geometry in that case.
        if !full && !scalar_changed && !touched.iter().any(|&row| row) {
            return Vec::new();
        }
        // Only retained candidates are visited here, not every snapshot cell. Keep
        // row-major admission deterministic, including promotion after overflow.
        let mut shared_color_guard = self.color.borrow_mut();
        let requests = self
            .rows
            .iter()
            .flat_map(|r| &r.cells)
            .filter_map(|c| c.request.as_ref());
        let changes =
            shared_color_guard
                .atlas
                .sync_owner(self.owner_id, requests, key.generation, |r| {
                    (*fonts.present_sequence(r)).clone()
                });
        let atlas_repacked = changes.full || color_rev_changed;
        let color_side = shared_color_guard.atlas.side() as f32;
        let mut scalar_damage = Vec::new();
        scratch.usability.clear();
        for (row, retained) in self.rows.iter_mut().enumerate() {
            if !touched[row]
                && !scalar_changed
                && !atlas_repacked
                && !retained.cells.iter().any(|c| {
                    let tile = c.tile(&shared_color_guard.atlas);
                    if matches!(c.resolved, Some(Resolved::Tile(..))) {
                        c.resolved != tile
                    } else {
                        tile.is_some()
                    }
                })
            {
                continue;
            }
            if retained.cells.is_empty()
                && retained.vertices.is_empty()
                && retained.missing.is_empty()
            {
                continue;
            }
            let mut rebuild = touched[row] || atlas_repacked;
            for candidate in &mut retained.cells {
                let cell = snap.cell(row, candidate.col);
                let resolved = if let Some(tile) = candidate.tile(&shared_color_guard.atlas) {
                    tile
                } else if *scratch
                    .usability
                    .entry(cell.ch)
                    .or_insert_with(|| usable_scalar(scalar, cell.ch))
                {
                    Resolved::Scalar
                } else {
                    Resolved::Missing
                };
                rebuild |= candidate.resolved != Some(resolved);
                candidate.resolved = Some(resolved);
            }
            if !rebuild {
                continue;
            }
            #[cfg(test)]
            {
                super::observations::record_sequence(|work| work.built_rows.push(row));
            }
            std::mem::swap(&mut scratch.suppressed, &mut retained.suppressed);
            retained.suppressed.clear();
            let old_suppression = &scratch.suppressed;
            for idx in old_suppression {
                self.tile_cells.remove(idx);
            }
            let vertices = &mut scratch.vertices;
            let missing = &mut scratch.missing;
            vertices.clear();
            missing.clear();
            for candidate in &retained.cells {
                let col = candidate.col;
                let idx = row * snap.cols + col;
                let cell = snap.cell(row, col);
                let (x, y) = viewport.cell_pos(row, col);
                let width = usize::from(cell.grid_width()).min(snap.cols - col) as f32
                    * viewport.cell_width;
                let rect = [x, y, width, viewport.line_height];
                if let Some(Resolved::Tile(bounds, px, py)) = candidate.resolved {
                    let uv = [
                        px as f32 / color_side,
                        py as f32 / color_side,
                        (px + bounds.width) as f32 / color_side,
                        (py + bounds.height) as f32 / color_side,
                    ];
                    if let Some(quad) =
                        fitted_quad(bounds, uv, rect, viewport.surface_dimensions(), [1.0; 4])
                    {
                        vertices.extend(quad);
                        self.tile_cells.insert(idx);
                        retained.suppressed.insert(idx);
                        continue;
                    }
                }
                // A complete tile which cannot fit retains the previous fallback policy.
                if candidate.resolved == Some(Resolved::Missing)
                    || matches!(candidate.resolved, Some(Resolved::Tile(..)))
                        && !usable_scalar(scalar, cell.ch)
                {
                    self.tile_cells.insert(idx);
                    retained.suppressed.insert(idx);
                    let selected = self
                        .selection
                        .is_some_and(|selection| selection.contains(row, col));
                    append_missing_cue(
                        missing,
                        rect,
                        viewport.surface_dimensions(),
                        effective_glyph_color(palette, cell.fg, cell.bg, cell.attrs, selected),
                    );
                }
            }
            // Placement-only changes never invalidate unrelated scalar rows.
            let suppression_changed = old_suppression
                .iter()
                .any(|idx| !self.tile_cells.contains(idx))
                || retained.cells.iter().any(|c| {
                    let idx = row * snap.cols + c.col;
                    self.tile_cells.contains(&idx) && !old_suppression.contains(&idx)
                });
            if suppression_changed {
                scalar_damage.push(crate::model::DirtyRange {
                    row,
                    start_col: 0,
                    end_col: snap.cols,
                });
            }
            let tile_bytes =
                gpu::update_row_buffer(gpu, &mut retained.quads, &mut retained.vertices, vertices);
            let cue_bytes =
                gpu::update_row_buffer(gpu, &mut retained.cues, &mut retained.missing, missing);
            #[cfg(test)]
            if tile_bytes + cue_bytes > 0 {
                super::observations::record_sequence(|work| {
                    work.writes.push((row, tile_bytes, cue_bytes))
                });
            }
            #[cfg(not(test))]
            let _ = (tile_bytes, cue_bytes);
        }
        let shared_color = &mut *shared_color_guard;
        if self.rows.iter().any(|r| !r.vertices.is_empty()) && shared_color.gpu.is_none() {
            let gpu_atlas = ColorGpu::new(gpu, &shared_color.atlas);
            // The texture may have accumulated tiles before its first visible quad.
            if !shared_color.atlas.pixels.is_empty() {
                gpu_atlas.upload_full(gpu, &shared_color.atlas);
                #[cfg(test)]
                {
                    super::observations::record_sequence(|work| {
                        work.texture_bytes += shared_color.atlas.pixels.len()
                    });
                }
            }
            shared_color.gpu = Some(gpu_atlas);
        } else if let Some(color) = &mut shared_color.gpu {
            if (changes.full || color.side != shared_color.atlas.side())
                && !shared_color.atlas.pixels.is_empty()
            {
                color.sync_full(gpu, &shared_color.atlas);
                #[cfg(test)]
                {
                    super::observations::record_sequence(|work| {
                        work.texture_bytes += shared_color.atlas.pixels.len()
                    });
                }
            } else {
                for request in &changes.added {
                    color.upload_tile(gpu, &shared_color.atlas, request);
                    #[cfg(test)]
                    {
                        super::observations::record_sequence(|work| {
                            work.texture_bytes += shared_color.atlas.entries[request]
                                .tile
                                .as_ref()
                                .unwrap()
                                .rgba
                                .len();
                        });
                    }
                }
            }
        }
        self.last_color_revision = shared_color.atlas.revision;
        drop(shared_color_guard);
        if self.rows.iter().any(|r| !r.missing.is_empty()) && self.missing.is_none() {
            self.missing = Some(MissingGpu::new(gpu, self.colored_pipeline.clone()));
        }
        self.key = Some(key);
        scalar_damage
    }

    pub fn draw(&self, pass: &mut wgpu::RenderPass) {
        let shared_color = self.color.borrow();
        if let Some(color) = &shared_color.gpu {
            for row in &self.rows {
                if let Some(quads) = &row.quads {
                    quads.draw(pass, &color.pipeline, Some(&color.bind_group));
                }
            }
        }
        drop(shared_color);
        if let Some(cue) = &self.missing {
            for row in &self.rows {
                if let Some(quads) = &row.cues {
                    quads.draw(pass, &cue.pipeline, None);
                }
            }
        }
    }
}

fn append_missing_cue(
    vertices: &mut Vec<ColoredVertex>,
    rect: [f32; 4],
    surface: (f32, f32),
    color: [f32; 4],
) {
    let [x, y, w, h] = rect;
    let inset = (w.min(h) * 0.15).min(2.0);
    let (l, t, r, b) = (x + inset, y + inset, x + w - inset, y + h - inset);
    let stroke = 1.0_f32.min((r - l) * 0.5).min((b - t) * 0.5);
    for [l, t, r, b] in [
        [l, t, r, t + stroke],
        [l, b - stroke, r, b],
        [l, t + stroke, l + stroke, b - stroke],
        [r - stroke, t + stroke, r, b - stroke],
    ] {
        vertices.extend(ColoredVertex::from_pixel_rect(
            l, t, r, b, color, surface.0, surface.1,
        ));
    }
}

const COLOR_SHADER: &str = r#"
struct In { @location(0) position: vec2<f32>, @location(1) uv: vec2<f32>, @location(2) color: vec4<f32> }
struct Out { @builtin(position) position: vec4<f32>, @location(0) uv: vec2<f32> }
@group(0) @binding(0) var atlas: texture_2d<f32>;
@group(0) @binding(1) var atlas_sampler: sampler;
@vertex fn vs_main(i: In) -> Out { var o: Out; o.position = vec4<f32>(i.position, 0.0, 1.0); o.uv = i.uv; return o; }
@fragment fn fs_main(i: Out) -> @location(0) vec4<f32> { return textureSample(atlas, atlas_sampler, i.uv); }
"#;

pub(super) struct ColorGpu {
    pub texture: wgpu::Texture,
    sampler: wgpu::Sampler,
    bind_group_layout: wgpu::BindGroupLayout,
    bind_group: wgpu::BindGroup,
    pipeline: wgpu::RenderPipeline,
    side: u32,
}
impl ColorGpu {
    fn create_texture_and_bind_group(
        device: &wgpu::Device,
        layout: &wgpu::BindGroupLayout,
        sampler: &wgpu::Sampler,
        side: u32,
    ) -> (wgpu::Texture, wgpu::BindGroup) {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("terminal color atlas"),
            size: wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            // PresentationTile provides linear-light premultiplied RGBA8, so upload as Rgba8Unorm.
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("terminal color atlas"),
            layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&view),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::Sampler(sampler),
                },
            ],
        });
        (texture, bind_group)
    }

    fn new(gpu: TerminalGpuAccess<'_>, atlas: &ColorAtlas) -> Self {
        let device = gpu.device();
        let side = atlas.side();
        let layout = gpu::create_texture_bind_group_layout(device);
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let (texture, bind_group) =
            Self::create_texture_and_bind_group(device, &layout, &sampler, side);
        let pipeline = gpu::textured_pipeline(
            device,
            gpu.format(),
            &layout,
            COLOR_SHADER,
            "fs_main",
            wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING,
            "terminal textured pipeline",
        );
        Self {
            texture,
            sampler,
            bind_group_layout: layout,
            bind_group,
            pipeline,
            side,
        }
    }

    fn sync_full(&mut self, gpu: TerminalGpuAccess<'_>, atlas: &ColorAtlas) {
        let side = atlas.side();
        if self.side != side {
            let (texture, bind_group) = Self::create_texture_and_bind_group(
                gpu.device(),
                &self.bind_group_layout,
                &self.sampler,
                side,
            );
            self.texture = texture;
            self.bind_group = bind_group;
            self.side = side;
        }
        self.upload_full(gpu, atlas);
    }

    fn upload_full(&self, gpu: TerminalGpuAccess<'_>, atlas: &ColorAtlas) {
        let side = atlas.side();
        gpu.queue().write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &atlas.pixels,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(side * 4),
                rows_per_image: Some(side),
            },
            wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
        );
    }
    fn upload_tile(
        &self,
        gpu: TerminalGpuAccess<'_>,
        atlas: &ColorAtlas,
        request: &SequenceRequest,
    ) {
        let entry = &atlas.entries[request];
        let (Some(tile), Some(p)) = (&entry.tile, entry.placement) else {
            return;
        };
        gpu.queue().write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.texture,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: p.x,
                    y: p.y,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            &tile.rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(tile.bounds.width * 4),
                rows_per_image: Some(tile.bounds.height),
            },
            wgpu::Extent3d {
                width: tile.bounds.width,
                height: tile.bounds.height,
                depth_or_array_layers: 1,
            },
        );
    }
}
struct MissingGpu {
    pipeline: Arc<wgpu::RenderPipeline>,
}
impl MissingGpu {
    fn new(gpu: TerminalGpuAccess<'_>, pipeline: Option<Arc<wgpu::RenderPipeline>>) -> Self {
        Self {
            pipeline: pipeline.unwrap_or_else(|| {
                Arc::new(gpu::create_colored_quad_pipeline(
                    gpu.device(),
                    gpu.format(),
                    "emoji missing cue",
                ))
            }),
        }
    }
}

#[cfg(test)]
mod tests;
