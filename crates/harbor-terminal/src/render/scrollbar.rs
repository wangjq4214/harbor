use crate::model::TerminalSnapshot;
use crate::types::{CommandMarkKind, ScrollbarCommandMark};
use std::sync::Arc;
use wgpu::util::DeviceExt;

use harbor_config::{Palette, SCROLLBAR_BORDER_RADIUS, SCROLLBAR_COLOR};

use super::gpu::{self, PackedColoredVertex, TerminalGpuAccess};
use crate::render::RenderViewport;
use crate::scrollbar_geometry::compute_mark_rect;

// ── Scrollbar uniform ─────────────────────────────────────────────────────────

/// Uniform buffer data for scrollbar rounded-rect SDF in the fragment shader.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct ScrollbarUniform {
    /// (left, top, right, bottom) of the thumb rectangle in pixel coordinates.
    rect: [f32; 4],
    /// Corner radius in pixels.
    corner_radius: f32,
    _padding: [f32; 3],
}

// ── Scrollbar shader ─────────────────────────────────────────────────────────

/// Renders a per-vertex color quad, then masks to a rounded rectangle via SDF.
const SCROLLBAR_SHADER: &str = r#"
struct Uniform {
    rect: vec4<f32>,
    corner_radius: f32,
}

@group(0) @binding(0) var<uniform> u: Uniform;

struct VertexInput {
    @location(0) position: vec2<f32>,
    @location(1) color: vec4<f32>,
}

struct Varyings {
    @builtin(position) position: vec4<f32>,
    @location(0) @interpolate(flat) color: vec4<f32>,
}

fn srgb_to_linear(v: vec3<f32>) -> vec3<f32> {
    let clamped = max(v, vec3<f32>(0.0));
    return select(
        clamped / 12.92,
        pow((clamped + 0.055) / 1.055, vec3<f32>(2.4)),
        clamped > vec3<f32>(0.04045),
    );
}

@vertex
fn vs_main(in: VertexInput) -> Varyings {
    var out: Varyings;
    out.position = vec4<f32>(in.position, 0.0, 1.0);
    out.color = in.color;
    return out;
}

@vertex
fn vs_main_srgb(in: VertexInput) -> Varyings {
    var out: Varyings;
    out.position = vec4<f32>(in.position, 0.0, 1.0);
    out.color = vec4<f32>(srgb_to_linear(in.color.rgb), in.color.a);
    return out;
}

fn scrollbar_alpha(in: Varyings) -> f32 {
    // Rounded-rectangle signed-distance field in pixel space.
    let pos = in.position.xy;
    let center = (u.rect.xy + u.rect.zw) * 0.5;
    let half_size = (u.rect.zw - u.rect.xy) * 0.5 - vec2<f32>(u.corner_radius);

    let d = abs(pos - center) - half_size;
    let dist = length(max(d, vec2<f32>(0.0))) + min(max(d.x, d.y), 0.0) - u.corner_radius;

    // Smooth anti-aliased edge over 1 pixel boundary.
    return 1.0 - smoothstep(-0.5, 0.5, dist);
}

@fragment
fn fs_main(in: Varyings) -> @location(0) vec4<f32> {
    let clip_alpha = rounded_clip_alpha(in.position.xy);
    if clip_alpha <= 0.0 {
        discard;
    }
    return vec4<f32>(in.color.rgb, in.color.a * scrollbar_alpha(in) * clip_alpha);
}
"#;

// ── Helper functions (testable without GPU handles) ──────────────────────────
// Geometry lives with the GPU-free pointer interaction boundary.
pub use crate::scrollbar_geometry::compute_thumb_rect;

/// Builds quad vertices for the scrollbar thumb.
fn build_vertices(rect: Option<[f32; 4]>, viewport: &RenderViewport) -> [PackedColoredVertex; 6] {
    let (surf_w, surf_h) = viewport.surface_dimensions();
    match rect {
        Some([left, top, right, bottom]) => PackedColoredVertex::from_pixel_rect(
            left,
            top,
            right,
            bottom,
            SCROLLBAR_COLOR,
            surf_w,
            surf_h,
        ),
        None => [PackedColoredVertex::default(); 6],
    }
}

