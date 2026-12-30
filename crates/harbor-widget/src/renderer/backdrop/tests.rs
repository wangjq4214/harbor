use super::glass::GlassParams;
use super::*;
use crate::layout::Point;
use crate::layout::{Rect, Size};
use crate::scene::primitive::Primitive;

#[test]
fn uniform_structs_stay_16_byte_aligned() {
    assert_eq!(std::mem::size_of::<pyramid::MipDownsampleParams>() % 16, 0);
    assert_eq!(std::mem::size_of::<GlassParams>() % 16, 0);
    assert_eq!(std::mem::size_of::<ProgressiveBlurParams>() % 16, 0);
}

#[test]
fn pool_helpers_follow_bounds() {
    assert_eq!(pool_bounds((50, 25), (100, 100)), [0.5, 0.25, 0.005, 0.005]);
    use crate::renderer::retained_target_size as pool_target_size;
    assert_eq!(pool_target_size(None, (64, 64)), Some((64, 64)));
    assert_eq!(pool_target_size(Some((100, 100)), (80, 80)), None);
    assert_eq!(
        pool_target_size(Some((100, 100)), (120, 80)),
        Some((120, 100))
    );
    assert_eq!(pool_target_size(Some((200, 200)), (50, 50)), Some((50, 50)));
}

#[test]
fn glass_region_expands_destination_by_outset_and_crop_by_reach_across_scales() {
    let mut cache = crate::glass::GlassRecipeCache::new();
    let rect = Rect::from_min_size(Point::new(100.0, 100.0), Size::new(80.0, 64.0));
    let spec = crate::glass::GlassSpec::regular(true);
    let item = SceneItem {
        id: 42,
        paint_order: 0,
        clips: vec![],
        transform: crate::scene::VisualTransform::IDENTITY,
        lens_capture: None,
        primitive: Primitive::glass(rect, [16.0; 4], spec),
    };
    for scale in [1.0f32, 1.5, 2.0] {
        let viewport = Viewport::new(600, 600, scale);
        let region = GlassRegion::new(&item, &viewport, &mut cache, None).unwrap();
        let shape_scissor =
            ExternalDrawContext::compute_scissor(rect, scale, viewport.physical_size);
        assert!(
            region.destination.x < shape_scissor.x && region.destination.y < shape_scissor.y,
            "destination must expand by outset at {scale}x"
        );
        assert!(
            region.destination.width > shape_scissor.width
                && region.destination.height > shape_scissor.height,
            "destination size must include outset at {scale}x"
        );
        assert!(
            region.crop.x <= region.destination.x && region.crop.y <= region.destination.y,
            "crop must cover destination and reach at {scale}x"
        );
    }
}

mod gpu {
    use super::*;

    #[test]
    #[ignore]
    fn lazy_pipelines_and_prewarm_only_glass() {
        let (device, queue) = crate::test_gpu::device();
        let mut backdrop = BackdropRenderer::new(&device, wgpu::TextureFormat::Bgra8Unorm);
        assert!(backdrop.downsample_mip.is_none());
        assert!(backdrop.glass.is_none());
        assert!(backdrop.progressive.is_none());

        backdrop.prewarm_glass(&device);
        assert!(backdrop.downsample_mip.is_some());
        assert!(backdrop.glass.is_some());
        assert!(backdrop.progressive.is_none());

        let mut lazy_backdrop = BackdropRenderer::new(&device, wgpu::TextureFormat::Bgra8Unorm);
        let item = SceneItem {
            id: 7,
            paint_order: 0,
            clips: vec![],
            transform: crate::scene::VisualTransform::IDENTITY,
            lens_capture: None,
            primitive: Primitive::glass(
                Rect::from_min_size(Point::new(16.0, 16.0), Size::new(80.0, 64.0)),
                [12.0; 4],
                crate::glass::GlassSpec::regular(true),
            ),
        };
        lazy_backdrop.prepare(
            &device,
            &queue,
            &Viewport::new(320, 240, 1.0),
            &[item],
            false,
            &HashMap::new(),
            |_, _| true,
        );
        assert!(lazy_backdrop.downsample_mip.is_some());
        assert!(lazy_backdrop.glass.is_some());
        assert!(lazy_backdrop.progressive.is_none());
    }

