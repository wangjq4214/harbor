//! Application split-tree projection and identity-qualified allocation exchange.
use crate::{
    tab_model::{PaneBinding, PaneExitState, PaneId},
    terminal_view::TerminalWidgetBridge,
};
use harbor_widget::ext::ExternalDrawId;
use harbor_widget::prelude::{LayoutObserver, Rect, SplitAxis, SplitController};
use std::sync::{Arc, Mutex};

/// Read-only application projection. Sessions are owned by `harbor-server`, never this tree.
#[derive(Clone)]
pub enum PaneLayout {
    Leaf {
        binding: PaneBinding,
        bridge: TerminalWidgetBridge,
        exit_state: Option<PaneExitState>,
    },
    Split {
        path: Vec<bool>,
        axis: SplitAxis,
        ratio: SplitController,
        first: Box<Self>,
        second: Box<Self>,
    },
}
impl PaneLayout {
    pub fn leaves(&self) -> Vec<(PaneBinding, ExternalDrawId)> {
        match self {
            Self::Leaf {
                binding, bridge, ..
            } => vec![(*binding, bridge.draw_id())],
            Self::Split { first, second, .. } => {
                let mut leaves = first.leaves();
                leaves.extend(second.leaves());
                leaves
            }
        }
    }

    pub fn bridge_for_pane(&self, pane_id: PaneId) -> Option<TerminalWidgetBridge> {
        match self {
            Self::Leaf {
                binding, bridge, ..
            } => (binding.pane == pane_id).then(|| bridge.clone()),
            Self::Split { first, second, .. } => first
                .bridge_for_pane(pane_id)
                .or_else(|| second.bridge_for_pane(pane_id)),
        }
    }

    pub fn exit_state_for_pane(&self, pane_id: PaneId) -> Option<PaneExitState> {
        match self {
            Self::Leaf {
                binding,
                exit_state,
                ..
            } => (binding.pane == pane_id).then_some(*exit_state).flatten(),
            Self::Split { first, second, .. } => first
                .exit_state_for_pane(pane_id)
                .or_else(|| second.exit_state_for_pane(pane_id)),
        }
    }
}

/// Allocation reports carry both the original binding and external registration.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneAllocation {
    pub binding: PaneBinding,
    pub draw_id: ExternalDrawId,
    pub rect: Rect,
}
#[derive(Default)]
struct AllocationState {
    generation: u64,
    visible: Vec<(PaneBinding, ExternalDrawId)>,
    observed: Vec<PaneAllocation>,
    input_metrics: Option<(f32, (u32, u32), harbor_terminal::render::TextMetrics)>,
}
#[derive(Clone, Default)]
#[doc(hidden)]
pub struct PaneAllocations(Arc<Mutex<AllocationState>>);
impl PaneAllocations {
    pub fn publish(&self, layout: Option<&PaneLayout>) {
        let visible = layout.map_or_else(Vec::new, PaneLayout::leaves);
        let mut state = self.0.lock().expect("pane allocations");
        if state.visible != visible {
            state.generation = state
                .generation
                .checked_add(1)
                .expect("allocation generation exhausted");
            state.visible = visible;
            state.observed.clear();
        }
    }
    pub fn set_input_metrics(
        &self,
        scale: f32,
        surface: (u32, u32),
        metrics: harbor_terminal::render::TextMetrics,
    ) {
        self.0.lock().expect("pane allocations").input_metrics = Some((scale, surface, metrics));
    }
    pub fn input_geometry(
        &self,
        binding: PaneBinding,
    ) -> Option<(
        harbor_terminal::render::RenderTarget,
        harbor_terminal::render::TextMetrics,
    )> {
        let state = self.0.lock().ok()?;
        let (scale, surface, metrics) = state.input_metrics?;
        let allocation = state
            .observed
            .iter()
            .find(|allocation| allocation.binding == binding)?;
        let (target, _) = crate::terminal_view::terminal_target_and_size(
            allocation.rect,
            scale,
            surface,
            &metrics,
        )?;
        Some((target, metrics))
    }
    #[doc(hidden)]
    pub fn generation(&self) -> u64 {
        self.0.lock().expect("pane allocations").generation
    }
    pub fn latest(&self) -> Vec<PaneAllocation> {
        self.0.lock().expect("pane allocations").observed.clone()
    }
    /// Returns the logical bounding-box dimensions (dp) spanning all observed panes.
    pub fn workspace_logical_size(&self) -> Option<(f32, f32)> {
        let state = self.0.lock().ok()?;
        let mut iter = state.observed.iter();
        let first = iter.next()?;
        if !first.rect.min.x.is_finite()
            || !first.rect.min.y.is_finite()
            || !first.rect.max.x.is_finite()
            || !first.rect.max.y.is_finite()
        {
            return None;
        }
        let mut min_x = first.rect.min.x;
        let mut min_y = first.rect.min.y;
        let mut max_x = first.rect.max.x;
        let mut max_y = first.rect.max.y;
        for alloc in iter {
            if !alloc.rect.min.x.is_finite()
                || !alloc.rect.min.y.is_finite()
                || !alloc.rect.max.x.is_finite()
                || !alloc.rect.max.y.is_finite()
            {
                return None;
            }
            min_x = min_x.min(alloc.rect.min.x);
            min_y = min_y.min(alloc.rect.min.y);
            max_x = max_x.max(alloc.rect.max.x);
            max_y = max_y.max(alloc.rect.max.y);
        }
        let width = max_x - min_x;
        let height = max_y - min_y;
        (width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0)
            .then_some((width, height))
    }
    #[doc(hidden)]
    pub fn observer(&self, binding: PaneBinding, draw_id: ExternalDrawId) -> LayoutObserver {
        self.observer_with(binding, draw_id, |_| {})
    }

