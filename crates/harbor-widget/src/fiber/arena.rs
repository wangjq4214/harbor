use super::layout::CachedLayout;
use super::paint::CachedPaint;
use super::reconcile::ReconcileDiagnostic;
use crate::layout::{LayoutDiagnostic, LayoutError, Rect};
use crate::signal::Hook;
use crate::theme::Theme;
use crate::view::{AnyView, Component, Key};
use slotmap::SlotMap;
use std::any::TypeId;
use std::sync::Arc;

// ── FiberId ──────────────────────────────────────────────────────────────────

slotmap::new_key_type! {
    /// A generation-checked handle to a Fiber in the arena.
    pub struct FiberId;
}

// ── DirtyFlags ───────────────────────────────────────────────────────────────

/// Bitflags for incremental update targeting.
///
/// Hand-rolled bit operations on a `u8` -- no `bitflags` crate dependency.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub struct DirtyFlags(u8);

impl DirtyFlags {
    pub const NONE: Self = DirtyFlags(0);
    pub const BUILD_DIRTY: Self = DirtyFlags(0b0001);
    pub const LAYOUT_DIRTY: Self = DirtyFlags(0b0010);
    pub const PAINT_DIRTY: Self = DirtyFlags(0b0100);
    pub const HIT_TEST_DIRTY: Self = DirtyFlags(0b1000);

    /// Returns true if every flag in `other` is set within `self`.
    #[must_use]
    pub fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Sets the given flags.
    pub fn insert(&mut self, other: Self) {
        self.0 |= other.0;
    }

    /// Clears the given flags.
    pub fn remove(&mut self, other: Self) {
        self.0 &= !other.0;
    }

    /// Returns true if no flags are set.
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Returns the raw u8 bits.
    #[must_use]
    pub fn bits(self) -> u8 {
        self.0
    }
}

impl std::ops::BitOr for DirtyFlags {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self::Output {
        Self(self.0 | rhs.0)
    }
}

// ── Fiber ────────────────────────────────────────────────────────────────────

/// A long-lived component instance with hooks, state, and children.
pub struct Fiber {
    pub(crate) id: Option<FiberId>,
    pub(crate) key: Option<Key>,
    pub(crate) widget_type: TypeId,
    #[allow(private_interfaces)]
    pub(crate) hooks: Vec<Box<dyn Hook>>,
    #[allow(private_interfaces)]
    pub(crate) subscriptions: Vec<Box<dyn Hook>>,
    pub(crate) children: Vec<FiberId>,
    pub(crate) parent: Option<FiberId>,
    pub(crate) flags: DirtyFlags,
    pub(crate) layout_rect: Option<Rect>,
    /// Cached clean measurement for incremental layout reuse across frames.
    pub(crate) cached_layout: Option<CachedLayout>,
    /// Cached clean subtree paint output for incremental paint reuse.
    pub(crate) cached_paint: Option<CachedPaint>,
    /// Last valid allocation delivered for this reconciliation identity.
    pub(crate) last_layout_notification: Option<Rect>,
    pub(crate) layout_diagnostics: Vec<LayoutDiagnostic>,
    pub(crate) layout_error: Option<LayoutError>,
    /// Diagnostics from the most recent child reconciliation.
    pub(crate) reconcile_diagnostics: Vec<ReconcileDiagnostic>,
    /// The type-erased widget data for layout and rebuild.
    pub(crate) view: Option<Arc<dyn AnyView>>,
    /// Retained component description for deferred fibers so dirty subtrees
    /// can be re-materialized without rebuilding the root.
    pub(crate) component: Option<Arc<dyn Component>>,
    /// Whether this fiber currently owns entries in `ExternalRegistry`.
    pub(crate) has_externals: bool,
    /// Whether this fiber currently owns entries in `AnimationRegistry`.
    pub(crate) has_animations: bool,
    /// Effective theme inherited during reconciliation.
    pub(crate) theme: Arc<Theme>,
    /// Effective glass tone inherited from the nearest enclosing glass surface.
    pub(crate) glass_tone: Option<crate::glass::GlassTone>,
    /// Persisted resolved `Auto Tone` on a glass surface fiber across parent rebuilds.
    pub(crate) resolved_auto_tone: Option<crate::glass::GlassTone>,
    /// Primitive-slot keys keep filtered shadows from renumbering later items.
    pub(crate) scene_item_slots: Vec<(u32, u64)>,
    /// Primitive-slot keys for this fiber's after-child primitive slots.
    pub(crate) after_scene_item_slots: Vec<(u32, u64)>,
}

