//! Remote IPC-backed terminal projection handle without a local PTY.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use harbor_terminal::RenderViewport;
use harbor_terminal::graphics::{
    DecodedImage, ImagePlacementDescriptor, MAX_DECODED_RGBA_BYTES, MAX_IMAGE_DIMENSION,
};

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
    pub(super) highlight_spans: Vec<harbor_terminal::read_model::CellSpan>,
    pub(super) images: HashMap<u32, (u64, Arc<DecodedImage>)>,
    requested_images: HashSet<(u32, u64)>,
}

impl RemoteTerminalHandle {
    pub(super) fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(RemoteTerminalState {
                projection: None,
                last_prepared_update_id: None,
                last_viewport: None,
                dirty: false,
                highlight_spans: Vec::new(),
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
            state.projection = Some((update_id, projection, blink_visible));
            state.dirty = true;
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
        }
    }

    /// Updates search highlight spans projected by the server.
    pub fn set_highlight_spans(&self, spans: Vec<harbor_terminal::read_model::CellSpan>) {
        if let Ok(mut state) = self.state.lock() {
            state.highlight_spans = spans;
            state.dirty = true;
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
        }
        changed
    }

    /// Releases all cached remote images (e.g. on detach or pane close).
    pub fn clear_images(&self) {
        if let Ok(mut state) = self.state.lock() {
            state.images.clear();
            state.requested_images.clear();
            state.dirty = true;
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

    pub fn input_modes(&self) -> harbor_terminal::InputModes {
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
