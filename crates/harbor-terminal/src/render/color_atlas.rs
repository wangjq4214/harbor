//! Terminal-owned presentation storage. No model/native handles; scalar atlas is unchanged.
use harbor_text::{
    PresentationGeneration, PresentationTile, SEQUENCE_MAX_UTF16, SEQUENCE_PIXEL_BUDGET,
    SEQUENCE_TILE_SIDE, SequenceOutcome, SequencePresentation, SequenceRequest,
};
use std::collections::HashMap;
use std::hash::BuildHasher;

pub(super) const MIN_COLOR_ATLAS_SIDE: u32 = 256;
pub(super) const COLOR_ATLAS_SIDE: u32 = 1024;
pub(super) const COLOR_CACHE_ENTRIES: usize = 128;

#[derive(Clone, Copy, Debug)]
pub(super) struct Placement {
    pub x: u32,
    pub y: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CachedOutcome {
    Complete(harbor_text::CompleteKind),
    Unsupported(harbor_text::UnsupportedReason),
    Overflow,
}

pub(super) struct CachedPresentation {
    pub tile: Option<PresentationTile>,
    pub placement: Option<Placement>,
    pub attempted: bool,
    pub outcome: CachedOutcome,
}

/// Keeps only the bounded currently requested set across active pane owners.
/// Tile RGBA payloads are shared via `Arc<[u8]>` with `SequencePresenter`'s cache,
/// and no permanent full-atlas CPU shadow buffer is retained.
pub(super) struct ColorAtlas {
    pub entries: HashMap<SequenceRequest, CachedPresentation>,
    pub revision: u64,
    side: u32,
    used_height: u32,
    generation: Option<PresentationGeneration>,
    x: u32,
    y: u32,
    shelf_height: u32,
    placed: usize,
    owner_active: Vec<(u64, Vec<SequenceRequest>)>,
    union_scratch: Vec<SequenceRequest>,
}

impl Default for ColorAtlas {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            revision: 0,
            side: MIN_COLOR_ATLAS_SIDE,
            used_height: 0,
            generation: None,
            x: 0,
            y: 0,
            shelf_height: 0,
            placed: 0,
            owner_active: Vec::new(),
            union_scratch: Vec::new(),
        }
    }
}

#[derive(Default)]
pub(super) struct AtlasChanges {
    pub full: bool,
    pub added: Vec<SequenceRequest>,
}

impl ColorAtlas {
    pub fn side(&self) -> u32 {
        self.side
    }

    pub fn used_height(&self) -> u32 {
        self.used_height.min(self.side)
    }

    pub fn has_placed_tiles(&self) -> bool {
        self.placed > 0
    }

    /// Materializes the placed rows (`side * used_height * 4` bytes) transiently
    /// for full GPU uploads without retaining a permanent 4 MiB CPU shadow buffer.
    pub fn materialize_rows(&self) -> Vec<u8> {
        let height = self.used_height();
        if height == 0 {
            return Vec::new();
        }
        let side = self.side as usize;
        let mut pixels = vec![0u8; side * height as usize * 4];
        for entry in self.entries.values() {
            let (Some(tile), Some(p)) = (&entry.tile, entry.placement) else {
                continue;
            };
            let width = tile.bounds.width as usize * 4;
            for row in 0..tile.bounds.height as usize {
                let dst = ((p.y as usize + row) * side + p.x as usize) * 4;
                pixels[dst..dst + width]
                    .copy_from_slice(&tile.rgba[row * width..(row + 1) * width]);
            }
        }
        pixels
    }

    pub fn clear_all(&mut self) {
        self.entries.clear();
        self.owner_active.clear();
        self.union_scratch.clear();
        self.side = MIN_COLOR_ATLAS_SIDE;
        self.generation = None;
        self.reset();
    }

    pub fn release_owner(&mut self, owner_id: u64) {
        self.owner_active.retain(|(id, _)| *id != owner_id);
        let owner_active = &self.owner_active;
        self.entries
            .retain(|r, _| owner_active.iter().any(|(_, reqs)| reqs.contains(r)));
    }

