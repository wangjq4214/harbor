//! Fiber tree storage, reconciliation, layout, and paint.
//!
//! Low-level runtime diagnostic seam. Application UI code should not import
//! from this module directly; use [`crate::prelude`], [`crate::style`],
//! [`crate::state`], [`crate::widgets`], or [`crate::ext`] instead.

mod arena;
mod diagnostics;
mod layout;
mod paint;
mod reconcile;

pub(crate) use arena::propagate_dirty;
pub use arena::{DirtyFlags, Fiber, FiberArena, FiberId};
pub use diagnostics::{FiberDiagnostic, collect_diagnostics, with_diagnostic_hook};
pub use reconcile::{ReconcileDiagnostic, ReconcileSiblingList};

#[cfg(test)]
pub(crate) use layout::layout_fiber;
pub(crate) use layout::{LayoutOutcome, LayoutRequest, LayoutScratch, layout_fiber_with_scratch};
#[cfg(test)]
pub(crate) use paint::paint_fiber;
pub(crate) use paint::{PaintRequest, PaintScratch, paint_fiber_with_scratch};
#[cfg(test)]
pub(crate) use reconcile::reconcile_children_with_externals;
pub(crate) use reconcile::{
    ReconcileChanges, rebuild_deferred_fiber, rebuild_root_fiber, unmount_fiber,
};

/// Root overlays in logical declaration order. Lifetime remains in the Fiber tree.
pub(crate) fn portal_roots(arena: &FiberArena, root: FiberId) -> Vec<FiberId> {
    let mut portals = Vec::new();
    let mut pending = vec![root];
    while let Some(id) = pending.pop() {
        if let Some(fiber) = arena.get(id) {
            if fiber.view.as_ref().is_some_and(|view| view.is_portal()) {
                portals.push(id);
            }
            pending.extend(fiber.children.iter().rev().copied());
        }
    }
    portals
}

#[cfg(test)]
mod tests;
