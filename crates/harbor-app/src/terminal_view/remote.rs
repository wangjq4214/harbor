//! Remote IPC-backed terminal projection handle without a local PTY.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use harbor_terminal::graphics::{
    DecodedImage, ImagePlacementDescriptor, MAX_DECODED_RGBA_BYTES, MAX_IMAGE_DIMENSION,
};
use harbor_terminal::input::{TerminalEvent, TerminalFocusEvent, TerminalKeyboardEvent};
use harbor_terminal::render::{CursorBlinkState, RenderViewport};
use harbor_widget::ext::ExternalScheduleDemand;

/// Shared remote projection handle updated by the frontend IPC client without local PTYs.
#[derive(Clone)]
pub struct RemoteTerminalHandle {
    pub(super) state: Arc<Mutex<RemoteTerminalState>>,
}

pub(super) struct RemoteTerminalState {
    pub(super) projection: Option<(u64, harbor_terminal::TerminalProjection, bool)>,
    pub(super) last_prepared_update_id: Option<u64>,
    pub(super) last_viewport: Option<(RenderViewport, f32)>,
    pub(super) dirty: bool,
    pub(super) aux_dirty: bool,
    pub(super) unprepared_updates: u32,
    pub(super) last_cursor: Option<(usize, usize)>,
    pub(super) last_visible_selection: Option<harbor_terminal::render::VisibleSelection>,
    pub(super) last_had_overlay: bool,
    pub(super) focused: bool,
    pub(super) last_focused: Option<bool>,
    pub(super) blink: CursorBlinkState,
    pub(super) last_blink_visible: Option<bool>,
    pub(super) highlight_spans: Vec<harbor_terminal::read_model::CellSpan>,
    pub(super) quick_select_spans: Vec<harbor_terminal::read_model::CellSpan>,
    pub(super) quick_select_cells: Vec<harbor_terminal::ext::QuickSelectHintCell>,
    pub(super) images: HashMap<u32, (u64, Arc<DecodedImage>)>,
    requested_images: HashSet<(u32, u64)>,
}

pub(super) fn projection_has_overlay(projection: &harbor_terminal::TerminalProjection) -> bool {
    projection.preedit.is_some()
        || !projection.image_placements.is_empty()
        || projection.sticky_prompt.is_some()
}

pub(super) struct ProjectionDiff {
    pub(super) update_id: u64,
    pub(super) viewport: RenderViewport,
    pub(super) grid_changed: bool,
    pub(super) viewport_changed: bool,
    pub(super) scale_changed: bool,
    pub(super) blink_visible: bool,
    pub(super) blink_changed: bool,
    pub(super) focused_changed: bool,
    pub(super) update_changed: bool,
    pub(super) has_overlay: bool,
}

impl RemoteTerminalState {
    pub(super) fn evaluate_diff(
        &self,
        renderer: &harbor_terminal::render::TerminalRenderPipeline,
        target: harbor_terminal::render::RenderTarget,
        now: Instant,
    ) -> Option<ProjectionDiff> {
        let &(update_id, ref projection, _) = self.projection.as_ref()?;
        let blink_visible = self.blink_visible_at(now);
        let metrics = *renderer.metrics();
        let viewport = RenderViewport::from_target(target, &metrics);
        Some(ProjectionDiff {
            update_id,
            viewport,
            grid_changed: renderer.grid_size()
                != (harbor_terminal::TerminalSize {
                    rows: projection.snapshot.rows,
                    cols: projection.snapshot.cols,
                }),
            viewport_changed: self.last_viewport != Some((viewport, target.scale_factor)),
            scale_changed: renderer.raster_scale() != target.scale_factor,
            blink_visible,
            blink_changed: self.last_blink_visible != Some(blink_visible),
            focused_changed: self.last_focused != Some(self.focused),
            update_changed: self.last_prepared_update_id != Some(update_id),
            has_overlay: projection_has_overlay(projection),
        })
    }

    pub(super) fn blink_visible_at(&self, now: Instant) -> bool {
        !self.focused || self.blink.phase_visible(now)
    }

    pub(super) fn schedule_demand(&self, now: Instant) -> ExternalScheduleDemand {
        let Some((_, ref proj, _)) = self.projection else {
            return ExternalScheduleDemand::empty();
        };
        let ordinary_present_eligible = proj.frame_demand.ordinary_present_eligible;
        let blinking = self.focused && proj.snapshot.cursor_visible && proj.snapshot.cursor_blink;
        let blink_visible = self.blink_visible_at(now);
        let blink_phase_changed = blinking
            && self
                .last_blink_visible
                .is_some_and(|prev| prev != blink_visible);
        let focus_changed = self.last_focused.is_some_and(|prev| prev != self.focused);
        let redraw_now = ordinary_present_eligible
            && (self.dirty || focus_changed || self.blink.pending_redraw() || blink_phase_changed);
        ExternalScheduleDemand {
            redraw_now,
            deadline: blinking.then(|| self.blink.next_deadline(now)),
            ordinary_present_eligible,
        }
    }
}