    #[cfg(test)]
    pub fn sync<'a>(
        &mut self,
        requests: impl IntoIterator<Item = &'a SequenceRequest>,
        generation: PresentationGeneration,
        present: impl FnMut(&SequenceRequest) -> SequencePresentation,
    ) -> AtlasChanges {
        self.sync_owner(0, requests, generation, present)
    }

    pub fn sync_owner<'a>(
        &mut self,
        owner_id: u64,
        requests: impl IntoIterator<Item = &'a SequenceRequest>,
        generation: PresentationGeneration,
        mut present: impl FnMut(&SequenceRequest) -> SequencePresentation,
    ) -> AtlasChanges {
        let mut changes = AtlasChanges::default();
        if self.generation != Some(generation) {
            self.entries.clear();
            self.owner_active.clear();
            self.side = MIN_COLOR_ATLAS_SIDE;
            self.reset();
            self.generation = Some(generation);
            changes.full = true;
        }
        // Keep only this owner's first admitted requests. Stable entries retain
        // their source strings; replacements drop previous identities.
        let mut owner_active = std::mem::take(&mut self.owner_active);
        let owner_idx = if let Some(idx) = owner_active.iter().position(|(id, _)| *id == owner_id) {
            idx
        } else {
            owner_active.push((owner_id, Vec::new()));
            owner_active.len() - 1
        };
        let mut active = std::mem::take(&mut owner_active[owner_idx].1);
        let mut count = 0;
        let mut hashes = [0; COLOR_CACHE_ENTRIES];
        for request in requests {
            let hash = self.entries.hasher().hash_one(request);
            if hashes[..count]
                .iter()
                .enumerate()
                .any(|(i, &old)| old == hash && active[i] == *request)
                || request.source.encode_utf16().count() > SEQUENCE_MAX_UTF16
            {
                continue;
            }
            if let Some(slot) = active.get_mut(count) {
                if slot != request {
                    *slot = request.clone();
                }
            } else {
                active.push(request.clone());
            }
            hashes[count] = hash;
            count += 1;
            if count == COLOR_CACHE_ENTRIES {
                break;
            }
        }
        active.truncate(count);
        owner_active[owner_idx].1 = active;

        let before = self.entries.len();
        self.entries
            .retain(|r, _| owner_active.iter().any(|(_, reqs)| reqs.contains(r)));
        if before != self.entries.len() {
            // A previously budget-rejected tile is not a native negative result.
            // Retry it when other active requests release retained pixel storage.
            self.entries
                .retain(|_, e| e.outcome != CachedOutcome::Overflow);
        }
        let retry = before != self.entries.len()
            && self
                .entries
                .values()
                .any(|e| e.tile.is_some() && e.placement.is_none());
        if retry {
            self.reset();
            for e in self.entries.values_mut() {
                e.placement = None;
                e.attempted = false;
            }
            changes.full = true;
        }

        let mut union_scratch = std::mem::take(&mut self.union_scratch);
        let combined: &[SequenceRequest] = if owner_active.len() == 1 {
            &owner_active[0].1
        } else {
            union_scratch.clear();
            for (_, reqs) in &owner_active {
                for req in reqs {
                    if !union_scratch.contains(req) {
                        union_scratch.push(req.clone());
                    }
                }
            }
            &union_scratch
        };

        let mut bytes: usize = self
            .entries
            .values()
            .filter_map(|e| e.tile.as_ref())
            .map(|t| t.rgba.len())
            .sum();
        for request in combined {
            if self.entries.contains_key(request) {
                continue;
            }
            let result = present(request);
            let (tile, outcome) = match result.outcome {
                SequenceOutcome::Complete { kind, tile, .. }
                    if result.generation == generation
                        && valid_tile(&tile)
                        && bytes + tile.rgba.len() <= SEQUENCE_PIXEL_BUDGET =>
                {
                    (Some(tile), CachedOutcome::Complete(kind))
                }
                SequenceOutcome::Unsupported(reason) => (None, CachedOutcome::Unsupported(reason)),
                _ => (None, CachedOutcome::Overflow),
            };
            bytes += tile.as_ref().map_or(0, |t| t.rgba.len());
            self.entries.insert(
                request.clone(),
                CachedPresentation {
                    tile,
                    placement: None,
                    attempted: false,
                    outcome,
                },
            );
        }
        for request in combined {
            let entry = &self.entries[request];
            if entry.tile.is_none() || entry.attempted {
                continue;
            }
            let bounds = entry.tile.as_ref().unwrap().bounds;
            if let Some(p) = self.pack(bounds.width, bounds.height) {
                self.blit(request, p);
                changes.added.push(request.clone());
            } else {
                // All previously issued UVs are invalid. Rebuild every retained
                // reference in one prepare, growing up to COLOR_ATLAS_SIDE if needed.
                loop {
                    self.reset();
                    for e in self.entries.values_mut() {
                        e.placement = None;
                        e.attempted = true;
                    }
                    let mut all_fit = true;
                    for r in combined {
                        if let Some(t) = self.entries[r].tile.as_ref() {
                            let bounds = t.bounds;
                            if let Some(p) = self.pack(bounds.width, bounds.height) {
                                self.blit(r, p);
                            } else {
                                all_fit = false;
                            }
                        }
                    }
                    if all_fit || self.side >= COLOR_ATLAS_SIDE {
                        break;
                    }
                    self.side = (self.side * 2).min(COLOR_ATLAS_SIDE);
                }
                changes.full = true;
                changes.added.clear();
                break;
            }
        }
        self.owner_active = owner_active;
        self.union_scratch = union_scratch;
        changes
    }

    fn reset(&mut self) {
        self.x = 0;
        self.y = 0;
        self.shelf_height = 0;
        self.used_height = 0;
        self.placed = 0;
        self.revision = self.revision.wrapping_add(1);
    }

    fn pack(&mut self, width: u32, height: u32) -> Option<Placement> {
        let (w, h) = (width + 2, height + 2); // Transparent filter gutter.
        if self.placed >= COLOR_CACHE_ENTRIES || w > self.side || h > self.side {
            return None;
        }
        if self.x + w > self.side {
            self.y += self.shelf_height;
            self.x = 0;
            self.shelf_height = 0;
        }
        if self.y + h > self.side {
            return None;
        }
        let p = Placement {
            x: self.x + 1,
            y: self.y + 1,
        };
        self.x += w;
        self.shelf_height = self.shelf_height.max(h);
        self.used_height = self.used_height.max(self.y + self.shelf_height);
        self.placed += 1;
        Some(p)
    }

    fn blit(&mut self, request: &SequenceRequest, p: Placement) {
        let e = self.entries.get_mut(request).unwrap();
        e.placement = Some(p);
        e.attempted = true;
    }
}