/// Builds flat quad vertices for OSC 133 scrollbar marks.
///
/// Pass marks are emitted before fail marks so failures render on top when dense marks overlap.
fn build_mark_vertices(
    snap: &TerminalSnapshot,
    marks: &[ScrollbarCommandMark],
    pass_color: [f32; 4],
    fail_color: [f32; 4],
    viewport: &RenderViewport,
) -> Vec<PackedColoredVertex> {
    if snap.is_alt || snap.scroll_count == 0 || marks.is_empty() {
        return Vec::new();
    }
    let (surf_w, surf_h) = viewport.surface_dimensions();
    let mut vertices = Vec::with_capacity(marks.len().saturating_mul(6));
    for (target_kind, color) in [
        (CommandMarkKind::Pass, pass_color),
        (CommandMarkKind::Fail, fail_color),
    ] {
        for mark in marks {
            if mark.kind != target_kind {
                continue;
            }
            if let Some([left, top, right, bottom]) =
                compute_mark_rect(snap, viewport, mark.generation)
            {
                vertices.extend_from_slice(&PackedColoredVertex::from_pixel_rect(
                    left, top, right, bottom, color, surf_w, surf_h,
                ));
            }
        }
    }
    vertices
}

fn color_bits(color: [f32; 4]) -> [u32; 4] {
    color.map(f32::to_bits)
}

/// Computes the uniform data for the scrollbar shader.
fn compute_uniform(rect: Option<[f32; 4]>, scale_factor: f32) -> ScrollbarUniform {
    ScrollbarUniform {
        rect: rect.unwrap_or([0.0; 4]),
        corner_radius: SCROLLBAR_BORDER_RADIUS * scale_factor,
        _padding: [0.0; 3],
    }
}

// ── Scrollbar ─────────────────────────────────────────────────────────────────

/// Cached identity for whether scrollbar vertex/uniform uploads can be skipped.
///
/// Changing any field forces a rebuild of the thumb vertices, mark vertices, and SDF uniform.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ScrollbarUploadKey {
    /// Visible grid row count from the terminal snapshot.
    rows: usize,
    /// Number of rows in scrollback (affects thumb height and presence).
    scroll_count: usize,
    /// How far the view is scrolled into scrollback (affects thumb Y).
    view_offset: usize,
    /// Oldest retained generation (affects mark projection on the track).
    history_start: u64,
    /// Alt-screen flag; scrollbar is hidden while true.
    is_alt: bool,
    /// Allocation origin X in pixels, stored as `f32::to_bits`.
    allocation_origin_x_bits: u32,
    /// Allocation origin Y in pixels, stored as `f32::to_bits`.
    allocation_origin_y_bits: u32,
    /// Allocation width in physical pixels (track sits on its right edge).
    allocation_width: u32,
    /// Allocation height in physical pixels (track spans this height).
    allocation_height: u32,
    /// Track padding in pixels, stored as `f32::to_bits`.
    padding_bits: u32,
    /// Display scale factor governing thumb/margin/radius scaling, stored as `f32::to_bits`.
    scale_factor_bits: u32,
    /// Full surface width in physical pixels (NDC projection).
    surface_width: u32,
    /// Full surface height in physical pixels (NDC projection).
    surface_height: u32,
    /// Active theme ANSI green (`palette.normal[2]`) bits for pass marks.
    pass_color_bits: [u32; 4],
    /// Active theme ANSI red (`palette.normal[1]`) bits for fail marks.
    fail_color_bits: [u32; 4],
}

impl ScrollbarUploadKey {
    fn from_snapshot(snap: &TerminalSnapshot, palette: Palette, viewport: &RenderViewport) -> Self {
        Self {
            rows: snap.rows,
            scroll_count: snap.scroll_count,
            view_offset: snap.view_offset,
            history_start: snap.history_start,
            is_alt: snap.is_alt,
            allocation_origin_x_bits: viewport.allocation_origin.0.to_bits(),
            allocation_origin_y_bits: viewport.allocation_origin.1.to_bits(),
            allocation_width: viewport.allocation_size.0,
            allocation_height: viewport.allocation_size.1,
            padding_bits: viewport.padding.to_bits(),
            scale_factor_bits: viewport.effective_scale_factor().to_bits(),
            surface_width: viewport.surface_size.0,
            surface_height: viewport.surface_size.1,
            pass_color_bits: color_bits(palette.normal[2].components()),
            fail_color_bits: color_bits(palette.normal[1].components()),
        }
    }
}

