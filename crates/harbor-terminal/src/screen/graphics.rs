//! Kitty graphics image store and placement lifecycle on [`Screen`].

use std::collections::HashSet;
use std::sync::Arc;

use super::Screen;
use crate::graphics::placement::{PlacementAnchor, PlacementEntry};
use crate::graphics::{
    CursorMovement, DecodedImage, DeleteSelector, GraphicsAction, ImagePlacementDescriptor,
    MAX_ACTIVE_PLACEMENTS, QuietMode, format_kitty_reply,
};
use crate::revision::Revision;

impl Screen {
    /// Graphics store and placement provenance revisions.
    pub(crate) fn graphics_revisions(&self) -> [Revision; 2] {
        [self.image_store.stamp(), self.graphics_placements.stamp()]
    }

    /// Returns lightweight, viewport-clipped placement descriptors for the active buffer.
    pub fn image_placement_descriptors(&self) -> Vec<ImagePlacementDescriptor> {
        self.active
            .placements
            .descriptors(&self.active.normal, &self.image_store)
    }

    pub fn image_inventory_revision(&self) -> u64 {
        self.image_store.inventory_revision()
    }

    pub fn image_revisions(&self) -> Vec<(u32, u64)> {
        self.image_store.image_revisions()
    }

    pub fn image_data(&self, image_id: u32) -> Option<Arc<DecodedImage>> {
        self.image_store.get_arc(image_id)
    }

    #[cfg(test)]
    pub(crate) fn active_placement_count(&self) -> usize {
        self.active.placements.len()
    }

    #[cfg(test)]
    pub(crate) fn saved_primary_placement_count(&self) -> usize {
        self.saved_primary
            .as_deref()
            .map_or(0, |b| b.placements.len())
    }

    #[cfg(test)]
    pub(crate) fn image_store_stats(&self) -> (usize, usize) {
        (self.image_store.len(), self.image_store.total_bytes())
    }

    /// Releases all session-owned images and buffer-local placements (e.g., on `RIS` or close).
    pub fn clear_graphics(&mut self) {
        let had_images = !self.image_store.is_empty();
        if had_images {
            let _ = self.image_store.clear();
        }
        let mut had_placements = self.active.placements.clear();
        if let Some(primary) = self.saved_primary.as_deref_mut() {
            had_placements |= primary.placements.clear();
        }
        if let Some(alt) = self.parked_alt.as_deref_mut() {
            had_placements |= alt.placements.clear();
        }
        if had_placements {
            self.bump_placements_revision();
        }
    }

    /// Executes a validated Kitty graphics decoder action against `ImageStore` and `PlacementModel`.
    pub fn apply_graphics_action(&mut self, action: GraphicsAction) {
        self.prune_evicted_placements();
        match action {
            GraphicsAction::Reply(bytes) => {
                self.push_reply(&bytes);
            }
            GraphicsAction::Query {
                id,
                image_number,
                quiet,
            } => {
                if quiet == QuietMode::Normal {
                    let reply = format_kitty_reply(id, image_number, None, "OK");
                    self.push_reply(&reply);
                }
            }
            GraphicsAction::Transmit {
                image,
                id,
                image_number,
                quiet,
                display,
            } => {
                let outcome = match self.image_store.insert(id, image_number, image) {
                    Ok(outcome) => outcome,
                    Err(msg) => {
                        if quiet != QuietMode::SuppressAll {
                            let reply = format_kitty_reply(
                                id,
                                image_number,
                                display.and_then(|s| s.placement_id),
                                &format!("EINVAL:{msg}"),
                            );
                            self.push_reply(&reply);
                        }
                        return;
                    }
                };
                self.cascade_remove_evicted_images(&outcome.evicted_ids);
                let mut pid = None;
                if let Some(spec) = display {
                    pid = spec.placement_id;
                    if let Some((img_w, img_h)) = self
                        .image_store
                        .get(outcome.id)
                        .map(|s| (s.image.width, s.image.height))
                    {
                        self.insert_placement_at_cursor(
                            outcome.id,
                            image_number,
                            spec,
                            img_w,
                            img_h,
                        );
                    }
                }
                if quiet == QuietMode::Normal && (id.is_some() || image_number.is_some()) {
                    let reply = format_kitty_reply(Some(outcome.id), image_number, pid, "OK");
                    self.push_reply(&reply);
                }
            }
            GraphicsAction::Place {
                id,
                image_number,
                placement,
                quiet,
            } => {
                let Some(resolved_id) = self.image_store.resolve_id(id, image_number) else {
                    if quiet != QuietMode::SuppressAll {
                        let reply = format_kitty_reply(
                            id,
                            image_number,
                            placement.placement_id,
                            "ENOENT:image not found",
                        );
                        self.push_reply(&reply);
                    }
                    return;
                };
                let (img_w, img_h) = {
                    let stored = self
                        .image_store
                        .touch(resolved_id)
                        .expect("resolved id exists");
                    (stored.image.width, stored.image.height)
                };
                self.insert_placement_at_cursor(resolved_id, image_number, placement, img_w, img_h);
                if quiet == QuietMode::Normal {
                    let reply = format_kitty_reply(
                        Some(resolved_id),
                        image_number,
                        placement.placement_id,
                        "OK",
                    );
                    self.push_reply(&reply);
                }
            }
            GraphicsAction::Delete {
                selector,
                free_data,
                quiet: _,
            } => {
                let cursor_row = self.cursor_y();
                let cursor_col = self.cursor_x();
                let (changed, mut candidates) = self.active.placements.delete(
                    selector,
                    &self.active.normal,
                    cursor_row,
                    cursor_col,
                );
                if changed {
                    self.bump_placements_revision();
                }
                if free_data {
                    match selector {
                        DeleteSelector::ById {
                            id,
                            placement_id: None,
                        } => candidates.push(id),
                        DeleteSelector::ByNumber {
                            image_number,
                            placement_id: None,
                        } => {
                            for (img_id, _) in self.image_store.image_revisions() {
                                if self
                                    .image_store
                                    .get(img_id)
                                    .is_some_and(|s| s.image_number == Some(image_number))
                                {
                                    candidates.push(img_id);
                                }
                            }
                        }
                        DeleteSelector::ByIdRange { min_id, max_id } => {
                            for (img_id, _) in self.image_store.image_revisions() {
                                if (min_id..=max_id).contains(&img_id) {
                                    candidates.push(img_id);
                                }
                            }
                        }
                        _ => {}
                    }
                    let mut referenced = HashSet::new();
                    self.active
                        .placements
                        .collect_referenced_images(&mut referenced);
                    if let Some(primary) = &self.saved_primary {
                        primary
                            .placements
                            .collect_referenced_images(&mut referenced);
                    }
                    if let Some(alt) = &self.parked_alt {
                        alt.placements.collect_referenced_images(&mut referenced);
                    }
                    let _ = self
                        .image_store
                        .remove_unreferenced(&referenced, &candidates);
                }
            }
        }
    }

