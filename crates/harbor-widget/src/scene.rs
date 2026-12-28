pub mod clip;
pub mod primitive;
pub use primitive::{LensCaptureMarker, ScissorRect, VisualTransform};

use clip::RoundedClip;
use hashbrown::{HashMap, HashSet};
use primitive::Primitive;

// ── SceneItem ───────────────────────────────────────────────────────────────

/// A retained GPU-visible draw item with identity and paint ordering.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneItem {
    pub id: u64,
    pub primitive: Primitive,
    /// Active rounded ancestor clips in outer-to-inner order.
    pub clips: Vec<RoundedClip>,
    pub paint_order: u32,
    /// Layout-neutral 2D visual transform (`VisualTransform::IDENTITY` at rest).
    pub transform: VisualTransform,
    /// Optional scoped foreground lens content capture marker (`uContent`).
    pub lens_capture: Option<LensCaptureMarker>,
}

// ── SceneDelta ──────────────────────────────────────────────────────────────

/// Incremental scene update produced by diffing the scene graph.
#[derive(Clone, Debug, PartialEq)]
pub struct SceneDelta {
    pub added: Vec<SceneItem>,
    pub removed: Vec<u64>,
    pub modified: Vec<SceneItem>,
}

impl SceneDelta {
    /// Returns true if this delta has no changes.
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.modified.is_empty()
    }

    /// Incorporates a later delta so this delta still applies to the original
    /// renderer baseline.
    pub(crate) fn coalesce(&mut self, later: SceneDelta) {
        enum Change {
            Added(SceneItem),
            Removed,
            Modified(SceneItem),
        }

        let initial_cap = self.added.len()
            + self.modified.len()
            + self.removed.len()
            + later.added.len()
            + later.modified.len()
            + later.removed.len();
        let mut changes: Vec<(u64, Option<Change>)> = Vec::with_capacity(initial_cap);
        let mut index_by_id: HashMap<u64, usize> = HashMap::with_capacity(initial_cap);
        for item in self.added.drain(..) {
            let idx = changes.len();
            index_by_id.insert(item.id, idx);
            changes.push((item.id, Some(Change::Added(item))));
        }
        for item in self.modified.drain(..) {
            let idx = changes.len();
            index_by_id.insert(item.id, idx);
            changes.push((item.id, Some(Change::Modified(item))));
        }
        for id in self.removed.drain(..) {
            let idx = changes.len();
            index_by_id.insert(id, idx);
            changes.push((id, Some(Change::Removed)));
        }

        for item in later.added {
            if let Some(&idx) = index_by_id.get(&item.id) {
                let slot = &mut changes[idx].1;
                // An item removed since the renderer baseline already has a
                // slot, so reintroducing it is an in-place modification.
                *slot = Some(if matches!(slot, Some(Change::Removed)) {
                    Change::Modified(item)
                } else {
                    Change::Added(item)
                });
            } else {
                let idx = changes.len();
                index_by_id.insert(item.id, idx);
                changes.push((item.id, Some(Change::Added(item))));
            }
        }

        for item in later.modified {
            if let Some(&idx) = index_by_id.get(&item.id) {
                let slot = &mut changes[idx].1;
                // Keep an unencoded addition as an addition, but replace it
                // with its latest contents.
                *slot = Some(if matches!(slot, Some(Change::Added(_))) {
                    Change::Added(item)
                } else {
                    Change::Modified(item)
                });
            } else {
                let idx = changes.len();
                index_by_id.insert(item.id, idx);
                changes.push((item.id, Some(Change::Modified(item))));
            }
        }

        for id in later.removed {
            if let Some(&idx) = index_by_id.get(&id) {
                let slot = &mut changes[idx].1;
                if matches!(slot, Some(Change::Added(_))) {
                    // The renderer never saw this item, so its addition and
                    // removal cancel out.
                    *slot = None;
                    index_by_id.remove(&id);
                } else {
                    *slot = Some(Change::Removed);
                }
            } else {
                let idx = changes.len();
                index_by_id.insert(id, idx);
                changes.push((id, Some(Change::Removed)));
            }
        }

        for (id, change) in changes {
            match change {
                Some(Change::Added(item)) => self.added.push(item),
                Some(Change::Removed) => self.removed.push(id),
                Some(Change::Modified(item)) => self.modified.push(item),
                None => {}
            }
        }
    }
}

// ── SceneGraph ──────────────────────────────────────────────────────────────

#[derive(Default)]
struct SceneDiffScratch {
    old_by_id: HashMap<u64, usize>,
    reserved_ids: HashSet<u64>,
    seen_ids: HashSet<u64>,
}

