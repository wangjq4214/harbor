//! Local and remote terminal draw preparation, input dispatch, and IME anchor helpers.

use std::sync::{Arc, Mutex};

use harbor_terminal::graphics::DecodedImage;
use harbor_terminal::{
    Preedit, RenderTarget, RenderViewport, Terminal, TerminalEvent, TerminalGpuAccess,
    TerminalProjection, TerminalRenderPipeline, TerminalSize, TextMetrics,
};
use harbor_widget::scene::primitive::ExternalDrawMode;

use super::DecorationProjection;
use super::input_map::forward_hyperlink_activation;
use super::remote::RemoteTerminalHandle;

/// Retained frames replay buffers unless their placement no longer matches the engine.
pub(super) fn needs_live_projection(
    mode: ExternalDrawMode,
    terminal: &Terminal,
    viewport: RenderViewport,
    target: RenderTarget,
    metrics: &TextMetrics,
) -> bool {
    mode == ExternalDrawMode::Live
        || terminal.projection_requires_full_update()
        || terminal.retained_geometry_changed(viewport, target, metrics)
}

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

#[allow(clippy::too_many_arguments)]
fn prepare_projection_and_images(
    renderer: &mut TerminalRenderPipeline,
    gpu: TerminalGpuAccess<'_>,
    viewport: RenderViewport,
    grid_changed: bool,
    projection: &TerminalProjection,
    blink_visible: bool,
    focused: bool,
    err_message: &str,
    has_image: impl FnMut(u32, u64) -> bool,
    fetch_image: impl FnMut(u32, u64) -> Option<Arc<DecodedImage>>,
) -> bool {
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

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_local_projection<'pass>(
    terminal: &Mutex<Terminal>,
    decorations: &Mutex<DecorationProjection>,
    hover_underline: &[harbor_terminal::DirtyRange],
    renderer: &mut TerminalRenderPipeline,
    gpu: TerminalGpuAccess<'_>,
    target: RenderTarget,
    pass: &mut wgpu::RenderPass<'pass>,
    mode: ExternalDrawMode,
) {
    let Ok(mut term) = terminal.lock() else {
        return;
    };
    renderer.sync_shared_fonts();
    renderer.set_hover_underline(hover_underline);
    if renderer.raster_scale() != target.scale_factor {
        let resource_update = term.read_update(std::time::Instant::now());
        match sync_dpi_scale(
            renderer,
            gpu,
            target.scale_factor,
            &resource_update,
            "terminal DPI resource preparation failed; update retained",
        ) {
            Ok(true) => term.invalidate_update(),
            Ok(false) => {}
            Err(()) => return,
        }
    }
    let metrics = *renderer.metrics();
    // A draw before admission can already install the new viewport
    // with an old grid. Compare the prepared projection as well.
    let projection_grid_changed = renderer.grid_size()
        != (TerminalSize {
            rows: term.screen().rows(),
            cols: term.screen().cols(),
        });
    let live_update = if needs_live_projection(mode, &term, renderer.viewport(), target, &metrics)
        || projection_grid_changed
        || renderer.has_pending_decoration_update()
    {
        let now = std::time::Instant::now();
        let (viewport, grid_changed) = term.prepare_render_frame(target, &metrics, now);
        let update = term.read_update(now);
        if !prepare_projection_and_images(
            renderer,
            gpu,
            viewport,
            grid_changed || projection_grid_changed,
            &update,
            term.blink_visible_at(now),
            term.is_focused(),
            "terminal projection preparation rejected; update retained",
            |id, _rev| term.image_data(id).is_some(),
            |id, _rev| term.image_data(id),
        ) {
            return;
        }
        Some(update)
    } else {
        None
    };
    let mut decorations = decorations.lock().expect("decoration lock");
    renderer.prepare_highlights(gpu, decorations.project(&term));
    renderer.draw(pass);
    if let Some(update) = live_update {
        term.acknowledge_update(&update);
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn draw_remote_projection<'pass>(
    remote: &RemoteTerminalHandle,
    hover_underline: &[harbor_terminal::DirtyRange],
    on_ack: &(dyn Fn(u64) + Send + Sync),
    on_request_sync: &(dyn Fn() + Send + Sync),
    renderer: &mut TerminalRenderPipeline,
    gpu: TerminalGpuAccess<'_>,
    target: RenderTarget,
    pass: &mut wgpu::RenderPass<'pass>,
    mode: ExternalDrawMode,
) {
    let Ok(mut state) = remote.state.lock() else {
        return;
    };
    renderer.sync_shared_fonts();
    renderer.set_hover_underline(hover_underline);
    let Some((update_id, ref projection, _)) = state.projection else {
        return;
    };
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
    let needs_prepare = mode == ExternalDrawMode::Live
        || update_changed
        || grid_changed
        || viewport_changed
        || blink_changed
        || focused_changed
        || state.dirty
        || renderer.has_pending_decoration_update();

    let prepared_update_id = if needs_prepare {
        if !prepare_projection_and_images(
            renderer,
            gpu,
            viewport,
            grid_changed,
            projection,
            blink_visible,
            state.focused,
            "remote terminal projection preparation rejected",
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
        state.blink.take_pending_redraw();
        state.dirty = false;
        update_changed.then_some(update_id)
    } else {
        None
    };
    renderer.prepare_highlights(gpu, &state.highlight_spans);
    renderer.draw(pass);
    if let Some(ack_id) = prepared_update_id {
        on_ack(ack_id);
    }
}

pub(super) fn dispatch_local_input(
    terminal: &Mutex<Terminal>,
    activate_hyperlink: &(dyn Fn(String) + Send + Sync),
    mapped: TerminalEvent,
    wheel: bool,
    key_wakes: bool,
    ctx: &mut harbor_widget::input::event_ctx::EventCtx,
) -> bool {
    let Ok(mut term) = terminal.lock() else {
        return false;
    };
    let offset_before = wheel.then(|| term.screen().view_offset());
    match term.handle_event_with_outcome(mapped) {
        Ok(outcome) => {
            if let Some(pointer_id) = outcome.capture_pointer {
                ctx.capture_pointer(pointer_id);
            }
            if let Some(pointer_id) = outcome.release_pointer {
                ctx.release_pointer(pointer_id);
            }
            if let Some(text) = outcome.clipboard_text {
                ctx.write_clipboard(text);
            }
            forward_hyperlink_activation(outcome.hyperlink_activation, activate_hyperlink);
            let offset_moved =
                offset_before.is_some_and(|before| before != term.screen().view_offset());
            key_wakes || offset_moved || outcome.redraw
        }
        Err(error) => {
            tracing::warn!(
                error = %format_args!("{error:#}"),
                "failed to write terminal input"
            );
            false
        }
    }
}

pub(super) fn ime_anchor_for_projection(
    preedit: &Preedit,
    cursor: (usize, usize),
    rows: usize,
    cols: usize,
    viewport: &RenderViewport,
) -> (f32, f32) {
    let layout = harbor_terminal::layout::layout_preedit(preedit, cursor, rows, cols);
    let (row, col) = layout.caret;
    let (mut x, mut y) = viewport.cell_pos(row, col.min(cols));
    let max_x = viewport.allocation_origin.0 + viewport.allocation_size.0 as f32;
    let max_y = viewport.allocation_origin.1 + viewport.allocation_size.1 as f32;
    x = x.clamp(viewport.allocation_origin.0, max_x);
    y = y.clamp(viewport.allocation_origin.1, max_y);
    (x, y)
}
