use crate::decoration::ClipBehavior;
use crate::layout::Rect;
use crate::renderer::Viewport;
use crate::scene::clip::RoundedClip;
use crate::scene::primitive::{ExternalDrawContext, ExternalDrawId, ExternalDrawMode, ScissorRect};

/// Encoder-facing decision for one external SceneItem.
pub(super) enum ExternalClipPlan {
    Skip,
    Draw {
        scissor: ScissorRect,
        apply_rounded_mask: bool,
    },
}

fn rounded_corners_intersect(rect: ScissorRect, clip: &RoundedClip, viewport: &Viewport) -> bool {
    if clip.behavior() == ClipBehavior::None {
        return false;
    }
    let radii = clip.radii().as_array();
    if radii.iter().all(|&r| r <= 0.0) {
        return false;
    }
    let bounds = clip.rect();
    let scale = viewport.scale_factor;
    let phys = viewport.physical_size;
    let corner_rects = [
        Rect::from_min_size(bounds.min, crate::layout::Size::new(radii[0], radii[0])),
        Rect::from_min_size(
            crate::layout::Point::new(bounds.max.x - radii[1], bounds.min.y),
            crate::layout::Size::new(radii[1], radii[1]),
        ),
        Rect::from_min_size(
            crate::layout::Point::new(bounds.max.x - radii[2], bounds.max.y - radii[2]),
            crate::layout::Size::new(radii[2], radii[2]),
        ),
        Rect::from_min_size(
            crate::layout::Point::new(bounds.min.x, bounds.max.y - radii[3]),
            crate::layout::Size::new(radii[3], radii[3]),
        ),
    ];
    corner_rects.into_iter().enumerate().any(|(i, corner)| {
        radii[i] > 0.0
            && rect.intersects(&ExternalDrawContext::compute_scissor(corner, scale, phys))
    })
}

impl ExternalClipPlan {
    #[cfg(test)]
    pub(super) fn from(rect: Rect, clips: &[RoundedClip], viewport: &Viewport) -> Self {
        Self::from_with_format(rect, clips, viewport, true)
    }

    pub(super) fn from_with_format(
        rect: Rect,
        clips: &[RoundedClip],
        viewport: &Viewport,
        is_srgb: bool,
    ) -> Self {
        let mut scissor = ExternalDrawContext::compute_scissor(
            rect,
            viewport.scale_factor,
            viewport.physical_size,
        );
        if scissor.is_empty() {
            return Self::Skip;
        }
        for clip in clips {
            if clip.behavior() == ClipBehavior::None {
                continue;
            }
            let clip_scissor = ExternalDrawContext::compute_scissor(
                clip.rect(),
                viewport.scale_factor,
                viewport.physical_size,
            );
            scissor = scissor.intersect(&clip_scissor);
            if scissor.is_empty() {
                return Self::Skip;
            }
        }
        let mut apply_rounded_mask = false;
        for clip in clips {
            if clip.behavior() == ClipBehavior::None {
                continue;
            }
            let has_radius = clip.radii().as_array().iter().any(|&r| r > 0.0);
            if has_radius && (is_srgb || rounded_corners_intersect(scissor, clip, viewport)) {
                apply_rounded_mask = true;
            }
        }
        Self::Draw {
            scissor,
            apply_rounded_mask,
        }
    }
}

/// Callback arguments plus clip scissor for one external SceneItem.
///
/// Ancestor clips may shrink `scissor` and set `apply_rounded_mask`; they must
/// not rewrite the draw id, allocation context, or Live/Retain mode.
pub(super) struct ExternalDrawInvocation {
    pub(super) id: ExternalDrawId,
    pub(super) context: ExternalDrawContext,
    pub(super) mode: ExternalDrawMode,
    pub(super) scissor: ScissorRect,
    pub(super) apply_rounded_mask: bool,
    pub(super) mask_slot: u32,
}

#[cfg(test)]
pub(super) fn plan_external_draw(
    id: impl Into<ExternalDrawId>,
    rect: Rect,
    clips: &[RoundedClip],
    viewport: &Viewport,
    eligible: bool,
    commit: bool,
) -> Option<ExternalDrawInvocation> {
    plan_external_draw_for_format(id, rect, clips, viewport, eligible, commit, true, false)
}

fn single_rounded_clip_phys(
    clips: &[RoundedClip],
    viewport: &Viewport,
) -> Option<Option<crate::scene::primitive::ExternalRoundedClip>> {
    let mut found: Option<crate::scene::primitive::ExternalRoundedClip> = None;
    let scale = viewport.scale_factor;
    for clip in clips {
        if clip.behavior() == ClipBehavior::None {
            continue;
        }
        let radii = clip.radii().as_array();
        if radii.iter().any(|&r| r > 0.0) {
            if found.is_some() {
                return None; // More than 1 active rounded clip: fall back to ExternalComposite.
            }
            let r = clip.rect();
            found = Some(crate::scene::primitive::ExternalRoundedClip {
                rect: [
                    r.min.x * scale,
                    r.min.y * scale,
                    r.max.x * scale,
                    r.max.y * scale,
                ],
                radii: radii.map(|v| v * scale),
                hard_edge: clip.behavior() == ClipBehavior::HardEdge,
            });
        }
    }
    Some(found)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn plan_external_draw_for_format(
    id: impl Into<ExternalDrawId>,
    rect: Rect,
    clips: &[RoundedClip],
    viewport: &Viewport,
    eligible: bool,
    commit: bool,
    is_srgb: bool,
    self_clipped: bool,
) -> Option<ExternalDrawInvocation> {
    let id = id.into();
    match ExternalClipPlan::from_with_format(rect, clips, viewport, is_srgb) {
        ExternalClipPlan::Skip => None,
        ExternalClipPlan::Draw {
            scissor,
            mut apply_rounded_mask,
        } => {
            let mut rounded_clip = None;
            if self_clipped
                && apply_rounded_mask
                && let Some(single) = single_rounded_clip_phys(clips, viewport)
            {
                apply_rounded_mask = false;
                rounded_clip = single;
            }
            Some(ExternalDrawInvocation {
                id,
                context: ExternalDrawContext::new(rect, viewport.clone())
                    .with_rounded_clip(rounded_clip),
                mode: ExternalDrawMode::from_eligibility(eligible, commit),
                scissor,
                apply_rounded_mask,
                mask_slot: 0,
            })
        }
    }
}