/// Scrollbar component: renders a rounded-rectangle thumb and OSC 133 pass/fail marks on the right edge.
pub struct Scrollbar {
    pipeline: Arc<wgpu::RenderPipeline>,
    mark_pipeline: Arc<wgpu::RenderPipeline>,
    vertex_buffer: wgpu::Buffer,
    mark_vertex_buffer: wgpu::Buffer,
    mark_vertex_capacity: usize,
    mark_vertex_count: u32,
    uniform_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    /// Cached upload key including scroll state, viewport geometry, and mark palette colors.
    last_upload_key: ScrollbarUploadKey,
    /// Cached projected marks corresponding to `mark_vertex_buffer`.
    last_marks: Vec<ScrollbarCommandMark>,
    /// Whether the thumb is currently visible.
    visible: bool,
}

impl Scrollbar {
    pub fn new(
        gpu: TerminalGpuAccess<'_>,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
    ) -> Self {
        let pipeline = Self::create_shared_pipeline(gpu.device(), gpu.format());
        let mark_pipeline = Arc::new(gpu::create_colored_quad_pipeline(
            gpu.device(),
            gpu.format(),
            "scrollbar mark pipeline",
        ));
        Self::new_with_pipelines(gpu, pipeline, mark_pipeline, snap, viewport)
    }

    pub(super) fn create_shared_pipeline(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) -> Arc<wgpu::RenderPipeline> {
        Arc::new(Self::create_pipeline(device, format))
    }