fn valid_tile(t: &PresentationTile) -> bool {
    t.bounds.width > 0
        && t.bounds.height > 0
        && t.bounds.width <= SEQUENCE_TILE_SIDE
        && t.bounds.height <= SEQUENCE_TILE_SIDE
        && t.rgba.len() == (t.bounds.width * t.bounds.height * 4) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use harbor_text::{CompleteKind, FontSize, TileBounds, UnsupportedReason};

    #[test]
    fn admission_reuses_sources_and_drops_historical_identities() {
        let generation = generation();
        let stable: Vec<_> = (0..COLOR_CACHE_ENTRIES).map(request).collect();
        let mut atlas = ColorAtlas::default();
        atlas.sync(&stable, generation, |_| SequencePresentation {
            generation,
            outcome: SequenceOutcome::Unsupported(UnsupportedReason::MissingGlyph),
        });
        let ptr = atlas.owner_active[0].1[0].source.as_ptr();
        let (_, stats) = crate::primary_reflow::allocation_probe::measure(|| {
            for _ in 0..128 {
                atlas.sync(&stable, generation, |_| panic!("already cached"));
            }
        });
        assert_eq!(stats.calls, 0);
        assert_eq!(atlas.owner_active[0].1[0].source.as_ptr(), ptr);
        for turn in 0..256 {
            let next = [request(turn)];
            atlas.sync(&next, generation, |_| SequencePresentation {
                generation,
                outcome: SequenceOutcome::Unsupported(UnsupportedReason::MissingGlyph),
            });
            assert_eq!(atlas.owner_active[0].1, next);
            assert_eq!(atlas.entries.len(), 1);
            assert!(atlas.owner_active[0].1.capacity() <= COLOR_CACHE_ENTRIES);
        }
        atlas.sync(std::iter::empty(), generation, |_| panic!("no requests"));
        assert!(atlas.owner_active[0].1.is_empty());
        assert!(atlas.entries.is_empty());
    }
    fn generation() -> PresentationGeneration {
        PresentationGeneration {
            session: 1,
            revision: 0,
        }
    }
    fn request(n: usize) -> SequenceRequest {
        SequenceRequest::new(
            format!("😀{n}"),
            FontSize::new(16.0).unwrap(),
            FontSize::new(96.0).unwrap(),
        )
    }
    fn tile(size: u32) -> SequencePresentation {
        SequencePresentation {
            generation: generation(),
            outcome: SequenceOutcome::Complete {
                kind: CompleteKind::Color,
                tile: PresentationTile {
                    bounds: TileBounds {
                        left: -4,
                        top: -8,
                        width: size,
                        height: size,
                    },
                    image_formats: 0,
                    rgba: std::sync::Arc::from(vec![128u8; (size * size * 4) as usize]),
                },
                runs: vec![],
            },
        }
    }
    #[test]
    fn admission_keeps_first_128_distinct_valid_requests_in_order() {
        let mut at_limit = request(1000);
        at_limit.source = format!("😀{}", "a".repeat(SEQUENCE_MAX_UTF16 - 2));
        assert_eq!(at_limit.source.encode_utf16().count(), SEQUENCE_MAX_UTF16);
        let mut different_foreground = at_limit.clone();
        different_foreground.foreground = [1, 2, 3, 4];
        let mut over_limit = at_limit.clone();
        over_limit.source.push('a');
        let mut over_limit_astral = at_limit.clone();
        over_limit_astral.source.push('💻');

        let mut requests = vec![
            over_limit.clone(),
            at_limit.clone(),
            at_limit.clone(),
            different_foreground.clone(),
            over_limit_astral.clone(),
        ];
        let mut expected = vec![at_limit.clone(), different_foreground];
        for n in 0..COLOR_CACHE_ENTRIES - 2 {
            let request = request(n);
            requests.push(request.clone());
            requests.push(request.clone());
            expected.push(request);
        }
        let excluded = request(COLOR_CACHE_ENTRIES);
        requests.push(excluded.clone());

        let mut atlas = ColorAtlas::default();
        let mut presented = Vec::new();
        let mut examined = 0;
        atlas.sync(
            requests.iter().inspect(|_| examined += 1),
            generation(),
            |r| {
                presented.push(r.clone());
                SequencePresentation {
                    generation: generation(),
                    outcome: SequenceOutcome::Unsupported(UnsupportedReason::MissingGlyph),
                }
            },
        );
        assert_eq!(presented, expected);
        // The duplicate and 129th distinct request after the cutoff stay unvisited.
        assert_eq!(examined, requests.len() - 2);
        assert_eq!(atlas.entries.len(), COLOR_CACHE_ENTRIES);
        assert!(!atlas.entries.contains_key(&over_limit));
        assert!(!atlas.entries.contains_key(&over_limit_astral));
        assert!(!atlas.entries.contains_key(&excluded));
        atlas.sync(&requests, generation(), |_| panic!("warm hit"));
    }

    #[test]
    fn lazy_warm_negative_and_generation_cache() {
        let mut a = ColorAtlas::default();
        a.sync(&[], generation(), |_| panic!("ordinary should not shape"));
        assert!(!a.has_placed_tiles());
        let negative = || SequencePresentation {
            generation: generation(),
            outcome: SequenceOutcome::Unsupported(UnsupportedReason::MissingGlyph),
        };
        a.sync(&[request(0)], generation(), |_| negative());
        assert!(!a.has_placed_tiles());
        assert_eq!(
            a.entries[&request(0)].outcome,
            CachedOutcome::Unsupported(UnsupportedReason::MissingGlyph)
        );
        a.sync(&[request(0)], generation(), |_| panic!("negative hit"));
        let next = PresentationGeneration {
            session: 2,
            revision: 0,
        };
        let mut calls = 0;
        a.sync(&[request(0)], next, |_| {
            calls += 1;
            let mut r = negative();
            r.generation = next;
            r
        });
        assert_eq!(calls, 1);
    }
    #[test]
    fn churn_overflow_revises_uvs_and_bounds_every_storage() {
        let mut a = ColorAtlas::default();
        for start in 0..20 {
            let req: Vec<_> = (start * 200..start * 200 + 200).map(request).collect();
            let before = a.revision;
            let changes = a.sync(&req, generation(), |_| tile(512));
            assert!(changes.full);
            let revision = a.revision;
            let warm = a.sync(&req, generation(), |_| {
                panic!("overflow must not repeat presentation")
            });
            assert!(!warm.full);
            assert_eq!(a.revision, revision);
            assert!(a.revision > before);
            assert!(a.entries.len() <= COLOR_CACHE_ENTRIES);
            assert!(
                a.entries
                    .values()
                    .filter_map(|e| e.tile.as_ref())
                    .map(|t| t.rgba.len())
                    .sum::<usize>()
                    <= SEQUENCE_PIXEL_BUDGET
            );
            assert!(a.side() <= COLOR_ATLAS_SIDE);
            assert!(a.entries.values().filter(|e| e.placement.is_some()).count() <= 1);
        }
    }
    #[test]
    fn complete_hits_skip_present_and_incremental_add_preserves_uvs() {
        let mut a = ColorAtlas::default();
        a.sync(&[request(0)], generation(), |_| tile(16));
        let p = a.entries[&request(0)].placement.unwrap();
        let revision = a.revision;
        let changes = a.sync(&[request(0), request(1)], generation(), |r| {
            assert_eq!(r, &request(1));
            tile(16)
        });
        assert!(!changes.full);
        assert_eq!(a.revision, revision);
        assert_eq!(a.entries[&request(0)].placement.unwrap().x, p.x);
        a.sync(&[request(0), request(1)], generation(), |_| {
            panic!("warm hit")
        });
    }
    #[test]
    fn repack_relocates_old_retained_tiles_and_clears_obsolete_pixels() {
        let mut a = ColorAtlas::default();
        let initial: Vec<_> = (0..COLOR_CACHE_ENTRIES).map(request).collect();
        a.sync(&initial, generation(), |_| tile(16));
        let old = a.entries[&request(127)].placement.unwrap();
        let revision = a.revision;
        let changes = a.sync(&[request(127), request(128)], generation(), |_| tile(16));
        assert!(changes.full);
        assert!(a.revision > revision);
        let new = a.entries[&request(127)].placement.unwrap();
        assert_ne!((old.x, old.y), (new.x, new.y));
        let side = a.side();
        let pixels = a.materialize_rows();
        let pixel = |p: Placement| ((p.y * side + p.x) * 4) as usize;
        assert_eq!(pixels[pixel(new)], 128);
        assert_eq!(pixels.get(pixel(old)).copied().unwrap_or(0), 0);
        assert_eq!(a.entries.len(), 2);
    }
    #[test]
    fn budget_overflow_retries_after_active_tiles_release_space() {
        let mut a = ColorAtlas::default();
        let requests: Vec<_> = (0..9).map(request).collect();
        a.sync(&requests, generation(), |_| tile(512));
        assert_eq!(a.entries[&request(8)].outcome, CachedOutcome::Overflow);
        let mut calls = 0;
        a.sync(&[request(8)], generation(), |_| {
            calls += 1;
            tile(512)
        });
        assert_eq!(calls, 1);
        assert_eq!(
            a.entries[&request(8)].outcome,
            CachedOutcome::Complete(harbor_text::CompleteKind::Color)
        );
        assert!(a.entries[&request(8)].placement.is_some());
    }
    #[test]
    fn intentional_transparent_complete_tile_does_not_become_unsupported_fallback() {
        let mut a = ColorAtlas::default();
        a.sync(&[request(0)], generation(), |_| {
            let mut result = tile(16);
            if let SequenceOutcome::Complete { kind, tile, .. } = &mut result.outcome {
                *kind = harbor_text::CompleteKind::Monochrome;
                tile.rgba = std::sync::Arc::from(vec![0u8; tile.rgba.len()]);
            }
            result
        });
        assert_eq!(
            a.entries[&request(0)].outcome,
            CachedOutcome::Complete(harbor_text::CompleteKind::Monochrome)
        );
        assert!(a.entries[&request(0)].placement.is_some());
    }

    #[test]
    fn color_atlas_starts_lazy_and_grows_by_powers_of_two_up_to_max() {
        let mut a = ColorAtlas::default();
        assert_eq!(a.side(), MIN_COLOR_ATLAS_SIDE);
        assert!(!a.has_placed_tiles());

        let first = a.sync(&[request(0)], generation(), |_| tile(64));
        assert!(first.full);
        assert_eq!(a.side(), 256);
        assert!(a.has_placed_tiles());
        assert_eq!(a.used_height(), 66);

        // Enough 120x120 tiles to overflow 256x256 -> grows to 512x512.
        let reqs_512: Vec<_> = (0..5).map(request).collect();
        let rev_before = a.revision;
        let grown_512 = a.sync(&reqs_512, generation(), |_| tile(120));
        assert!(grown_512.full);
        assert!(a.revision > rev_before);
        assert_eq!(a.side(), 512);

        // Request a 512x512 tile (needs 514 with gutter) -> grows to 1024x1024.
        let rev_512 = a.revision;
        let grown_1024 = a.sync(&[request(99)], generation(), |_| tile(512));
        assert!(grown_1024.full);
        assert!(a.revision > rev_512);
        assert_eq!(a.side(), COLOR_ATLAS_SIDE);
    }

    #[test]
    fn multi_owner_retains_peers_and_release_drops_only_owner() {
        let mut a = ColorAtlas::default();
        a.sync_owner(1, &[request(1)], generation(), |_| tile(32));
        a.sync_owner(2, &[request(2)], generation(), |_| tile(32));
        assert!(a.entries.contains_key(&request(1)));
        assert!(a.entries.contains_key(&request(2)));

        a.release_owner(1);
        assert!(!a.entries.contains_key(&request(1)));
        assert!(a.entries.contains_key(&request(2)));
    }
}
