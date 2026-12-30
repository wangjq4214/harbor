use super::*;
use crate::decoration::BorderRadius;
use crate::layout::{Point, Size};
use crate::scene::primitive::ExternalDrawMode;

fn clip(rect: Rect, radius: f32, behavior: ClipBehavior) -> RoundedClip {
    RoundedClip::new(rect, BorderRadius::all(radius).unwrap(), behavior).unwrap()
}

fn overlapping_hard_edge_clip(rect: Rect) -> [RoundedClip; 1] {
    [clip(
        Rect::from_min_size(
            Point::new(rect.min.x + 10.0, rect.min.y - 10.0),
            Size::new(20.0, rect.size().height + 20.0),
        ),
        4.0,
        ClipBehavior::HardEdge,
    )]
}

#[test]
fn should_draw_without_mask_when_clips_are_empty() {
    let viewport = Viewport::new(800, 600, 1.0);
    let rect = Rect::from_min_size(Point::new(10.0, 20.0), Size::new(100.0, 50.0));

    let plan = ExternalClipPlan::from(rect, &[], &viewport);

    match plan {
        ExternalClipPlan::Draw {
            scissor,
            apply_rounded_mask,
        } => {
            assert_eq!(scissor, (10, 20, 100, 50));
            assert!(!apply_rounded_mask);
        }
        ExternalClipPlan::Skip => panic!("drawable allocation must not skip"),
    }
}

#[test]
fn should_ignore_none_clips_when_planning_external_mask() {
    let viewport = Viewport::new(800, 600, 1.0);
    let rect = Rect::from_min_size(Point::ZERO, Size::new(40.0, 40.0));
    let clips = [clip(rect, 8.0, ClipBehavior::None)];

    let plan = ExternalClipPlan::from(rect, &clips, &viewport);

    match plan {
        ExternalClipPlan::Draw {
            apply_rounded_mask, ..
        } => assert!(!apply_rounded_mask),
        ExternalClipPlan::Skip => panic!("None clip must not skip a drawable allocation"),
    }
}

#[test]
fn should_set_mask_when_hard_edge_or_anti_alias_clip_is_active() {
    let viewport = Viewport::new(800, 600, 1.0);
    let rect = Rect::from_min_size(Point::ZERO, Size::new(40.0, 40.0));

    for behavior in [ClipBehavior::HardEdge, ClipBehavior::AntiAlias] {
        let clips = [clip(rect, 8.0, behavior)];
        match ExternalClipPlan::from(rect, &clips, &viewport) {
            ExternalClipPlan::Draw {
                apply_rounded_mask, ..
            } => assert!(apply_rounded_mask),
            ExternalClipPlan::Skip => panic!("{behavior:?} clip must draw with a mask"),
        }
    }
}

#[test]
fn should_skip_when_allocation_or_surface_is_empty() {
    let rect = Rect::from_min_size(Point::ZERO, Size::new(40.0, 40.0));
    assert!(matches!(
        ExternalClipPlan::from(rect, &[], &Viewport::new(0, 256, 1.0)),
        ExternalClipPlan::Skip
    ));
    let empty = Rect::from_min_size(Point::ZERO, Size::ZERO);
    assert!(matches!(
        ExternalClipPlan::from(empty, &[], &Viewport::new(256, 256, 1.0)),
        ExternalClipPlan::Skip
    ));
}

#[test]
fn should_skip_when_ancestor_clip_aabb_does_not_overlap_allocation() {
    let viewport = Viewport::new(800, 600, 1.0);
    let rect = Rect::from_min_size(Point::new(100.0, 100.0), Size::new(40.0, 40.0));
    let clips = [clip(
        Rect::from_min_size(Point::ZERO, Size::new(20.0, 20.0)),
        4.0,
        ClipBehavior::HardEdge,
    )];

    assert!(matches!(
        ExternalClipPlan::from(rect, &clips, &viewport),
        ExternalClipPlan::Skip
    ));
}