    pub(crate) fn observer_with(
        &self,
        binding: PaneBinding,
        draw_id: ExternalDrawId,
        on_rect: impl Fn(Rect) + 'static,
    ) -> LayoutObserver {
        let generation = self.generation();
        let shared = self.clone();
        LayoutObserver::new(move |rect| {
            on_rect(rect);
            let mut state = shared.0.lock().expect("pane allocations");
            if generation != state.generation || !state.visible.contains(&(binding, draw_id)) {
                return;
            }
            state
                .observed
                .retain(|allocation| allocation.binding != binding);
            state.observed.push(PaneAllocation {
                binding,
                draw_id,
                rect,
            });
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tab_model::{SessionId, TabId};
    use harbor_widget::prelude::{Point, Size};

    fn make_allocation(id: u64, rect: Rect) -> PaneAllocation {
        PaneAllocation {
            binding: PaneBinding {
                workspace: TabId(1),
                pane: PaneId(id),
                session: SessionId(id),
            },
            draw_id: ExternalDrawId::new(id),
            rect,
        }
    }

    #[test]
    fn workspace_logical_size_returns_union_bounds_and_rejects_invalid_rects() {
        let allocations = PaneAllocations::default();
        assert_eq!(allocations.workspace_logical_size(), None);

        // Single pane rect.
        allocations.0.lock().unwrap().observed.push(make_allocation(
            1,
            Rect::from_min_size(Point::new(10.0, 20.0), Size::new(1000.0, 600.0)),
        ));
        assert_eq!(allocations.workspace_logical_size(), Some((1000.0, 600.0)));

        // Multi-pane union bounding box (including divider gap).
        {
            let mut state = allocations.0.lock().unwrap();
            state.observed = vec![
                make_allocation(
                    1,
                    Rect::from_min_size(Point::new(0.0, 0.0), Size::new(498.0, 600.0)),
                ),
                make_allocation(
                    2,
                    Rect::from_min_size(Point::new(502.0, 0.0), Size::new(498.0, 600.0)),
                ),
            ];
        }
        assert_eq!(allocations.workspace_logical_size(), Some((1000.0, 600.0)));

        // Invalid NaN coordinate returns None.
        {
            let mut state = allocations.0.lock().unwrap();
            state.observed = vec![make_allocation(
                1,
                Rect::from_min_size(Point::new(0.0, f32::NAN), Size::new(1000.0, 600.0)),
            )];
        }
        assert_eq!(allocations.workspace_logical_size(), None);

        // Zero-area rect returns None.
        {
            let mut state = allocations.0.lock().unwrap();
            state.observed = vec![make_allocation(
                1,
                Rect::from_min_size(Point::new(0.0, 0.0), Size::new(0.0, 600.0)),
            )];
        }
        assert_eq!(allocations.workspace_logical_size(), None);
    }
}