impl RemoteTerminalHandle {
    pub(super) fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(RemoteTerminalState {
                projection: None,
                last_prepared_update_id: None,
                last_viewport: None,
                dirty: false,
                aux_dirty: false,
                unprepared_updates: 0,
                last_cursor: None,
                last_visible_selection: None,
                last_had_overlay: false,
                focused: false,
                last_focused: None,
                blink: CursorBlinkState::new(Instant::now()),
                last_blink_visible: None,
                highlight_spans: Vec::new(),
                quick_select_spans: Vec::new(),
                quick_select_cells: Vec::new(),
                images: HashMap::new(),
                requested_images: HashSet::new(),
            })),
        }
    }

    /// Stores the latest server-issued projection and marks the bridge dirty for redraw.
    pub fn apply_projection(
        &self,
        update_id: u64,
        projection: harbor_terminal::TerminalProjection,
        blink_visible: bool,
    ) {
        if let Ok(mut state) = self.state.lock() {
            let cursor_moved = state.projection.as_ref().is_some_and(|(_, prev, _)| {
                (prev.snapshot.cursor_x, prev.snapshot.cursor_y)
                    != (projection.snapshot.cursor_x, projection.snapshot.cursor_y)
            });
            if cursor_moved {
                state.blink.reset(Instant::now());
            }
            state.projection = Some((update_id, projection, blink_visible));
            state.unprepared_updates = state.unprepared_updates.saturating_add(1);
            state.dirty = true;
        }
    }

    pub(super) fn on_local_event(&self, event: &TerminalEvent, now: Instant) -> bool {
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        match event {
            TerminalEvent::Focus(focus) => {
                let focused = *focus == TerminalFocusEvent::Gained;
                if state.focused != focused {
                    state.focused = focused;
                    state.blink.reset(now);
                    return true;
                }
                false
            }
            TerminalEvent::Keyboard(
                TerminalKeyboardEvent::KeyDown { .. } | TerminalKeyboardEvent::Ime(_),
            ) => {
                state.blink.reset(now);
                false
            }
            _ => false,
        }
    }

    #[cfg(test)]
    pub(super) fn blink_visible_at(&self, now: Instant) -> bool {
        self.state
            .lock()
            .is_ok_and(|state| state.blink_visible_at(now))
    }

    #[cfg(test)]
    pub(super) fn mark_presented_for_test(&self, update_id: u64, now: Instant) {
        if let Ok(mut state) = self.state.lock() {
            state.last_prepared_update_id = Some(update_id);
            state.last_blink_visible = Some(state.blink_visible_at(now));
            state.last_focused = Some(state.focused);
            state.last_cursor = state
                .projection
                .as_ref()
                .map(|(_, p, _)| (p.snapshot.cursor_x, p.snapshot.cursor_y));
            state.last_visible_selection = state.projection.as_ref().and_then(|(_, p, _)| {
                p.selection.and_then(|b| {
                    harbor_terminal::render::VisibleSelection::from_snapshot(&p.snapshot, b)
                })
            });
            state.last_had_overlay = state
                .projection
                .as_ref()
                .is_some_and(|(_, p, _)| projection_has_overlay(p));
            state.blink.take_pending_redraw();
            state.unprepared_updates = 0;
            state.aux_dirty = false;
            state.dirty = false;
        }
    }

    /// Returns the latest client-cached snapshot for incremental delta reconstruction.
    pub fn latest_snapshot(&self) -> Option<Arc<harbor_terminal::TerminalSnapshot>> {
        self.state.lock().ok().and_then(|s| {
            s.projection
                .as_ref()
                .map(|(_, p, _)| Arc::clone(&p.snapshot))
        })
    }

    /// Returns the latest prepared `(RenderViewport, scale_factor)` for this pane, if any.
    pub fn latest_viewport(&self) -> Option<(RenderViewport, f32)> {
        self.state.lock().ok().and_then(|s| s.last_viewport)
    }

    /// Returns a cloned copy of the latest projection, if any.
    pub fn latest_projection(&self) -> Option<harbor_terminal::TerminalProjection> {
        self.state
            .lock()
            .ok()
            .and_then(|s| s.projection.as_ref().map(|(_, p, _)| p.clone()))
    }

    /// Marks the bridge dirty so the next draw re-prepares against current renderer state.
    pub fn mark_dirty(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.dirty = true;
            state.aux_dirty = true;
            if let Some((_, ref mut projection, _)) = state.projection {
                projection.damage = harbor_terminal::UpdateDamage::FullUpload;
            }
        }
    }

    /// Updates search highlight spans projected by the server.
    pub fn set_highlight_spans(&self, spans: Vec<harbor_terminal::read_model::CellSpan>) {
        if let Ok(mut state) = self.state.lock() {
            state.highlight_spans = spans;
            state.dirty = true;
            state.aux_dirty = true;
        }
    }

    /// Updates transient client-only Quick Select highlight spans and in-grid hint cells.
    pub fn set_quick_select_overlay(
        &self,
        spans: Vec<harbor_terminal::read_model::CellSpan>,
        cells: Vec<harbor_terminal::ext::QuickSelectHintCell>,
    ) {
        if let Ok(mut state) = self.state.lock() {
            if state.quick_select_spans == spans && state.quick_select_cells == cells {
                return;
            }
            state.quick_select_spans = spans;
            state.quick_select_cells = cells;
            state.dirty = true;
            state.aux_dirty = true;
        }
    }

    /// Inserts or updates a validated decoded RGBA image for this remote session.
    pub fn upsert_image(
        &self,
        image_id: u32,
        image_revision: u64,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
    ) -> bool {
        if width == 0 || height == 0 || width > MAX_IMAGE_DIMENSION || height > MAX_IMAGE_DIMENSION
        {
            return false;
        }
        let Some(expected) = (width as usize)
            .checked_mul(height as usize)
            .and_then(|px| px.checked_mul(4))
        else {
            return false;
        };
        if rgba.len() != expected || rgba.len() > MAX_DECODED_RGBA_BYTES {
            return false;
        }
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        if state
            .images
            .get(&image_id)
            .is_some_and(|(existing_rev, _)| *existing_rev > image_revision)
        {
            return false;
        }
        state.images.insert(
            image_id,
            (
                image_revision,
                Arc::new(DecodedImage {
                    width,
                    height,
                    rgba,
                }),
            ),
        );
        state.requested_images.remove(&(image_id, image_revision));
        state.dirty = true;
        state.aux_dirty = true;
        true
    }

    /// Evicts cached images removed by the server `ImageStore`.
    pub fn evict_images(&self, image_ids: &[u32]) -> bool {
        if image_ids.is_empty() {
            return false;
        }
        let Ok(mut state) = self.state.lock() else {
            return false;
        };
        let mut changed = false;
        for id in image_ids {
            changed |= state.images.remove(id).is_some();
            state.requested_images.retain(|(req_id, _)| req_id != id);
        }
        if changed {
            state.dirty = true;
            state.aux_dirty = true;
        }
        changed
    }

    /// Releases all cached remote images (e.g. on detach or pane close).
    pub fn clear_images(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.images.clear();
            state.requested_images.clear();
            state.dirty = true;
            state.aux_dirty = true;
        }
    }

    /// Returns a cached decoded image if its revision matches `image_revision`.
    pub fn image_data(&self, image_id: u32, image_revision: u64) -> Option<Arc<DecodedImage>> {
        self.state.lock().ok().and_then(|state| {
            state
                .images
                .get(&image_id)
                .filter(|(rev, _)| *rev == image_revision)
                .map(|(_, img)| Arc::clone(img))
        })
    }

    /// Returns deduplicated `(image_id, image_revision)` pairs needed for `descriptors`.
    pub fn take_missing_image_requests(
        &self,
        descriptors: &[ImagePlacementDescriptor],
    ) -> Vec<(u32, u64)> {
        if descriptors.is_empty() {
            return Vec::new();
        }
        let Ok(mut state) = self.state.lock() else {
            return Vec::new();
        };
        let mut missing = Vec::new();
        for desc in descriptors {
            let have_fresh = state
                .images
                .get(&desc.image_id)
                .is_some_and(|(rev, _)| *rev >= desc.image_revision);
            if !have_fresh
                && state
                    .requested_images
                    .insert((desc.image_id, desc.image_revision))
            {
                missing.push((desc.image_id, desc.image_revision));
            }
        }
        missing
    }

    pub fn has_selection(&self) -> bool {
        self.state.lock().ok().is_some_and(|s| {
            s.projection
                .as_ref()
                .is_some_and(|(_, p, _)| p.selection.is_some())
        })
    }

    pub fn is_alt_screen(&self) -> bool {
        self.state.lock().ok().is_some_and(|s| {
            s.projection
                .as_ref()
                .is_some_and(|(_, p, _)| p.snapshot.is_alt)
        })
    }

    pub fn input_modes(&self) -> harbor_terminal::input::InputModes {
        self.state
            .lock()
            .ok()
            .and_then(|s| {
                s.projection
                    .as_ref()
                    .map(|(_, p, _)| p.snapshot.input_modes)
            })
            .unwrap_or_default()
    }
}
