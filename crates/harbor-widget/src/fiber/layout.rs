use super::{DirtyFlags, FiberArena, FiberId};
use crate::layout::child_layout::valid_diagnostic;
use crate::layout::{
    BoxConstraints, ChildMeasurer, LayoutDiagnostic, LayoutError, ParentData, ParentLayout, Point,
    Rect, Size,
};
use crate::text::{TextMetrics, text_metrics_equal};
use hashbrown::HashSet;
use std::cell::Cell;
use std::rc::Rc;

/// A complete candidate subtree. Cached alternatives never mutate the arena.
struct MeasuredFiber {
    id: FiberId,
    constraints: BoxConstraints,
    provisional: bool,
    size: Size,
    children: Vec<(Point, Rc<MeasuredFiber>)>,
    diagnostics: Vec<LayoutDiagnostic>,
}

/// Retained clean-subtree measurement stored on a `Fiber` after commit.
pub(crate) struct CachedLayout {
    constraints: BoxConstraints,
    provisional: bool,
    metrics: TextMetrics,
    metrics_stamp: u64,
    measured: Rc<MeasuredFiber>,
}

#[derive(Clone, Copy)]
struct Failure {
    id: FiberId,
    error: LayoutError,
}

/// Reusable scratch allocations shared across layout passes inside a `Runtime`.
#[derive(Default)]
pub(crate) struct LayoutScratch {
    active: HashSet<FiberId>,
    seen: HashSet<FiberId>,
    pending: Vec<FiberId>,
    nodes: Vec<FiberId>,
    portals: Vec<FiberId>,
    commit_pending: Vec<(Rc<MeasuredFiber>, Point)>,
    commits: Vec<(FiberId, Rect, Rc<MeasuredFiber>)>,
    layouts: Vec<Rc<MeasuredFiber>>,
}

impl LayoutScratch {
    /// Portal roots collected during the most recent layout pass.
    pub(crate) fn portals(&self) -> &[FiberId] {
        &self.portals
    }

    pub(crate) fn clear(&mut self) {
        self.clear_for_pass();
    }

    fn clear_for_pass(&mut self) {
        self.active.clear();
        self.seen.clear();
        self.pending.clear();
        self.nodes.clear();
        self.portals.clear();
        self.commit_pending.clear();
        self.commits.clear();
        self.layouts.clear();
    }
}

/// Shared by all nested measurements, including corrective passes. The first
/// error is sticky so a custom parent cannot commit after swallowing a failure.
struct LayoutPass<'a, 's> {
    arena: &'a FiberArena,
    metrics: &'a TextMetrics,
    metrics_stamp: u64,
    use_cache: bool,
    has_portals: bool,
    remaining: usize,
    active: &'s mut HashSet<FiberId>,
    failure: Cell<Option<Failure>>,
}

impl LayoutPass<'_, '_> {
    fn fail<T>(&self, id: FiberId, error: LayoutError) -> Result<T, LayoutError> {
        let failure = self.failure.get().unwrap_or(Failure { id, error });
        self.failure.set(Some(failure));
        Err(failure.error)
    }

    fn measure(
        &mut self,
        id: FiberId,
        constraints: BoxConstraints,
        provisional: bool,
    ) -> Result<Rc<MeasuredFiber>, LayoutError> {
        if let Some(failure) = self.failure.get() {
            return Err(failure.error);
        }
        if let Err(error) = constraints.validate() {
            return self.fail(id, error);
        }
        if self.active.contains(&id) {
            return self.fail(id, LayoutError::RecursiveMeasurement);
        }
        if self.remaining == 0 {
            return self.fail(id, LayoutError::WorkBudgetExceeded);
        }
        self.remaining -= 1;

        // Clean-subtree cache hit: reuse prior committed subtree when inputs match.
        if self.use_cache
            && !provisional
            && let Some(fiber) = self.arena.get(id)
            && !fiber.flags.contains(DirtyFlags::LAYOUT_DIRTY)
            && let Some(cached) = fiber.cached_layout.as_ref()
            && !cached.provisional
            && cached.metrics_stamp == self.metrics_stamp
            && cached.constraints == constraints
            && text_metrics_equal(&cached.metrics, self.metrics)
        {
            return Ok(Rc::clone(&cached.measured));
        }

        self.active.insert(id);
        let result = self.measure_active(id, constraints, provisional);
        self.active.remove(&id);
        match result {
            Ok(layout) => Ok(layout),
            Err(error) => self.fail(id, error),
        }
    }

