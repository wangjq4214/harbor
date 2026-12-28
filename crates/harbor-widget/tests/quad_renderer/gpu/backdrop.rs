use super::*;

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn generic_glass_composes_gradient_fill_stroke_live_blur_and_sharp_foreground() {
    let (device, queue) = gpu_device();
    let paint = test_gradient(
        Point::ZERO,
        Point::new(0.0, 1.0),
        &[
            (
                0.0,
                Color {
                    a: 0.12,
                    ..Color::WHITE
                },
            ),
            (
                1.0,
                Color {
                    a: 0.04,
                    ..Color::WHITE
                },
            ),
        ],
    );
    let radius = BorderRadius::all(6.0).unwrap();
    let decoration = BoxDecoration::new()
        .try_paint(paint)
        .unwrap()
        .border(Border::with_paint(paint, 1.0).unwrap())
        .border_radius(radius);
    let glass = || {
        Padding::all(4.0).unwrap().child(
            harbor_widget::BackdropFilter::new(2.0)
                .unwrap()
                .border_radius(radius)
                .child(
                    DecoratedBox::new(decoration.clone())
                        .clip_behavior(ClipBehavior::AntiAlias)
                        .child(SizedBox::new(Size::new(24.0, 24.0)).unwrap()),
                ),
        )
    };
    let root = |background| {
        Stack::new()
            .push_child(
                SizedBox::new(Size::new(32.0, 32.0))
                    .unwrap()
                    .background(Color::GREEN)
                    .expect("valid color"),
            )
            .push_child(
                Padding::new(harbor_widget::Insets {
                    top: 0.0,
                    right: 0.0,
                    bottom: 0.0,
                    left: 16.0,
                })
                .unwrap()
                .child(
                    SizedBox::new(Size::new(16.0, 32.0))
                        .unwrap()
                        .background(background)
                        .expect("valid color"),
                ),
            )
            .push_child(glass())
            .push_child(
                Padding::all(13.0).unwrap().child(
                    SizedBox::new(Size::new(6.0, 6.0))
                        .unwrap()
                        .background(Color::RED)
                        .expect("valid color"),
                ),
            )
    };
    let mut runtime = Runtime::new();
    runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
    for scale in [1.0, 1.5, 2.0] {
        let viewport = Viewport::new((32.0 * scale) as u32, (32.0 * scale) as u32, scale);
        runtime.set_viewport(viewport.clone());
        runtime.set_root(root(Color::BLUE));
        runtime.update(Instant::now());
        let first = encode_filter_frame(&device, &queue, &mut runtime, viewport.clone());
        let at =
            |pixels: &[u8], x: f32, y: f32| bgra(pixels, (x * scale) as u32, (y * scale) as u32);
        let mixed = at(&first, 15.0, 10.0);
        assert!(
            mixed[0] > 20 && mixed[1] > 80,
            "live background colors survive glass: {mixed:?}"
        );
        assert_eq!(
            at(&first, 16.0, 16.0),
            [0, 0, 255, 255],
            "foreground remains sharp"
        );
        assert_eq!(
            at(&first, 4.0, 4.0),
            [0, 255, 0, 255],
            "round corner unchanged"
        );
        let retained = encode_filter_frame(&device, &queue, &mut runtime, viewport.clone());
        assert_eq!(first, retained, "unchanged glass does not accumulate alpha");
        runtime.set_root(root(Color::RED));
        runtime.update(Instant::now());
        let changed = encode_filter_frame(&device, &queue, &mut runtime, viewport);
        let updated = at(&changed, 15.0, 10.0);
        assert!(
            updated[0] < mixed[0] && updated[2] > mixed[2],
            "new background appears through glass"
        );
    }
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn backdrop_refraction_moves_edges_and_corners_but_not_center_outside_or_foreground() {
    use harbor_widget::{BackdropFilter, EdgeRefraction, GradientStop, LinearGradient};
    let (device, queue) = gpu_device();
    let mut runtime = Runtime::new();
    runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
    for scale in [1.0, 1.5, 2.0] {
        let side = (32.0 * scale) as u32;
        let viewport = Viewport::new(side, side, scale);
        runtime.set_viewport(viewport.clone());
        for sigma in [0.0, 2.0, 8.0] {
            for alpha in [0.5, 1.0] {
                let root = |displacement, flipped| {
                    let start = Color {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                        a: alpha,
                    };
                    let end = Color {
                        a: alpha,
                        ..Color::WHITE
                    };
                    let (start, end) = if flipped { (end, start) } else { (start, end) };
                    let ramp = LinearGradient::new(
                        Point::ZERO,
                        Point::new(1.0, 1.0),
                        &[GradientStop::new(0.0, start), GradientStop::new(1.0, end)],
                    )
                    .unwrap();
                    Stack::new()
                        .push_child(
                            DecoratedBox::new(BoxDecoration::new().try_paint(ramp.into()).unwrap())
                                .child(SizedBox::new(Size::new(32.0, 32.0)).unwrap()),
                        )
                        .push_child(
                            Padding::all(4.0).unwrap().child(
                                BackdropFilter::new(sigma)
                                    .unwrap()
                                    .edge_refraction(
                                        EdgeRefraction::new(5.0, displacement).unwrap(),
                                    )
                                    .border_radius(BorderRadius::all(6.0).unwrap())
                                    .child(SizedBox::new(Size::new(24.0, 24.0)).unwrap()),
                            ),
                        )
                        // A sharp foreground marker lies directly over the edge band.
                        .push_child(
                            Padding::new(harbor_widget::Insets {
                                top: 4.0,
                                right: 0.0,
                                bottom: 0.0,
                                left: 14.0,
                            })
                            .unwrap()
                            .child(
                                SizedBox::new(Size::new(4.0, 2.0))
                                    .unwrap()
                                    .background(Color::RED)
                                    .expect("valid color"),
                            ),
                        )
                };
                runtime.set_root(root(0.0, false));
                runtime.update(Instant::now());
                let baseline = encode_filter_frame(&device, &queue, &mut runtime, viewport.clone());
                runtime.set_root(root(3.0, false));
                runtime.update(Instant::now());
                let refracted =
                    encode_filter_frame(&device, &queue, &mut runtime, viewport.clone());
                let at = |pixels: &[u8], x: f32, y: f32| {
                    bgra(pixels, (x * scale) as u32, (y * scale) as u32)
                };
                for (x, y, direction) in [
                    (5.0, 16.0, 1),
                    (26.0, 16.0, -1),
                    (12.0, 5.0, 1),
                    (16.0, 26.0, -1),
                    (7.0, 7.0, 1),
                ] {
                    let before = at(&baseline, x, y);
                    let after = at(&refracted, x, y);
                    assert!(
                        (i32::from(after[0]) - i32::from(before[0])) * direction > 1,
                        "edge/corner displacement at ({x},{y}), scale={scale}, sigma={sigma}, alpha={alpha}: {before:?} -> {after:?}"
                    );
                    // Resampling can move the backdrop's antialiased outer alpha
                    // ramp; it must not add opacity or break premultiplication.
                    assert!(f32::from(after[3]) <= (alpha * 255.0).round() + 1.0);
                    assert!(after[..3].iter().all(|channel| *channel <= after[3]));
                }
                for (x, y) in [(16.0, 16.0), (2.0, 16.0), (4.0, 4.0), (15.0, 5.0)] {
                    let before = at(&baseline, x, y);
                    let after = at(&refracted, x, y);
                    assert!(
                        before
                            .iter()
                            .zip(after)
                            .all(|(a, b)| (i32::from(*a) - i32::from(b)).abs() <= 1),
                        "center/outside/corner-cutout/foreground unchanged ({x},{y}): {before:?} -> {after:?}"
                    );
                }
                let retained = encode_filter_frame(&device, &queue, &mut runtime, viewport.clone());
                assert_eq!(
                    refracted, retained,
                    "retained frames do not compound distortion"
                );
                runtime.set_root(root(3.0, true));
                runtime.update(Instant::now());
                let live = encode_filter_frame(&device, &queue, &mut runtime, viewport.clone());
                assert_ne!(
                    at(&live, 7.0, 7.0),
                    at(&refracted, 7.0, 7.0),
                    "live background updates"
                );
                assert_eq!(
                    at(&live, 15.0, 5.0),
                    at(&refracted, 15.0, 5.0),
                    "foreground remains sharp"
                );
            }
        }
    }
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn backdrop_material_tone_is_applied_in_srgb_for_both_attachment_formats() {
    use harbor_widget::{BackdropFilter, BackdropMaterial};
    let (device, queue) = gpu_device();
    let srgb = |v: f32| {
        if v <= 0.0031308 {
            12.92 * v
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        }
    };
    for format in [
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureFormat::Bgra8UnormSrgb,
    ] {
        let mut runtime = Runtime::new();
        runtime.init_renderer(&device, format);
        let viewport = Viewport::new(32, 32, 1.0);
        runtime.set_viewport(viewport.clone());
        let gray = Color {
            r: 0.25,
            g: 0.25,
            b: 0.25,
            a: 1.0,
        };
        let material = BackdropMaterial::new(
            0.0,
            0.0,
            BackdropTone {
                offset: 0.1,
                slope: 0.5,
                quadratic: 0.0,
                saturation: 1.0,
            },
            BackdropRim {
                highlight: 0.0,
                shade: 0.0,
            },
        )
        .unwrap();
        runtime.set_root(material_test_scene(
            gray,
            gray,
            BackdropFilter::new(0.0).unwrap().material(Some(material)),
        ));
        runtime.update(Instant::now());
        let pixels = encode_filter_frame_format(&device, &queue, &mut runtime, viewport, format);
        let input = if format.is_srgb() { srgb(0.25) } else { 0.25 };
        let expected = ((0.1 + 0.5 * input) * 255.0).round() as i32;
        assert!(
            (i32::from(bgra(&pixels, 16, 16)[0]) - expected).abs() <= 2,
            "{format:?}"
        );
        assert_eq!(bgra(&pixels, 16, 16)[3], 255);
    }
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn backdrop_large_sigma_softens_a_thin_line_without_a_sparse_sampling_comb() {
    let (device, queue) = gpu_device();
    for scale in [1.0, 1.5, 2.0] {
        let side = (32.0 * scale) as u32;
        let viewport = Viewport::new(side, side, scale);
        let mut runtime = Runtime::new();
        runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
        let stripe = || {
            Padding::new(harbor_widget::Insets {
                top: 0.0,
                right: 0.0,
                bottom: 0.0,
                left: 16.0,
            })
            .unwrap()
            .child(
                SizedBox::new(Size::new(1.0, 32.0))
                    .unwrap()
                    .background(Color::WHITE)
                    .expect("valid color"),
            )
        };
        runtime.set_viewport(viewport.clone());
        runtime.set_root(Stack::new().push_child(stripe()));
        runtime.update(Instant::now());
        let source_pixels = encode_filter_frame(&device, &queue, &mut runtime, viewport.clone());
        // Account for the source shape's DPI-dependent edge coverage rather
        // than assuming a 1dp shape covers an integer number of physical pixels.
        let source_energy: u32 = (0..side)
            .map(|x| u32::from(bgra(&source_pixels, x, side / 2)[3]))
            .sum();
        let expected_peak =
            source_energy as f32 / ((2.0 * std::f32::consts::PI).sqrt() * 8.0 * scale);
        runtime.set_root(
            Stack::new().push_child(stripe()).push_child(
                harbor_widget::BackdropFilter::new(8.0)
                    .unwrap()
                    .child(SizedBox::new(Size::new(32.0, 32.0)).unwrap()),
            ),
        );
        runtime.update(Instant::now());
        let pixels = encode_filter_frame(&device, &queue, &mut runtime, viewport);
        let center = (16.5 * scale) as u32;
        let profile: Vec<_> = (0..side).map(|x| bgra(&pixels, x, side / 2)[3]).collect();
        let peak = *profile.iter().max().unwrap();
        assert!(
            (f32::from(peak) - expected_peak).abs() <= 2.0,
            "sigma=8 should spread a thin line, not repeat sparse taps at {scale}x: expected peak={expected_peak}, {profile:?}"
        );
        for x in 2..center {
            assert!(
                profile[x as usize] <= profile[x as usize + 1] + 1,
                "left Gaussian profile must be smooth: {profile:?}"
            );
        }
        for x in center + 1..side - 2 {
            assert!(
                profile[x as usize + 1] <= profile[x as usize] + 1,
                "right Gaussian profile must be smooth: {profile:?}"
            );
        }
    }
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn backdrop_blurs_external_pixels_once_per_frame_and_keeps_foreground_sharp() {
    let (device, queue) = gpu_device();
    let material = harbor_widget::BackdropMaterial::new(
        5.0,
        0.25,
        BackdropTone {
            offset: 0.0,
            slope: 1.0,
            quadratic: 0.0,
            saturation: 1.0,
        },
        BackdropRim {
            highlight: 0.0,
            shade: 0.0,
        },
    )
    .unwrap();
    for (displacement, material) in [(0.0, None), (1.0, None), (1.0, Some(material))] {
        let green = create_solid_pipeline_rgb(&device, 0.0, 1.0, 0.0);
        let blue = create_solid_pipeline_rgb(&device, 0.0, 0.0, 1.0);
        let red = create_solid_pipeline_rgb(&device, 1.0, 0.0, 0.0);
        for scale in [1.0, 1.5, 2.0] {
            let calls = Arc::new(AtomicU64::new(0));
            let changed = Arc::new(AtomicBool::new(false));
            let observed = calls.clone();
            let flip = changed.clone();
            let (green, blue, red) = (green.clone(), blue.clone(), red.clone());
            let handler: Arc<ExternalDrawFn<'static>> = Arc::new(move |_, _, _, pass, _| {
                observed.fetch_add(1, Ordering::SeqCst);
                let size = (32.0 * scale) as u32;
                pass.set_scissor_rect(0, 0, size / 2, size);
                pass.set_pipeline(&green);
                pass.draw(0..3, 0..1);
                pass.set_scissor_rect(size / 2, 0, size / 2, size);
                pass.set_pipeline(if flip.load(Ordering::SeqCst) {
                    &red
                } else {
                    &blue
                });
                pass.draw(0..3, 0..1);
            });
            let side = (32.0 * scale) as u32;
            let viewport = Viewport::new(side, side, scale);
            let mut runtime = Runtime::new();
            runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
            runtime.set_root(
                Stack::new()
                    .push_child(ExternalSurface::new(1).on_draw(handler))
                    .push_child(
                        Padding::all(4.0).unwrap().child(
                            harbor_widget::BackdropFilter::new(2.0)
                                .unwrap()
                                .edge_refraction(
                                    harbor_widget::EdgeRefraction::new(4.0, displacement).unwrap(),
                                )
                                .material(material)
                                .border_radius(BorderRadius::all(6.0).unwrap())
                                .child(SizedBox::new(Size::new(24.0, 24.0)).unwrap()),
                        ),
                    )
                    .push_child(
                        Padding::all(13.0).unwrap().child(
                            SizedBox::new(Size::new(6.0, 6.0))
                                .unwrap()
                                .background(Color::RED)
                                .expect("valid color"),
                        ),
                    ),
            );
            runtime.set_viewport(viewport.clone());
            runtime.update(Instant::now());
            let first = encode_filter_frame(&device, &queue, &mut runtime, viewport.clone());
            let at = |pixels: &[u8], x: f32, y: f32| {
                bgra(pixels, (x * scale) as u32, (y * scale) as u32)
            };
            let mixed = at(&first, 15.0, 10.0);
            assert!(
                mixed[0] > 20 && mixed[1] > 80,
                "real background blur at {scale}x: {mixed:?}"
            );
            assert_eq!(
                at(&first, 2.0, 10.0),
                [0, 255, 0, 255],
                "outside filter unchanged"
            );
            assert_eq!(
                at(&first, 4.0, 4.0),
                [0, 255, 0, 255],
                "rounded corner unchanged"
            );
            assert_eq!(
                at(&first, 16.0, 16.0),
                [0, 0, 255, 255],
                "foreground stays sharp"
            );
            assert_eq!(
                calls.load(Ordering::SeqCst),
                1,
                "no replay for background capture"
            );
            assert!(runtime.pending_delta().is_none());
            let retained = encode_filter_frame(&device, &queue, &mut runtime, viewport.clone());
            assert_eq!(
                first, retained,
                "unchanged scene survives retained encoding"
            );
            changed.store(true, Ordering::SeqCst);
            let live = encode_filter_frame(&device, &queue, &mut runtime, viewport);
            let updated = at(&live, 15.0, 10.0);
            assert_eq!(updated[0], 0);
            assert!(updated[2] > 20, "live external output appears through blur");
            assert_eq!(calls.load(Ordering::SeqCst), 3);
        }
    }
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn backdrop_generic_composition_preserves_alpha_clips_and_resize() {
    let (device, queue) = gpu_device();
    let material = harbor_widget::BackdropMaterial::new(
        5.0,
        0.25,
        BackdropTone {
            offset: 0.0,
            slope: 1.0,
            quadratic: 0.0,
            saturation: 1.0,
        },
        BackdropRim {
            highlight: 0.0,
            shade: 0.0,
        },
    )
    .unwrap();
    for (displacement, material) in [(0.0, None), (1.0, None), (1.0, Some(material))] {
        let mut runtime = Runtime::new();
        runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
        let translucent = Color {
            r: 0.0,
            g: 1.0,
            b: 0.0,
            a: 0.5,
        };
        runtime.set_root(
            Stack::new()
                .push_child(
                    SizedBox::new(Size::new(32.0, 32.0))
                        .unwrap()
                        .background(translucent)
                        .expect("valid color"),
                )
                .push_child(
                    Padding::all(4.0).unwrap().child(
                        DecoratedBox::new(
                            BoxDecoration::new().border_radius(BorderRadius::all(8.0).unwrap()),
                        )
                        .clip_behavior(ClipBehavior::AntiAlias)
                        .child(
                            harbor_widget::BackdropFilter::new(3.0)
                                .unwrap()
                                .edge_refraction(
                                    harbor_widget::EdgeRefraction::new(4.0, displacement).unwrap(),
                                )
                                .material(material)
                                .child(SizedBox::new(Size::new(24.0, 24.0)).unwrap()),
                        ),
                    ),
                ),
        );
        for (side, scale) in [(32, 1.0), (64, 2.0), (48, 1.5), (32, 1.0)] {
            let viewport = Viewport::new(side, side, scale);
            runtime.set_viewport(viewport.clone());
            runtime.update(Instant::now());
            let pixels = encode_filter_frame(&device, &queue, &mut runtime, viewport);
            for (x, y) in [(16.0, 16.0), (4.0, 4.0), (2.0, 16.0)] {
                let pixel = bgra(&pixels, (x * scale) as u32, (y * scale) as u32);
                assert!(
                    (i32::from(pixel[3]) - 128).abs() <= 1,
                    "alpha not blended twice: {pixel:?}"
                );
                assert_eq!(pixel[0], 0);
                assert_eq!(pixel[2], 0);
            }
        }
        // Removing the filter returns to the direct target path, without stale blur.
        runtime.set_root(
            SizedBox::new(Size::new(32.0, 32.0))
                .unwrap()
                .background(Color::BLUE)
                .expect("valid color"),
        );
        runtime.update(Instant::now());
        let pixels = encode_filter_frame(&device, &queue, &mut runtime, Viewport::new(32, 32, 1.0));
        assert_eq!(bgra(&pixels, 16, 16), [255, 0, 0, 255]);
    }
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn backdrop_multiple_regions_use_distinct_uniforms_and_respect_ancestor_clip() {
    let (device, queue) = gpu_device();
    for displacement in [0.0, 1.0] {
        let mut runtime = Runtime::new();
        runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
        runtime.set_root(
            Stack::new()
                .push_child(
                    SizedBox::new(Size::new(32.0, 32.0))
                        .unwrap()
                        .background(Color::GREEN)
                        .expect("valid color"),
                )
                .push_child(
                    Padding::new(harbor_widget::Insets {
                        top: 0.0,
                        right: 0.0,
                        bottom: 0.0,
                        left: 16.0,
                    })
                    .unwrap()
                    .child(
                        SizedBox::new(Size::new(16.0, 32.0))
                            .unwrap()
                            .background(Color::BLUE)
                            .expect("valid color"),
                    ),
                )
                .push_child(
                    Padding::new(harbor_widget::Insets {
                        top: 4.0,
                        right: 18.0,
                        bottom: 4.0,
                        left: 4.0,
                    })
                    .unwrap()
                    .child(
                        harbor_widget::BackdropFilter::new(3.0)
                            .unwrap()
                            .edge_refraction(
                                harbor_widget::EdgeRefraction::new(4.0, displacement).unwrap(),
                            )
                            .child(SizedBox::new(Size::new(10.0, 24.0)).unwrap()),
                    ),
                )
                .push_child(
                    Padding::new(harbor_widget::Insets {
                        top: 4.0,
                        right: 4.0,
                        bottom: 4.0,
                        left: 18.0,
                    })
                    .unwrap()
                    .child(
                        DecoratedBox::new(
                            BoxDecoration::new().border_radius(BorderRadius::all(4.0).unwrap()),
                        )
                        .clip_behavior(ClipBehavior::HardEdge)
                        .child(
                            harbor_widget::BackdropFilter::new(2.0)
                                .unwrap()
                                .edge_refraction(
                                    harbor_widget::EdgeRefraction::new(2.0, displacement * 0.5)
                                        .unwrap(),
                                )
                                .child(SizedBox::new(Size::new(10.0, 24.0)).unwrap()),
                        ),
                    ),
                ),
        );
        let viewport = Viewport::new(32, 32, 1.0);
        runtime.set_viewport(viewport.clone());
        runtime.update(Instant::now());
        let pixels = encode_filter_frame(&device, &queue, &mut runtime, viewport);
        let left = bgra(&pixels, 13, 16);
        let right = bgra(&pixels, 18, 16);
        assert!(
            left[0] > 10 && left[1] > 100,
            "first filter not replaced by second params: {left:?}"
        );
        assert!(
            right[0] > 100 && right[1] > 5,
            "second filter samples independently: {right:?}"
        );
        assert_eq!(bgra(&pixels, 15, 16), [0, 255, 0, 255], "gap remains sharp");
        assert_eq!(bgra(&pixels, 17, 16), [255, 0, 0, 255], "gap remains sharp");
        assert_eq!(
            bgra(&pixels, 18, 4),
            [255, 0, 0, 255],
            "rounded ancestor is authoritative"
        );
    }
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn backdrop_material_nonlinear_profile_preserves_center_foreground_and_live_updates() {
    use harbor_widget::{BackdropFilter, BackdropMaterial, EdgeRefraction};
    let (device, queue) = gpu_device();
    let material = BackdropMaterial::new(
        0.0,
        0.0,
        BackdropTone {
            offset: 0.0,
            slope: 1.0,
            quadratic: 0.0,
            saturation: 1.0,
        },
        BackdropRim {
            highlight: 0.0,
            shade: 0.0,
        },
    )
    .unwrap();
    let mut runtime = Runtime::new();
    runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
    for scale in [1.0, 1.5, 2.0] {
        let viewport = Viewport::new((32.0 * scale) as u32, (32.0 * scale) as u32, scale);
        runtime.set_viewport(viewport.clone());
        for alpha in [0.5, 1.0] {
            let start = Color {
                a: alpha,
                ..Color::BLACK
            };
            let end = Color {
                a: alpha,
                ..Color::WHITE
            };
            let filter = |strength, material| {
                BackdropFilter::new(0.0)
                    .unwrap()
                    .edge_refraction(EdgeRefraction::new(5.0, strength).unwrap())
                    .material(material)
            };
            let mut render = |f, a, b| {
                runtime.set_root(material_test_scene(a, b, f));
                runtime.update(Instant::now());
                encode_filter_frame(&device, &queue, &mut runtime, viewport.clone())
            };
            let base = render(filter(0.0, None), start, end);
            let old = render(filter(3.0, None), start, end);
            let new = render(filter(3.0, Some(material)), start, end);
            let at =
                |data: &[u8], x: f32, y: f32| bgra(data, (x * scale) as u32, (y * scale) as u32);
            let b = i32::from(at(&base, 5.0, 16.0)[0]);
            let o = i32::from(at(&old, 5.0, 16.0)[0]);
            let n = i32::from(at(&new, 5.0, 16.0)[0]);
            assert!(
                b < n && n < o,
                "nonlinear lens differs from old smoothstep: {b} < {n} < {o}"
            );
            for (x, y) in [(16.0, 16.0), (2.0, 16.0), (4.0, 4.0), (15.0, 5.0)] {
                assert_eq!(
                    at(&base, x, y),
                    at(&new, x, y),
                    "center/outside/cutout/foreground"
                );
            }
            assert_eq!(at(&new, 5.0, 16.0)[3], at(&base, 5.0, 16.0)[3]);
            let retained = render(filter(3.0, Some(material)), start, end);
            assert_eq!(
                new, retained,
                "material does not compound across retained frames"
            );
            let live = render(filter(3.0, Some(material)), end, start);
            assert_ne!(at(&live, 5.0, 16.0), at(&new, 5.0, 16.0));
            assert_eq!(at(&live, 15.0, 5.0), at(&new, 15.0, 5.0));
            let disabled = render(filter(3.0, None), start, end);
            assert_eq!(old, disabled, "removing material restores legacy output");
        }
    }
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn backdrop_material_rim_responds_to_normals_and_tone_preserves_transparent_alpha() {
    use harbor_widget::{BackdropFilter, BackdropMaterial};
    let (device, queue) = gpu_device();
    let mut runtime = Runtime::new();
    runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
    for scale in [1.0, 1.5, 2.0] {
        let viewport = Viewport::new((32.0 * scale) as u32, (32.0 * scale) as u32, scale);
        runtime.set_viewport(viewport.clone());
        for alpha in [0.0, 0.5, 1.0] {
            let gray = Color {
                r: 0.4,
                g: 0.4,
                b: 0.4,
                a: alpha,
            };
            let mut render = |tone, rim| {
                let m = BackdropMaterial::new(0.0, 0.0, tone, rim).unwrap();
                runtime.set_root(material_test_scene(
                    gray,
                    gray,
                    BackdropFilter::new(0.0).unwrap().material(Some(m)),
                ));
                runtime.update(Instant::now());
                encode_filter_frame(&device, &queue, &mut runtime, viewport.clone())
            };
            let identity = BackdropTone {
                offset: 0.0,
                slope: 1.0,
                quadratic: 0.0,
                saturation: 1.0,
            };
            let base = render(
                identity,
                BackdropRim {
                    highlight: 0.0,
                    shade: 0.0,
                },
            );
            let toned = render(
                BackdropTone {
                    offset: 0.1,
                    slope: 0.8,
                    quadratic: -0.1,
                    saturation: 1.05,
                },
                BackdropRim {
                    highlight: 0.0,
                    shade: 0.0,
                },
            );
            let rim = render(
                identity,
                BackdropRim {
                    highlight: 0.7,
                    shade: 0.6,
                },
            );
            let at =
                |data: &[u8], x: f32, y: f32| bgra(data, (x * scale) as u32, (y * scale) as u32);
            assert_eq!(at(&toned, 16.0, 16.0)[3], at(&base, 16.0, 16.0)[3]);
            let expected = ((0.1 + 0.8 * 0.4 - 0.1 * 0.4 * 0.4) * alpha * 255.0_f32).round() as i32;
            assert!((i32::from(at(&toned, 16.0, 16.0)[0]) - expected).abs() <= 2);
            assert_eq!(at(&rim, 16.0, 16.0), at(&base, 16.0, 16.0));
            assert_eq!(at(&rim, 2.0, 16.0), at(&base, 2.0, 16.0));
            assert_eq!(
                at(&rim, 15.0, 5.0),
                [0, 0, 255, 255],
                "foreground stays sharp over rim"
            );
            if alpha > 0.0 {
                assert!(
                    at(&rim, 12.0, 4.0)[0] > at(&base, 12.0, 4.0)[0],
                    "top highlight"
                );
                assert!(
                    at(&rim, 4.0, 16.0)[0] < at(&base, 4.0, 16.0)[0],
                    "side shade scale={scale} alpha={alpha}: {:?} -> {:?}",
                    at(&base, 4.0, 16.0),
                    at(&rim, 4.0, 16.0)
                );
            }
            for pixel in rim.as_chunks::<4>().0 {
                assert!(
                    pixel[..3].iter().all(|c| *c <= pixel[3]),
                    "premultiplied rim"
                );
            }
        }
    }
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn backdrop_material_broad_frost_blurs_both_axes_and_releases_when_disabled() {
    use harbor_widget::{BackdropFilter, BackdropMaterial};
    let (device, queue) = gpu_device();
    let mut runtime = Runtime::new();
    runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
    let viewport = Viewport::new(32, 32, 1.0);
    runtime.set_viewport(viewport.clone());
    let mut render = |mix| {
        let material = BackdropMaterial::new(
            5.0,
            mix,
            BackdropTone {
                offset: 0.0,
                slope: 1.0,
                quadratic: 0.0,
                saturation: 1.0,
            },
            BackdropRim {
                highlight: 0.0,
                shade: 0.0,
            },
        )
        .unwrap();
        let root = Stack::new()
            .push_child(
                SizedBox::new(Size::new(32.0, 32.0))
                    .unwrap()
                    .background(Color::BLACK)
                    .expect("valid color"),
            )
            .push_child(
                Padding::new(harbor_widget::Insets {
                    top: 15.0,
                    right: 0.0,
                    bottom: 0.0,
                    left: 15.0,
                })
                .unwrap()
                .child(
                    SizedBox::new(Size::new(2.0, 2.0))
                        .unwrap()
                        .background(Color::WHITE)
                        .expect("valid color"),
                ),
            )
            .push_child(
                BackdropFilter::new(0.5)
                    .unwrap()
                    .material(Some(material))
                    .child(SizedBox::new(Size::new(32.0, 32.0)).unwrap()),
            );
        runtime.set_root(root);
        runtime.update(Instant::now());
        encode_filter_frame(&device, &queue, &mut runtime, viewport.clone())
    };
    let base = render(0.0);
    let light = render(1.0);
    let dark = render(-1.0);
    assert!(
        bgra(&light, 20, 16)[0] > bgra(&base, 20, 16)[0],
        "wide horizontal support"
    );
    assert!(
        bgra(&light, 16, 20)[0] > bgra(&base, 16, 20)[0],
        "wide vertical support"
    );
    assert!(
        bgra(&dark, 16, 16)[0] < bgra(&base, 16, 16)[0],
        "dark frost mixes a broader field"
    );
    assert_eq!(
        base,
        render(0.0),
        "turning frost off doesn't retain stale broad pixels"
    );
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn backdrop_pool_shares_textures_across_filters_and_releases_when_empty() {
    use harbor_widget::{BackdropFilter, BackdropMaterial, BackdropRim, BackdropTone};
    let (device, queue) = gpu_device();
    let viewport = Viewport::new(64, 64, 1.0);
    let mut runtime = Runtime::new();
    runtime.init_renderer(&device, wgpu::TextureFormat::Bgra8Unorm);
    runtime.set_viewport(viewport.clone());

    let material = BackdropMaterial::new(
        16.0,
        -0.2,
        BackdropTone {
            offset: 0.0,
            slope: 1.0,
            quadratic: 0.0,
            saturation: 1.0,
        },
        BackdropRim {
            highlight: 0.2,
            shade: 0.2,
        },
    )
    .unwrap();
    let make_filter = || {
        BackdropFilter::new(8.0)
            .unwrap()
            .border_radius(BorderRadius::all(4.0).unwrap())
            .material(Some(material))
            .child(SizedBox::new(Size::new(20.0, 20.0)).unwrap())
    };

    runtime.set_root(
        Stack::new()
            .push_child(
                SizedBox::new(Size::new(64.0, 64.0))
                    .unwrap()
                    .background(Color::BLUE)
                    .expect("valid color"),
            )
            .push_child(make_filter()),
    );
    runtime.update(Instant::now());
    let _ = encode_filter_frame(&device, &queue, &mut runtime, viewport.clone());
    let single_vram = harbor_widget::__bench::offscreen_vram_bytes(&runtime);
    assert!(single_vram > 0);

    // Adding 3 identical-size filters must reuse the single shared pool.
    runtime.set_root(
        Stack::new()
            .push_child(
                SizedBox::new(Size::new(64.0, 64.0))
                    .unwrap()
                    .background(Color::BLUE)
                    .expect("valid color"),
            )
            .push_child(make_filter())
            .push_child(
                Padding::new(harbor_widget::Insets {
                    top: 32.0,
                    left: 0.0,
                    right: 0.0,
                    bottom: 0.0,
                })
                .unwrap()
                .child(make_filter()),
            )
            .push_child(
                Padding::new(harbor_widget::Insets {
                    top: 0.0,
                    left: 32.0,
                    right: 0.0,
                    bottom: 0.0,
                })
                .unwrap()
                .child(make_filter()),
            )
            .push_child(
                Padding::new(harbor_widget::Insets {
                    top: 32.0,
                    left: 32.0,
                    right: 0.0,
                    bottom: 0.0,
                })
                .unwrap()
                .child(make_filter()),
            ),
    );
    runtime.update(Instant::now());
    let _ = encode_filter_frame(&device, &queue, &mut runtime, viewport.clone());
    let quad_vram = harbor_widget::__bench::offscreen_vram_bytes(&runtime);
    assert_eq!(
        quad_vram, single_vram,
        "4 identical-size backdrop filters must share a single scratch pool"
    );

    // Removing all backdrop filters releases frame + pool VRAM completely.
    runtime.set_root(
        SizedBox::new(Size::new(64.0, 64.0))
            .unwrap()
            .background(Color::BLUE)
            .expect("valid color"),
    );
    runtime.update(Instant::now());
    let _ = encode_filter_frame(&device, &queue, &mut runtime, viewport);
    assert_eq!(harbor_widget::__bench::offscreen_vram_bytes(&runtime), 0);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn backdrop_direct_copy_source_matches_offscreen_frame_target_and_saves_frame_vram() {
    let (device, queue) = gpu_device();
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let viewport = Viewport::new(64, 64, 1.0);
    let scene = || {
        Stack::new()
            .push_child(
                SizedBox::new(Size::new(64.0, 64.0))
                    .unwrap()
                    .background(Color::GREEN)
                    .expect("valid color"),
            )
            .push_child(
                Padding::new(harbor_widget::Insets {
                    top: 0.0,
                    left: 32.0,
                    right: 0.0,
                    bottom: 0.0,
                })
                .unwrap()
                .child(
                    SizedBox::new(Size::new(32.0, 64.0))
                        .unwrap()
                        .background(Color::BLUE)
                        .expect("valid color"),
                ),
            )
            .push_child(
                Padding::all(12.0).unwrap().child(
                    harbor_widget::BackdropFilter::new(4.0)
                        .unwrap()
                        .border_radius(BorderRadius::all(6.0).unwrap())
                        .child(SizedBox::new(Size::new(40.0, 40.0)).unwrap()),
                ),
            )
            .push_child(
                Padding::all(28.0).unwrap().child(
                    SizedBox::new(Size::new(8.0, 8.0))
                        .unwrap()
                        .background(Color::RED)
                        .expect("valid color"),
                ),
            )
    };

    let mut offscreen_rt = Runtime::new();
    offscreen_rt.init_renderer(&device, format);
    offscreen_rt.set_viewport(viewport.clone());
    offscreen_rt.set_root(scene());
    offscreen_rt.update(Instant::now());
    let offscreen_pixels =
        encode_filter_frame(&device, &queue, &mut offscreen_rt, viewport.clone());
    let offscreen_vram = harbor_widget::__bench::offscreen_vram_bytes(&offscreen_rt);

    let mut direct_rt = Runtime::new();
    direct_rt.init_renderer(&device, format);
    direct_rt.set_viewport(viewport.clone());
    direct_rt.set_root(scene());
    direct_rt.update(Instant::now());
    let target = test_gpu::readback::target(&device, "direct copy_source backdrop", 64, 64, format);
    let view = target.create_view(&Default::default());
    let mut encoder = device.create_command_encoder(&Default::default());
    direct_rt.encode_frame(
        ExternalDrawGpu::new(&device, &queue, format),
        &mut encoder,
        harbor_widget::renderer::FrameTarget {
            view: &view,
            clear_color: wgpu::Color::TRANSPARENT,
            copy_source: Some(&target),
        },
        viewport,
        false,
    );
    queue.submit(Some(encoder.finish()));
    let direct_pixels = read_texture_sized(&device, &queue, &target, 64);
    let direct_vram = harbor_widget::__bench::offscreen_vram_bytes(&direct_rt);

    assert_eq!(direct_pixels, offscreen_pixels);
    let expected_frame_bytes = 64 * 64 * 4;
    assert_eq!(offscreen_vram - direct_vram, expected_frame_bytes);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn cached_backdrop_at_odd_origin_matches_live_composite_bit_for_bit() {
    use harbor_widget::{BackdropFilter, BackdropMaterial, Padding};
    let (device, queue) = gpu_device();
    for format in [
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureFormat::Bgra8UnormSrgb,
    ] {
        let viewport = Viewport::new(64, 64, 1.0);
        let material = BackdropMaterial::new(
            6.0,
            0.25,
            BackdropTone {
                offset: 0.04,
                slope: 0.9,
                quadratic: 0.0,
                saturation: 1.2,
            },
            BackdropRim {
                highlight: 0.6,
                shade: 0.4,
            },
        )
        .unwrap();
        let mut runtime = Runtime::new();
        runtime.init_renderer(&device, format);
        runtime.set_viewport(viewport.clone());
        runtime.set_root(
            Stack::new()
                .push_child(
                    SizedBox::new(Size::new(64.0, 64.0))
                        .unwrap()
                        .background(Color::BLUE)
                        .expect("valid color"),
                )
                .push_child(
                    Padding::trbl(15.0, 0.0, 0.0, 13.0).unwrap().child(
                        BackdropFilter::new(3.0)
                            .unwrap()
                            .border_radius(BorderRadius::all(8.0).unwrap())
                            .material(Some(material))
                            .child(SizedBox::new(Size::new(37.0, 35.0)).unwrap()),
                    ),
                ),
        );
        runtime.update(Instant::now());
        // Frame 1 uses live fs_composite; Frame 2 populates/blits cached_output.
        let frame1 =
            encode_filter_frame_format(&device, &queue, &mut runtime, viewport.clone(), format);
        let frame2 =
            encode_filter_frame_format(&device, &queue, &mut runtime, viewport.clone(), format);
        let frame3 = encode_filter_frame_format(&device, &queue, &mut runtime, viewport, format);
        assert_eq!(
            frame1, frame2,
            "{format:?}: odd-origin cached backdrop must match live composite bit-for-bit"
        );
        assert_eq!(
            frame2, frame3,
            "{format:?}: cached blit must stay deterministic"
        );
    }
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn glass_mipmap_pyramid_progressively_softens_and_renders_regular_and_clear_on_srgb_and_unorm() {
    use harbor_widget::{BackdropFilter, GlassSpec};
    let (device, queue) = gpu_device();
    for format in [
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureFormat::Bgra8UnormSrgb,
    ] {
        let viewport = Viewport::new(64, 64, 1.0);
        let build_scene = |spec: Option<GlassSpec>| {
            let mut stack = Stack::new()
                .push_child(
                    SizedBox::new(Size::new(64.0, 64.0))
                        .unwrap()
                        .background(Color::from_srgb_u8(20, 30, 50, 255))
                        .unwrap(),
                )
                .push_child(
                    Padding::trbl(0.0, 0.0, 0.0, 31.0).unwrap().child(
                        SizedBox::new(Size::new(2.0, 64.0))
                            .unwrap()
                            .background(Color::WHITE)
                            .unwrap(),
                    ),
                );
            if let Some(glass_spec) = spec {
                stack = stack.push_child(
                    Padding::all(8.0).unwrap().child(
                        BackdropFilter::glass(glass_spec)
                            .border_radius(BorderRadius::all(12.0).unwrap())
                            .child(SizedBox::new(Size::new(48.0, 48.0)).unwrap()),
                    ),
                );
            }
            stack.push_child(
                Padding::all(29.0).unwrap().child(
                    SizedBox::new(Size::new(6.0, 6.0))
                        .unwrap()
                        .background(Color::RED)
                        .unwrap(),
                ),
            )
        };

        let mut rt = Runtime::new();
        rt.init_renderer(&device, format);
        rt.set_viewport(viewport.clone());

        rt.set_root(build_scene(None));
        rt.update(Instant::now());
        let plain = encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format);

        rt.set_root(build_scene(Some(GlassSpec::clear(true))));
        rt.update(Instant::now());
        let clear = encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format);

        rt.set_root(build_scene(Some(GlassSpec::regular(true))));
        rt.update(Instant::now());
        let regular = encode_filter_frame_format(&device, &queue, &mut rt, viewport, format);

        // Sample stripe peak inside the glass above the foreground red square (x=31, y=20).
        let plain_peak = bgra(&plain, 31, 20)[0];
        let clear_peak = bgra(&clear, 31, 20)[0];
        let regular_peak = bgra(&regular, 31, 20)[0];
        assert!(
            plain_peak > clear_peak && clear_peak > regular_peak,
            "{format:?}: Mipmap pyramid should progressively soften stripe: plain={plain_peak}, clear={clear_peak}, regular={regular_peak}"
        );
        // Sample neighbor pixels off the stripe (x=26, y=20) to confirm blur spreads energy.
        let plain_side = bgra(&plain, 26, 20)[0];
        let regular_side = bgra(&regular, 26, 20)[0];
        assert!(
            regular_side > plain_side,
            "{format:?}: Regular blur must spread stripe energy laterally: plain={plain_side}, regular={regular_side}"
        );
        // Foreground red square remains crisp and unblurred.
        assert_eq!(bgra(&regular, 32, 32), [0, 0, 255, 255]);
        assert_eq!(bgra(&clear, 32, 32), [0, 0, 255, 255]);
    }
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn glass_squircle_refraction_bleed_vivid_rim_shadow_outset_and_glow() {
    use harbor_widget::{BackdropFilter, GlassGlow, GlassRecipe, GlassSpec};
    let (device, queue) = gpu_device();
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let viewport = Viewport::new(64, 64, 1.0);

    let mut rt = Runtime::new();
    rt.init_renderer(&device, format);
    rt.set_viewport(viewport.clone());

    let scene = |spec: GlassSpec| {
        Stack::new()
            // Bright white background so drop shadow in outset is clearly measurable.
            .push_child(
                SizedBox::new(Size::new(64.0, 64.0))
                    .unwrap()
                    .background(Color::from_srgb_u8(230, 230, 230, 255))
                    .unwrap(),
            )
            // High-contrast vivid magenta strip just outside the left edge of the card (x=4..12)
            // to test edge color bleed and edge refraction.
            .push_child(
                Padding::trbl(10.0, 0.0, 0.0, 4.0).unwrap().child(
                    SizedBox::new(Size::new(8.0, 36.0))
                        .unwrap()
                        .background(Color::from_srgb_u8(240, 20, 220, 255))
                        .unwrap(),
                ),
            )
            // Glass card at (12, 10) size 40x36 with radius 14.
            .push_child(
                Padding::trbl(10.0, 0.0, 0.0, 12.0).unwrap().child(
                    BackdropFilter::glass(spec)
                        .border_radius(BorderRadius::all(14.0).unwrap())
                        .child(SizedBox::new(Size::new(40.0, 36.0)).unwrap()),
                ),
            )
    };

    // 1. Baseline Regular Dark glass without glow.
    let base_spec = GlassSpec::regular(true);
    rt.set_root(scene(base_spec));
    rt.update(Instant::now());
    let base = encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format);

    // Check integrated drop shadow renders below the card (y=49, outside layout bottom y=46)
    // within outset bounds, darkening the bright 230 background (linear ~202 in Bgra8Unorm).
    let shadow_px = bgra(&base, 32, 49);
    // Sample outside the bottom shadow outset (y=46+15.5=61.5 -> scissor bottom 62) and inside
    // the 64x64 background quad's full-coverage interior (avoiding the 1px edge AA fringe at y=63).
    let outside_px = bgra(&base, 32, 62);
    assert_eq!(
        outside_px[3], 255,
        "background inside y=62 must be opaque: {outside_px:?}"
    );
    assert!(
        shadow_px[0] < 225 && shadow_px[0] + 15 < outside_px[0],
        "integrated drop shadow must darken pixels in bottom outset: shadow={shadow_px:?}, outside={outside_px:?}"
    );

    // Check edge color bleed + refraction near left edge (x=14, y=28): magenta strip has high R & B, low G.
    let left_edge = bgra(&base, 14, 28);
    assert!(
        left_edge[2] > left_edge[1] + 5 && left_edge[0] > left_edge[1] + 5,
        "edge bleed/refraction should pull magenta hue into left glass edge: {left_edge:?}"
    );

    // Check Squircle curvature: at top-right corner box (rect max.x=52, min.y=10, r=14),
    // center of corner arc is (38, 24). At 45deg, circle boundary is at d=14*0.707=9.9 -> (47.9, 14.1).
    // Squircle (n=4.4) extends further out to d=14*0.854=11.96 -> (50.0, 12.0).
    // So (49, 13) is OUTSIDE a circular corner but INSIDE the Apple Squircle corner!
    let squircle_probe = bgra(&base, 49, 13);
    let corner_outside = bgra(&base, 51, 11);
    assert_ne!(
        squircle_probe, corner_outside,
        "Squircle corner must extend past circular arc at 45deg: probe={squircle_probe:?}, outside={corner_outside:?}"
    );

    // Check vivid rim highlight: top edge pixel (32, 11) is brighter than interior (32, 28).
    let top_rim = bgra(&base, 32, 11);
    let interior = bgra(&base, 32, 28);
    assert!(
        top_rim[1] > interior[1],
        "top vivid rim highlight must lift top edge above interior: rim={top_rim:?}, interior={interior:?}"
    );

    // 2. Interactive pointer glow at (32, 28) brightens the interior.
    let glow_spec = base_spec.glow(GlassGlow::new(Point::new(32.0, 28.0), 1.0).unwrap());
    rt.set_root(scene(glow_spec));
    rt.update(Instant::now());
    let glowing = encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format);
    let glow_center = bgra(&glowing, 32, 28);
    assert!(
        glow_center[1] > interior[1] + 10,
        "pointer glow must brighten glass at pointer position: base={interior:?}, glow={glow_center:?}"
    );

    // 3. Zero-refraction comparison verifies dual-ray refraction alters edge sampling.
    let mut no_refract =
        GlassRecipe::for_surface(harbor_widget::GlassMaterial::Regular, 36.0, true);
    no_refract.refract_inner_strength = 0.0;
    no_refract.refract_outer_strength = 0.0;
    rt.set_root(scene(base_spec.recipe(no_refract)));
    rt.update(Instant::now());
    let unrefracted = encode_filter_frame_format(&device, &queue, &mut rt, viewport, format);
    assert_ne!(
        bgra(&base, 14, 28),
        bgra(&unrefracted, 14, 28),
        "dual-ray refraction must displace edge samples"
    );
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn glass_static_cache_invalidates_on_outset_and_crop_damage_and_zero_glass_allocates_zero_vram() {
    use harbor_widget::{BackdropFilter, GlassSpec};
    let (device, queue) = gpu_device();
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let viewport = Viewport::new(64, 64, 1.0);

    let mut rt = Runtime::new();
    rt.init_renderer(&device, format);
    rt.set_viewport(viewport.clone());

    let scene = |outset_strip_color: Color| {
        Stack::new()
            .push_child(
                SizedBox::new(Size::new(64.0, 64.0))
                    .unwrap()
                    .background(Color::from_srgb_u8(200, 200, 200, 255))
                    .unwrap(),
            )
            // Strip sits at y=48..54: strictly OUTSIDE the card's layout rect (y=10..46),
            // but INSIDE the card's bottom drop-shadow outset!
            .push_child(
                Padding::trbl(48.0, 0.0, 0.0, 12.0).unwrap().child(
                    SizedBox::new(Size::new(40.0, 6.0))
                        .unwrap()
                        .background(outset_strip_color)
                        .unwrap(),
                ),
            )
            .push_child(
                Padding::trbl(10.0, 0.0, 0.0, 12.0).unwrap().child(
                    BackdropFilter::glass(GlassSpec::regular(true))
                        .border_radius(BorderRadius::all(12.0).unwrap())
                        .child(SizedBox::new(Size::new(40.0, 36.0)).unwrap()),
                ),
            )
    };

    rt.set_root(scene(Color::GREEN));
    rt.update(Instant::now());
    let f1 = encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format);
    let f2 = encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format);
    assert_eq!(
        f1, f2,
        "cached glass output must match live composite bit-for-bit"
    );
    assert!(harbor_widget::__bench::offscreen_vram_bytes(&rt) > 0);

    // Mutate only the background strip in the outset region -> cache must invalidate!
    rt.set_root(scene(Color::BLUE));
    rt.update(Instant::now());
    let f3 = encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format);
    let before_outset = bgra(&f2, 32, 50);
    let after_outset = bgra(&f3, 32, 50);
    assert!(
        after_outset[0] > before_outset[0] && after_outset[1] < before_outset[1],
        "outset damage must invalidate CachedFilterOutput: before={before_outset:?}, after={after_outset:?}"
    );

    // Removing all glass primitives must release all offscreen VRAM (0 bytes).
    rt.set_root(
        SizedBox::new(Size::new(64.0, 64.0))
            .unwrap()
            .background(Color::BLACK)
            .unwrap(),
    );
    rt.update(Instant::now());
    let _ = encode_filter_frame_format(&device, &queue, &mut rt, viewport, format);
    assert_eq!(
        harbor_widget::__bench::offscreen_vram_bytes(&rt),
        0,
        "zero active glass primitives must allocate 0 offscreen backdrop bytes"
    );
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn glass_group_melts_adjacent_shapes_with_shared_rim_and_shadow_and_soft_blends_overlap() {
    use harbor_widget::{BackdropFilter, GlassGroup, GlassSpec, Row};
    let (device, queue) = gpu_device();
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let viewport = Viewport::new(64, 64, 1.0);

    let mut rt = Runtime::new();
    rt.init_renderer(&device, format);
    rt.set_viewport(viewport.clone());

    // Two adjacent 22x24 shapes separated by a 6dp gap at x=7..29 and x=35..57, y=14..38.
    // Bright background with a vivid green vertical bar right through the 6dp gap (x=29..35)
    // so we can directly distinguish unmelted background vs fused glass bridge!
    let adjacent_scene = |melt: f32| {
        Stack::new()
            .push_child(
                SizedBox::new(Size::new(64.0, 64.0))
                    .unwrap()
                    .background(Color::from_srgb_u8(230, 230, 230, 255))
                    .unwrap(),
            )
            .push_child(
                Padding::trbl(0.0, 0.0, 0.0, 29.0).unwrap().child(
                    SizedBox::new(Size::new(6.0, 64.0))
                        .unwrap()
                        .background(Color::from_srgb_u8(20, 220, 40, 255))
                        .unwrap(),
                ),
            )
            .push_child(
                Padding::trbl(14.0, 0.0, 0.0, 7.0).unwrap().child(
                    GlassGroup::new(GlassSpec::regular(true))
                        .melt(melt)
                        .unwrap()
                        .child(
                            Row::new()
                                .gap(6.0)
                                .unwrap()
                                .push_child(
                                    BackdropFilter::glass(GlassSpec::regular(true))
                                        .border_radius(BorderRadius::all(8.0).unwrap())
                                        .child(
                                            SizedBox::new(Size::new(22.0, 24.0)).unwrap().child(
                                                Padding::all(8.0).unwrap().child(
                                                    SizedBox::new(Size::new(6.0, 6.0))
                                                        .unwrap()
                                                        .background(Color::RED)
                                                        .unwrap(),
                                                ),
                                            ),
                                        ),
                                )
                                .push_child(
                                    BackdropFilter::glass(GlassSpec::regular(true))
                                        .border_radius(BorderRadius::all(8.0).unwrap())
                                        .child(SizedBox::new(Size::new(22.0, 24.0)).unwrap()),
                                ),
                        ),
                ),
            )
    };

    rt.set_root(adjacent_scene(0.0));
    rt.update(Instant::now());
    let unmelted = encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format);

    rt.set_root(adjacent_scene(24.0));
    rt.update(Instant::now());
    let melted = encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format);

    // At the gap center (x=32, y=26):
    // Unmelted has raw vivid green bar; melted fuses the two shapes into a
    // continuous glass bridge blurring the surrounding bright background into the gap!
    let gap_unmelted = bgra(&unmelted, 32, 26);
    let gap_melted = bgra(&melted, 32, 26);
    assert!(
        gap_melted[0] > gap_unmelted[0] + 40 && gap_melted[2] > gap_unmelted[2] + 40,
        "melt > 0 must fuse the gap between adjacent shapes into a blurred glass bridge: unmelted={gap_unmelted:?}, melted={gap_melted:?}"
    );

    // Shared drop shadow below the fused bridge (x=32, y=42) darkens the green bar more when melted.
    let shadow_unmelted = bgra(&unmelted, 32, 42);
    let shadow_melted = bgra(&melted, 32, 42);
    assert!(
        shadow_melted[1] < shadow_unmelted[1],
        "melted bridge must cast a continuous shared drop shadow: unmelted={shadow_unmelted:?}, melted={shadow_melted:?}"
    );

    // Foreground red square inside the left grouped button (x=15..21, y=22..28) remains pixel-sharp!
    assert_eq!(bgra(&melted, 18, 25), [0, 0, 255, 255]);

    // Overlapping shapes with Clark `soft > 0` smoothly soften/blend the contour compared to `soft == 0`.
    let overlap_scene = |soft: f32| {
        Stack::new()
            .push_child(
                SizedBox::new(Size::new(64.0, 64.0))
                    .unwrap()
                    .background(Color::from_srgb_u8(230, 230, 230, 255))
                    .unwrap(),
            )
            .push_child(
                GlassGroup::new(GlassSpec::regular(true))
                    .soft(soft)
                    .unwrap()
                    .child(
                        Stack::new()
                            .push_child(
                                Padding::trbl(10.0, 0.0, 0.0, 8.0).unwrap().child(
                                    BackdropFilter::glass(GlassSpec::regular(true))
                                        .border_radius(BorderRadius::all(6.0).unwrap())
                                        .child(SizedBox::new(Size::new(26.0, 24.0)).unwrap()),
                                ),
                            )
                            .push_child(
                                Padding::trbl(20.0, 0.0, 0.0, 24.0).unwrap().child(
                                    BackdropFilter::glass(GlassSpec::regular(true))
                                        .border_radius(BorderRadius::all(6.0).unwrap())
                                        .child(SizedBox::new(Size::new(30.0, 24.0)).unwrap()),
                                ),
                            ),
                    ),
            )
    };

    rt.set_root(overlap_scene(0.0));
    rt.update(Instant::now());
    let hard_overlap =
        encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format);

    rt.set_root(overlap_scene(10.0));
    rt.update(Instant::now());
    let soft_overlap = encode_filter_frame_format(&device, &queue, &mut rt, viewport, format);

    // Probe the concave corner junction (x=35, y=18) right where the two overlapping boxes meet:
    // soft > 0 smoothly blends the junction rather than leaving a sharp 90-degree step.
    assert_ne!(
        bgra(&hard_overlap, 35, 18),
        bgra(&soft_overlap, 35, 18),
        "Clark soft > 0 must smoothly blend overlapping shapes at their junction"
    );
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn progressive_blur_smoothly_blurs_configured_edges_and_leaves_interior_sharp() {
    use harbor_widget::{IntoChildView, ProgressiveBlur};
    let (device, queue) = gpu_device();
    for format in [
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureFormat::Bgra8UnormSrgb,
    ] {
        let viewport = Viewport::new(64, 64, 1.0);
        let mut rt = Runtime::new();
        rt.init_renderer(&device, format);
        rt.set_viewport(viewport.clone());

        // High-contrast vertical white stripe (x=31..33) and horizontal white stripe (y=31..33)
        // on a dark background so blur attenuation along all 4 edges is directly measurable.
        let build_scene = |edges: Option<[f32; 4]>| {
            let stripes = Stack::new()
                .push_child(
                    SizedBox::new(Size::new(64.0, 64.0))
                        .unwrap()
                        .background(Color::from_srgb_u8(15, 20, 30, 255))
                        .unwrap(),
                )
                .push_child(
                    Padding::trbl(0.0, 0.0, 0.0, 31.0).unwrap().child(
                        SizedBox::new(Size::new(2.0, 64.0))
                            .unwrap()
                            .background(Color::WHITE)
                            .unwrap(),
                    ),
                )
                .push_child(
                    Padding::trbl(31.0, 0.0, 0.0, 0.0).unwrap().child(
                        SizedBox::new(Size::new(64.0, 2.0))
                            .unwrap()
                            .background(Color::WHITE)
                            .unwrap(),
                    ),
                );
            if let Some([t, r, b, l]) = edges {
                ProgressiveBlur::trbl(t, r, b, l)
                    .unwrap()
                    .max_blur(14.0)
                    .unwrap()
                    .child(stripes)
                    .into_child_view()
            } else {
                stripes.into_child_view()
            }
        };

        rt.set_root(build_scene(None));
        rt.update(Instant::now());
        let sharp = encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format);

        rt.set_root(build_scene(Some([20.0, 20.0, 20.0, 20.0])));
        rt.update(Instant::now());
        let blurred =
            encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format);

        // 1. Interior outside all 20dp bands (center x=32, y=32 and x=32, y=26) stays pixel-identical!
        assert_eq!(
            bgra(&blurred, 32, 32),
            bgra(&sharp, 32, 32),
            "{format:?}: interior center must remain completely sharp"
        );
        assert_eq!(
            bgra(&blurred, 32, 26),
            bgra(&sharp, 32, 26),
            "{format:?}: interior stripe outside band must remain completely sharp"
        );

        // 2. Along the top band (x=32, y moving from interior 16 -> edge 2), stripe peak decreases
        //    monotonically as blur increases smoothly with zero hard seams.
        let top_inner = bgra(&blurred, 32, 16)[0];
        let top_mid = bgra(&blurred, 32, 8)[0];
        let top_outer = bgra(&blurred, 32, 2)[0];
        assert!(
            top_inner >= top_mid && top_mid > top_outer,
            "{format:?}: top band must increase blur smoothly toward edge: inner={top_inner}, mid={top_mid}, outer={top_outer}"
        );

        // 3. Bottom, left, and right edges also blur their stripes near the boundary.
        let bottom_outer = bgra(&blurred, 32, 61)[0];
        let left_outer = bgra(&blurred, 2, 32)[0];
        let right_outer = bgra(&blurred, 61, 32)[0];
        assert!(
            bottom_outer < 200 && left_outer < 200 && right_outer < 200,
            "{format:?}: bottom/left/right bands must blur near edges: b={bottom_outer}, l={left_outer}, r={right_outer}"
        );

        // 4. Static cache determinism on second frame.
        let cached = encode_filter_frame_format(&device, &queue, &mut rt, viewport, format);
        assert_eq!(
            blurred, cached,
            "{format:?}: cached progressive blur must match live output"
        );
    }
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn auto_tone_gpu_readback_resolves_dark_then_flips_to_light_without_blocking() {
    use harbor_widget::{BackdropFilter, BuildCx, Component, GlassSpec, GlassTone, Signal, View};
    use std::cell::RefCell;
    use std::rc::Rc;
    use std::time::Duration;

    #[derive(Clone)]
    struct AutoToneScene {
        bright_bg: Signal<bool>,
        observed: Rc<RefCell<Vec<Option<GlassTone>>>>,
    }

    #[derive(Clone)]
    struct DescendantToneReader {
        observed: Rc<RefCell<Vec<Option<GlassTone>>>>,
    }

    impl Component for DescendantToneReader {
        fn build(&self, cx: &mut BuildCx) -> View {
            let tone = cx.glass_tone();
            self.observed.borrow_mut().push(tone);
            SizedBox::new(Size::new(48.0, 48.0))
                .unwrap()
                .background(match tone {
                    Some(GlassTone::Light) => Color::BLACK,
                    _ => Color::WHITE,
                })
                .unwrap()
                .build(cx)
        }
    }

    impl Component for AutoToneScene {
        fn build(&self, cx: &mut BuildCx) -> View {
            cx.track(&self.bright_bg);
            let bg = if *self.bright_bg.read() {
                Color::WHITE
            } else {
                Color::from_srgb_u8(8, 10, 16, 255)
            };
            Stack::new()
                .push_child(
                    SizedBox::new(Size::new(96.0, 96.0))
                        .unwrap()
                        .background(bg)
                        .unwrap(),
                )
                .push_child(
                    Padding::all(24.0).unwrap().child(
                        BackdropFilter::glass(GlassSpec::regular(true).auto_tone())
                            .border_radius(BorderRadius::all(12.0).unwrap())
                            .child(View::deferred(DescendantToneReader {
                                observed: Rc::clone(&self.observed),
                            })),
                    ),
                )
                .build(cx)
        }
    }

    let (device, queue) = gpu_device();
    for format in [
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureFormat::Bgra8UnormSrgb,
    ] {
        let viewport = Viewport::new(96, 96, 1.0);
        let bright_bg = Signal::new(false);
        let observed = Rc::new(RefCell::new(Vec::new()));
        let mut rt = Runtime::new();
        rt.init_renderer(&device, format);
        rt.set_viewport(viewport.clone());
        rt.set_root(AutoToneScene {
            bright_bg: bright_bg.clone(),
            observed: Rc::clone(&observed),
        });

        let mut now = Instant::now();
        rt.update(now);
        let surface_id = rt.metered_glass_surface_ids()[0];

        let target = test_gpu::readback::target(&device, "auto tone target", 96, 96, format);
        let view = target.create_view(&Default::default());

        let submit_frame = |rt: &mut Runtime| {
            let mut encoder = device.create_command_encoder(&Default::default());
            rt.encode_frame(
                ExternalDrawGpu::new(&device, &queue, format),
                &mut encoder,
                harbor_widget::renderer::FrameTarget {
                    view: &view,
                    clear_color: wgpu::Color::BLACK,
                    copy_source: Some(&target),
                },
                viewport.clone(),
                false,
            );
            queue.submit(Some(encoder.finish()));
            rt.on_frame_submitted();
        };

        // 1. Dark backdrop: submit frame and poll asynchronously (non-blocking) until complete.
        submit_frame(&mut rt);
        let mut completed = false;
        for _ in 0..200 {
            rt.poll_luminance_readings(&device);
            now += Duration::from_millis(5);
            rt.update(now);
            if !rt.has_pending_luminance_readbacks() {
                completed = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            completed,
            "{format:?}: dark backdrop readback must complete without deadlock"
        );
        assert_eq!(
            rt.auto_tone_state(surface_id).map(|(t, _)| t),
            Some(GlassTone::Dark),
            "{format:?}: dark backdrop must resolve GlassTone::Dark"
        );
        assert_eq!(
            observed.borrow().last().copied(),
            Some(Some(GlassTone::Dark))
        );

        // 2. Switch backdrop to bright white: async readback must flip tone to GlassTone::Light.
        bright_bg.set(true);
        now += Duration::from_millis(16);
        rt.update(now);
        submit_frame(&mut rt);

        let mut flipped = false;
        for _ in 0..200 {
            rt.poll_luminance_readings(&device);
            now += Duration::from_millis(5);
            rt.update(now);
            if rt.auto_tone_state(surface_id).map(|(t, _)| t) == Some(GlassTone::Light) {
                flipped = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        assert!(
            flipped,
            "{format:?}: bright backdrop must flip Auto Tone to GlassTone::Light"
        );
        assert_eq!(
            observed.borrow().last().copied(),
            Some(Some(GlassTone::Light)),
            "{format:?}: descendant must observe flipped GlassTone::Light"
        );

        // 3. Advance >= 0.3s to verify smooth darkness settles to 0.0 and stops polling.
        now += Duration::from_millis(350);
        let settled = rt.update(now);
        assert_eq!(
            rt.auto_tone_state(surface_id),
            Some((GlassTone::Light, 0.0)),
            "{format:?}: darkness must settle to 0.0 after 0.3s"
        );
        assert_ne!(
            settled.control_flow,
            Some(harbor_widget::ControlFlowEffect::Poll),
            "{format:?}: settled Auto Tone must stop polling"
        );
    }
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn visual_transform_identity_is_pixel_identical_and_scale_translate_moves_glass_and_labels_in_lockstep()
 {
    use harbor_widget::{BackdropFilter, GlassSpec, Icon, LucideIcon, Transform};
    let (device, queue) = gpu_device();
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let viewport = Viewport::new(64, 64, 1.0);

    let mut rt = Runtime::new();
    rt.init_renderer(&device, format);
    rt.set_viewport(viewport.clone());

    let make_card = || {
        BackdropFilter::glass(GlassSpec::regular(true))
            .border_radius(BorderRadius::all(6.0).unwrap())
            .child(
                SizedBox::new(Size::new(24.0, 20.0)).unwrap().child(
                    Stack::new()
                        .push_child(
                            Padding::trbl(6.0, 0.0, 0.0, 8.0).unwrap().child(
                                SizedBox::new(Size::new(8.0, 8.0))
                                    .unwrap()
                                    .background(Color::RED)
                                    .unwrap(),
                            ),
                        )
                        .push_child(
                            Padding::trbl(2.0, 0.0, 0.0, 2.0).unwrap().child(
                                Icon::new(LucideIcon::Plus)
                                    .size(12.0)
                                    .unwrap()
                                    .foreground(Color::WHITE)
                                    .unwrap(),
                            ),
                        ),
                ),
            )
    };

    let bg = || {
        SizedBox::new(Size::new(64.0, 64.0))
            .unwrap()
            .background(Color::from_srgb_u8(40, 80, 140, 255))
            .unwrap()
    };

    // 1. Untransformed baseline at (8, 8), size 24x20 (center = (20, 18)).
    rt.set_root(
        Stack::new().push_child(bg()).push_child(
            Padding::trbl(8.0, 0.0, 0.0, 8.0)
                .unwrap()
                .child(make_card()),
        ),
    );
    rt.update(Instant::now());
    let baseline = encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format);

    // 2. Wrapped in Transform::identity(): must be bit-for-bit pixel-identical!
    rt.set_root(
        Stack::new().push_child(bg()).push_child(
            Padding::trbl(8.0, 0.0, 0.0, 8.0)
                .unwrap()
                .child(Transform::identity().child(make_card())),
        ),
    );
    rt.update(Instant::now());
    let identity = encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format);
    assert_eq!(
        baseline, identity,
        "identity VisualTransform must produce bit-for-bit identical output to untransformed glass/quads/icons"
    );

    // 3. Non-identity scale (1.5x) + translate (+18, +18):
    // Card center moves from (20, 18) -> (38, 36).
    // Card size scales from 24x20 -> 36x30 -> bounds (20..56, 21..51).
    // Inner red 8x8 quad centered at (20, 18) scales to 12x12 centered at (38, 36) -> (32..44, 30..42).
    rt.set_root(
        Stack::new().push_child(bg()).push_child(
            Padding::trbl(8.0, 0.0, 0.0, 8.0).unwrap().child(
                Transform::scale(1.5)
                    .unwrap()
                    .with_translate(18.0, 18.0)
                    .unwrap()
                    .child(make_card()),
            ),
        ),
    );
    rt.update(Instant::now());
    let transformed = encode_filter_frame_format(&device, &queue, &mut rt, viewport, format);

    // Red foreground square moved to (38, 36) and expanded to 12x12 (32..44, 30..42):
    // (42, 36) is inside the scaled 12x12 red square (outside an unscaled 8x8 square at 34..42).
    let moved_red = bgra(&transformed, 42, 39);
    assert_eq!(
        moved_red,
        [0, 0, 255, 255],
        "foreground quad must scale and translate in lockstep without clipping: {moved_red:?}"
    );
    // Original center (20, 18) is no longer red.
    assert_ne!(bgra(&transformed, 20, 18), [0, 0, 255, 255]);
    // Transformed glass card top rim (38, 22) differs from untouched background.
    let raw_bg = bgra(&baseline, 62, 2);
    assert_ne!(bgra(&transformed, 38, 22), raw_bg);
    // Far-away untouched background (62, 2) stays exact background color.
    assert_eq!(bgra(&transformed, 62, 2), raw_bg);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn lifted_lens_ucontent_refracts_foreground_independently_and_renders_chromatic_edge_fringe() {
    use harbor_widget::{BackdropFilter, GlassSpec, LensContentCapture, LensContentSpec};
    let (device, queue) = gpu_device();
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let viewport = Viewport::new(64, 64, 1.0);

    let mut rt = Runtime::new();
    rt.init_renderer(&device, format);
    rt.set_viewport(viewport.clone());

    // Uniform neutral dark gray backdrop behind the control, plus a pure-white vertical
    // foreground stripe (x=28..36, y=6..58) inside LensContentCapture.
    // A lifted 40x36 Lens sits centered at (12..52, 14..50), straddling the white stripe
    // so the stripe crosses both the lens interior and the top/bottom outer fringe bands.
    let render_lens = |rt: &mut Runtime, lens_spec: LensContentSpec| {
        let root = Stack::new()
            .push_child(
                SizedBox::new(Size::new(64.0, 64.0))
                    .unwrap()
                    .background(Color::from_srgb_u8(48, 48, 48, 255))
                    .unwrap(),
            )
            .push_child(
                LensContentCapture::new().child(
                    Stack::new()
                        .push_child(
                            Padding::trbl(0.0, 0.0, 0.0, 28.0).unwrap().child(
                                SizedBox::new(Size::new(8.0, 64.0))
                                    .unwrap()
                                    .background(Color::WHITE)
                                    .unwrap(),
                            ),
                        )
                        .push_child(
                            Padding::trbl(14.0, 0.0, 0.0, 12.0).unwrap().child(
                                BackdropFilter::glass(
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

    // 1. No magnification/refraction/fringe baseline.
    let neutral = render_lens(&mut rt, LensContentSpec::new(0.0, 1.0, 0.0, 10.0).unwrap());
    // 2. Magnified + refracted uContent without fringe.
    let magnified = render_lens(
        &mut rt,
        LensContentSpec::new(10.0, 1.35, 0.0, 10.0).unwrap(),
    );
    // 3. Magnified + refracted uContent WITH 7-tap RGB chromatic edge fringe.
    let fringed = render_lens(
        &mut rt,
        LensContentSpec::new(10.0, 1.35, 0.95, 10.0).unwrap(),
    );

    // Independent magnification check: x=37 is outside the original 28..36 white stripe
    // (1px past right edge). At 1.35x magnification around center x=32, the stripe widens
    // to ~32 +/- 5.4 -> x=26.6..37.4, so (37, 32) must brighten substantially!
    let neutral_edge = bgra(&neutral, 37, 32);
    let mag_edge = bgra(&magnified, 37, 32);
    assert!(
        mag_edge[1] > neutral_edge[1] + 50,
        "lifted Lens uContent must magnify/bend foreground independently of uniform backdrop: neutral={neutral_edge:?}, magnified={mag_edge:?}"
    );

    // Outside the lens (y=1, x=32), the foreground white stripe stays crisp and neutral!
    let out_px = bgra(&fringed, 32, 1);
    assert!(
        out_px[0] >= 250 && out_px[0] == out_px[1] && out_px[1] == out_px[2],
        "outside foreground stripe must stay crisp white: {out_px:?}"
    );

    // 7-tap RGB chromatic edge fringe check: scan the top outer fringe band (y=15..23, x=26..38)
    // where the neutral white stripe meets the neutral gray backdrop.
    let max_rb_diff = |buf: &[u8]| -> u8 {
        let mut max_diff = 0u8;
        for y in 15..23 {
            for x in 26..39 {
                let px = bgra(buf, x, y);
                let diff = px[2].abs_diff(px[0]);
                max_diff = max_diff.max(diff);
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

    // Removing the lens and glass releases the uContent scratch target (0 VRAM).
    rt.set_root(
        SizedBox::new(Size::new(64.0, 64.0))
            .unwrap()
            .background(Color::BLACK)
            .unwrap(),
    );
    rt.update(Instant::now());
    let _ = encode_filter_frame_format(&device, &queue, &mut rt, viewport, format);
    assert_eq!(
        harbor_widget::__bench::offscreen_vram_bytes(&rt),
        0,
        "removing lens glass must release pooled uContent scratch VRAM"
    );
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn reusable_glass_toolbar_segmented_menu_and_highlight_render_cleanly() {
    use harbor_widget::prelude::*;
    let (device, queue) = gpu_device();
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let width = 320u32;
    let height = 240u32;
    let viewport = Viewport::new(width, height, 1.0);
    let bytes_per_row = width * 4; // 1280 is a multiple of 256 (COPY_BYTES_PER_ROW_ALIGNMENT)

    let render_320x240 = |rt: &mut Runtime| -> Vec<u8> {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("reusable-glass-controls-test"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        rt.encode_frame(
            ExternalDrawGpu::new(&device, &queue, format),
            &mut encoder,
            harbor_widget::renderer::FrameTarget {
                view: &view,
                clear_color: wgpu::Color::TRANSPARENT,
                copy_source: None,
            },
            viewport.clone(),
            false,
        );
        queue.submit(Some(encoder.finish()));
        let read_enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        test_gpu::readback::read(
            &device,
            &queue,
            read_enc,
            &texture,
            test_gpu::readback::Rows::Padded(bytes_per_row),
        )
    };

    let mut rt = Runtime::new();
    rt.init_renderer(&device, format);
    rt.set_viewport(viewport.clone());

    let backdrop = Stack::new()
        .push_child(
            SizedBox::new(Size::new(320.0, 240.0))
                .unwrap()
                .background(Color::from_srgb_u8(24, 34, 62, 255))
                .unwrap(),
        )
        .push_child(
            Padding::trbl(20.0, 0.0, 0.0, 40.0).unwrap().child(
                SizedBox::new(Size::new(240.0, 80.0))
                    .unwrap()
                    .background(Color::from_srgb_u8(210, 90, 140, 255))
                    .unwrap(),
            ),
        );

    rt.set_root(backdrop.clone());
    rt.update(Instant::now());
    let plain_backdrop = render_320x240(&mut rt);

    // 1. GlassToolbar split by GlassToolbarSpacer into two melted GlassGroup islands.
    let toolbar_scene = Stack::new().push_child(backdrop.clone()).push_child(
        Padding::all(12.0).unwrap().child(
            SizedBox::new(Size::new(296.0, 48.0)).unwrap().child(
                GlassToolbar::new()
                    .melt(14.0)
                    .unwrap()
                    .push_child(GlassButton::text("New"))
                    .push_child(GlassToolbarSeparator::new())
                    .push_child(GlassButton::text("Split"))
                    .push_child(GlassToolbarSpacer::new())
                    .push_child(GlassButton::icon_only(LucideIcon::Bell)),
            ),
        ),
    );
    rt.set_root(toolbar_scene);
    rt.update(Instant::now());
    let toolbar_px = render_320x240(&mut rt);
    assert_ne!(
        toolbar_px, plain_backdrop,
        "GlassToolbar scene must visibly render melted glass islands over backdrop"
    );

    // 2. GlassSegmentedControl with lifted Lens over labels.
    let seg_scene = Stack::new().push_child(backdrop.clone()).push_child(
        Padding::all(20.0).unwrap().child(
            SizedBox::width(260.0).unwrap().child(
                GlassSegmentedControl::new(
                    [
                        ("a".to_string(), "Regular".to_string()),
                        ("b".to_string(), "Clear".to_string()),
                        ("c".to_string(), "Lens".to_string()),
                    ],
                    "b".to_string(),
                )
                .preview_lifted(true),
            ),
        ),
    );
    rt.set_root(seg_scene);
    rt.update(Instant::now());
    let seg_px = render_320x240(&mut rt);
    assert_ne!(
        seg_px, plain_backdrop,
        "GlassSegmentedControl lifted Lens scene must render visibly over labels"
    );

    // 3. GlassMenu mid-Morph (progress = 0.5, active melt & soft).
    let menu_scene = Stack::new().push_child(backdrop.clone()).push_child(
        Padding::all(16.0).unwrap().child(
            GlassMenu::new("Actions")
                .open(true)
                .preview_morph_progress(Some(0.5))
                .item(GlassMenuItem::new("New Tab"))
                .item(GlassMenuItem::new("Split Right")),
        ),
    );
    rt.set_root(menu_scene);
    rt.update(Instant::now());
    let menu_px = render_320x240(&mut rt);
    assert_ne!(
        menu_px, plain_backdrop,
        "GlassMenu mid-Morph scene must render visibly over backdrop"
    );

    // 4. GlassHighlight sliding capsule over rows.
    let hl_scene = Stack::new().push_child(backdrop).push_child(
        Padding::all(20.0).unwrap().child(
            GlassHighlight::new()
                .target_rect(Some(Rect::from_min_size(
                    Point::new(0.0, 28.0),
                    Size::new(200.0, 32.0),
                )))
                .child(
                    Column::new()
                        .gap(4.0)
                        .unwrap()
                        .push_child(SizedBox::new(Size::new(200.0, 24.0)).unwrap())
                        .push_child(
                            SizedBox::new(Size::new(200.0, 32.0))
                                .unwrap()
                                .child(TextLabel::new("Highlighted Row")),
                        ),
                ),
        ),
    );
    rt.set_root(hl_scene);
    rt.update(Instant::now());
    let hl_px = render_320x240(&mut rt);
    assert_ne!(
        hl_px, plain_backdrop,
        "GlassHighlight scene must render visibly over backdrop"
    );
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn glass_diagonal_specular_rim_is_crisp_and_dark_hairline_frames_white_background() {
    use harbor_widget::{BackdropFilter, GlassSpec};
    let (device, queue) = gpu_device();
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let viewport = Viewport::new(64, 64, 1.0);

    let mut rt = Runtime::new();
    rt.init_renderer(&device, format);
    rt.set_viewport(viewport.clone());

    let mut render_over = |bg: Color| {
        let scene = Stack::new()
            .push_child(
                SizedBox::new(Size::new(64.0, 64.0))
                    .unwrap()
                    .background(bg)
                    .unwrap(),
            )
            .push_child(
                Padding::trbl(12.0, 0.0, 0.0, 12.0).unwrap().child(
                    BackdropFilter::glass(GlassSpec::regular(true))
                        .border_radius(BorderRadius::all(12.0).unwrap())
                        .child(SizedBox::new(Size::new(40.0, 40.0)).unwrap()),
                ),
            );
        rt.set_root(scene);
        rt.update(Instant::now());
        encode_filter_frame_format(&device, &queue, &mut rt, viewport.clone(), format)
    };

    // 1. Over a dark background: diagonal top-left & bottom-right corners show crisp specular
    //    highlights while pixels 5dp inward remain clean interior (no wide muddy rim fog).
    let dark_px = render_over(Color::from_srgb_u8(30, 35, 45, 255));
    let center = bgra(&dark_px, 32, 32);
    // Card is (12, 12)..(52, 52) with squircle radius 12. At 45deg, squircle edge is ~1.76dp
    // inside the corner bounding box -> top-left edge is around (14, 14), bottom-right around (49, 49).
    let tl_rim = bgra(&dark_px, 14, 14);
    let br_rim = bgra(&dark_px, 49, 49);
    let inner_band = bgra(&dark_px, 32, 17);
    assert!(
        tl_rim[1] > center[1] + 25,
        "top-left diagonal specular rim must shine brightly over dark background: tl_rim={tl_rim:?}, center={center:?}"
    );
    assert!(
        br_rim[1] > center[1] + 8,
        "bottom-right diagonal bounce rim must lift over dark background: br_rim={br_rim:?}, center={center:?}"
    );
    assert!(
        (i32::from(inner_band[1]) - i32::from(center[1])).abs() <= 6,
        "5dp inward from top edge must not be washed out by wide rim fog: inner_band={inner_band:?}, center={center:?}"
    );

    // 2. Over a pure white background: outer hairline right above the top edge (y=11, where d in (0, 0.75]
    //    and drop shadow is shifted downward) must draw a crisp dark contour (< 250) to frame the glass.
    let white_px = render_over(Color::WHITE);
    let top_hairline = bgra(&white_px, 32, 11);
    assert!(
        top_hairline[0] < 250 && top_hairline[1] < 250 && top_hairline[2] < 250,
        "outer hairline must darken pure white background outside top edge to frame glass: {top_hairline:?}"
    );
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn glass_followup_controls_render_resting_and_lifted_knob_thumb_lenses() {
    use harbor_widget::{GlassPad, GlassSlider, GlassSwitch, GradientStop, LinearGradient, Paint};

    let (device, queue) = gpu_device();
    let format = wgpu::TextureFormat::Bgra8Unorm;
    let width = 320u32;
    let height = 240u32;
    let viewport = Viewport::new(width, height, 1.0);
    let bytes_per_row = width * 4;

    let render_320x240 = |rt: &mut Runtime| -> Vec<u8> {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("glass_followup_controls_target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        rt.encode_frame(
            ExternalDrawGpu::new(&device, &queue, format),
            &mut encoder,
            harbor_widget::renderer::FrameTarget {
                view: &view,
                clear_color: wgpu::Color::TRANSPARENT,
                copy_source: None,
            },
            viewport.clone(),
            false,
        );
        queue.submit(Some(encoder.finish()));
        let read_enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        test_gpu::readback::read(
            &device,
            &queue,
            read_enc,
            &texture,
            test_gpu::readback::Rows::Padded(bytes_per_row),
        )
    };

    let mut rt = Runtime::new();
    rt.init_renderer(&device, format);
    rt.set_viewport(viewport.clone());

    let backdrop = Stack::new()
        .push_child(
            SizedBox::new(Size::new(320.0, 240.0))
                .unwrap()
                .background(Color::from_srgb_u8(20, 30, 56, 255))
                .unwrap(),
        )
        .push_child(
            Padding::trbl(24.0, 0.0, 0.0, 32.0).unwrap().child(
                SizedBox::new(Size::new(256.0, 120.0))
                    .unwrap()
                    .background(Color::from_srgb_u8(180, 92, 162, 255))
                    .unwrap(),
            ),
        );

    rt.set_root(backdrop.clone());
    rt.update(Instant::now());
    let plain_backdrop = render_320x240(&mut rt);

    // 1. GlassSwitch resting vs lifted Knob lens.
    let switch_rest = Stack::new()
        .push_child(backdrop.clone())
        .push_child(Padding::all(24.0).unwrap().child(GlassSwitch::new(true)));
    rt.set_root(switch_rest);
    rt.update(Instant::now());
    let switch_rest_px = render_320x240(&mut rt);
    assert_ne!(
        switch_rest_px, plain_backdrop,
        "resting GlassSwitch must render visibly over backdrop"
    );

    let switch_lifted = Stack::new().push_child(backdrop.clone()).push_child(
        Padding::all(24.0)
            .unwrap()
            .child(GlassSwitch::new(true).preview_lifted(true)),
    );
    rt.set_root(switch_lifted);
    rt.update(Instant::now());
    let switch_lifted_px = render_320x240(&mut rt);
    assert_ne!(
        switch_lifted_px, switch_rest_px,
        "lifted Knob GlassSwitch must differ visually from resting state"
    );

    // 2. GlassSlider resting vs lifted Thumb lens (with ticks).
    let slider_rest = Stack::new().push_child(backdrop.clone()).push_child(
        Padding::all(24.0).unwrap().child(
            SizedBox::width(240.0).unwrap().child(
                GlassSlider::new(50.0)
                    .range(0.0, 100.0)
                    .unwrap()
                    .ticks([0.0, 25.0, 50.0, 75.0, 100.0]),
            ),
        ),
    );
    rt.set_root(slider_rest);
    rt.update(Instant::now());
    let slider_rest_px = render_320x240(&mut rt);
    assert_ne!(
        slider_rest_px, plain_backdrop,
        "resting GlassSlider must render visibly over backdrop"
    );

    let slider_lifted = Stack::new().push_child(backdrop.clone()).push_child(
        Padding::all(24.0).unwrap().child(
            SizedBox::width(240.0).unwrap().child(
                GlassSlider::new(50.0)
                    .range(0.0, 100.0)
                    .unwrap()
                    .ticks([0.0, 25.0, 50.0, 75.0, 100.0])
                    .preview_lifted(true),
            ),
        ),
    );
    rt.set_root(slider_lifted);
    rt.update(Instant::now());
    let slider_lifted_px = render_320x240(&mut rt);
    assert_ne!(
        slider_lifted_px, slider_rest_px,
        "lifted Thumb GlassSlider must differ visually from resting state"
    );

    // 3. GlassPad resting vs lifted Knob lens over a LinearGradient fill.
    let pad_grad = LinearGradient::new(
        Point::new(0.0, 0.0),
        Point::new(1.0, 1.0),
        &[
            GradientStop::new(0.0, Color::from_srgb_u8(56, 132, 255, 220)),
            GradientStop::new(1.0, Color::from_srgb_u8(244, 114, 182, 220)),
        ],
    )
    .unwrap();
    let pad_rest = Stack::new().push_child(backdrop.clone()).push_child(
        Padding::all(24.0).unwrap().child(
            GlassPad::new(0.5, 0.5)
                .size(Size::new(200.0, 140.0))
                .unwrap()
                .fill(Paint::LinearGradient(pad_grad))
                .unwrap(),
        ),
    );
    rt.set_root(pad_rest);
    rt.update(Instant::now());
    let pad_rest_px = render_320x240(&mut rt);
    assert_ne!(
        pad_rest_px, plain_backdrop,
        "resting GlassPad must render visibly over backdrop"
    );

    let pad_lifted = Stack::new().push_child(backdrop).push_child(
        Padding::all(24.0).unwrap().child(
            GlassPad::new(0.5, 0.5)
                .size(Size::new(200.0, 140.0))
                .unwrap()
                .fill(Paint::LinearGradient(pad_grad))
                .unwrap()
                .preview_lifted(true),
        ),
    );
    rt.set_root(pad_lifted);
    rt.update(Instant::now());
    let pad_lifted_px = render_320x240(&mut rt);
    assert_ne!(
        pad_lifted_px, pad_rest_px,
        "lifted Knob GlassPad must differ visually from resting state"
    );
}
