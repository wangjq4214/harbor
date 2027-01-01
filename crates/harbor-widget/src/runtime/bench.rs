//! Hidden micro-benchmark hooks on [`Runtime`].

use super::Runtime;
use crate::fiber::{
    LayoutRequest, PaintRequest, layout_fiber_with_scratch, paint_fiber_with_scratch,
    rebuild_root_fiber,
};
use crate::layout::{BoxConstraints, Point, Size};
use crate::signal::RuntimeScope;

impl Runtime {
    #[doc(hidden)]
    pub fn bench_offscreen_vram_bytes(&self) -> u64 {
        self.encoder.offscreen_vram_bytes()
    }

    #[doc(hidden)]
    pub fn bench_reconcile_only(&mut self) {
        let Some(root_id) = self.root_id else {
            return;
        };
        let _scope = RuntimeScope::enter(self.runtime_id);
        let view = self
            .root_view
            .as_ref()
            .expect("bench_reconcile_only called without root view")
            .clone();
        self.reconcile_changes.clear();
        rebuild_root_fiber(&mut self.arena, root_id, view, &mut self.reconcile_changes);
        self.apply_reconcile_changes();
    }

    #[doc(hidden)]
    pub fn bench_layout_only(&mut self) {
        let Some(root_id) = self.root_id else {
            return;
        };
        let viewport_size = self
            .current_viewport
            .as_ref()
            .map(|v| v.logical_size)
            .unwrap_or(Size::new(800.0, 600.0));
        let constraints = BoxConstraints::loose(viewport_size);
        let _ = layout_fiber_with_scratch(
            &mut self.arena,
            LayoutRequest {
                id: root_id,
                constraints,
                origin: Point::ZERO,
                metrics: &self.text_metrics,
                metrics_stamp: self.metrics_stamp,
                use_cache: true,
            },
            &mut self.layout_scratch,
        );
    }

    #[doc(hidden)]
    pub fn bench_paint_only(&mut self) -> Vec<crate::scene::SceneItem> {
        let Some(root_id) = self.root_id else {
            return Vec::new();
        };
        paint_fiber_with_scratch(
            &mut self.arena,
            PaintRequest {
                id: root_id,
                portals: self.layout_scratch.portals(),
                base_order: 0,
                metrics: &self.text_metrics,
                use_cache: true,
            },
            &mut self.next_scene_item_id,
            &mut self.paint_scratch,
        )
    }
}
