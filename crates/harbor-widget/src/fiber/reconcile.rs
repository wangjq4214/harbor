use super::{DirtyFlags, Fiber, FiberArena, FiberId};
use crate::theme::Theme;
use crate::view::{
    BuildCx, Component, ExternalRegistrations, Key, View, ViewContents, materialize_for_fiber,
};
use hashbrown::{HashMap, HashSet};
use std::sync::Arc;

// ── Reconciliation ───────────────────────────────────────────────────────────

/// Identifies which sibling list contained a duplicate reconciliation key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReconcileSiblingList {
    /// The children currently retained by the parent Fiber.
    Previous,
    /// The incoming children being reconciled.
    Incoming,
}

/// A deterministic diagnostic emitted when sibling keys are ambiguous.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ReconcileDiagnostic {
    /// A key occurs more than once in one sibling list.
    DuplicateSiblingKey {
        /// The parent whose immediate children were reconciled.
        parent: FiberId,
        /// Which sibling list contained the duplicate.
        list: ReconcileSiblingList,
        /// The duplicated key.
        key: Key,
        /// All source-order occurrences of `key` in `list`.
        occurrences: Vec<usize>,
    },
}

/// Side-channel registry updates collected during reconciliation or unmounting.
#[derive(Default)]
pub(crate) struct ReconcileChanges {
    pub(crate) replaced: Vec<(FiberId, ExternalRegistrations)>,
    pub(crate) cleared_externals: Vec<FiberId>,
    pub(crate) cleared_animations: Vec<FiberId>,
    pub(crate) unmounted: Vec<FiberId>,
}

impl ReconcileChanges {
    pub(crate) fn clear(&mut self) {
        self.replaced.clear();
        self.cleared_externals.clear();
        self.cleared_animations.clear();
        self.unmounted.clear();
    }
}

/// Recursively unmounts a fiber and its entire subtree.
///
/// Unsubscribes all hooks and removes all fibers from the arena.
pub(crate) fn unmount_fiber(arena: &mut FiberArena, id: FiberId) {
    let mut changes = ReconcileChanges::default();
    unmount_fiber_tracked(arena, id, &mut changes);
}

pub(crate) fn unmount_fiber_tracked(
    arena: &mut FiberArena,
    id: FiberId,
    changes: &mut ReconcileChanges,
) {
    let children = arena
        .get_mut(id)
        .map(|f| std::mem::take(&mut f.children))
        .unwrap_or_default();
    for child_id in children {
        unmount_fiber_tracked(arena, child_id, changes);
    }
    if let Some(fiber) = arena.remove(id) {
        if fiber.has_externals || fiber.has_animations {
            changes.unmounted.push(id);
        }
        if let Some(view) = &fiber.view {
            view.unmount();
        }
        for hook in &fiber.hooks {
            hook.unsubscribe_all(id);
        }
        for subscription in &fiber.subscriptions {
            subscription.unsubscribe_all(id);
        }
    }
}

/// Creates a new Fiber from a View and recursively reconciles its children.
/// Pass `None` for `parent_id` for root-level fibers.
#[cfg(test)]
pub(crate) fn create_fiber_from_view(
    arena: &mut FiberArena,
    parent_id: Option<FiberId>,
    view: View,
) -> FiberId {
    create_fiber_from_view_with_externals(
        arena,
        parent_id,
        view,
        &mut ReconcileChanges::default(),
        Arc::new(Theme::default()),
        None,
    )
}

fn create_fiber_from_view_with_externals(
    arena: &mut FiberArena,
    parent_id: Option<FiberId>,
    view: View,
    changes: &mut ReconcileChanges,
    inherited_theme: Arc<Theme>,
    inherited_glass_tone: Option<crate::GlassTone>,
) -> FiberId {
    let key = view.key().cloned();
    let widget_type = view.widget_type();

    let mut fiber = Fiber::new(key, widget_type, None);
    fiber.parent = parent_id;
    fiber.theme = inherited_theme;
    fiber.glass_tone = inherited_glass_tone;
    fiber.flags.insert(DirtyFlags::BUILD_DIRTY);
    fiber.flags.insert(DirtyFlags::LAYOUT_DIRTY);
    fiber.flags.insert(DirtyFlags::PAINT_DIRTY);
    let id = arena.insert(fiber);

    reconcile_fiber(arena, id, view, changes);
    id
}