    fn encode_filter_frame_format(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        runtime: &mut crate::runtime::Runtime,
        viewport: Viewport,
        format: wgpu::TextureFormat,
    ) -> Vec<u8> {
        let (width, height) = viewport.physical_size;
        let target = crate::test_gpu::readback::target(
            device,
            "backdrop internal gpu",
            width,
            height,
            format,
        );
        let view = target.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        runtime.encode_frame(
            crate::scene::primitive::ExternalDrawGpu::new(device, queue, format),
            &mut encoder,
            crate::renderer::FrameTarget {
                view: &view,
                clear_color: wgpu::Color::TRANSPARENT,
                copy_source: None,
            },
            viewport,
            false,
        );
        queue.submit(Some(encoder.finish()));
        let read_encoder = device.create_command_encoder(&Default::default());
        crate::test_gpu::readback::read(
            device,
            queue,
            read_encoder,
            &target,
            crate::test_gpu::readback::Rows::Tight,
        )
    }

    fn bgra(buf: &[u8], width: u32, x: u32, y: u32) -> [u8; 4] {
        let i = ((y * width + x) * 4) as usize;
        [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
    }

    #[test]
    #[ignore]
    fn glass_glow_and_zero_refraction_recipe_checks() {
        use crate::glass::{GlassGlow, GlassMaterial, GlassRecipe, GlassSpec};
        use crate::runtime::Runtime;
        use crate::{BackdropFilter, BorderRadius, Padding, SizedBox, Stack};
        use std::time::Instant;

        let (device, queue) = crate::test_gpu::device();
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let viewport = Viewport::new(64, 64, 1.0);
        let mut rt = Runtime::new();
        rt.init_renderer(&device, format);
        rt.set_viewport(viewport.clone());

        let scene = |spec: GlassSpec| {
            Stack::new()
                .push_child(
                    SizedBox::new(Size::new(64.0, 64.0))
                        .unwrap()
                        .background(crate::Color::from_srgb_u8(230, 230, 230, 255))
                        .unwrap(),
                )
                .push_child(
                    Padding::trbl(10.0, 0.0, 0.0, 4.0).unwrap().child(
                        SizedBox::new(Size::new(8.0, 36.0))
                            .unwrap()
                            .background(crate::Color::from_srgb_u8(240, 20, 220, 255))
                            .unwrap(),
                    ),
                )
                .push_child(
                    Padding::trbl(10.0, 0.0, 0.0, 12.0).unwrap().child(
                        BackdropFilter::from_spec(spec)
                            .border_radius(BorderRadius::all(14.0).unwrap())
                            .child(SizedBox::new(Size::new(40.0, 36.0)).unwrap()),
                    ),
                )
        };

        let base_spec = GlassSpec::regular(true);
        rt.set_root(scene(base_spec));
        rt.update(Instant::now());
        let base = encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format);
        let interior = bgra(&base, 64, 32, 28);

        let glow_spec = base_spec.glow(GlassGlow::new(Point::new(32.0, 28.0), 1.0).unwrap());
        rt.set_root(scene(glow_spec));
        rt.update(Instant::now());
        let glowing =
            encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format);
        let glow_center = bgra(&glowing, 64, 32, 28);
        assert!(
            glow_center[1] > interior[1] + 10,
            "pointer glow must brighten glass at pointer position: base={interior:?}, glow={glow_center:?}"
        );