    fn measure_active(
        &mut self,
        id: FiberId,
        constraints: BoxConstraints,
        provisional: bool,
    ) -> Result<Rc<MeasuredFiber>, LayoutError> {
        let fiber = self.arena.get(id).ok_or(LayoutError::StaleChild)?;
        let view = fiber.view.clone();
        // Portal edges have no ordinary layout slot (not even a flex gap).
        let child_ids = if fiber.children.is_empty() {
            Vec::new()
        } else if self.has_portals {
            fiber
                .children
                .iter()
                .copied()
                .filter(|child| {
                    !self
                        .arena
                        .get(*child)
                        .and_then(|f| f.view.as_ref())
                        .is_some_and(|view| view.is_portal())
                })
                .collect::<Vec<_>>()
        } else {
            fiber.children.clone()
        };
        let is_root = fiber.parent.is_none();
        let metrics = self.metrics;
        let mut slots = Vec::with_capacity(child_ids.len());
        slots.resize_with(child_ids.len(), ChildSlot::default);
        let mut children = FiberChildMeasurer {
            parent: id,
            provisional,
            slots,
            child_ids,
            pass: self,
        };

        // Parent data is observed at exactly one edge. Never inspect descendants
        // or rebuild a Component to discover metadata.
        let accepts_flex = view
            .as_ref()
            .is_some_and(|view| view.accepts_flex_children());
        let is_flex_wrapper = view
            .as_ref()
            .is_some_and(|view| view.parent_data().flex.is_some());
        let mut diagnostics = Vec::new();
        if is_root && is_flex_wrapper {
            diagnostics.push(LayoutDiagnostic::InvalidFlexParent);
        }
        for index in 0..children.len() {
            if children.parent_data(index)?.flex.is_some() {
                let diagnostic = if is_flex_wrapper {
                    Some(LayoutDiagnostic::ConflictingFlexParentData)
                } else if !accepts_flex {
                    Some(LayoutDiagnostic::InvalidFlexParent)
                } else {
                    None
                };
                if let Some(diagnostic) = diagnostic
                    && !diagnostics.contains(&diagnostic)
                {
                    diagnostics.push(diagnostic);
                }
            }
        }

        let result = match view {
            Some(view) => view.layout(constraints, &mut children, metrics),
            None => {
                for index in 0..children.len() {
                    children.measure(index, constraints)?;
                }
                Ok(ParentLayout {
                    size: constraints.constrain(Size::ZERO),
                    placements: (0..children.len())
                        .map(|index| (index, Point::ZERO))
                        .collect(),
                    diagnostics: Vec::new(),
                })
            }
        };
        if let Some(failure) = children.pass.failure.get() {
            return Err(failure.error);
        }
        let result = result?;
        if !result.size.is_valid()
            || result.size.width < constraints.min.width
            || result.size.height < constraints.min.height
            || result.size.width > constraints.max.width
            || result.size.height > constraints.max.height
            || !result.diagnostics.iter().all(valid_diagnostic)
        {
            return Err(LayoutError::InvalidGeometry);
        }
        let mut origins = vec![None; children.len()];
        for (index, origin) in result.placements {
            let placement = origins
                .get_mut(index)
                .ok_or(LayoutError::InvalidChildIndex)?;
            if placement.is_some() {
                return Err(LayoutError::DuplicatePlacement);
            }
            if !origin.is_valid() {
                return Err(LayoutError::InvalidGeometry);
            }
            *placement = Some(origin);
        }
        let mut measured_children = Vec::with_capacity(children.len());
        for (origin, slot) in origins.into_iter().zip(children.slots) {
            let origin = origin.ok_or(LayoutError::MissingPlacement)?;
            let layout = slot.selected.ok_or(LayoutError::UnmeasuredChild)?;
            measured_children.push((origin, layout));
        }
        diagnostics.extend(result.diagnostics);
        Ok(Rc::new(MeasuredFiber {
            id,
            constraints,
            provisional,
            size: result.size,
            children: measured_children,
            diagnostics,
        }))
    }
}

