//! Session-owned bounded decoded image pool (`64 MiB` / `128` images LRU).

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use super::decoder::{DecodedImage, MAX_DECODED_RGBA_BYTES, MAX_IMAGE_DIMENSION};

/// Maximum aggregate decoded RGBA bytes retained per terminal session (`64 MiB`).
pub const MAX_SESSION_IMAGE_BYTES: usize = 64 * 1024 * 1024;
/// Maximum number of decoded images retained per terminal session.
pub const MAX_SESSION_IMAGES: usize = 128;

/// A validated RGBA image stored in a session's [`ImageStore`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct StoredImage {
    pub id: u32,
    pub image_number: Option<u32>,
    pub revision: u64,
    pub image: Arc<DecodedImage>,
    last_used_tick: u64,
}

/// Result of inserting an image into [`ImageStore`].
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct InsertOutcome {
    pub id: u32,
    pub revision: u64,
    pub evicted_ids: Vec<u32>,
}

/// Bounded per-session pool of decoded RGBA images with deterministic LRU eviction.
#[derive(Debug, Default)]
pub struct ImageStore {
    images: HashMap<u32, StoredImage>,
    total_bytes: usize,
    next_auto_id: u32,
    next_revision: u64,
    lru_tick: u64,
    inventory_revision: u64,
}

impl ImageStore {
    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.images.len()
    }

    pub fn is_empty(&self) -> bool {
        self.images.is_empty()
    }

    #[cfg(test)]
    pub fn total_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn inventory_revision(&self) -> u64 {
        self.inventory_revision
    }

    pub fn get(&self, id: u32) -> Option<&StoredImage> {
        self.images.get(&id)
    }

    pub fn get_arc(&self, id: u32) -> Option<Arc<DecodedImage>> {
        self.images.get(&id).map(|entry| entry.image.clone())
    }

    /// Marks `id` as most-recently-used and returns it.
    pub fn touch(&mut self, id: u32) -> Option<&StoredImage> {
        let tick = self.bump_tick();
        let entry = self.images.get_mut(&id)?;
        entry.last_used_tick = tick;
        Some(entry)
    }

    /// Resolves an image ID from explicit `id` or newest matching `image_number`.
    pub fn resolve_id(&self, id: Option<u32>, image_number: Option<u32>) -> Option<u32> {
        if let Some(id) = id {
            return self.images.contains_key(&id).then_some(id);
        }
        let target_num = image_number?;
        self.images
            .values()
            .filter(|entry| entry.image_number == Some(target_num))
            .max_by_key(|entry| entry.revision)
            .map(|entry| entry.id)
    }

    /// Snapshot of `(image_id, image_revision)` pairs sorted by `image_id`.
    pub fn image_revisions(&self) -> Vec<(u32, u64)> {
        let mut out: Vec<(u32, u64)> = self
            .images
            .values()
            .map(|entry| (entry.id, entry.revision))
            .collect();
        out.sort_unstable_by_key(|&(id, _)| id);
        out
    }

    /// Inserts or replaces an image, evicting LRU entries if needed to stay within budget.
    pub fn insert(
        &mut self,
        requested_id: Option<u32>,
        image_number: Option<u32>,
        image: DecodedImage,
    ) -> Result<InsertOutcome, &'static str> {
        if image.width == 0
            || image.height == 0
            || image.width > MAX_IMAGE_DIMENSION
            || image.height > MAX_IMAGE_DIMENSION
        {
            return Err("image dimensions exceed single-image limits");
        }
        let expected_len = (image.width as usize)
            .checked_mul(image.height as usize)
            .and_then(|px| px.checked_mul(4))
            .ok_or("image dimensions overflow")?;
        if image.rgba.len() != expected_len || image.rgba.len() > MAX_DECODED_RGBA_BYTES {
            return Err("decoded image exceeds 16 MiB limit");
        }

        let id = match requested_id {
            Some(id) if id > 0 => id,
            _ => self.allocate_auto_id(),
        };

        if let Some(existing) = self.images.remove(&id) {
            self.total_bytes = self.total_bytes.saturating_sub(existing.image.rgba.len());
        }

        let new_bytes = image.rgba.len();
        let mut evicted_ids = Vec::new();
        while self.images.len() >= MAX_SESSION_IMAGES
            || self.total_bytes.saturating_add(new_bytes) > MAX_SESSION_IMAGE_BYTES
        {
            let Some(victim_id) = self
                .images
                .values()
                .min_by_key(|entry| (entry.last_used_tick, entry.revision, entry.id))
                .map(|entry| entry.id)
            else {
                break;
            };
            if let Some(victim) = self.images.remove(&victim_id) {
                self.total_bytes = self.total_bytes.saturating_sub(victim.image.rgba.len());
                evicted_ids.push(victim_id);
            }
        }

        self.next_revision = self.next_revision.wrapping_add(1).max(1);
        let revision = self.next_revision;
        let tick = self.bump_tick();
        self.total_bytes += new_bytes;
        self.images.insert(
            id,
            StoredImage {
                id,
                image_number,
                revision,
                image: Arc::new(image),
                last_used_tick: tick,
            },
        );
        self.bump_inventory_revision();

        Ok(InsertOutcome {
            id,
            revision,
            evicted_ids,
        })
    }

    pub fn remove(&mut self, id: u32) -> bool {
        let Some(removed) = self.images.remove(&id) else {
            return false;
        };
        self.total_bytes = self.total_bytes.saturating_sub(removed.image.rgba.len());
        self.bump_inventory_revision();
        true
    }

    /// Removes candidate IDs that are not present in `referenced`.
    pub fn remove_unreferenced(
        &mut self,
        referenced: &HashSet<u32>,
        candidates: &[u32],
    ) -> Vec<u32> {
        let mut removed = Vec::new();
        for &id in candidates {
            if !referenced.contains(&id) && self.remove(id) {
                removed.push(id);
            }
        }
        removed
    }

    /// Clears all images from the session store and returns their IDs.
    pub fn clear(&mut self) -> Vec<u32> {
        if self.images.is_empty() {
            return Vec::new();
        }
        let ids: Vec<u32> = self.images.keys().copied().collect();
        self.images.clear();
        self.total_bytes = 0;
        self.bump_inventory_revision();
        ids
    }

    fn allocate_auto_id(&mut self) -> u32 {
        loop {
            self.next_auto_id = self.next_auto_id.wrapping_add(1).max(1);
            if !self.images.contains_key(&self.next_auto_id) {
                return self.next_auto_id;
            }
        }
    }

    fn bump_tick(&mut self) -> u64 {
        self.lru_tick = self.lru_tick.wrapping_add(1);
        self.lru_tick
    }

    fn bump_inventory_revision(&mut self) {
        self.inventory_revision = self.inventory_revision.wrapping_add(1);
    }
}