/// Rebuilds an existing root fiber from its stored View description.
pub(crate) fn rebuild_root_fiber(
    arena: &mut FiberArena,
    id: FiberId,
    view: View,
    changes: &mut ReconcileChanges,
) {
    let key = view.key().cloned();
    let widget_type = view.widget_type();
    let component = match &view.contents {
        ViewContents::Deferred { component, .. } => Some(Arc::clone(component)),
        ViewContents::Concrete(_) => None,
    };
    if let Some(fiber) = arena.get_mut(id) {
        fiber.key = key;
        fiber.widget_type = widget_type;
        fiber.component = component;
        fiber.theme = Arc::new(Theme::default());
        fiber.glass_tone = None;
    }
    reconcile_deferred_fiber(arena, id, changes, |cx| materialize_for_fiber(view, cx));
}

/// Rebuilds a single deferred fiber in place using its retained `Component`,
/// preserving its inherited theme and sibling fibers.
pub(crate) fn rebuild_deferred_fiber(
    arena: &mut FiberArena,
    id: FiberId,
    component: Arc<dyn Component>,
    changes: &mut ReconcileChanges,
) {
    if let Some(fiber) = arena.get_mut(id) {
        fiber.component = Some(Arc::clone(&component));
    }
    reconcile_deferred_fiber(arena, id, changes, |cx| {
        materialize_for_fiber(component.build(cx), cx)
    });
}

/// Builds a deferred view in its assigned Fiber, then reconciles the concrete
/// tree that it returns. Its hook vector is restored before its descendants are
/// reconciled, so state stays owned by the same Fiber across updates.
fn reconcile_fiber(
    arena: &mut FiberArena,
    id: FiberId,
    view: View,
    changes: &mut ReconcileChanges,
) {
    let (contents, children, _key) = view.into_parts();
    match contents {
        ViewContents::Concrete(inner) => {
            if let Some(fiber) = arena.get_mut(id) {
                fiber.component = None;
            }
            reconcile_concrete_fiber(arena, id, inner, children, None, changes);
        }
        ViewContents::Deferred { component, .. } => {
            if let Some(fiber) = arena.get_mut(id) {
                fiber.component = Some(Arc::clone(&component));
            }
            reconcile_deferred_fiber(arena, id, changes, |cx| {
                materialize_for_fiber(component.build(cx), cx)
            });
        }
    }
}

fn reconcile_deferred_fiber(
    arena: &mut FiberArena,
    id: FiberId,
    changes: &mut ReconcileChanges,
    materialize: impl FnOnce(&mut BuildCx) -> (Arc<dyn crate::view::AnyView>, Vec<View>, Option<Key>),
) {
    let (theme, glass_tone, had_externals, had_animations, hooks, subscriptions) = {
        let fiber = arena.get_mut(id).unwrap();
        (
            fiber.theme.clone(),
            fiber.glass_tone,
            fiber.has_externals,
            fiber.has_animations,
            std::mem::take(&mut fiber.hooks),
            std::mem::take(&mut fiber.subscriptions),
        )
    };
    for subscription in subscriptions {
        subscription.unsubscribe_all(id);
    }
    let mut cx = BuildCx {
        current_fiber: Some(id),
        hooks,
        subscriptions: Vec::new(),
        hook_index: 0,
        externals: ExternalRegistrations::default(),
        theme,
        glass_tone,
    };
    let (inner, materialized_children, _key) = materialize(&mut cx);
    let hooks = cx.hooks;
    let subscriptions = cx.subscriptions;
    let has_externals = cx.externals.has_externals();
    let has_animations = !cx.externals.animations.is_empty();
    if has_externals || has_animations {
        changes.replaced.push((id, cx.externals));
    }
    if had_externals && !has_externals {
        changes.cleared_externals.push(id);
    }
    if had_animations && !has_animations {
        changes.cleared_animations.push(id);
    }
    reconcile_concrete_fiber(
        arena,
        id,
        inner,
        materialized_children,
        Some(hooks),
        changes,
    );
    if let Some(fiber) = arena.get_mut(id) {
        fiber.has_externals = has_externals;
        fiber.has_animations = has_animations;
        fiber.subscriptions = subscriptions;
        fiber.cached_layout = None;
        fiber.flags.remove(DirtyFlags::BUILD_DIRTY);
        fiber
            .flags
            .insert(DirtyFlags::LAYOUT_DIRTY | DirtyFlags::PAINT_DIRTY);
    }
}