/// Retained ordered scene that diffs incoming SceneItems against retained state.
pub struct SceneGraph {
    items: Vec<SceneItem>,
    next_id: u64,
    scratch: SceneDiffScratch,
}

impl Default for SceneGraph {
    fn default() -> Self {
        Self::new()
    }
}

impl SceneGraph {
    pub fn new() -> Self {
        SceneGraph {
            items: Vec::new(),
            next_id: 1,
            scratch: SceneDiffScratch::default(),
        }
    }

    /// Diffs `incoming` into retained state and returns the previous retained
    /// `Vec` so callers can recycle its allocation.
    pub(crate) fn diff_reuse(&mut self, incoming: Vec<SceneItem>) -> (SceneDelta, Vec<SceneItem>) {
        let mut previous = Vec::new();
        let delta = self.diff_inner(incoming, &mut previous);
        (delta, previous)
    }

    /// Diffs incoming items against retained items by paint_order, primitive,
    /// and id. Matches on id; creates new ids for unmatched items.
    pub fn diff(&mut self, incoming: Vec<SceneItem>) -> SceneDelta {
        let mut _previous = Vec::new();
        self.diff_inner(incoming, &mut _previous)
    }

    fn diff_inner(
        &mut self,
        mut incoming: Vec<SceneItem>,
        previous_out: &mut Vec<SceneItem>,
    ) -> SceneDelta {
        let mut added = Vec::new();
        let mut removed = Vec::new();
        let mut modified = Vec::new();

        // Fast path: identical length and exact same non-zero ID order needs no hash tables.
        let same_id_order = self.items.len() == incoming.len()
            && self
                .items
                .iter()
                .zip(incoming.iter())
                .all(|(old, new)| new.id != 0 && old.id == new.id);
        if same_id_order {
            for (old, item) in self.items.iter().zip(incoming.iter()) {
                if old.paint_order != item.paint_order
                    || old.primitive != item.primitive
                    || old.clips != item.clips
                    || old.transform != item.transform
                    || old.lens_capture != item.lens_capture
                {
                    modified.push(item.clone());
                }
            }
            *previous_out = std::mem::replace(&mut self.items, incoming);
            return SceneDelta {
                added,
                removed,
                modified,
            };
        }

        self.scratch.old_by_id.clear();
        self.scratch.reserved_ids.clear();
        self.scratch.seen_ids.clear();

        for (index, item) in self.items.iter().enumerate() {
            self.scratch.old_by_id.insert(item.id, index);
            self.scratch.reserved_ids.insert(item.id);
        }
        for item in &incoming {
            if item.id != 0 {
                self.scratch.reserved_ids.insert(item.id);
            }
        }

        let mut next_id = self.next_id;

        for item in &mut incoming {
            if item.id == 0 {
                while next_id == 0 || !self.scratch.reserved_ids.insert(next_id) {
                    next_id = next_id
                        .checked_add(1)
                        .expect("scene item ID allocator exhausted");
                }
                item.id = next_id;
                next_id = next_id
                    .checked_add(1)
                    .expect("scene item ID allocator exhausted");
            }

            self.scratch.seen_ids.insert(item.id);
            if let Some(&old_index) = self.scratch.old_by_id.get(&item.id) {
                let old = &self.items[old_index];
                if old.paint_order != item.paint_order
                    || old.primitive != item.primitive
                    || old.clips != item.clips
                    || old.transform != item.transform
                    || old.lens_capture != item.lens_capture
                {
                    modified.push(item.clone());
                }
            } else {
                added.push(item.clone());
            }
        }

        self.next_id = next_id;

        // Collect removals in retained order.
        for old in &self.items {
            if !self.scratch.seen_ids.contains(&old.id) {
                removed.push(old.id);
            }
        }

        *previous_out = std::mem::replace(&mut self.items, incoming);

        SceneDelta {
            added,
            removed,
            modified,
        }
    }

    /// Clears all retained items.
    pub fn clear(&mut self) {
        self.items.clear();
    }

    /// Returns the current retained items in paint order.
    pub fn items(&self) -> &[SceneItem] {
        &self.items
    }