#[test]
fn should_intersect_scissor_with_overlapping_ancestor_clip_aabb() {
    let viewport = Viewport::new(800, 600, 1.0);
    let rect = Rect::from_min_size(Point::new(10.0, 10.0), Size::new(40.0, 40.0));
    let clips = [clip(
        Rect::from_min_size(Point::new(20.0, 0.0), Size::new(20.0, 80.0)),
        4.0,
        ClipBehavior::HardEdge,
    )];

    match ExternalClipPlan::from(rect, &clips, &viewport) {
        ExternalClipPlan::Draw {
            scissor,
            apply_rounded_mask,
        } => {
            assert_eq!(scissor, (20, 10, 20, 40));
            assert!(apply_rounded_mask);
        }
        ExternalClipPlan::Skip => panic!("overlapping clip AABB must remain drawable"),
    }
}

#[test]
fn should_intersect_scissor_at_one_and_a_half_and_two_times_scale() {
    let rect = Rect::from_min_size(Point::new(10.0, 10.0), Size::new(20.0, 20.0));
    let clip_rect = Rect::from_min_size(Point::new(15.0, 0.0), Size::new(20.0, 40.0));
    let clips = [clip(clip_rect, 4.0, ClipBehavior::AntiAlias)];

    for (scale, expected) in [
        (2.0, (30, 20, 30, 40)),
        // Fractional clip edges round outward: 22.5 -> 22, 52.5 -> 53.
        (1.5, (22, 15, 23, 30)),
    ] {
        match ExternalClipPlan::from(rect, &clips, &Viewport::new(800, 600, scale)) {
            ExternalClipPlan::Draw { scissor, .. } => {
                assert_eq!(scissor, expected, "scale={scale}");
            }
            ExternalClipPlan::Skip => panic!("{scale}x overlapping clip must remain drawable"),
        }
    }
}

#[test]
fn should_draw_without_mask_when_none_clip_aabb_is_disjoint() {
    // Arrange
    let viewport = Viewport::new(800, 600, 1.0);
    let rect = Rect::from_min_size(Point::new(100.0, 100.0), Size::new(40.0, 40.0));
    let clips = [clip(
        Rect::from_min_size(Point::ZERO, Size::new(20.0, 20.0)),
        4.0,
        ClipBehavior::None,
    )];

    // Act
    let plan = ExternalClipPlan::from(rect, &clips, &viewport);

    // Assert
    match plan {
        ExternalClipPlan::Draw {
            scissor,
            apply_rounded_mask,
        } => {
            assert_eq!(scissor, (100, 100, 40, 40));
            assert!(!apply_rounded_mask);
        }
        ExternalClipPlan::Skip => panic!("None clip must not skip a drawable allocation"),
    }
}

#[test]
fn should_keep_callback_id_and_geometry_when_rounded_clip_is_active() {
    // Arrange
    let viewport = Viewport::new(800, 600, 2.0);
    let rect = Rect::from_min_size(Point::new(10.0, 20.0), Size::new(40.0, 30.0));
    let clips = overlapping_hard_edge_clip(rect);
    let draw_id = 7;

    // Act
    let invocation = plan_external_draw(draw_id, rect, &clips, &viewport, true, false)
        .expect("overlapping rounded clip must remain drawable");

    // Assert
    assert_eq!(invocation.id, draw_id);
    assert_eq!(invocation.context.logical_rect, rect);
    assert_eq!(invocation.context.surface_size(), (800, 600));
    assert_eq!(invocation.context.scale_factor(), 2.0);
    assert!(invocation.apply_rounded_mask);
    assert_ne!(invocation.scissor, invocation.context.scissor_rect());
}