fn reconcile_concrete_fiber(
    arena: &mut FiberArena,
    id: FiberId,
    inner: Arc<dyn crate::view::AnyView>,
    children: Vec<View>,
    hooks: Option<Vec<Box<dyn crate::signal::Hook>>>,
    changes: &mut ReconcileChanges,
) {
    let (old_children, inherited_theme, inherited_glass_tone, existing_auto_tone) = arena
        .get_mut(id)
        .map(|fiber| {
            (
                std::mem::take(&mut fiber.children),
                fiber.theme.clone(),
                fiber.glass_tone,
                fiber.resolved_auto_tone,
            )
        })
        .unwrap_or_else(|| (Vec::new(), Arc::new(Theme::default()), None, None));

    let effective_theme = inner
        .as_themed()
        .and_then(|t| t.theme_override())
        .unwrap_or(inherited_theme);
    let (effective_glass_tone, next_auto_tone) = match inner.glass_appearance() {
        Some((crate::GlassToneMode::Light, _)) => (Some(crate::GlassTone::Light), None),
        Some((crate::GlassToneMode::Dark, _)) => (Some(crate::GlassTone::Dark), None),
        Some((crate::GlassToneMode::Auto, base_dark)) => {
            let resolved =
                existing_auto_tone.unwrap_or_else(|| crate::GlassTone::from_dark(base_dark));
            (Some(resolved), Some(resolved))
        }
        None => (inherited_glass_tone, None),
    };
    if let Some(fiber) = arena.get_mut(id) {
        fiber.view = Some(inner);
        fiber.theme = effective_theme;
        fiber.glass_tone = effective_glass_tone;
        fiber.resolved_auto_tone = next_auto_tone;
        fiber.cached_layout = None;
        if let Some(hooks) = hooks {
            fiber.hooks = hooks;
        }
        fiber
            .flags
            .insert(DirtyFlags::LAYOUT_DIRTY | DirtyFlags::PAINT_DIRTY);
    }

    let new_children =
        reconcile_children_with_externals(arena, id, &old_children, children, changes);
    if let Some(fiber) = arena.get_mut(id) {
        fiber.children = new_children;
    }
}

/// Reconciles a parent fiber's children against new Views.
///
/// Matches old and new children by position, widget type, and key.
/// Returns the new list of child FiberIds.
#[cfg(test)]
pub(crate) fn reconcile_children(
    arena: &mut FiberArena,
    parent_id: FiberId,
    old_children: &[FiberId],
    new_views: Vec<View>,
) -> Vec<FiberId> {
    reconcile_children_with_externals(
        arena,
        parent_id,
        old_children,
        new_views,
        &mut ReconcileChanges::default(),
    )
}

fn key_counts(keys: &[Option<Key>]) -> HashMap<Key, usize> {
    let mut counts = HashMap::new();
    for key in keys.iter().flatten() {
        *counts.entry(key.clone()).or_insert(0) += 1;
    }
    counts
}

fn duplicate_key_diagnostics(
    parent: FiberId,
    list: ReconcileSiblingList,
    keys: &[Option<Key>],
) -> Vec<ReconcileDiagnostic> {
    let mut occurrences_by_key: HashMap<Key, Vec<usize>> = HashMap::new();
    for (index, key) in keys.iter().enumerate() {
        if let Some(key) = key {
            occurrences_by_key
                .entry(key.clone())
                .or_default()
                .push(index);
        }
    }

    let mut diagnostics = Vec::new();
    for key in keys.iter().flatten() {
        // Removing the first occurrence also prevents reporting a key twice.
        if let Some(occurrences) = occurrences_by_key.remove(key)
            && occurrences.len() > 1
        {
            diagnostics.push(ReconcileDiagnostic::DuplicateSiblingKey {
                parent,
                list,
                key: key.clone(),
                occurrences,
            });
        }
    }
    diagnostics
}