impl Fiber {
    pub(crate) fn new(
        key: Option<Key>,
        widget_type: TypeId,
        view: Option<Arc<dyn AnyView>>,
    ) -> Self {
        Fiber {
            id: None, // set by FiberArena::insert
            key,
            widget_type,
            hooks: Vec::new(),
            subscriptions: Vec::new(),
            children: Vec::new(),
            parent: None,
            flags: DirtyFlags::NONE,
            layout_rect: None,
            cached_layout: None,
            cached_paint: None,
            last_layout_notification: None,
            layout_diagnostics: Vec::new(),
            layout_error: None,
            reconcile_diagnostics: Vec::new(),
            view,
            component: None,
            has_externals: false,
            has_animations: false,
            theme: Arc::new(Theme::default()),
            glass_tone: None,
            resolved_auto_tone: None,
            scene_item_slots: Vec::new(),
            after_scene_item_slots: Vec::new(),
        }
    }

    /// Type id of the widget stored on this fiber.
    pub fn widget_type(&self) -> TypeId {
        self.widget_type
    }

    /// Layout rectangle in tree coordinates, if laid out.
    pub fn layout_rect(&self) -> Option<Rect> {
        self.layout_rect
    }

    /// Diagnostics belonging to the last committed layout, not failed trials.
    pub fn layout_diagnostics(&self) -> &[LayoutDiagnostic] {
        &self.layout_diagnostics
    }

    /// The most recent failed layout attempt, cleared on a successful commit.
    pub fn layout_error(&self) -> Option<LayoutError> {
        self.layout_error
    }

    /// Diagnostics from the last child reconciliation, cleared on a clean pass.
    pub fn reconcile_diagnostics(&self) -> &[ReconcileDiagnostic] {
        &self.reconcile_diagnostics
    }

    /// Reconciliation key assigned by the description, when present.
    pub fn key(&self) -> Option<&crate::view::Key> {
        self.key.as_ref()
    }

    /// Child fiber ids in paint order.
    pub fn children(&self) -> &[FiberId] {
        &self.children
    }

    /// Whether the view reports itself as focusable.
    pub fn is_focusable(&self) -> bool {
        self.view
            .as_ref()
            .and_then(|v| v.focus_metadata())
            .is_some_and(|m| m.enabled)
    }
}

// ── FiberArena ───────────────────────────────────────────────────────────────

/// Generation-checked fiber storage backed by a slotmap.
pub struct FiberArena {
    fibers: SlotMap<FiberId, Fiber>,
}

impl Default for FiberArena {
    fn default() -> Self {
        Self::new()
    }
}

impl FiberArena {
    pub fn new() -> Self {
        FiberArena {
            fibers: SlotMap::with_key(),
        }
    }

    /// Inserts a fiber and returns its generation-checked key.
    /// The fiber's `id` field is updated to the assigned key.
    pub fn insert(&mut self, fiber: Fiber) -> FiberId {
        let id = self.fibers.insert(fiber);
        if let Some(f) = self.fibers.get_mut(id) {
            f.id = Some(id);
        }
        id
    }

    /// Looks up a fiber by key. Returns `None` if the key is stale (generation
    /// mismatch) or the fiber was removed.
    pub fn get(&self, id: FiberId) -> Option<&Fiber> {
        self.fibers.get(id)
    }

    /// Looks up a fiber mutably by key.
    pub fn get_mut(&mut self, id: FiberId) -> Option<&mut Fiber> {
        self.fibers.get_mut(id)
    }

    /// Removes a fiber, returning the owned value. Returns `None` on stale key.
    pub fn remove(&mut self, id: FiberId) -> Option<Fiber> {
        self.fibers.remove(id)
    }

    /// Removes every live fiber while preserving slot generations so stale IDs
    /// cannot identify fibers mounted after a lifecycle teardown.
    pub(crate) fn clear(&mut self) {
        self.fibers.clear();
    }

    /// Returns true if the arena contains a live fiber for the given key.
    pub fn contains(&self, id: FiberId) -> bool {
        self.fibers.contains_key(id)
    }
}

/// Marks `start` and its ancestor chain with `flags`, stopping early once an
/// ancestor already contains every requested flag.
pub(crate) fn propagate_dirty(arena: &mut FiberArena, start: FiberId, flags: DirtyFlags) {
    let mut current = Some(start);
    while let Some(id) = current {
        let Some(fiber) = arena.get_mut(id) else {
            break;
        };
        if id != start && fiber.flags.contains(flags) {
            break;
        }
        fiber.flags.insert(flags);
        current = fiber.parent;
    }
}
