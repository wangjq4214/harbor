use std::sync::Arc;
use std::time::Instant;

use harbor_text::TextMetrics;

use crate::graphics;
use crate::layout::RenderViewport;
use crate::model::{TerminalSize, TerminalSnapshot, UpdateDamage};
use crate::screen::Screen;
use crate::snapshot;
use crate::types::{FrameDemand, RenderTarget, TerminalAppearance};
use crate::update::{self, TerminalProjection, TerminalUpdate};

use super::Terminal;

impl Terminal {
    pub fn projection_requires_full_update(&self) -> bool {
        self.presentation.requires_full_update()
    }

    // ── render orchestration ──────────────────────────────────────────

    /// Returns the terminal-owned default clear color for the host environment.
    pub fn clear_rgba(&self, backdrop_available: bool) -> [f32; 4] {
        TerminalAppearance::from_palette(self.screen.active_palette())
            .clear_rgba(backdrop_available)
    }

    /// Records the host compositor backdrop fact for the default background.
    ///
    /// Set once at startup; the background layer rebuilds when the resolved
    /// tint changes on the next prepare.
    pub fn set_backdrop_available(&mut self, available: bool) {
        if self.backdrop_available != available {
            self.presentation.advance_revision();
            self.backdrop_available = available;
        }
    }

    /// Publish committed pane-local input geometry without drawing, draining, or resizing.
    pub fn set_input_geometry(
        &mut self,
        target: RenderTarget,
        metrics: &TextMetrics,
    ) -> RenderViewport {
        let viewport = RenderViewport::from_target(target, metrics);
        self.pointer.set_viewport(viewport);
        self.pointer.set_input_scale(target.scale_factor);
        viewport
    }

    /// Advances the GPU-independent engine for a live host draw. A failed PTY resize
    /// leaves the old grid intact so a subsequent draw can retry it.
    pub fn prepare_render_frame(
        &mut self,
        target: RenderTarget,
        metrics: &TextMetrics,
        now: Instant,
    ) -> (RenderViewport, bool) {
        let viewport = self.set_input_geometry(target, metrics);
        // Managed terminals take geometry intent only from their allocation owner.
        let grid_changed =
            !self.host_driven_resize && self.resize_if_changed(viewport.compute_grid_size());
        self.ingest_and_blink(|io, screen, pointer| io.drain(screen, pointer));
        let _ = self.pointer.tick(&mut self.screen, now);
        (viewport, grid_changed)
    }

    /// Engine-owned cursor-blink phase for the current renderer projection.
    pub fn blink_visible_at(&self, now: Instant) -> bool {
        !self.focused || self.blink.phase_visible(now)
    }

    /// Whether this terminal currently holds input focus.
    pub fn is_focused(&self) -> bool {
        self.focused
    }

    /// Whether retained projection or logical pointer mapping needs a live frame.
    /// A scale-only DPI change keeps physical geometry but changes input coordinates.
    pub fn retained_geometry_changed(
        &self,
        current_viewport: RenderViewport,
        target: RenderTarget,
        metrics: &TextMetrics,
    ) -> bool {
        target.scale_factor != self.pointer.input_scale()
            || retain_geometry_changed(
                current_viewport,
                TerminalSize {
                    rows: self.screen.rows(),
                    cols: self.screen.cols(),
                },
                target,
                metrics,
            )
    }

    /// Host-neutral frame demand from ingested PTY, Cursor blink, and screen cursor flags.
    ///
    /// The engine owns blink timing even without a GPU renderer.
    pub fn frame_demand(&mut self, now: Instant) -> FrameDemand {
        let drained = self.drain_pty();
        let mut demand = self.current_frame_demand(now);
        demand.redraw_now |= demand.ordinary_present_eligible && drained;
        demand
    }

    /// Scheduling policy shared by live polling and read-only renderer updates.
    fn current_frame_demand(&self, now: Instant) -> FrameDemand {
        let ordinary_present_eligible = self.screen.ordinary_present_eligible();
        let mut demand = FrameDemand {
            redraw_now: ordinary_present_eligible
                && (self.blink.pending_redraw() || self.presentation.has_pending_redraw()),
            deadline: (!self.copy_mode.is_active()
                && self.focused
                && self.screen.cursor_visible()
                && self.screen.cursor_blink())
            .then(|| self.blink.next_deadline(now)),
            ordinary_present_eligible,
        };
        if let Some(deadline) = self.pointer.auto_scroll_deadline() {
            demand.redraw_now |= deadline <= now;
            demand.deadline = Some(demand.deadline.map_or(deadline, |d| d.min(deadline)));
        }
        if let Some(deadline) = self.resize_deadline() {
            demand.deadline = Some(demand.deadline.map_or(deadline, |d| d.min(deadline)));
        }
        demand
    }

    // ── screen access ─────────────────────────────────────────────────

    /// Returns the renderable screen snapshot owned by this terminal.
    pub fn screen(&self) -> &Screen {
        &self.screen
    }

    /// Returns the current GPU-independent terminal state for the UI/update contract.
    pub fn snapshot(&self) -> TerminalSnapshot {
        self.screen.terminal_snapshot()
    }

    /// Returns the monotonic image inventory revision for this session.
    pub fn image_inventory_revision(&self) -> u64 {
        self.screen.image_inventory_revision()
    }

    /// Returns `(image_id, image_revision)` pairs currently retained in this session's store.
    pub fn image_revisions(&self) -> Vec<(u32, u64)> {
        self.screen.image_revisions()
    }