#[derive(Default)]
struct ChildSlot {
    cache: Vec<(BoxConstraints, bool, Rc<MeasuredFiber>)>,
    selected: Option<Rc<MeasuredFiber>>,
}

struct FiberChildMeasurer<'pass, 'arena, 'scratch> {
    parent: FiberId,
    provisional: bool,
    child_ids: Vec<FiberId>,
    slots: Vec<ChildSlot>,
    pass: &'pass mut LayoutPass<'arena, 'scratch>,
}

impl ChildMeasurer for FiberChildMeasurer<'_, '_, '_> {
    fn len(&self) -> usize {
        self.child_ids.len()
    }

    fn parent_data(&self, index: usize) -> Result<ParentData, LayoutError> {
        if let Some(failure) = self.pass.failure.get() {
            return Err(failure.error);
        }
        let Some(&id) = self.child_ids.get(index) else {
            return self.pass.fail(self.parent, LayoutError::InvalidChildIndex);
        };
        let Some(fiber) = self.pass.arena.get(id) else {
            return self.pass.fail(self.parent, LayoutError::StaleChild);
        };
        Ok(fiber
            .view
            .as_ref()
            .map_or_else(ParentData::default, |view| view.parent_data()))
    }

    fn is_provisional(&self) -> bool {
        self.provisional
    }

    fn measure(&mut self, index: usize, constraints: BoxConstraints) -> Result<Size, LayoutError> {
        self.measure_child(index, constraints, self.provisional)
    }

    fn measure_provisional(
        &mut self,
        index: usize,
        constraints: BoxConstraints,
    ) -> Result<Size, LayoutError> {
        self.measure_child(index, constraints, true)
    }
}

impl FiberChildMeasurer<'_, '_, '_> {
    fn measure_child(
        &mut self,
        index: usize,
        constraints: BoxConstraints,
        provisional: bool,
    ) -> Result<Size, LayoutError> {
        if let Some(failure) = self.pass.failure.get() {
            return Err(failure.error);
        }
        let Some(&id) = self.child_ids.get(index) else {
            return self.pass.fail(self.parent, LayoutError::InvalidChildIndex);
        };
        if let Err(error) = constraints.validate() {
            return self.pass.fail(self.parent, error);
        }
        let slot = &mut self.slots[index];
        if let Some((_, _, cached)) = slot
            .cache
            .iter()
            .find(|(key, phase, _)| *key == constraints && *phase == provisional)
        {
            slot.selected = Some(Rc::clone(cached));
            return Ok(cached.size);
        }
        if slot.cache.len() == 2 {
            return self.pass.fail(self.parent, LayoutError::MeasurementLimit);
        }
        let measured = self.pass.measure(id, constraints, provisional)?;
        let size = measured.size;
        slot.selected = Some(Rc::clone(&measured));
        slot.cache.push((constraints, provisional, measured));
        Ok(size)
    }
}

#[cfg(test)]
fn reachable_nodes(arena: &FiberArena, root: FiberId) -> Vec<FiberId> {
    let mut scratch = LayoutScratch::default();
    collect_reachable_and_portals(arena, root, &mut scratch);
    scratch.nodes
}

