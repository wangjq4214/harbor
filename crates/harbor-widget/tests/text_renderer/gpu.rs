use super::*;

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_construct_text_renderer_with_supported_formats() {
    let (device, _queue) = gpu_device();
    let atlas_texture = create_atlas_texture(&device);
    let atlas_sampler = create_atlas_sampler(&device);
    let (bind_layout, bind_group) = create_bind_group(&device, &atlas_texture, &atlas_sampler);
    for format in [
        wgpu::TextureFormat::Bgra8Unorm,
        wgpu::TextureFormat::Rgba8Unorm,
    ] {
        eprintln!("construct TextRenderer with {format:?}");
        let _renderer = TextRenderer::new(&device, format, &bind_layout, &bind_group);
    }
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_leave_glyph_pixels_unchanged_when_clip_policy_is_none() {
    // Arrange
    let (device, queue) = gpu_device();
    let none_clip = RoundedClip::new(
        Rect::from_min_size(Point::ZERO, Size::new(32.0, 32.0)),
        BorderRadius::all(8.0).unwrap(),
        ClipBehavior::None,
    )
    .unwrap();

    // Act
    let unclipped = render_text_item(&device, &queue, text_item(Vec::new()));
    let none_policy = render_text_item(&device, &queue, text_item(vec![none_clip]));

    // Assert
    assert_eq!(unclipped, none_policy);
    assert_eq!(bgra(&unclipped, 0, 0)[2], 255);
    assert_eq!(bgra(&unclipped, 16, 16)[2], 255);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_clip_glyph_pixels_outside_rounded_corner_when_hard_edge_is_active() {
    // Arrange
    let (device, queue) = gpu_device();
    let clip = RoundedClip::new(
        Rect::from_min_size(Point::ZERO, Size::new(32.0, 32.0)),
        BorderRadius::all(8.0).unwrap(),
        ClipBehavior::HardEdge,
    )
    .unwrap();

    // Act
    let pixels = render_text_item(&device, &queue, text_item(vec![clip]));

    // Assert
    assert_eq!(bgra(&pixels, 0, 0), [0, 0, 0, 0]);
    assert_eq!(bgra(&pixels, 16, 16)[2], 255);
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn should_keep_straight_edge_glyph_pixels_when_clip_is_rounded_not_aabb() {
    // Arrange
    let (device, queue) = gpu_device();
    let clip = RoundedClip::new(
        Rect::from_min_size(Point::ZERO, Size::new(32.0, 32.0)),
        BorderRadius::all(8.0).unwrap(),
        ClipBehavior::HardEdge,
    )
    .unwrap();

    // Act
    let pixels = render_text_item(&device, &queue, text_item(vec![clip]));

    // Assert
    assert_eq!(bgra(&pixels, 0, 0), [0, 0, 0, 0]);
    assert!(
        bgra(&pixels, 16, 0)[2] > 200,
        "straight top edge must remain; an inscribed scissor would drop it: {:?}",
        bgra(&pixels, 16, 0)
    );
}

#[test]
#[ignore = "gpu: run the matching explicit test recipe"]
fn visual_transform_identity_is_pixel_identical_and_scale_translate_shifts_glyphs() {
    use harbor_widget::VisualTransform;
    let (device, queue) = gpu_device();

    let mut base_item = text_item(Vec::new());
    base_item.primitive = Primitive::text("X", Point::new(4.0, 4.0), Color::RED);
    // Shrink glyph size via transform test: text_item uses a 32x32 glyph in tests/text_renderer.rs;
    // scale down to 0.25x (8x8) and translate (+12, +10) around (4, 4) -> (16..24, 14..22).
    let untransformed = render_text_item(&device, &queue, base_item.clone());

    let mut id_item = base_item.clone();
    id_item.transform = VisualTransform::new(Point::new(16.0, 16.0), 1.0, 1.0, 0.0, 0.0).unwrap();
    let identity = render_text_item(&device, &queue, id_item);
    assert_eq!(
        untransformed, identity,
        "identity VisualTransform must produce bit-for-bit identical text output"
    );

    let mut moved_item = base_item;
    moved_item.transform =
        VisualTransform::new(Point::new(4.0, 4.0), 0.25, 0.25, 12.0, 10.0).unwrap();
    let moved = render_text_item(&device, &queue, moved_item);
    // Inside transformed 8x8 glyph (16..24, 14..22) -> red pixel; outside (6, 6) -> transparent.
    assert_eq!(bgra(&moved, 20, 18), [0, 0, 255, 255]);
    assert_eq!(bgra(&moved, 6, 6), [0, 0, 0, 0]);
}