    /// Returns a shared decoded RGBA image by `image_id` if present in the session store.
    pub fn image_data(&self, image_id: u32) -> Option<Arc<graphics::DecodedImage>> {
        self.screen.image_data(image_id)
    }

    /// Reads a complete engine projection without consuming damage or pending redraw.
    /// The first projection and projections after `invalidate_update` require a full upload.
    /// Call `acknowledge_update` only once the renderer has prepared this exact state.
    pub fn read_update(&self, now: Instant) -> TerminalUpdate {
        let mut snapshot = self.presentation.project_snapshot(&self.screen);
        let mut copy_mode = None;
        let mut selection = self.pointer.bounds();
        if !self.screen.is_alt()
            && let Some(cm) = self.copy_mode.projection(&self.screen)
        {
            let snap = Arc::make_mut(&mut snapshot);
            snap.cursor_x = cm.cursor_col;
            snap.cursor_y = cm.cursor_row;
            snap.cursor_visible = true;
            snap.cursor_blink = false;
            snap.cursor_shape = snapshot::CursorShape::Block;
            selection = self.copy_mode.selection_bounds(&self.screen);
            copy_mode = Some(cm);
        }
        let full_upload = self.presentation.requires_full_update();
        let damage = if full_upload {
            UpdateDamage::FullUpload
        } else {
            UpdateDamage::Ranges(snapshot.dirty_ranges.clone())
        };
        let image_placements: Arc<[graphics::ImagePlacementDescriptor]> =
            self.screen.image_placement_descriptors().into();
        let image_inventory_revision = self.screen.image_inventory_revision();
        let scrollbar_marks: Arc<[snapshot::ScrollbarCommandMark]> =
            self.screen.scrollbar_marks().into();
        let command_durations: Arc<[snapshot::VisibleCommandDuration]> =
            self.screen.visible_command_durations().into();
        let sticky_prompt = self.screen.sticky_prompt_header().map(Arc::new);
        TerminalUpdate {
            acknowledgement: update::Acknowledgement {
                snapshot: snapshot.clone(),
                revisions: self.mutation_revisions(),
                session: self.read_session,
                presentation: self.presentation.presentation_revision(),
                full_upload,
            },
            projection: TerminalProjection {
                snapshot,
                damage,
                selection,
                preedit: self.preedit.clone(),
                appearance: TerminalAppearance::from_palette(self.screen.active_palette()),
                backdrop_available: self.backdrop_available,
                frame_demand: self.current_frame_demand(now),
                image_placements,
                image_inventory_revision,
                scrollbar_marks,
                command_durations,
                sticky_prompt,
                copy_mode,
            },
            projection_epoch: self.presentation.projection_epoch(),
        }
    }

    /// Acknowledge only an authentic update with current mutation/projection provenance.
    /// No grid-cell comparison is performed, including for A -> B -> A mutations.
    /// Returns false on intervening changes, so a later read can replay them.
    pub fn acknowledge_update(&mut self, update: &TerminalUpdate) -> bool {
        if self.presentation.projection_epoch() != update.projection_epoch {
            return false;
        }
        let current_copy_mode = if self.screen.is_alt() {
            None
        } else {
            self.copy_mode.projection(&self.screen)
        };
        let current_selection = if current_copy_mode.is_some() {
            self.copy_mode.selection_bounds(&self.screen)
        } else {
            self.pointer.bounds()
        };
        if update.acknowledgement.session != self.read_session
            || update.acknowledgement.revisions != self.mutation_revisions()
            || update.acknowledgement.presentation != self.presentation.presentation_revision()
            || !Arc::ptr_eq(&update.acknowledgement.snapshot, &update.snapshot)
            || !update.acknowledgement.matches_damage(&update.damage)
            || current_selection != update.selection
            || current_copy_mode != update.copy_mode
            || self.preedit != update.preedit
            || TerminalAppearance::from_palette(self.screen.active_palette()) != update.appearance
            || self.backdrop_available != update.backdrop_available
        {
            return false;
        }
        self.screen.clear_dirty();
        self.blink.take_pending_redraw();
        self.presentation.acknowledge_applied();
        true
    }

    fn mutation_revisions(&self) -> update::MutationRevisions {
        update::MutationRevisions {
            screen: self.screen.mutation_revisions(),
            graphics: self.screen.graphics_revisions(),
            command_tracker: self.screen.command_tracker_revision(),
            selection: self.pointer.mutation_revision(),
            copy_mode: self.copy_mode.stamp(),
            blink: self.blink.stamp(),
        }
    }

    /// Request a full reconstruction when a renderer's retained projection is uncertain.
    pub fn invalidate_update(&mut self) {
        self.presentation.invalidate();
    }

    /// Parses one bounded batch of PTY output before returning the current snapshot.
    pub fn drain_and_snapshot(&mut self) -> TerminalSnapshot {
        self.ingest_and_blink(|io, screen, pointer| io.drain(screen, pointer));
        self.snapshot()
    }

    /// Mutable screen access for tests.
    #[cfg(test)]
    pub fn screen_mut(&mut self) -> &mut Screen {
        &mut self.screen
    }

    pub fn row_text(&self, row: usize) -> String {
        self.screen.row_text(row)
    }
}

pub(super) fn retain_geometry_changed(
    current_viewport: RenderViewport,
    current_grid: TerminalSize,
    target: RenderTarget,
    metrics: &TextMetrics,
) -> bool {
    let viewport = RenderViewport::from_target(target, metrics);
    let grid = viewport.compute_grid_size();
    viewport != current_viewport || grid != current_grid
}