/// Count unique reachable live nodes and collect portal roots in one traversal
/// without recursing through malformed cycles.
fn collect_reachable_and_portals(arena: &FiberArena, root: FiberId, scratch: &mut LayoutScratch) {
    scratch.seen.clear();
    scratch.pending.clear();
    scratch.nodes.clear();
    scratch.portals.clear();
    scratch.pending.push(root);
    while let Some(id) = scratch.pending.pop() {
        if !scratch.seen.insert(id) {
            continue;
        }
        if let Some(fiber) = arena.get(id) {
            scratch.nodes.push(id);
            if fiber.view.as_ref().is_some_and(|view| view.is_portal()) {
                scratch.portals.push(id);
            }
            scratch.pending.extend(fiber.children.iter().rev().copied());
        }
    }
}

/// Validate absolute coordinates and edges for the *whole* selected candidate
/// before writing any retained rect, including overflow from adding finite values.
fn prepare_commit(
    arena: &FiberArena,
    layout: &Rc<MeasuredFiber>,
    origin: Point,
    seen: &mut HashSet<FiberId>,
    pending: &mut Vec<(Rc<MeasuredFiber>, Point)>,
    commits: &mut Vec<(FiberId, Rect, Rc<MeasuredFiber>)>,
) -> Result<(), Failure> {
    pending.clear();
    pending.push((Rc::clone(layout), origin));
    while let Some((layout, origin)) = pending.pop() {
        let error = if !arena.contains(layout.id) {
            Some(LayoutError::StaleChild)
        } else if !seen.insert(layout.id) {
            Some(LayoutError::DuplicateChild)
        } else if layout.provisional {
            Some(LayoutError::UnfinalizedMeasurement)
        } else {
            None
        };
        if let Some(error) = error {
            return Err(Failure {
                id: layout.id,
                error,
            });
        }
        let rect = Rect::from_min_size(origin, layout.size);
        if !origin.is_valid() || !rect.max.is_valid() || !rect.size().is_valid() {
            return Err(Failure {
                id: layout.id,
                error: LayoutError::InvalidGeometry,
            });
        }
        for (relative, child) in layout.children.iter().rev() {
            pending.push((
                Rc::clone(child),
                Point::new(origin.x + relative.x, origin.y + relative.y),
            ));
        }
        commits.push((layout.id, rect, layout));
    }
    Ok(())
}

/// Whether the selected candidate completed its atomic geometry commit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct LayoutOutcome {
    pub committed: bool,
    pub any_rect_changed: bool,
}

/// Bounded parent-directed measurement followed by one atomic geometry commit.
/// Each actual node measurement consumes the shared 8 × reachable-node budget.
/// Failure retains committed geometry/diagnostics; first-layout fallback is zero
/// and non-hit-testable. A stale top-level id remains a failed/no-op outcome.
#[cfg(test)]
pub(crate) fn layout_fiber(
    arena: &mut FiberArena,
    id: FiberId,
    constraints: BoxConstraints,
    origin: Point,
    metrics: &TextMetrics,
) -> LayoutOutcome {
    let mut scratch = LayoutScratch::default();
    layout_fiber_with_scratch(
        arena,
        LayoutRequest {
            id,
            constraints,
            origin,
            metrics,
            metrics_stamp: 0,
            use_cache: false,
        },
        &mut scratch,
    )
}

pub(crate) struct LayoutRequest<'a> {
    pub id: FiberId,
    pub constraints: BoxConstraints,
    pub origin: Point,
    pub metrics: &'a TextMetrics,
    pub metrics_stamp: u64,
    pub use_cache: bool,
}