    /// Returns the number of retained items.
    pub fn item_count(&self) -> usize {
        self.items.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::{Point, Rect, Size};
    use primitive::{Color, Primitive};

    fn make_quad(id: u64, order: u32, x: f32, y: f32) -> SceneItem {
        SceneItem {
            id,
            primitive: Primitive::quad(
                Rect::from_min_size(Point::new(x, y), Size::new(100.0, 50.0)),
                Color::WHITE,
                0.0,
            ),
            clips: Vec::new(),
            paint_order: order,
            transform: VisualTransform::IDENTITY,
            lens_capture: None,
        }
    }

    #[test]
    fn diff_empty_to_one() {
        let mut graph = SceneGraph::new();
        // All ids are 0 (unset), so they're treated as new
        let incoming = vec![make_quad(0, 0, 0.0, 0.0)];
        let delta = graph.diff(incoming);

        assert_eq!(delta.added.len(), 1);
        assert_eq!(delta.removed.len(), 0);
        assert_eq!(delta.modified.len(), 0);
        assert_eq!(delta.added[0].id, 1); // first alloc starts at 1
        assert_eq!(graph.item_count(), 1);
    }

    #[test]
    fn diff_preserves_initial_stable_ids_and_skips_them_when_allocating_fallback_ids() {
        let mut graph = SceneGraph::new();
        let delta = graph.diff(vec![make_quad(1, 0, 0.0, 0.0), make_quad(0, 1, 100.0, 0.0)]);

        assert_eq!(
            delta.added.iter().map(|item| item.id).collect::<Vec<_>>(),
            [1, 2]
        );
        assert_eq!(
            graph.items().iter().map(|item| item.id).collect::<Vec<_>>(),
            [1, 2]
        );
    }

    #[test]
    fn diff_mixed_ids_preserves_order_and_detects_clip_only_changes() {
        let mut graph = SceneGraph::new();
        graph.diff(vec![
            make_quad(10, 0, 0.0, 0.0),
            make_quad(20, 1, 0.0, 0.0),
            make_quad(30, 2, 0.0, 0.0),
        ]);
        let mut clipped = make_quad(20, 1, 0.0, 0.0);
        clipped.clips.push(
            RoundedClip::new(
                Rect::from_min_size(Point::ZERO, Size::new(10.0, 10.0)),
                crate::BorderRadius::default(),
                crate::ClipBehavior::HardEdge,
            )
            .unwrap(),
        );
        let mut allocated = make_quad(0, 0, 5.0, 5.0);
        // Reserve explicit IDs even when they occur after an unassigned item.
        let explicit = make_quad(1, 2, 10.0, 10.0);
        let delta = graph.diff(vec![allocated.clone(), clipped.clone(), explicit.clone()]);
        allocated.id = 2;

        assert_eq!(delta.added, vec![allocated.clone(), explicit.clone()]);
        assert_eq!(delta.modified, vec![clipped.clone()]);
        assert_eq!(delta.removed, vec![10, 30]);
        assert_eq!(graph.items(), &[allocated, clipped, explicit]);
        assert!(graph.diff(graph.items().to_vec()).is_empty());
    }

    #[test]
    fn coalesce_keeps_unencoded_addition_with_latest_item() {
        let initial = make_quad(1, 0, 0.0, 0.0);
        let latest = make_quad(1, 0, 50.0, 50.0);
        let mut delta = SceneDelta {
            added: vec![initial],
            removed: vec![],
            modified: vec![],
        };

        delta.coalesce(SceneDelta {
            added: vec![],
            removed: vec![],
            modified: vec![latest.clone()],
        });

        assert_eq!(delta.added, vec![latest]);
        assert!(delta.removed.is_empty());
        assert!(delta.modified.is_empty());
    }

    #[test]
    fn coalesce_cancels_unencoded_add_then_remove() {
        let mut delta = SceneDelta {
            added: vec![make_quad(1, 0, 0.0, 0.0)],
            removed: vec![],
            modified: vec![],
        };

        delta.coalesce(SceneDelta {
            added: vec![],
            removed: vec![1],
            modified: vec![],
        });

        assert!(delta.is_empty());
    }

    #[test]
    fn coalesce_composes_removed_then_added_and_modified_then_removed() {
        let restored = make_quad(2, 0, 50.0, 50.0);
        let mut delta = SceneDelta {
            added: vec![],
            removed: vec![2],
            modified: vec![make_quad(1, 0, 0.0, 0.0)],
        };

        delta.coalesce(SceneDelta {
            added: vec![restored.clone()],
            removed: vec![1],
            modified: vec![],
        });

        assert!(delta.added.is_empty());
        assert_eq!(delta.removed, vec![1]);
        assert_eq!(delta.modified, vec![restored]);
    }

    #[test]
    fn diff_same_twice_empty_delta() {
        let mut graph = SceneGraph::new();
        let incoming = vec![make_quad(0, 0, 0.0, 0.0)];
        let delta1 = graph.diff(incoming);
        let item_id = delta1.added[0].id;

        // Second diff with same item (using the assigned id)
        let incoming2 = vec![make_quad(item_id, 0, 0.0, 0.0)];
        let delta2 = graph.diff(incoming2);

        assert!(delta2.is_empty());
        assert_eq!(graph.item_count(), 1);
    }

    #[test]
    fn diff_remove_item() {
        let mut graph = SceneGraph::new();
        // Add two items
        let incoming = vec![make_quad(0, 0, 0.0, 0.0), make_quad(0, 1, 100.0, 0.0)];
        let delta1 = graph.diff(incoming);
        assert_eq!(delta1.added.len(), 2);
        let id0 = delta1.added[0].id;
        let id1 = delta1.added[1].id;

        // Remove first item
        let incoming2 = vec![make_quad(id1, 1, 100.0, 0.0)];
        let delta2 = graph.diff(incoming2);
        assert_eq!(delta2.removed.len(), 1);
        assert_eq!(delta2.removed[0], id0);
        assert_eq!(graph.item_count(), 1);
    }

    #[test]
    fn diff_modify_item() {
        let mut graph = SceneGraph::new();
        let incoming = vec![make_quad(0, 0, 0.0, 0.0)];
        let delta1 = graph.diff(incoming);
        let id = delta1.added[0].id;

        // Same id, different position (different primitive)
        let modified = make_quad(id, 0, 50.0, 50.0);
        let delta2 = graph.diff(vec![modified]);

        assert!(delta2.added.is_empty());
        assert!(delta2.removed.is_empty());
        assert_eq!(delta2.modified.len(), 1);
    }

    #[test]
    fn diff_clear_and_rebuild() {
        let mut graph = SceneGraph::new();
        let incoming = vec![make_quad(0, 0, 0.0, 0.0)];
        graph.diff(incoming);

        // Clear and add different items
        graph.clear();
        let incoming2 = vec![make_quad(0, 0, 100.0, 100.0)];
        let delta = graph.diff(incoming2);
        assert_eq!(delta.added.len(), 1);
        assert_eq!(graph.item_count(), 1);
    }

    #[test]
    fn diff_mixed_added_removed_modified() {
        let mut graph = SceneGraph::new();
        // Build initial state: items A, B, C
        let incoming = vec![
            make_quad(0, 0, 0.0, 0.0),   // A: id will be 1
            make_quad(0, 1, 100.0, 0.0), // B: id will be 2
            make_quad(0, 2, 200.0, 0.0), // C: id will be 3
        ];
        let delta1 = graph.diff(incoming);
        assert_eq!(delta1.added.len(), 3);
        let id_a = delta1.added[0].id;
        //let id_b = delta1.added[1].id; // Not used explicitly
        let id_c = delta1.added[2].id;
        assert_eq!(graph.item_count(), 3);

        // Second diff:
        // - A stays the same (retained, no change)
        // - B removed
        // - C modified (changed position)
        // - D added (new item)
        let incoming2 = vec![
            make_quad(id_a, 0, 0.0, 0.0),   // A: unchanged
            make_quad(id_c, 2, 300.0, 0.0), // C: modified (different rect)
            make_quad(0, 3, 400.0, 0.0),    // D: new item
        ];
        let delta2 = graph.diff(incoming2);

        assert_eq!(delta2.added.len(), 1, "one new item added");
        assert_eq!(delta2.removed.len(), 1, "B should be removed");
        assert_eq!(delta2.modified.len(), 1, "C should be modified");
        assert!(!delta2.is_empty());
        assert_eq!(graph.item_count(), 3);
    }

    #[test]
    fn diff_empty_incoming_clears_all() {
        let mut graph = SceneGraph::new();
        let incoming = vec![make_quad(0, 0, 0.0, 0.0), make_quad(0, 1, 100.0, 0.0)];
        graph.diff(incoming);
        assert_eq!(graph.item_count(), 2);

        // Empty incoming should mark all as removed
        let delta = graph.diff(vec![]);
        assert_eq!(delta.added.len(), 0);
        assert_eq!(delta.removed.len(), 2);
        assert_eq!(delta.modified.len(), 0);
        assert!(!delta.is_empty());
        assert_eq!(graph.item_count(), 0);
    }

    #[test]
    fn diff_id_zero_items_always_treated_as_new() {
        let mut graph = SceneGraph::new();
        // First diff with id=0 items
        let incoming1 = vec![make_quad(0, 0, 0.0, 0.0)];
        let delta1 = graph.diff(incoming1);
        let first_id = delta1.added[0].id;

        // Second diff with id=0 item (no retained id reference) — treated as new
        let incoming2 = vec![make_quad(0, 0, 50.0, 50.0)];
        let delta2 = graph.diff(incoming2);
        assert_eq!(delta2.added.len(), 1);
        assert!(
            delta2.added[0].id != first_id,
            "id=0 items get new ids each time"
        );
        assert_eq!(delta2.removed.len(), 1, "old item should be removed");
        assert_eq!(graph.item_count(), 1);
    }

    #[test]
    fn diff_reorder_triggers_modify_due_to_paint_order_change() {
        let mut graph = SceneGraph::new();
        let incoming = vec![make_quad(0, 0, 0.0, 0.0), make_quad(0, 1, 100.0, 0.0)];
        let delta1 = graph.diff(incoming);
        let id_a = delta1.added[0].id;
        let id_b = delta1.added[1].id;

        // Swap paint_order: B first, A second
        let incoming2 = vec![make_quad(id_b, 0, 100.0, 0.0), make_quad(id_a, 1, 0.0, 0.0)];
        let delta2 = graph.diff(incoming2);
        // Both items have different paint_order => both should be modified
        assert_eq!(delta2.modified.len(), 2);
        assert!(delta2.added.is_empty());
        assert!(delta2.removed.is_empty());
    }

    #[test]
    fn diff_paint_order_unchanged_but_primitive_changed() {
        let mut graph = SceneGraph::new();
        let incoming = vec![make_quad(0, 0, 0.0, 0.0)];
        let delta1 = graph.diff(incoming);
        let id = delta1.added[0].id;

        // Same paint_order, same primitive => no change
        let incoming2 = vec![make_quad(id, 0, 0.0, 0.0)];
        let delta2 = graph.diff(incoming2);
        assert!(delta2.is_empty());

        // Same paint_order, different position => modified
        let incoming3 = vec![make_quad(id, 0, 50.0, 50.0)];
        let delta3 = graph.diff(incoming3);
        assert_eq!(delta3.modified.len(), 1);
        assert!(delta3.added.is_empty());
    }

    // ── items() accessor ──────────────────────────────────────────────

    #[test]
    fn items_returns_empty_slice_for_new_graph() {
        let graph = SceneGraph::new();
        assert!(graph.items().is_empty());
    }

    #[test]
    fn items_returns_retained_items_in_order() {
        let mut graph = SceneGraph::new();
        let incoming = vec![
            make_quad(0, 0, 0.0, 0.0),
            make_quad(0, 1, 100.0, 0.0),
            make_quad(0, 2, 200.0, 0.0),
        ];
        graph.diff(incoming);
        let items = graph.items();
        assert_eq!(items.len(), 3);
        assert_eq!(items[0].paint_order, 0);
        assert_eq!(items[1].paint_order, 1);
        assert_eq!(items[2].paint_order, 2);
    }

    #[test]
    fn items_reflects_diff_result() {
        let mut graph = SceneGraph::new();
        // Diff some items in
        let incoming = vec![make_quad(0, 0, 0.0, 0.0)];
        graph.diff(incoming);
        assert_eq!(graph.items().len(), 1);

        // Diff empty — all removed
        graph.diff(vec![]);
        assert!(graph.items().is_empty());
    }

    #[test]
    fn items_after_clear_is_empty() {
        let mut graph = SceneGraph::new();
        let incoming = vec![make_quad(0, 0, 0.0, 0.0), make_quad(0, 1, 100.0, 0.0)];
        graph.diff(incoming);
        assert_eq!(graph.items().len(), 2);

        graph.clear();
        assert!(graph.items().is_empty());
        assert_eq!(graph.item_count(), 0);
    }

    #[test]
    fn items_includes_external_primitives() {
        use crate::scene::primitive::{ExternalDrawId, Primitive};

        let mut graph = SceneGraph::new();
        let external_item = SceneItem {
            id: 0,
            primitive: Primitive::External {
                draw: ExternalDrawId::new(42),
                rect: Rect::from_min_size(Point::new(0.0, 0.0), Size::new(800.0, 600.0)),
            },
            clips: Vec::new(),
            paint_order: 0,
            transform: VisualTransform::IDENTITY,
            lens_capture: None,
        };
        graph.diff(vec![external_item]);

        let items = graph.items();
        assert_eq!(items.len(), 1);
        match &items[0].primitive {
            Primitive::External { draw, rect } => {
                assert_eq!(*draw, 42);
                assert_eq!(rect.size(), Size::new(800.0, 600.0));
            }
            _ => panic!("expected External primitive"),
        }
    }
}