        let mut no_refract = GlassRecipe::for_surface(GlassMaterial::Regular, 36.0, true);
        no_refract.refract_inner_strength = 0.0;
        no_refract.refract_outer_strength = 0.0;
        rt.set_root(scene(base_spec.recipe(no_refract)));
        rt.update(Instant::now());
        let unrefracted = encode_filter_frame_format(&device, &queue, &mut rt, viewport, format);
        assert_ne!(
            bgra(&base, 64, 14, 28),
            bgra(&unrefracted, 64, 14, 28),
            "dual-ray refraction must displace edge samples"
        );
    }

    #[test]
    #[ignore]
    fn lifted_lens_ucontent_refracts_foreground_independently_and_renders_chromatic_edge_fringe() {
        use crate::glass::{GlassSpec, LensContentSpec};
        use crate::runtime::Runtime;
        use crate::{BackdropFilter, BorderRadius, LensContentCapture, Padding, SizedBox, Stack};
        use std::time::Instant;

        let (device, queue) = crate::test_gpu::device();
        let format = wgpu::TextureFormat::Bgra8Unorm;
        let viewport = Viewport::new(64, 64, 1.0);
        let mut rt = Runtime::new();
        rt.init_renderer(&device, format);
        rt.set_viewport(viewport.clone());

        let render_lens = |rt: &mut Runtime, lens_spec: LensContentSpec| {
            let root = Stack::new()
                .push_child(
                    SizedBox::new(Size::new(64.0, 64.0))
                        .unwrap()
                        .background(crate::Color::from_srgb_u8(48, 48, 48, 255))
                        .unwrap(),
                )
                .push_child(
                    LensContentCapture::new().child(
                        Stack::new()
                            .push_child(
                                Padding::trbl(0.0, 0.0, 0.0, 28.0).unwrap().child(
                                    SizedBox::new(Size::new(8.0, 64.0))
                                        .unwrap()
                                        .background(crate::Color::WHITE)
                                        .unwrap(),
                                ),
                            )
                            .push_child(
                                Padding::trbl(14.0, 0.0, 0.0, 12.0).unwrap().child(
                                    BackdropFilter::from_spec(
                                        GlassSpec::lens(true).lens_content(Some(lens_spec)),
                                    )
                                    .border_radius(BorderRadius::all(14.0).unwrap())
                                    .child(SizedBox::new(Size::new(40.0, 36.0)).unwrap()),
                                ),
                            ),
                    ),
                );
            rt.set_root(root);
            rt.update(Instant::now());
            encode_filter_frame_format(&device, &queue, rt, viewport.clone(), format)
        };

        let neutral = render_lens(&mut rt, LensContentSpec::new(0.0, 1.0, 0.0, 10.0).unwrap());
        let magnified = render_lens(
            &mut rt,
            LensContentSpec::new(10.0, 1.35, 0.0, 10.0).unwrap(),
        );
        let fringed = render_lens(
            &mut rt,
            LensContentSpec::new(10.0, 1.35, 0.95, 10.0).unwrap(),
        );

        let neutral_edge = bgra(&neutral, 64, 37, 32);
        let mag_edge = bgra(&magnified, 64, 37, 32);
        assert!(
            mag_edge[1] > neutral_edge[1] + 50,
            "lifted Lens uContent must magnify/bend foreground independently of uniform backdrop: neutral={neutral_edge:?}, magnified={mag_edge:?}"
        );

        let out_px = bgra(&fringed, 64, 32, 1);
        assert!(
            out_px[0] >= 250 && out_px[0] == out_px[1] && out_px[1] == out_px[2],
            "outside foreground stripe must stay crisp white: {out_px:?}"
        );

        let max_rb_diff = |buf: &[u8]| -> u8 {
            let mut max_diff = 0u8;
            for y in 15..23 {
                for x in 26..39 {
                    let px = bgra(buf, 64, x, y);
                    max_diff = max_diff.max(px[2].abs_diff(px[0]));
                }
            }
            max_diff
        };
        let diff_no_fringe = max_rb_diff(&magnified);
        let diff_with_fringe = max_rb_diff(&fringed);
        assert!(
            diff_with_fringe > diff_no_fringe + 15,
            "7-tap RGB chromatic edge fringe must separate R/B channels along outer lens band: no_fringe={diff_no_fringe}, with_fringe={diff_with_fringe}"
        );

        rt.set_root(
            SizedBox::new(Size::new(64.0, 64.0))
                .unwrap()
                .background(crate::Color::BLACK)
                .unwrap(),
        );
        rt.update(Instant::now());
        let _ = encode_filter_frame_format(&device, &queue, &mut rt, viewport, format);
        assert_eq!(
            crate::__bench::offscreen_vram_bytes(&rt),
            0,
            "removing lens glass must release pooled uContent scratch VRAM"
        );
    }

    #[test]
    #[ignore]
    fn two_strip_progressive_blur_renders_valid_bottom_strip_on_first_frame() {
        use crate::runtime::Runtime;
        use crate::{Padding, ProgressiveBlur, SizedBox, Stack};
        use std::time::Instant;

        let (device, queue) = crate::test_gpu::device();
        let format = wgpu::TextureFormat::Bgra8Unorm;
        // Tall enough (320px) with 24dp vertical fades and 8dp max_blur so
        // `decompose_vertical_strips` splits into primary top + extra bottom strips.
        let viewport = Viewport::new(128, 320, 1.0);
        let mut rt = Runtime::new();
        rt.init_renderer(&device, format);
        rt.set_viewport(viewport.clone());

        // Alternating red/blue vertical stripes behind a tall panel with both
        // top and bottom 24dp ProgressiveBlur fades so the bottom `extra_strip`
        // must actually blur using valid MipDownsampleParams on frame 0.
        let root = Stack::new()
            .push_child(
                SizedBox::new(Size::new(128.0, 320.0))
                    .unwrap()
                    .background(crate::Color::from_srgb_u8(20, 40, 220, 255))
                    .unwrap(),
            )
            .push_child(
                Padding::trbl(0.0, 0.0, 0.0, 64.0).unwrap().child(
                    SizedBox::new(Size::new(64.0, 320.0))
                        .unwrap()
                        .background(crate::Color::from_srgb_u8(220, 40, 20, 255))
                        .unwrap(),
                ),
            )
            .push_child(
                ProgressiveBlur::vertical(24.0, 24.0)
                    .unwrap()
                    .max_blur(8.0)
                    .unwrap()
                    .child(SizedBox::new(Size::new(128.0, 320.0)).unwrap()),
            );
        rt.set_root(root);
        rt.update(Instant::now());

        // Frame 0 triggers `rebuild_groups || rebuild_extra`.
        let frame0 = encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format);
        // Frame 1 exercises steady-state `extra_unchanged`.
        let frame1 = encode_filter_frame_format(&device, &queue, &mut rt, viewport, format);

        for (label, buf) in [("frame0", &frame0), ("frame1", &frame1)] {
            // Sample near the bottom edge along the vertical color seam (x=62..65, y=317).
            // With valid mip downsampling, the seam blurs into a blended purple-ish
            // midtone rather than sharp unblurred blue/red or NaN corruption.
            let left = bgra(buf, 128, 62, 317);
            let right = bgra(buf, 128, 65, 317);
            assert!(
                left[2] > 45 && right[0] > 45,
                "{label}: bottom ProgressiveBlur strip must blend across seam (left={left:?}, right={right:?})"
            );
            assert!(
                left[3] >= 250 && right[3] >= 250,
                "{label}: bottom strip alpha must stay near opaque (left={left:?}, right={right:?})"
            );
        }
    }

    #[test]
    #[ignore]
    fn clamp_lod_uv_blocks_stale_pyramid_bleed_on_odd_and_thin_crops_with_dont_care() {
        use crate::glass::GlassSpec;
        use crate::runtime::Runtime;
        use crate::{BackdropFilter, BorderRadius, Padding, SizedBox, Stack};
        use std::time::Instant;

        let (device, queue) = crate::test_gpu::device();
        let format = wgpu::TextureFormat::Bgra8Unorm;
        // Odd physical width (101) so mip levels have odd dimensions (e.g. 50, 25, 12).
        let viewport = Viewport::new(101, 101, 1.0);
        let mut rt = Runtime::new();
        rt.init_renderer(&device, format);
        rt.set_viewport(viewport.clone());

        // Frame 0: full-viewport bright green backdrop + glass populates the
        // pyramid with bright green across all mip texels.
        let prime = Stack::new()
            .push_child(
                SizedBox::new(Size::new(101.0, 101.0))
                    .unwrap()
                    .background(crate::Color::from_srgb_u8(0, 255, 0, 255))
                    .unwrap(),
            )
            .push_child(
                BackdropFilter::from_spec(GlassSpec::regular(true))
                    .child(SizedBox::new(Size::new(101.0, 101.0)).unwrap()),
            );
        rt.set_root(prime);
        rt.update(Instant::now());
        let _ = encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format);

        // Frame 1: pure dark-blue background with a thin top glass strip (101x24)
        // whose vertical mips hit active=1 while sharing the 101px pyramid, plus
        // an odd-sized 49x49 crop at the top-left. Under LoadOp::DontCare, stale
        // green texels outside the new crop in higher mips must never bleed in.
        let verify = Stack::new()
            .push_child(
                SizedBox::new(Size::new(101.0, 101.0))
                    .unwrap()
                    .background(crate::Color::from_srgb_u8(0, 0, 40, 255))
                    .unwrap(),
            )
            .push_child(
                BackdropFilter::from_spec(GlassSpec::regular(true))
                    .border_radius(BorderRadius::all(2.0).unwrap())
                    .child(SizedBox::new(Size::new(49.0, 49.0)).unwrap()),
            )
            .push_child(
                Padding::trbl(60.0, 0.0, 0.0, 0.0).unwrap().child(
                    BackdropFilter::from_spec(GlassSpec::regular(true))
                        .border_radius(BorderRadius::all(2.0).unwrap())
                        .child(SizedBox::new(Size::new(96.0, 18.0)).unwrap()),
                ),
            );
        rt.set_root(verify);
        rt.update(Instant::now());
        let out = encode_filter_frame_format(&device, &queue, &mut rt, viewport, format);

        for y in 44..49 {
            for x in 44..49 {
                let px = bgra(&out, 101, x, y);
                assert!(
                    px[1] < 80,
                    "odd crop bottom-right ({x},{y}) bled stale green from pyramid: {px:?}"
                );
            }
        }
        for y in 72..78 {
            for x in 90..96 {
                let px = bgra(&out, 101, x, y);
                assert!(
                    px[1] < 80,
                    "thin strip bottom-right ({x},{y}) bled stale green from pyramid: {px:?}"
                );
            }
        }
    }
}