pub(crate) fn layout_fiber_with_scratch(
    arena: &mut FiberArena,
    request: LayoutRequest<'_>,
    scratch: &mut LayoutScratch,
) -> LayoutOutcome {
    let LayoutRequest {
        id,
        constraints,
        origin,
        metrics,
        metrics_stamp,
        use_cache,
    } = request;
    if !arena.contains(id) {
        scratch.clear_for_pass();
        return LayoutOutcome {
            committed: false,
            any_rect_changed: false,
        };
    }
    scratch.clear_for_pass();
    collect_reachable_and_portals(arena, id, scratch);
    let has_portals = !scratch.portals.is_empty();
    let remaining = scratch.nodes.len().saturating_mul(8);
    let mut pass = LayoutPass {
        arena,
        metrics,
        metrics_stamp,
        use_cache,
        has_portals,
        remaining,
        active: &mut scratch.active,
        failure: Cell::new(None),
    };
    let measured = if origin.is_valid() {
        pass.measure(id, constraints, false)
    } else {
        pass.fail(id, LayoutError::InvalidGeometry)
    };
    let result = measured.map_err(|error| pass.failure.get().unwrap_or(Failure { id, error }));
    let result = result.and_then(|layout| {
        // Measure every escaped subtree against the same root extent, never the
        // declaring parent's constraints. Validate all geometry before any write.
        let overlay_constraints = BoxConstraints::tight(constraints.fill_bounded(layout.size));
        scratch.layouts.push(layout);
        for &portal in &scratch.portals {
            if portal == id {
                continue;
            }
            let overlay = pass
                .measure(portal, overlay_constraints, false)
                .map_err(|error| pass.failure.get().unwrap_or(Failure { id: portal, error }))?;
            scratch.layouts.push(overlay);
        }
        Ok(())
    });
    let mut any_rect_changed = false;
    let result = result.and_then(|()| {
        scratch.seen.clear();
        scratch.commits.clear();
        for layout in &scratch.layouts {
            prepare_commit(
                arena,
                layout,
                origin,
                &mut scratch.seen,
                &mut scratch.commit_pending,
                &mut scratch.commits,
            )?;
        }
        for (node_id, rect, layout) in scratch.commits.drain(..) {
            let changed = {
                let fiber = arena.get_mut(node_id).expect("validated live fiber");
                let changed = fiber.layout_rect != Some(rect);
                if changed {
                    any_rect_changed = true;
                    fiber.flags.insert(DirtyFlags::PAINT_DIRTY);
                }
                fiber.layout_rect = Some(rect);
                fiber.layout_diagnostics.clone_from(&layout.diagnostics);
                #[cfg(debug_assertions)]
                if !layout.diagnostics.is_empty() {
                    let widget = fiber
                        .view
                        .as_ref()
                        .map_or("<unknown>", |view| view.widget_type_name());
                    let is_root = fiber.parent.is_none();
                    for &diagnostic in &layout.diagnostics {
                        super::diagnostics::report_layout_diagnostic(
                            node_id, widget, is_root, diagnostic,
                        );
                    }
                }
                fiber.layout_error = None;
                fiber.cached_layout = Some(CachedLayout {
                    constraints: layout.constraints,
                    provisional: layout.provisional,
                    metrics: *metrics,
                    metrics_stamp,
                    measured: layout,
                });
                fiber.flags.remove(DirtyFlags::LAYOUT_DIRTY);
                changed
            };
            if changed {
                super::propagate_dirty(arena, node_id, DirtyFlags::PAINT_DIRTY);
            }
        }
        Ok(())
    });
    scratch.layouts.clear();
    scratch.commit_pending.clear();
    scratch.commits.clear();

    let committed = result.is_ok();
    if let Err(failure) = result {
        for &node in &scratch.nodes {
            let fiber = arena.get_mut(node).expect("reachable live fiber");
            fiber
                .layout_rect
                .get_or_insert(Rect::from_min_size(Point::ZERO, Size::ZERO));
            fiber.cached_layout = None;
        }
        arena.get_mut(id).expect("live root").layout_error = Some(failure.error);
        if let Some(fiber) = arena.get_mut(failure.id) {
            fiber.layout_error = Some(failure.error);
        }
    }
    LayoutOutcome {
        committed,
        any_rect_changed,
    }
}

#[cfg(test)]
mod tests;
