//! Application split-tree projection and identity-qualified allocation exchange.
use crate::{
    tab_manager::{PaneBinding, PaneId},
    terminal_view::TerminalWidgetBridge,
};
use harbor_widget::{
    LayoutObserver, SplitAxis, SplitController, layout::Rect, scene::primitive::ExternalDrawId,
};
use std::sync::{Arc, Mutex};

/// Read-only application projection. Sessions are owned by `harbor-server`, never this tree.
#[derive(Clone)]
pub enum PaneLayout {
    Leaf {
        binding: PaneBinding,
        bridge: TerminalWidgetBridge,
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
            Self::Leaf { binding, bridge } => vec![(*binding, bridge.draw_id())],
            Self::Split { first, second, .. } => {
                let mut leaves = first.leaves();
                leaves.extend(second.leaves());
                leaves
            }
        }
    }

    pub fn bridge_for_pane(&self, pane_id: PaneId) -> Option<TerminalWidgetBridge> {
        match self {
            Self::Leaf { binding, bridge } => (binding.pane == pane_id).then(|| bridge.clone()),
            Self::Split { first, second, .. } => first
                .bridge_for_pane(pane_id)
                .or_else(|| second.bridge_for_pane(pane_id)),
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
