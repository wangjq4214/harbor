use crate::model::TerminalSnapshot;
use std::sync::Arc;
use wgpu::util::DeviceExt;

use harbor_config::{SCROLLBAR_BORDER_RADIUS, SCROLLBAR_COLOR};

use super::gpu::{self, PackedColoredVertex, TerminalGpuAccess};
use crate::render::RenderViewport;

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
    @location(0) color: vec4<f32>,
}

@vertex
fn vs_main(in: VertexInput) -> Varyings {
    var out: Varyings;
    out.position = vec4<f32>(in.position, 0.0, 1.0);
    out.color = in.color;
    return out;
}

fn srgb_to_linear(v: vec3<f32>) -> vec3<f32> {
    let clamped = max(v, vec3<f32>(0.0));
    return select(
        clamped / 12.92,
        pow((clamped + 0.055) / 1.055, vec3<f32>(2.4)),
        clamped > vec3<f32>(0.04045),
    );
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
    return vec4<f32>(in.color.rgb, in.color.a * scrollbar_alpha(in));
}

@fragment
fn fs_main_srgb(in: Varyings) -> @location(0) vec4<f32> {
    return vec4<f32>(srgb_to_linear(in.color.rgb), in.color.a * scrollbar_alpha(in));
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

/// Computes the uniform data for the scrollbar shader.
fn compute_uniform(rect: Option<[f32; 4]>) -> ScrollbarUniform {
    ScrollbarUniform {
        rect: rect.unwrap_or([0.0; 4]),
        corner_radius: SCROLLBAR_BORDER_RADIUS,
        _padding: [0.0; 3],
    }
}

// ── Scrollbar ─────────────────────────────────────────────────────────────────

/// Cached identity for whether scrollbar vertex/uniform uploads can be skipped.
///
/// Changing any field forces a rebuild of the thumb vertices and SDF uniform.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ScrollbarUploadKey {
    /// Visible grid row count from the terminal snapshot.
    rows: usize,
    /// Number of rows in scrollback (affects thumb height and presence).
    scroll_count: usize,
    /// How far the view is scrolled into scrollback (affects thumb Y).
    view_offset: usize,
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
    /// Full surface width in physical pixels (NDC projection).
    surface_width: u32,
    /// Full surface height in physical pixels (NDC projection).
    surface_height: u32,
}

impl ScrollbarUploadKey {
    fn from_snapshot(snap: &TerminalSnapshot, viewport: &RenderViewport) -> Self {
        Self {
            rows: snap.rows,
            scroll_count: snap.scroll_count,
            view_offset: snap.view_offset,
            is_alt: snap.is_alt,
            allocation_origin_x_bits: viewport.allocation_origin.0.to_bits(),
            allocation_origin_y_bits: viewport.allocation_origin.1.to_bits(),
            allocation_width: viewport.allocation_size.0,
            allocation_height: viewport.allocation_size.1,
            padding_bits: viewport.padding.to_bits(),
            surface_width: viewport.surface_size.0,
            surface_height: viewport.surface_size.1,
        }
    }
}

/// Scrollbar component: renders a rounded-rectangle thumb on the right edge.
pub struct Scrollbar {
    pipeline: Arc<wgpu::RenderPipeline>,
    vertex_buffer: wgpu::Buffer,
    uniform_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    /// Cached upload key including scroll state and viewport geometry.
    last_upload_key: ScrollbarUploadKey,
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
        Self::new_with_pipeline(gpu, pipeline, snap, viewport)
    }

    pub(super) fn create_shared_pipeline(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
    ) -> Arc<wgpu::RenderPipeline> {
        Arc::new(Self::create_pipeline(device, format))
    }

    pub(super) fn new_with_pipeline(
        gpu: TerminalGpuAccess<'_>,
        pipeline: Arc<wgpu::RenderPipeline>,
        snap: &TerminalSnapshot,
        viewport: &RenderViewport,
    ) -> Self {
        let rect = compute_thumb_rect(snap, viewport);
        let initial_vertices = build_vertices(rect, viewport);
        let vertex_buffer =
            gpu::create_packed_colored_vertex_buffer(gpu.device(), &initial_vertices);

        let initial_uniform = compute_uniform(rect);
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
            vertex_buffer,
            uniform_buffer,
            bind_group,
            last_upload_key: ScrollbarUploadKey::from_snapshot(snap, viewport),
            visible: false,
        }
    }

    fn create_pipeline(device: &wgpu::Device, format: wgpu::TextureFormat) -> wgpu::RenderPipeline {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("scrollbar shader"),
            source: wgpu::ShaderSource::Wgsl(SCROLLBAR_SHADER.into()),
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

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("scrollbar pipeline layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });

        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("scrollbar pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: wgpu::PipelineCompilationOptions::default(),
                buffers: &[Some(PackedColoredVertex::layout())],
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(if format.is_srgb() {
                    "fs_main_srgb"
                } else {
                    "fs_main"
                }),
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
        let Some(snap) = snap else {
            self.visible = false;
            return;
        };
        self.visible = snap.scroll_count > 0 && !snap.is_alt;
        let key = ScrollbarUploadKey::from_snapshot(snap, viewport);
        if self.last_upload_key == key {
            return;
        }
        self.last_upload_key = key;

        let rect = compute_thumb_rect(snap, viewport);
        let vertices = build_vertices(rect, viewport);
        gpu.write_buffer(&self.vertex_buffer, 0, bytemuck::cast_slice(&vertices));

        let uniform = compute_uniform(rect);
        gpu.write_buffer(&self.uniform_buffer, 0, bytemuck::bytes_of(&uniform));
    }

    /// Draw the scrollbar thumb (no-op when hidden).
    pub fn draw(&self, pass: &mut wgpu::RenderPass) {
        if !self.visible {
            return;
        }
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.bind_group, &[]);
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
        let key = ScrollbarUploadKey::from_snapshot(&snap, &viewport);

        let mut different_cols = snap.clone();
        different_cols.cols += 1;
        assert_eq!(
            key,
            ScrollbarUploadKey::from_snapshot(&different_cols, &viewport)
        );

        let mut different_padding = viewport;
        different_padding.padding += 1.0;
        assert_ne!(
            key,
            ScrollbarUploadKey::from_snapshot(&snap, &different_padding)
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
    }
}