#[test]
fn should_use_live_mode_when_eligible_and_rounded_clip_is_active() {
    // Arrange
    let viewport = Viewport::new(800, 600, 1.0);
    let rect = Rect::from_min_size(Point::new(10.0, 10.0), Size::new(40.0, 40.0));
    let clips = overlapping_hard_edge_clip(rect);

    // Act
    let invocation = plan_external_draw(1, rect, &clips, &viewport, true, false)
        .expect("overlapping rounded clip must remain drawable");

    // Assert
    assert_eq!(invocation.mode, ExternalDrawMode::Live);
}

#[test]
fn should_use_retain_mode_when_ineligible_without_commit_and_rounded_clip_is_active() {
    // Arrange
    let viewport = Viewport::new(800, 600, 1.0);
    let rect = Rect::from_min_size(Point::new(10.0, 10.0), Size::new(40.0, 40.0));
    let clips = overlapping_hard_edge_clip(rect);

    // Act
    let invocation = plan_external_draw(1, rect, &clips, &viewport, false, false)
        .expect("overlapping rounded clip must remain drawable");

    // Assert
    assert_eq!(invocation.mode, ExternalDrawMode::Retain);
}

#[test]
fn should_use_live_mode_when_commit_overrides_ineligible_and_rounded_clip_is_active() {
    // Arrange
    let viewport = Viewport::new(800, 600, 1.0);
    let rect = Rect::from_min_size(Point::new(10.0, 10.0), Size::new(40.0, 40.0));
    let clips = overlapping_hard_edge_clip(rect);

    // Act
    let invocation = plan_external_draw(1, rect, &clips, &viewport, false, true)
        .expect("overlapping rounded clip must remain drawable");

    // Assert
    assert_eq!(invocation.mode, ExternalDrawMode::Live);
}

#[test]
fn should_omit_callback_when_clip_plan_skips() {
    // Arrange
    let viewport = Viewport::new(800, 600, 1.0);
    let rect = Rect::from_min_size(Point::new(100.0, 100.0), Size::new(40.0, 40.0));
    let clips = [clip(
        Rect::from_min_size(Point::ZERO, Size::new(20.0, 20.0)),
        4.0,
        ClipBehavior::HardEdge,
    )];

    // Act
    let invocation = plan_external_draw(1, rect, &clips, &viewport, true, false);

    // Assert
    assert!(invocation.is_none());
}

#[test]
fn should_intersect_scissor_when_two_ancestor_clips_overlap() {
    // Arrange
    let viewport = Viewport::new(800, 600, 1.0);
    let rect = Rect::from_min_size(Point::new(10.0, 10.0), Size::new(40.0, 40.0));
    let clips = [
        clip(
            Rect::from_min_size(Point::new(20.0, 0.0), Size::new(20.0, 80.0)),
            4.0,
            ClipBehavior::HardEdge,
        ),
        clip(
            Rect::from_min_size(Point::new(0.0, 20.0), Size::new(80.0, 20.0)),
            4.0,
            ClipBehavior::AntiAlias,
        ),
    ];

    // Act
    let plan = ExternalClipPlan::from(rect, &clips, &viewport);

    // Assert
    match plan {
        ExternalClipPlan::Draw {
            scissor,
            apply_rounded_mask,
        } => {
            assert_eq!(scissor, (20, 20, 20, 20));
            assert!(apply_rounded_mask);
        }
        ExternalClipPlan::Skip => panic!("nested overlapping clips must remain drawable"),
    }
}