    pub(super) fn new_with_pipelines(
        gpu: TerminalGpuAccess<'_>,
        pipeline: Arc<wgpu::RenderPipeline>,
        mark_pipeline: Arc<wgpu::RenderPipeline>,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
    ) -> Self {
        let rect = compute_thumb_rect(snap, viewport);
        let initial_vertices = build_vertices(rect, viewport);
        let vertex_buffer =
            gpu::create_packed_colored_vertex_buffer(gpu.device(), &initial_vertices);

        let initial_mark_vertices = [PackedColoredVertex::default(); 6];
        let mark_vertex_buffer =
            gpu::create_packed_colored_vertex_buffer(gpu.device(), &initial_mark_vertices);

        let initial_uniform = compute_uniform(rect, viewport.effective_scale_factor());
        let uniform_buffer = gpu
            .device()
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("scrollbar uniform buffer"),
                contents: bytemuck::bytes_of(&initial_uniform),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });

        let bind_group = Self::create_bind_group(gpu.device(), &pipeline, &uniform_buffer);

        Self {
            pipeline,
            mark_pipeline,
            vertex_buffer,
            mark_vertex_buffer,
            mark_vertex_capacity: initial_mark_vertices.len(),
            mark_vertex_count: 0,
            uniform_buffer,
            bind_group,
            last_upload_key: ScrollbarUploadKey::from_snapshot(snap, Palette::default(), viewport),
            last_marks: Vec::new(),
            visible: false,
        }
    }

    fn create_pipeline(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
        let full_source = format!("{}\n{SCROLLBAR_SHADER}", gpu::ROUNDED_CLIP_GROUP_1_WGSL);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scrollbar shader"),
            source: wgpu::ShaderSource::Wgsl(full_source.into()),
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("scrollbar bind group layout"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let viewport_layout = gpu::create_viewport_bind_group_layout(device);
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scrollbar pipeline layout"),
            bind_group_layouts: &[Some(&bind_group_layout), Some(&viewport_layout)],
            immediate_size: 0,
        });

        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("scrollbar pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some(if format.is_srgb() {
                    "vs_main_srgb"
                } else {
                    "vs_main"
                }),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(PackedColoredVertex::layout())],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        })
    }

    fn create_bind_group(
        device: &wgpu::Device,
        pipeline: &wgpu::RenderPipeline,
        uniform_buffer: &wgpu::Buffer,
    ) -> wgpu::BindGroup {
        let bind_group_layout = pipeline.get_bind_group_layout(0);
        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("scrollbar bind group"),
            layout: &bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        })
    }

    /// Shows the scrollbar.
    pub fn show(&mut self) {
        self.visible = true;
    }

    pub fn prepare(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: Option<&TerminalSnapshot>,
        viewport: &RenderViewport,
    ) {
        self.prepare_with_marks(gpu, snap, &[], Palette::default(), viewport);
    }

    pub fn prepare_with_marks(
        &mut self,
        gpu: TerminalGpuAccess<'_>,
        snap: Option<&TerminalSnapshot>,
        marks: &[ScrollbarCommandMark],
        palette: Palette,
        viewport: &RenderViewport,
    ) {
        let Some(snap) = snap else {
            self.visible = false;
            return;
        };
        self.visible = snap.scroll_count > 0 && !snap.is_alt;
        let key = ScrollbarUploadKey::from_snapshot(snap, palette, viewport);
        if self.last_upload_key == key && self.last_marks.as_slice() == marks {
            return;
        }
        self.last_upload_key = key;
        self.last_marks.clear();
        self.last_marks.extend_from_slice(marks);

        let rect = compute_thumb_rect(snap, viewport);
        let vertices = build_vertices(rect, viewport);
        gpu.write_buffer(&self.vertex_buffer, 0, bytemuck::cast_slice(&vertices));

        let uniform = compute_uniform(rect, viewport.effective_scale_factor());
        gpu.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniform));

        let mark_vertices = build_mark_vertices(
            snap,
            marks,
            palette.normal[2].components(),
            palette.normal[1].components(),
            viewport,
        );
        self.mark_vertex_count = mark_vertices.len() as u32;
        if !mark_vertices.is_empty() {
            if mark_vertices.len() > self.mark_vertex_capacity {
                self.mark_vertex_buffer =
                    gpu::create_packed_colored_vertex_buffer(gpu.device(), &mark_vertices);
                self.mark_vertex_capacity = mark_vertices.len();
            } else {
                gpu.write_buffer(
                    &self.mark_vertex_buffer,
                    0,
                    bytemuck::cast_slice(&mark_vertices),
                );
            }
        }
    }

    /// Draw the scrollbar pass/fail marks and thumb (no-op when hidden).
    pub(crate) fn draw_with_clip(&self, pass: &mut wgpu::RenderPass, clip_group: &wgpu::BindGroup) {
        if !self.visible {
            return;
        }
        if self.mark_vertex_count > 0 {
            pass.set_pipeline(&self.mark_pipeline);
            pass.set_bind_group(0, clip_group, &[]);
            pass.set_vertex_buffer(0, self.mark_vertex_buffer.slice(..));
            pass.draw(0..self.mark_vertex_count, 0..1);
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
        pass.set_bind_group(1, clip_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.draw(0..6, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Terminal;
    use crate::render::RenderViewport;
    use crate::scrollbar_geometry::{ScrollbarHit, hit_test, offset_for_thumb};
    use harbor_config::{SCROLLBAR_MARGIN, SCROLLBAR_WIDTH};

    fn full_surface_viewport(width: u32, height: u32) -> RenderViewport {
        RenderViewport::with_surface(10.0, 20.0, (width, height), (width, height))
    }

    #[test]
    fn scrollbar_hidden_in_alt_screen() {
        let mut terminal = Terminal::new_headless(24, 80);
        terminal.put_bytes(b"\x1b[?1049h");
        let snap = terminal.screen().terminal_snapshot();
        assert!(compute_thumb_rect(&snap, &full_surface_viewport(800, 600)).is_none());
    }

    #[test]
    fn scrollbar_hidden_when_no_scrollback() {
        let terminal = Terminal::new_headless(24, 80);
        let snap = terminal.screen().terminal_snapshot();
        assert!(compute_thumb_rect(&snap, &full_surface_viewport(800, 600)).is_none());
    }

    #[test]
    fn scrollbar_visible_when_scrollback_exists() {
        let mut terminal = Terminal::new_headless(2, 5);
        terminal.put_str("1\n2\n3\n");
        let snap = terminal.screen().terminal_snapshot();

        let rect = compute_thumb_rect(&snap, &full_surface_viewport(800, 600));
        assert!(
            rect.is_some(),
            "thumb rect should be present when scrollback > 0"
        );
        let [left, top, right, bottom] = rect.unwrap();
        assert!(right > left, "thumb width must be positive");
        assert!(bottom > top, "thumb height must be positive");
    }

    #[test]
    fn scrollbar_uses_allocation_origin_for_inset_regions() {
        let mut terminal = Terminal::new_headless(2, 5);
        terminal.put_str("1\n2\n3\n");
        let snap = terminal.screen().terminal_snapshot();

        let mut inset = RenderViewport::with_surface(10.0, 20.0, (400, 300), (800, 600));
        inset.allocation_origin = (100.0, 50.0);

        let [left, top, right, bottom] =
            compute_thumb_rect(&snap, &inset).expect("thumb should exist");
        assert!(
            (right - (100.0 + 400.0 - SCROLLBAR_MARGIN)).abs() < 0.01,
            "right edge follows allocation + width"
        );
        assert!(
            (left - (right - SCROLLBAR_WIDTH)).abs() < 0.01,
            "thumb width is SCROLLBAR_WIDTH"
        );
        assert!(top >= 50.0, "thumb stays below allocation origin y");
        assert!(
            bottom <= 50.0 + 300.0,
            "thumb stays within allocation height"
        );
    }

    #[test]
    fn should_hide_thumb_when_allocation_track_height_is_non_positive() {
        // Arrange: allocation height too small for padding on both edges.
        let mut terminal = Terminal::new_headless(2, 5);
        terminal.put_str("1\n2\n3\n");
        let snap = terminal.screen().terminal_snapshot();
        let mut viewport = RenderViewport::with_surface(10.0, 20.0, (400, 20), (800, 600));
        viewport.allocation_origin = (100.0, 50.0);
        viewport.padding = 16.0;

        // Act
        let rect = compute_thumb_rect(&snap, &viewport);

        // Assert
        assert!(rect.is_none());
    }

    #[test]
    fn should_offset_thumb_x_by_allocation_origin_not_full_surface() {
        // Arrange
        let mut terminal = Terminal::new_headless(2, 5);
        terminal.put_str("1\n2\n3\n");
        let snap = terminal.screen().terminal_snapshot();
        let full = full_surface_viewport(800, 600);
        let mut inset = RenderViewport::with_surface(10.0, 20.0, (400, 300), (800, 600));
        inset.allocation_origin = (120.0, 40.0);

        // Act
        let [full_left, _, full_right, _] =
            compute_thumb_rect(&snap, &full).expect("full-surface thumb");
        let [inset_left, _, inset_right, _] =
            compute_thumb_rect(&snap, &inset).expect("inset thumb");

        // Assert: inset thumb sits on the allocation's right edge, not the surface.
        assert!((full_right - (800.0 - SCROLLBAR_MARGIN)).abs() < 0.01);
        assert!((inset_right - (120.0 + 400.0 - SCROLLBAR_MARGIN)).abs() < 0.01);
        assert!((inset_left - inset_right + SCROLLBAR_WIDTH).abs() < 0.01);
        assert!((full_left - full_right + SCROLLBAR_WIDTH).abs() < 0.01);
        assert!((inset_right - full_right).abs() > 1.0);
    }

    #[test]
    fn should_classify_scrollbar_thumb_and_track_points_in_all_regions() {
        // Arrange
        let mut terminal = Terminal::new_headless(2, 5);
        terminal.put_str("1\n2\n3\n4\n5\n");
        terminal.scroll_viewport_up(1);
        let snap = terminal.snapshot();
        let viewport = full_surface_viewport(800, 600);
        let [left, top, right, bottom] = compute_thumb_rect(&snap, &viewport).unwrap();
        let track_top = viewport.padding;
        let x = (left + right) / 2.0;

        // Act
        let thumb = hit_test(&snap, &viewport, (x, (top + bottom) / 2.0));
        let before = hit_test(&snap, &viewport, (x, track_top + 1.0));
        let after = hit_test(&snap, &viewport, (x, bottom + 1.0));
        let outside = hit_test(&snap, &viewport, (left - 1.0, (top + bottom) / 2.0));

        // Assert
        assert!(matches!(thumb, ScrollbarHit::Thumb { .. }));
        assert_eq!(before, ScrollbarHit::TrackBefore);
        assert_eq!(after, ScrollbarHit::TrackAfter);
        assert_eq!(outside, ScrollbarHit::None);
    }

    #[test]
    fn should_map_thumb_positions_back_to_clamped_scrollback_offsets() {
        // Arrange
        let mut terminal = Terminal::new_headless(2, 5);
        terminal.put_str("1\n2\n3\n4\n5\n");
        terminal.scroll_viewport_up(1);
        let snap = terminal.snapshot();
        let mut viewport = RenderViewport::with_surface(10.0, 20.0, (400, 300), (800, 600));
        viewport.allocation_origin = (100.0, 50.0);
        let [_left, top, _right, _bottom] = compute_thumb_rect(&snap, &viewport).unwrap();
        let track_top = viewport.allocation_origin.1 + viewport.padding;
        let track_bottom =
            viewport.allocation_origin.1 + viewport.allocation_size.1 as f32 - viewport.padding;

        // Act
        let round_trip = offset_for_thumb(&snap, &viewport, top, 0.0).unwrap();
        let oldest = offset_for_thumb(&snap, &viewport, track_top, 0.0).unwrap();
        let newest = offset_for_thumb(&snap, &viewport, track_bottom + 100.0, 0.0).unwrap();

        // Assert
        assert_eq!(round_trip, snap.view_offset);
        assert_eq!(oldest, snap.scroll_count);
        assert_eq!(newest, 0);
    }

    #[test]
    fn upload_key_ignores_columns_but_tracks_padding() {
        let terminal = Terminal::new_headless(2, 5);
        let snap = terminal.snapshot();
        let viewport = full_surface_viewport(800, 600);
        let key = ScrollbarUploadKey::from_snapshot(&snap, Palette::default(), &viewport);

        let mut different_cols = snap.clone();
        different_cols.cols += 1;
        assert_eq!(
            key,
            ScrollbarUploadKey::from_snapshot(&different_cols, Palette::default(), &viewport)
        );

        let mut different_padding = viewport;
        different_padding.padding += 1.0;
        assert_ne!(
            key,
            ScrollbarUploadKey::from_snapshot(&snap, Palette::default(), &different_padding)
        );

        let mut different_scale = viewport;
        different_scale.scale_factor = 2.0;
        assert_ne!(
            key,
            ScrollbarUploadKey::from_snapshot(&snap, Palette::default(), &different_scale)
        );
    }

    #[test]
    fn scrollbar_geometry_and_corner_radius_scale_with_dpi() {
        let mut terminal = Terminal::new_headless(2, 5);
        terminal.put_str("1\n2\n3\n4\n5\n");
        let snap = terminal.snapshot();

        let mut vp_1x = full_surface_viewport(800, 600);
        vp_1x.scale_factor = 1.0;
        let mut vp_2x = RenderViewport::with_surface(20.0, 40.0, (1600, 1200), (1600, 1200));
        vp_2x.padding = harbor_config::TEXT_PADDING * 2.0;
        vp_2x.scale_factor = 2.0;

        let [l1, _, r1, _] = compute_thumb_rect(&snap, &vp_1x).unwrap();
        let [l2, t2, r2, b2] = compute_thumb_rect(&snap, &vp_2x).unwrap();
        assert!(((r1 - l1) - SCROLLBAR_WIDTH).abs() < 0.01);
        assert!(((r2 - l2) - SCROLLBAR_WIDTH * 2.0).abs() < 0.01);
        assert!(((800.0 - r1) - SCROLLBAR_MARGIN).abs() < 0.01);
        assert!(((1600.0 - r2) - SCROLLBAR_MARGIN * 2.0).abs() < 0.01);

        let hit_2x = hit_test(&snap, &vp_2x, ((l2 + r2) * 0.5, (t2 + b2) * 0.5));
        assert!(matches!(hit_2x, ScrollbarHit::Thumb { .. }));

        let u1 = compute_uniform(Some([l1, 0.0, r1, 20.0]), vp_1x.effective_scale_factor());
        let u2 = compute_uniform(Some([l2, 0.0, r2, 40.0]), vp_2x.effective_scale_factor());
        assert_eq!(u1.corner_radius, SCROLLBAR_BORDER_RADIUS);
        assert_eq!(u2.corner_radius, SCROLLBAR_BORDER_RADIUS * 2.0);
    }

    #[test]
    fn mark_hit_test_prioritizes_thumb_then_fail_then_closest_then_latest() {
        use crate::scrollbar_geometry::hit_test_metrics_with_marks;

        let mut terminal = Terminal::new_headless(4, 10);
        for i in 0..40 {
            terminal.put_str(&format!("line-{i}\r\n"));
        }
        let snap = terminal.snapshot();
        let metrics = crate::scrollbar_geometry::ScrollbarMetrics::from_snapshot(&snap);
        let viewport = full_surface_viewport(800, 600);
        let [left, thumb_top, right, thumb_bottom] = compute_thumb_rect(&snap, &viewport).unwrap();
        let x = (left + right) * 0.5;

        let pass_rect = compute_mark_rect(&snap, &viewport, 2).unwrap();
        let pass_y = (pass_rect[1] + pass_rect[3]) * 0.5;

        // Overlapping pass (id=1, gen=2) and fail (id=2, gen=2) -> fail wins.
        let marks_overlap = [
            (
                1,
                ScrollbarCommandMark {
                    generation: 2,
                    kind: CommandMarkKind::Pass,
                },
            ),
            (
                2,
                ScrollbarCommandMark {
                    generation: 2,
                    kind: CommandMarkKind::Fail,
                },
            ),
        ];
        assert_eq!(
            hit_test_metrics_with_marks(metrics, &viewport, &marks_overlap, (x, pass_y)),
            ScrollbarHit::CommandMark { command_id: 2 }
        );

        // Two pass marks at identical generation -> latest slice index (id=20) wins.
        let marks_tie = [
            (
                10,
                ScrollbarCommandMark {
                    generation: 2,
                    kind: CommandMarkKind::Pass,
                },
            ),
            (
                20,
                ScrollbarCommandMark {
                    generation: 2,
                    kind: CommandMarkKind::Pass,
                },
            ),
        ];
        assert_eq!(
            hit_test_metrics_with_marks(metrics, &viewport, &marks_tie, (x, pass_y)),
            ScrollbarHit::CommandMark { command_id: 20 }
        );

        // Mark behind thumb -> thumb drag wins.
        let thumb_gen = snap.history_start + snap.scroll_count as u64 + 1;
        let marks_under_thumb = [(
            99,
            ScrollbarCommandMark {
                generation: thumb_gen,
                kind: CommandMarkKind::Fail,
            },
        )];
        assert!(matches!(
            hit_test_metrics_with_marks(
                metrics,
                &viewport,
                &marks_under_thumb,
                (x, (thumb_top + thumb_bottom) * 0.5)
            ),
            ScrollbarHit::Thumb { .. }
        ));

        // Unmarked region far from marks keeps TrackBefore / TrackAfter.
        assert_eq!(
            hit_test_metrics_with_marks(
                metrics,
                &viewport,
                &marks_overlap,
                (x, (thumb_top - 40.0).max(viewport.padding + 1.0))
            ),
            ScrollbarHit::TrackBefore
        );
    }

    #[test]
    fn mark_vertices_draw_fail_after_pass_and_use_palette_ansi_colors() {
        let mut terminal = Terminal::new_headless(4, 10);
        for i in 0..20 {
            terminal.put_str(&format!("l{i}\r\n"));
        }
        let snap = terminal.snapshot();
        let viewport = full_surface_viewport(800, 600);
        let pass_color = [0.1, 0.9, 0.2, 1.0];
        let fail_color = [0.95, 0.15, 0.1, 1.0];
        let marks = [
            ScrollbarCommandMark {
                generation: 1,
                kind: CommandMarkKind::Fail,
            },
            ScrollbarCommandMark {
                generation: 1,
                kind: CommandMarkKind::Pass,
            },
        ];
        let verts = build_mark_vertices(&snap, &marks, pass_color, fail_color, &viewport);
        assert_eq!(verts.len(), 12);
        // First quad is pass (green), second quad is fail (red drawn on top).
        assert_eq!(
            verts[0].color,
            crate::render::gpu::pack_unorm8x4(pass_color)
        );
        assert_eq!(
            verts[6].color,
            crate::render::gpu::pack_unorm8x4(fail_color)
        );

        // Hidden in alt screen or when scroll_count == 0.
        let mut alt = snap.clone();
        alt.is_alt = true;
        assert!(build_mark_vertices(&alt, &marks, pass_color, fail_color, &viewport).is_empty());
        let mut no_scroll = snap;
        no_scroll.scroll_count = 0;
        assert!(
            build_mark_vertices(&no_scroll, &marks, pass_color, fail_color, &viewport).is_empty()
        );
    }

    #[test]
    fn upload_key_tracks_history_start_and_mark_palette_colors() {
        let terminal = Terminal::new_headless(2, 5);
        let snap = terminal.snapshot();
        let viewport = full_surface_viewport(800, 600);
        let base_palette = Palette::default();
        let base_key = ScrollbarUploadKey::from_snapshot(&snap, base_palette, &viewport);

        let mut shifted = snap.clone();
        shifted.history_start += 1;
        assert_ne!(
            base_key,
            ScrollbarUploadKey::from_snapshot(&shifted, base_palette, &viewport)
        );

        let mut green_changed = base_palette;
        green_changed.normal[2] = harbor_config::Rgba::from_rgb8(0x11, 0xee, 0x22);
        assert_ne!(
            base_key,
            ScrollbarUploadKey::from_snapshot(&snap, green_changed, &viewport)
        );

        let mut red_changed = base_palette;
        red_changed.normal[1] = harbor_config::Rgba::from_rgb8(0xdd, 0x22, 0x11);
        assert_ne!(
            base_key,
            ScrollbarUploadKey::from_snapshot(&snap, red_changed, &viewport)
        );
    }

    mod gpu {
        use super::*;

        #[test]
        #[ignore = "gpu: run the matching explicit test recipe"]
        fn cached_scrollbar_reappears_after_hiding() {
            let (device, queue) = crate::test_gpu::device();
            let gpu = TerminalGpuAccess::new(&device, &queue, wgpu::TextureFormat::Rgba8Unorm);
            let viewport = full_surface_viewport(800, 600);
            let mut terminal = Terminal::new_headless(2, 5);
            terminal.put_str("1\r\n2\r\n3\r\n");
            let snap = terminal.snapshot();
            let mut scrollbar = Scrollbar::new(gpu, &snap, &viewport);
            let initial_key = scrollbar.last_upload_key;
            assert!(!scrollbar.visible);

            scrollbar.prepare(gpu, Some(&snap), &viewport);
            assert!(scrollbar.visible);
            assert_eq!(scrollbar.last_upload_key, initial_key);
            scrollbar.prepare(gpu, None, &viewport);
            assert!(!scrollbar.visible);
            assert_eq!(scrollbar.last_upload_key, initial_key);
            scrollbar.show();
            assert!(scrollbar.visible);

            let mut alt = snap.clone();
            alt.is_alt = true;
            scrollbar.prepare(gpu, Some(&alt), &viewport);
            assert!(!scrollbar.visible);
            assert_ne!(scrollbar.last_upload_key, initial_key);
            scrollbar.prepare(gpu, Some(&snap), &viewport);
            assert!(scrollbar.visible);
            assert_eq!(scrollbar.last_upload_key, initial_key);
        }

        #[test]
        #[ignore = "gpu: run the matching explicit test recipe"]
        fn scrollbar_prepares_and_draws_pass_fail_marks_and_updates_on_palette_change() {
            let (device, queue) = crate::test_gpu::device();
            let format = wgpu::TextureFormat::Rgba8Unorm;
            let gpu = TerminalGpuAccess::new(&device, &queue, format);
            let viewport = full_surface_viewport(160, 120);
            let mut terminal = Terminal::new_headless(4, 12);
            for i in 0..16 {
                terminal.put_str(&format!("line {i}\r\n"));
            }
            let snap = terminal.snapshot();
            let mut scrollbar = Scrollbar::new(gpu, &snap, &viewport);

            let marks = vec![
                ScrollbarCommandMark {
                    generation: snap.history_start + 1,
                    kind: CommandMarkKind::Pass,
                },
                ScrollbarCommandMark {
                    generation: snap.history_start + 2,
                    kind: CommandMarkKind::Fail,
                },
            ];
            let mut palette = Palette::default();
            scrollbar.prepare_with_marks(gpu, Some(&snap), &marks, palette, &viewport);
            assert!(scrollbar.visible);
            assert_eq!(scrollbar.mark_vertex_count, 12);
            assert_eq!(scrollbar.last_marks, marks);

            let prev_key = scrollbar.last_upload_key;
            palette.normal[1] = harbor_config::Rgba::from_rgb8(0xff, 0x00, 0x44);
            scrollbar.prepare_with_marks(gpu, Some(&snap), &marks, palette, &viewport);
            assert_ne!(scrollbar.last_upload_key, prev_key);

            // Growing beyond initial 1-quad capacity reallocates the vertex buffer safely.
            let many: Vec<_> = (0..10)
                .map(|i| ScrollbarCommandMark {
                    generation: snap.history_start + i,
                    kind: if i % 2 == 0 {
                        CommandMarkKind::Pass
                    } else {
                        CommandMarkKind::Fail
                    },
                })
                .collect();
            scrollbar.prepare_with_marks(gpu, Some(&snap), &many, palette, &viewport);
            assert_eq!(scrollbar.mark_vertex_count, 60);
            assert!(scrollbar.mark_vertex_capacity >= 60);

            let target = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("scrollbar mark test target"),
                size: wgpu::Extent3d {
                    width: 160,
                    height: 120,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            });
            let view = target.create_view(&wgpu::TextureViewDescriptor::default());
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("scrollbar mark test encoder"),
            });
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("scrollbar mark test pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::BLACK),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    occlusion_query_set: None,
                    timestamp_writes: None,
                    multiview_mask: None,
                });
                let vp_layout = crate::render::gpu::create_viewport_bind_group_layout(&device);
                let unclipped =
                    crate::render::gpu::ViewportUniformBuffer::unclipped(&device, &vp_layout);
                scrollbar.draw_with_clip(&mut pass, unclipped.bind_group());
            }
            queue.submit([encoder.finish()]);
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
        }
    }
}