/// Reconciles a parent fiber's children using keyed matching plus positional
/// matching for unkeyed siblings.
///
/// A unique key can retain a compatible Fiber across sibling positions. An
/// unkeyed View can only retain the compatible unkeyed Fiber at the same index.
/// Duplicate keys fail closed: no occurrence reuses an existing Fiber, and all
/// unmatched old Fibers are swept only after every new child has been selected.
pub(crate) fn reconcile_children_with_externals(
    arena: &mut FiberArena,
    parent_id: FiberId,
    old_children: &[FiberId],
    new_views: Vec<View>,
    changes: &mut ReconcileChanges,
) -> Vec<FiberId> {
    let (parent_theme, parent_glass_tone) = arena
        .get(parent_id)
        .map(|fiber| (fiber.theme.clone(), fiber.glass_tone))
        .unwrap_or_else(|| (Arc::new(Theme::default()), None));

    let any_keyed = new_views.iter().any(|view| view.key().is_some())
        || old_children
            .iter()
            .any(|&id| arena.get(id).is_some_and(|fiber| fiber.key.is_some()));

    if !any_keyed {
        let mut new_child_ids = Vec::with_capacity(new_views.len());
        for (index, view) in new_views.into_iter().enumerate() {
            let reusable = old_children.get(index).copied().filter(|old_id| {
                arena.get(*old_id).is_some_and(|old_fiber| {
                    old_fiber.widget_type == view.widget_type() && old_fiber.key.is_none()
                })
            });
            if let Some(old_id) = reusable {
                if let Some(fiber) = arena.get_mut(old_id) {
                    fiber.theme = parent_theme.clone();
                    fiber.glass_tone = parent_glass_tone;
                }
                reconcile_fiber(arena, old_id, view, changes);
                new_child_ids.push(old_id);
            } else {
                new_child_ids.push(create_fiber_from_view_with_externals(
                    arena,
                    Some(parent_id),
                    view,
                    changes,
                    parent_theme.clone(),
                    parent_glass_tone,
                ));
            }
        }
        for (index, &old_id) in old_children.iter().enumerate() {
            if index >= new_child_ids.len() || new_child_ids[index] != old_id {
                unmount_fiber_tracked(arena, old_id, changes);
            }
        }
        if let Some(parent) = arena.get_mut(parent_id)
            && !parent.reconcile_diagnostics.is_empty()
        {
            parent.reconcile_diagnostics.clear();
        }
        return new_child_ids;
    }

    let old_keys: Vec<Option<Key>> = old_children
        .iter()
        .map(|&id| arena.get(id).and_then(|fiber| fiber.key.clone()))
        .collect();
    let new_keys: Vec<Option<Key>> = new_views.iter().map(|view| view.key().cloned()).collect();

    let old_key_counts = key_counts(&old_keys);
    let new_key_counts = key_counts(&new_keys);
    let old_unique_by_key: HashMap<Key, FiberId> = old_children
        .iter()
        .copied()
        .zip(old_keys.iter())
        .filter_map(|(id, key)| {
            key.as_ref()
                .filter(|key| old_key_counts.get(*key) == Some(&1))
                .map(|key| (key.clone(), id))
        })
        .collect();

    let mut diagnostics =
        duplicate_key_diagnostics(parent_id, ReconcileSiblingList::Previous, &old_keys);
    diagnostics.extend(duplicate_key_diagnostics(
        parent_id,
        ReconcileSiblingList::Incoming,
        &new_keys,
    ));

    let mut consumed = HashSet::new();
    let mut new_child_ids = Vec::with_capacity(new_views.len());
    for (new_index, view) in new_views.into_iter().enumerate() {
        let key = &new_keys[new_index];
        let candidate = match key {
            Some(key) if new_key_counts.get(key) == Some(&1) => old_unique_by_key.get(key).copied(),
            Some(_) => None,
            None => old_children.get(new_index).copied(),
        };

        let reusable = candidate.filter(|old_id| {
            !consumed.contains(old_id)
                && arena.get(*old_id).is_some_and(|old_fiber| {
                    old_fiber.widget_type == view.widget_type()
                        && old_fiber.key.as_ref() == key.as_ref()
                })
        });

        if let Some(old_id) = reusable {
            consumed.insert(old_id);
            if let Some(fiber) = arena.get_mut(old_id) {
                fiber.theme = parent_theme.clone();
                fiber.glass_tone = parent_glass_tone;
            }
            reconcile_fiber(arena, old_id, view, changes);
            new_child_ids.push(old_id);
        } else {
            new_child_ids.push(create_fiber_from_view_with_externals(
                arena,
                Some(parent_id),
                view,
                changes,
                parent_theme.clone(),
                parent_glass_tone,
            ));
        }
    }

    for &old_id in old_children {
        if !consumed.contains(&old_id) {
            unmount_fiber_tracked(arena, old_id, changes);
        }
    }
    #[cfg(debug_assertions)]
    if !diagnostics.is_empty() {
        let parent_widget = arena
            .get(parent_id)
            .and_then(|fiber| fiber.view.as_ref())
            .map_or("<unknown>", |view| view.widget_type_name());
        for diagnostic in &diagnostics {
            super::diagnostics::report_reconcile_diagnostic(diagnostic, parent_widget);
        }
    }
    if let Some(parent) = arena.get_mut(parent_id) {
        parent.reconcile_diagnostics = diagnostics;
    }

    new_child_ids
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_diagnostics_follow_first_occurrence_order() {
        let mut arena = FiberArena::new();
        let parent = arena.insert(Fiber::new(None, std::any::TypeId::of::<()>(), None));
        let keys = ["b", "unique", "a", "b", "a", "b"].map(|key| Some(Key::new(key)));
        for list in [
            ReconcileSiblingList::Previous,
            ReconcileSiblingList::Incoming,
        ] {
            assert_eq!(
                duplicate_key_diagnostics(parent, list, &keys),
                vec![
                    ReconcileDiagnostic::DuplicateSiblingKey {
                        parent,
                        list,
                        key: Key::new("b"),
                        occurrences: vec![0, 3, 5],
                    },
                    ReconcileDiagnostic::DuplicateSiblingKey {
                        parent,
                        list,
                        key: Key::new("a"),
                        occurrences: vec![2, 4],
                    },
                ]
            );
        }
    }
}
