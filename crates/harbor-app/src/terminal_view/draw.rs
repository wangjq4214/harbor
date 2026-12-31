//! Remote terminal draw preparation helpers.

use std::sync::Arc;

use harbor_terminal::graphics::DecodedImage;
use harbor_terminal::render::{
    RenderTarget, RenderViewport, TerminalGpuAccess, TerminalRenderPipeline,
};
use harbor_terminal::{TerminalProjection, TerminalSize};
use harbor_widget::ext::{ExternalDrawMode, RenderPass};

use super::remote::RemoteTerminalHandle;

fn sync_dpi_scale(
    renderer: &mut TerminalRenderPipeline,
    gpu: TerminalGpuAccess<'_>,
    scale_factor: f32,
    projection: &TerminalProjection,
    err_message: &str,
) -> Result<bool, ()> {
    match renderer.sync_raster_scale(gpu, scale_factor, projection) {
        Ok(changed) => Ok(changed),
        Err(error) => {
            tracing::warn!(%error, "{err_message}");
            Err(())
        }
    }
}

struct ProjectionPrepare<'a> {
    viewport: RenderViewport,
    grid_changed: bool,
    projection: &'a TerminalProjection,
    blink_visible: bool,
    focused: bool,
    err_message: &'a str,
}

fn prepare_projection_and_images(
    renderer: &mut TerminalRenderPipeline,
    gpu: TerminalGpuAccess<'_>,
    input: ProjectionPrepare<'_>,
    has_image: impl FnMut(u32, u64) -> bool,
    fetch_image: impl FnMut(u32, u64) -> Option<Arc<DecodedImage>>,
) -> bool {
    let ProjectionPrepare {
        viewport,
        grid_changed,
        projection,
        blink_visible,
        focused,
        err_message,
    } = input;
    if !renderer.sync_viewport(viewport, grid_changed)
        || !renderer.prepare_with_focus(gpu, projection, blink_visible, focused)
    {
        tracing::warn!("{err_message}");
        return false;
    }
    renderer.retain_images(has_image);
    renderer.prepare_images(gpu, &projection.image_placements, fetch_image);
    true
}

pub(super) struct RemoteDrawInput<'a> {
    pub(super) remote: &'a RemoteTerminalHandle,
    pub(super) hover_underline: &'a [harbor_terminal::snapshot::DirtyRange],
    pub(super) on_ack: &'a (dyn Fn(u64) + Send + Sync),
    pub(super) on_request_sync: &'a (dyn Fn() + Send + Sync),
}

pub(super) fn draw_remote_projection<'pass>(
    input: RemoteDrawInput<'_>,
    renderer: &mut TerminalRenderPipeline,
    gpu: TerminalGpuAccess<'_>,
    target: RenderTarget,
    pass: &mut RenderPass<'pass>,
    mode: ExternalDrawMode,
) {
    let RemoteDrawInput {
        remote,
        hover_underline,
        on_ack,
        on_request_sync,
    } = input;
    let Ok(mut state) = remote.state.lock() else {
        return;
    };
    renderer.sync_shared_fonts();
    renderer.set_hover_underline(hover_underline);
    let Some((update_id, ref projection, _)) = state.projection else {
        return;
    };
    let quick_select_accent = projection.appearance.palette().normal[3].components();
    let now = std::time::Instant::now();
    let blink_visible = state.blink_visible_at(now);
    if renderer.raster_scale() != target.scale_factor {
        match sync_dpi_scale(
            renderer,
            gpu,
            target.scale_factor,
            projection,
            "remote terminal DPI preparation failed",
        ) {
            Ok(true) => on_request_sync(),
            Ok(false) => {}
            Err(()) => return,
        }
    }
    let metrics = *renderer.metrics();
    let viewport = RenderViewport::from_target(target, &metrics);
    let grid_changed = renderer.grid_size()
        != (TerminalSize {
            rows: projection.snapshot.rows,
            cols: projection.snapshot.cols,
        });
    let viewport_changed = state.last_viewport != Some((viewport, target.scale_factor));
    let blink_changed = state.last_blink_visible != Some(blink_visible);
    let focused_changed = state.last_focused != Some(state.focused);
    let update_changed = state.last_prepared_update_id != Some(update_id);
    let needs_prepare = update_changed
        || grid_changed
        || viewport_changed
        || blink_changed
        || focused_changed
        || state.dirty
        || renderer.has_pending_decoration_update();

    let prepared_update_id = if needs_prepare {
        let prepared_cursor = (projection.snapshot.cursor_x, projection.snapshot.cursor_y);
        let prepared_visible_selection = projection.selection.and_then(|bounds| {
            harbor_terminal::render::VisibleSelection::from_snapshot(&projection.snapshot, bounds)
        });
        let prepared_had_overlay = projection.preedit.is_some()
            || !projection.image_placements.is_empty()
            || projection.sticky_prompt.is_some();
        let effective_focused = state.focused || projection.copy_mode.is_some();
        let effective_blink = blink_visible || projection.copy_mode.is_some();
        if !prepare_projection_and_images(
            renderer,
            gpu,
            ProjectionPrepare {
                viewport,
                grid_changed,
                projection,
                blink_visible: effective_blink,
                focused: effective_focused,
                err_message: "remote terminal projection preparation rejected",
            },
            |id, rev| {
                state
                    .images
                    .get(&id)
                    .is_some_and(|(cached_rev, _)| *cached_rev == rev)
            },
            |id, rev| {
                state
                    .images
                    .get(&id)
                    .filter(|(cached_rev, _)| *cached_rev == rev)
                    .map(|(_, img)| Arc::clone(img))
            },
        ) {
            return;
        }
        state.last_prepared_update_id = Some(update_id);
        state.last_viewport = Some((viewport, target.scale_factor));
        state.last_blink_visible = Some(blink_visible);
        state.last_focused = Some(state.focused);
        state.last_cursor = Some(prepared_cursor);
        state.last_visible_selection = prepared_visible_selection;
        state.last_had_overlay = prepared_had_overlay;
        state.blink.take_pending_redraw();
        state.unprepared_updates = 0;
        state.aux_dirty = false;
        state.dirty = false;
        // Clear consumed cell damage so subsequent blink/focus-only prepares on
        // the same update_id do not re-upload the full grid from stale damage.
        if let Some((_, ref mut projection, _)) = state.projection {
            projection.damage = harbor_terminal::UpdateDamage::Ranges(Vec::new());
        }
        update_changed.then_some(update_id)
    } else {
        if mode == ExternalDrawMode::Live {
            // Consume any blink-reset wakeup even when the cursor phase is
            // already visible and no grid upload is needed; otherwise
            // `schedule_demand` stays `redraw_now == true` and spins until the
            // next blink half-period flip.
            state.blink.take_pending_redraw();
        }
        None
    };
    if !state.quick_select_spans.is_empty() {
        renderer.prepare_highlights_with_color(
            gpu,
            &state.quick_select_spans,
            [
                quick_select_accent[0],
                quick_select_accent[1],
                quick_select_accent[2],
                0.14,
            ],
        );
    } else {
        renderer.prepare_highlights(gpu, &state.highlight_spans);
    }
    renderer.prepare_quick_select_cells(gpu, &state.quick_select_cells);
    renderer.draw(pass);
    if let Some(ack_id) = prepared_update_id {
        on_ack(ack_id);
    }
}