    fn insert_placement_at_cursor(
        &mut self,
        image_id: u32,
        image_number: Option<u32>,
        spec: crate::graphics::PlacementSpec,
        image_width: u32,
        image_height: u32,
    ) {
        self.enforce_placement_budget();
        self.next_placement_order = self.next_placement_order.wrapping_add(1).max(1);
        let cursor_row = self.cursor_y();
        let cursor_col = self.cursor_x();
        let anchor = if self.active.is_alternate() {
            PlacementAnchor::Alternate {
                row: cursor_row,
                col: cursor_col,
            }
        } else {
            let meta = self.active.normal.display_row_metadata(cursor_row);
            PlacementAnchor::Primary {
                line_id: meta.logical_line_id,
                logical_col: meta.logical_start.saturating_add(cursor_col),
            }
        };
        let entry = PlacementEntry::new(
            image_id,
            image_number,
            self.next_placement_order,
            anchor,
            spec,
            image_width,
            image_height,
        );
        let cols = entry.cols;
        let rows = entry.rows;
        self.active.placements.insert(entry);
        self.bump_placements_revision();

        if spec.cursor_movement == CursorMovement::Move {
            self.advance_cursor_for_placement(cols, rows);
        }
    }

    fn advance_cursor_for_placement(&mut self, cols: u32, rows: u32) {
        let total_cols = self.cols();
        let start_col = self.cursor_x();
        for _ in 1..rows {
            self.index();
        }
        let next_col = start_col.saturating_add(cols as usize);
        if next_col < total_cols {
            self.active.cursor.cursor.x = next_col;
        } else {
            self.newline();
        }
        self.active.cursor.clear_pending_wrap();
    }

    fn enforce_placement_budget(&mut self) {
        loop {
            let total = self.active.placements.len()
                + self
                    .saved_primary
                    .as_deref()
                    .map_or(0, |b| b.placements.len())
                + self.parked_alt.as_deref().map_or(0, |b| b.placements.len());
            if total < MAX_ACTIVE_PLACEMENTS {
                break;
            }
            let active_min = self.active.placements.oldest_order();
            let primary_min = self
                .saved_primary
                .as_deref()
                .and_then(|b| b.placements.oldest_order());
            let parked_min = self
                .parked_alt
                .as_deref()
                .and_then(|b| b.placements.oldest_order());

            let evicted = match (active_min, primary_min, parked_min) {
                (Some(a), p, k) if p.is_none_or(|pv| a <= pv) && k.is_none_or(|kv| a <= kv) => {
                    self.active.placements.evict_oldest()
                }
                (_, Some(p), k) if k.is_none_or(|kv| p <= kv) => self
                    .saved_primary
                    .as_deref_mut()
                    .is_some_and(|b| b.placements.evict_oldest()),
                (_, _, Some(_)) => self
                    .parked_alt
                    .as_deref_mut()
                    .is_some_and(|b| b.placements.evict_oldest()),
                _ => false,
            };
            if !evicted {
                break;
            }
            self.bump_placements_revision();
        }
    }

    fn cascade_remove_evicted_images(&mut self, evicted_ids: &[u32]) {
        if evicted_ids.is_empty() {
            return;
        }
        let mut changed = self.active.placements.remove_for_images(evicted_ids);
        if let Some(primary) = self.saved_primary.as_deref_mut() {
            changed |= primary.placements.remove_for_images(evicted_ids);
        }
        if let Some(alt) = self.parked_alt.as_deref_mut() {
            changed |= alt.placements.remove_for_images(evicted_ids);
        }
        if changed {
            self.bump_placements_revision();
        }
    }

    pub(in crate::screen) fn prune_evicted_placements(&mut self) {
        if !self.active.is_alternate()
            && self
                .active
                .placements
                .prune_evicted_primary(&self.active.normal)
        {
            self.bump_placements_revision();
        }
    }

    pub(in crate::screen) fn bump_placements_revision(&mut self) {
        *self.graphics_placements = self.graphics_placements.wrapping_add(1);
    }
}
