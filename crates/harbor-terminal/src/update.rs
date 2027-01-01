//! Owned, read-only projection of one terminal engine state for a single renderer.
use crate::graphics::ImagePlacementDescriptor;
use crate::input::Preedit;
use crate::snapshot::{CopyModeProjection, SelectionBounds};
use crate::{FrameDemand, TerminalAppearance, TerminalSnapshot, UpdateDamage};

/// A coherent engine state at one instant. Reading it never acknowledges visual changes.
///
/// `Ranges` are valid only relative to the most recently acknowledged update of this
/// engine; the first update (and any update after an uncertain projection) is full.
///
/// Engine-issued data cannot be modified:
/// ```compile_fail
/// let mut terminal = harbor_terminal::Terminal::new_headless(2, 4);
/// let mut update = terminal.read_update(std::time::Instant::now());
/// update.damage = harbor_terminal::UpdateDamage::FullUpload;
/// ```
/// Detached candidates cannot consume live damage:
/// ```compile_fail
/// let mut terminal = harbor_terminal::Terminal::new_headless(2, 4);
/// let candidate = terminal.read_update(std::time::Instant::now()).projection().clone();
/// terminal.acknowledge_update(&candidate);
/// ```
#[derive(Clone, Debug)]
pub struct TerminalUpdate {
    pub(crate) projection: TerminalProjection,
    /// Internal projection epoch; invalidation makes old acknowledgements stale.
    pub(crate) projection_epoch: u64,
    pub(crate) acknowledgement: Acknowledgement,
}

/// Renderer-neutral data, including detached configuration candidates and custom
/// synthetic projections. Unlike an engine-issued update, this cannot be acknowledged.
#[derive(Clone, Debug)]
pub struct TerminalProjection {
    pub snapshot: std::sync::Arc<TerminalSnapshot>,
    pub damage: UpdateDamage,
    pub selection: Option<SelectionBounds>,
    pub preedit: Option<Preedit>,
    pub appearance: TerminalAppearance,
    pub backdrop_available: bool,
    pub frame_demand: FrameDemand,
    pub image_placements: std::sync::Arc<[ImagePlacementDescriptor]>,
    pub image_inventory_revision: u64,
    pub scrollbar_marks: std::sync::Arc<[crate::snapshot::ScrollbarCommandMark]>,
    pub command_durations: std::sync::Arc<[crate::snapshot::VisibleCommandDuration]>,
    pub sticky_prompt: Option<std::sync::Arc<crate::snapshot::StickyPromptHeader>>,
    pub copy_mode: Option<CopyModeProjection>,
}

/// Engine-issued projections are read-only; clone the projection explicitly for
/// synthetic rendering. There is deliberately no DerefMut or public constructor.
impl std::ops::Deref for TerminalUpdate {
    type Target = TerminalProjection;
    fn deref(&self) -> &Self::Target {
        &self.projection
    }
}

impl TerminalUpdate {
    pub fn projection(&self) -> &TerminalProjection {
        &self.projection
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MutationRevisions {
    pub(crate) screen: [crate::revision::Revision; 4],
    pub(crate) graphics: [crate::revision::Revision; 2],
    pub(crate) command_tracker: crate::revision::Revision,
    pub(crate) selection: crate::revision::Revision,
    pub(crate) copy_mode: crate::revision::Revision,
    pub(crate) blink: crate::revision::Revision,
}

#[derive(Clone, Debug)]
pub(crate) struct Acknowledgement {
    pub(crate) snapshot: std::sync::Arc<TerminalSnapshot>,
    pub(crate) revisions: MutationRevisions,
    pub(crate) session: crate::read_model::SessionId,
    pub(crate) presentation: u64,
    pub(crate) full_upload: bool,
}

impl Acknowledgement {
    pub(crate) fn matches_damage(&self, damage: &UpdateDamage) -> bool {
        match (self.full_upload, damage) {
            (true, UpdateDamage::FullUpload) => true,
            (false, UpdateDamage::Ranges(ranges)) => *ranges == self.snapshot.dirty_ranges,
            _ => false,
        }
    }
}

/// Groups engine-side presentation revision, full-upload, and snapshot cache state.
pub(crate) struct PresentationState {
    pub(crate) pending_ordinary_present: bool,
    pending_preedit_redraw: bool,
    update_needs_full: bool,
    projection_epoch: u64,
    presentation_revision: u64,
    cached_snapshot: std::cell::RefCell<SnapshotCache>,
}

impl Default for PresentationState {
    fn default() -> Self {
        Self {
            pending_ordinary_present: false,
            pending_preedit_redraw: false,
            update_needs_full: true,
            projection_epoch: 0,
            presentation_revision: 0,
            cached_snapshot: std::cell::RefCell::new(SnapshotCache::default()),
        }
    }
}

impl PresentationState {
    pub(crate) const fn requires_full_update(&self) -> bool {
        self.update_needs_full
    }

    pub(crate) const fn has_pending_redraw(&self) -> bool {
        self.pending_ordinary_present || self.pending_preedit_redraw
    }

    pub(crate) fn mark_ordinary_present(&mut self) {
        self.pending_ordinary_present = true;
    }

    pub(crate) fn mark_preedit_redraw(&mut self, changed: bool) {
        self.pending_preedit_redraw |= changed;
        if changed {
            self.advance_revision();
        }
    }

    pub(crate) fn advance_revision(&mut self) {
        self.presentation_revision = self
            .presentation_revision
            .checked_add(1)
            .expect("terminal presentation revision exhausted");
    }

    pub(crate) fn invalidate(&mut self) {
        self.update_needs_full = true;
        self.projection_epoch = self.projection_epoch.wrapping_add(1);
    }

    pub(crate) fn project_snapshot(
        &self,
        screen: &crate::ext::Screen,
    ) -> std::sync::Arc<TerminalSnapshot> {
        self.cached_snapshot.borrow_mut().project(screen)
    }

    pub(crate) const fn projection_epoch(&self) -> u64 {
        self.projection_epoch
    }

    pub(crate) const fn presentation_revision(&self) -> u64 {
        self.presentation_revision
    }

    pub(crate) fn acknowledge_applied(&mut self) {
        self.update_needs_full = false;
        self.pending_ordinary_present = false;
        self.pending_preedit_redraw = false;
        self.projection_epoch = self.projection_epoch.wrapping_add(1);
    }
}

/// One latest projection, not a history of frames. Public owned Vec metadata stays
/// independent whenever an earlier update is still alive.
#[derive(Default)]
pub(crate) struct SnapshotCache {
    latest: Option<(
        [crate::revision::Revision; 4],
        std::sync::Arc<TerminalSnapshot>,
    )>,
}

impl SnapshotCache {
    pub(crate) fn project(
        &mut self,
        screen: &crate::ext::Screen,
    ) -> std::sync::Arc<TerminalSnapshot> {
        let revisions = screen.mutation_revisions();
        if let Some((old, snapshot)) = &mut self.latest {
            if *old == revisions {
                return snapshot.clone();
            }
            if let Some(unique) = std::sync::Arc::get_mut(snapshot) {
                screen.refresh_terminal_snapshot(unique);
                *old = revisions;
                return snapshot.clone();
            }
        }
        let snapshot = std::sync::Arc::new(screen.terminal_snapshot());
        self.latest = Some((revisions, snapshot.clone()));
        snapshot
    }
}

#[cfg(test)]
mod hot_path_tests;
#[cfg(test)]
mod tests;