#[test]
fn non_srgb_interior_external_skips_rounded_mask_when_outside_corners() {
    let viewport = Viewport::new(800, 600, 1.0);
    let rounded_outer = [clip(
        Rect::from_min_size(Point::new(0.0, 0.0), Size::new(800.0, 600.0)),
        8.0,
        ClipBehavior::AntiAlias,
    )];
    let interior = Rect::from_min_size(Point::new(100.0, 100.0), Size::new(200.0, 200.0));
    match ExternalClipPlan::from_with_format(interior, &rounded_outer, &viewport, false) {
        ExternalClipPlan::Draw {
            apply_rounded_mask, ..
        } => assert!(!apply_rounded_mask),
        ExternalClipPlan::Skip => panic!("interior rect must draw"),
    }
    // Corner-overlapping child still requires the mask.
    let corner = Rect::from_min_size(Point::new(0.0, 0.0), Size::new(200.0, 200.0));
    match ExternalClipPlan::from_with_format(corner, &rounded_outer, &viewport, false) {
        ExternalClipPlan::Draw {
            apply_rounded_mask, ..
        } => assert!(apply_rounded_mask),
        ExternalClipPlan::Skip => panic!("corner rect must draw"),
    }
    // sRGB surfaces retain the mask for premultiplied-alpha interior adjustment.
    match ExternalClipPlan::from_with_format(interior, &rounded_outer, &viewport, true) {
        ExternalClipPlan::Draw {
            apply_rounded_mask, ..
        } => assert!(apply_rounded_mask),
        ExternalClipPlan::Skip => panic!("sRGB interior rect must draw"),
    }
}

#[test]
fn should_intersect_only_active_clips_when_none_clip_is_mixed_in() {
    // Arrange
    let viewport = Viewport::new(800, 600, 1.0);
    let rect = Rect::from_min_size(Point::new(10.0, 10.0), Size::new(40.0, 40.0));
    let clips = [
        clip(
            Rect::from_min_size(Point::ZERO, Size::new(5.0, 5.0)),
            1.0,
            ClipBehavior::None,
        ),
        clip(
            Rect::from_min_size(Point::new(20.0, 0.0), Size::new(20.0, 80.0)),
            4.0,
            ClipBehavior::HardEdge,
        ),
    ];

    // Act
    let plan = ExternalClipPlan::from(rect, &clips, &viewport);

    // Assert
    match plan {
        ExternalClipPlan::Draw {
            scissor,
            apply_rounded_mask,
        } => {
            assert_eq!(scissor, (20, 10, 20, 40));
            assert!(apply_rounded_mask);
        }
        ExternalClipPlan::Skip => {
            panic!("disjoint None clip must not skip an overlapping HardEdge clip")
        }
    }
}

#[test]
fn scene_item_bounds_accounts_for_visual_transform_on_quad_text_and_glass() {
    let viewport = Viewport::new(400, 400, 1.0);
    let base_rect = Rect::from_min_size(Point::new(100.0, 100.0), Size::new(40.0, 20.0));
    let tf = crate::scene::VisualTransform::new(
        Point::new(120.0, 110.0), // center of base_rect
        1.5,
        2.0,
        10.0,
        -5.0,
    )
    .unwrap();

    let quad_item = crate::scene::SceneItem {
        id: 1,
        primitive: Primitive::quad(base_rect, crate::scene::primitive::Color::RED, 0.0),
        clips: Vec::new(),
        paint_order: 0,
        transform: tf,
        lens_capture: None,
    };
    // Scaled width=60 (120-30..120+30) + dx=10 => x=100..160;
    // Scaled height=40 (110-20..110+20) + dy=-5 => y=85..125.
    assert_eq!(scene_item_bounds(&quad_item, &viewport), (100, 85, 60, 40));

    let glass_untransformed = crate::scene::SceneItem {
        id: 2,
        primitive: Primitive::glass(base_rect, [8.0; 4], crate::glass::GlassSpec::regular(true)),
        clips: Vec::new(),
        paint_order: 1,
        transform: crate::scene::VisualTransform::IDENTITY,
        lens_capture: None,
    };
    let glass_transformed = crate::scene::SceneItem {
        transform: tf,
        ..glass_untransformed.clone()
    };
    let b_id = scene_item_bounds(&glass_untransformed, &viewport);
    let b_tf = scene_item_bounds(&glass_transformed, &viewport);
    assert!(
        b_tf.width > b_id.width && b_tf.height > b_id.height,
        "scaled glass damage bounds must expand beyond identity bounds: id={b_id:?}, tf={b_tf:?}"
    );
}
