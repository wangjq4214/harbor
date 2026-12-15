//! Terminal screen and buffer lifecycle owner.
//!
//! Screen retains session colors, replies, focus and synchronized output.
//! BufferState owns only buffer-local storage, cursor/pen, hyperlinks and anchors.
//! Switching buffers never swaps session properties; pointer selections consume
//! the same authoritative BufferTransition without becoming Screen-owned state.

mod anchors;
mod cursor;
mod default_colors;
mod edit;
mod focus_reporting;
#[cfg(test)]
mod history_tests;
mod hyperlink;
#[cfg(test)]
mod palette_tests;
mod resize;
mod synchronized_output;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod text_admission_tests;

use std::collections::HashSet;
use std::sync::Arc;

use self::default_colors::DefaultColors;
use crate::command_tracker::CommandTracker;
#[cfg(test)]
use crate::content_anchor::Affinity;
use crate::content_anchor::{
    AnchorMutation, AnchorMutationBatch, ContentAnchor, ContentProjection,
};
use crate::graphics::placement::{PlacementAnchor, PlacementEntry, PlacementModel};
use crate::graphics::{
    CursorMovement, DecodedImage, DeleteSelector, GraphicsAction, ImagePlacementDescriptor,
    ImageStore, MAX_ACTIVE_PLACEMENTS, QuietMode, format_kitty_reply,
};
use crate::logical_content::LogicalAtomOffset;
#[cfg(test)]
use crate::primary_reflow::{PreparationError, PreparedPrimaryResize, ReflowViewport};
use crate::revision::{Revision, Revisioned};
use crate::selection_model::GenPos;
use crate::{CommandStatus, DirtyRange, InputModes, NormalBuf, ShellIntegrationMarker};
use harbor_parser::Params;

use self::cursor::CursorEngine;
use self::edit::{CellOps, CellWriter, PenState};
use self::focus_reporting::FocusReporting;
use self::resize::PreparedBufferResize;
use self::synchronized_output::SynchronizedOutput;
use harbor_config::{Palette, Rgba};
use hyperlink::HyperlinkRegistry;

pub(crate) use self::default_colors::DefaultColorSlot;
pub(crate) use self::resize::PreparedScreenResize;

// ── re-exports ────────────────────────────────────────────────────────

pub use crate::model::AltScreenAction;
pub use crate::model::Cell;
pub use crate::model::CellAttrs;
pub use crate::model::CharacterProtection;
pub use crate::model::CursorShape;
pub use crate::model::CursorStyleArg;
pub use crate::model::SelectionBounds;
pub use harbor_config::Color;

/// State reported by DECRPM for a queried terminal mode.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum ModeStatus {
    Unknown,
    Set,
    Reset,
}

impl ModeStatus {
    pub(crate) const fn code(self) -> usize {
        match self {
            Self::Unknown => 0,
            Self::Set => 1,
            Self::Reset => 2,
        }
    }
}

impl From<bool> for ModeStatus {
    fn from(enabled: bool) -> Self {
        if enabled { Self::Set } else { Self::Reset }
    }
}

// ── Screen ────────────────────────────────────────────────────────────

/// Visible terminal screen state rendered by the text pipeline.
///
/// Owns the active/saved/parked buffers and session-wide protocol state. It does not
/// parse byte streams; `TerminalParser` calls these methods after recognizing control sequences.
#[derive(Debug)]
pub struct Screen {
    /// Accepted primary policy, retained even while alternate backing has zero history.
    pub(in crate::screen) history_limits: harbor_config::HistoryLimits,
    /// Active buffer state; session properties never participate in a buffer swap.
    pub(in crate::screen) active: BufferState,
    /// Pending alt-screen request set by the parser, consumed by I/O.
    alt_request: Option<AltScreenAction>,
    /// Primary screen saved while the alternate screen is active.
    /// Invariant: `Some` iff in alt screen (`is_alt()` is true).
    pub(in crate::screen) saved_primary: Option<Box<BufferState>>,
    /// Latest prepared primary geometry while ConPTY defers resize in alt mode.
    /// The original saved primary remains the source for every intervening resize.
    pub(in crate::screen) deferred_primary_resize: Vec<PreparedBufferResize>,
    /// Alternate screen parked across `?47` exit/re-enter.
    /// A parked buffer is a leaf and cannot carry another saved primary.
    pub(in crate::screen) parked_alt: Option<Box<BufferState>>,
    /// Outgoing VT replies buffer.
    pub(crate) replies: Vec<u8>,
    /// Session-owned `?1004` mode and latest observed native-window focus.
    focus_reporting: FocusReporting,
    /// Session-owned `?2026` nesting; preserved across alt-screen swap.
    synchronized_output: Revisioned<SynchronizedOutput>,
    /// Startup and active OSC default and indexed colors, owned by the terminal session.
    default_colors: Revisioned<DefaultColors>,
    /// Session-owned bounded pool of decoded Kitty graphics images.
    image_store: Revisioned<ImageStore>,
    /// Monotonic revision bumped whenever buffer-local placements mutate.
    graphics_placements: Revisioned<u64>,
    /// Monotonic sequence number for deterministic placement ordering.
    next_placement_order: u64,
}

impl Screen {
    pub fn new(rows: usize, cols: usize) -> Self {
        Self::with_palette(rows, cols, Palette::default())
    }

    pub(crate) fn with_palette(rows: usize, cols: usize, palette: Palette) -> Self {
        Self::with_palette_and_history(rows, cols, palette, harbor_config::HistoryLimits::default())
    }

    pub(crate) fn with_palette_and_history(
        rows: usize,
        cols: usize,
        palette: Palette,
        limits: harbor_config::HistoryLimits,
    ) -> Self {
        let rows = rows.max(1);
        let cols = cols.max(1);
        Self {
            history_limits: limits,
            active: BufferState::new(rows, cols, limits),
            alt_request: None,
            saved_primary: None,
            deferred_primary_resize: Vec::new(),
            parked_alt: None,
            replies: Vec::new(),
            focus_reporting: FocusReporting::default(),
            synchronized_output: SynchronizedOutput::default().into(),
            default_colors: DefaultColors::new(palette).into(),
            image_store: ImageStore::default().into(),
            graphics_placements: 0u64.into(),
            next_placement_order: 0,
        }
    }

    pub fn history_limits(&self) -> harbor_config::HistoryLimits {
        self.history_limits
    }

    /// Primary scrollback only, including primary saved behind alternate.
    pub fn history_content_bytes(&self) -> usize {
        self.saved_primary.as_deref().map_or_else(
            || self.active.normal.history_content_bytes(),
            |buffer| buffer.normal.history_content_bytes(),
        )
    }

    pub(crate) fn active_palette(&self) -> Palette {
        self.default_colors.active_palette()
    }

    pub(crate) fn configuration_palette(&self, baseline: Palette) -> Palette {
        let mut colors = *self.default_colors;
        colors.advance_baseline(baseline);
        colors.active_palette()
    }

    pub(crate) fn accept_configuration_palette(&mut self, baseline: Palette) {
        self.default_colors.advance_baseline(baseline);
        self.mark_all_dirty();
    }

    pub(crate) fn default_color(&self, slot: DefaultColorSlot) -> Rgba {
        self.default_colors.get(slot)
    }

    pub(crate) fn set_default_color_rgb(&mut self, slot: DefaultColorSlot, rgb: [u8; 3]) {
        if self.default_colors.set_rgb(slot, rgb) {
            self.mark_all_dirty();
        }
    }

    pub(crate) fn reset_default_color(&mut self, slot: DefaultColorSlot) {
        if self.default_colors.reset(slot) {
            self.mark_all_dirty();
        }
    }

    pub(crate) fn indexed_color(&self, index: u8) -> Rgba {
        self.default_colors.indexed(index)
    }

    pub(crate) fn set_indexed_color_rgb(&mut self, index: u8, rgb: [u8; 3]) {
        if self.default_colors.set_indexed_rgb(index, rgb) {
            self.mark_all_dirty();
        }
    }

    pub(crate) fn reset_indexed_color(&mut self, index: u8) {
        if self.default_colors.reset_indexed(index) {
            self.mark_all_dirty();
        }
    }

    // ── dimensions / viewport ──────────────────────────────────────────

    pub fn rows(&self) -> usize {
        self.active.normal.rows()
    }

    pub fn cols(&self) -> usize {
        self.active.normal.cols()
    }

    pub fn scroll_count(&self) -> usize {
        self.active.normal.scroll_count()
    }

    pub(crate) fn saved_primary_scroll_count(&self) -> usize {
        self.saved_primary
            .as_deref()
            .map_or(0, |buffer| buffer.normal.scroll_count())
    }

    pub fn view_offset(&self) -> usize {
        self.active.normal.view_offset()
    }

    pub fn history_start(&self) -> u64 {
        self.active.normal.history_start()
    }

    // ── cursor queries ─────────────────────────────────────────────────

    pub fn cursor_x(&self) -> usize {
        self.active.cursor.cursor_x()
    }

    pub fn cursor_y(&self) -> usize {
        self.active.cursor.cursor_y(&self.active.normal)
    }

    #[cfg(test)]
    pub(crate) fn pending_wrap(&self) -> bool {
        self.active.cursor.modes.pending_wrap
    }

    pub fn cursor_shape(&self) -> CursorShape {
        self.active.cursor.cursor_shape()
    }

    pub fn cursor_blink(&self) -> bool {
        self.active.cursor.cursor_blink()
    }

    pub fn cursor_visible(&self) -> bool {
        self.active.cursor.cursor_visible()
    }

    /// Current SGR foreground, background, and attributes as observed for DECRQSS.
    pub(crate) fn current_sgr(&self) -> (Color, Color, CellAttrs, Color) {
        (
            self.active.pen_state.pen.fg,
            self.active.pen_state.pen.bg,
            self.active.pen_state.pen.attrs,
            self.active.pen_state.pen.underline_color,
        )
    }

    /// 1-based inclusive DECSTBM top/bottom bounds.
    pub(crate) fn scroll_region(&self) -> (usize, usize) {
        self.active.cursor.scroll_region()
    }

    /// 1-based inclusive saved DECSLRM left/right bounds.
    pub(crate) fn left_right_margins(&self) -> (usize, usize) {
        self.active.cursor.left_right_margins()
    }

    /// Canonical DECSCUSR style derived from current shape and blink.
    pub(crate) fn cursor_style(&self) -> CursorStyleArg {
        self.active.cursor.cursor_style()
    }

    /// Current DECSCA protection applied to newly written cells.
    pub(crate) fn character_protection(&self) -> CharacterProtection {
        if self.active.pen_state.pen.protected {
            CharacterProtection::Protected
        } else {
            CharacterProtection::Unprotected
        }
    }

    pub fn push_reply(&mut self, reply: &[u8]) {
        if self.replies.len() + reply.len() <= 1024 {
            self.replies.extend_from_slice(reply);
        } else {
            tracing::warn!("Terminal reply buffer limit (1024 bytes) reached. Discarding reply.");
        }
    }

    pub fn drain_replies(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.replies)
    }

    /// Returns the 1-based (row, col) coordinates relative to origin/margins if DECOM is enabled.
    pub fn cpr_coordinates(&self) -> (usize, usize) {
        self.active.cursor.cpr_coordinates()
    }

    pub fn set_cursor_style(&mut self, arg: CursorStyleArg) {
        self.active.cursor.set_cursor_style(arg);
    }

    pub fn input_modes(&self) -> InputModes {
        self.active.cursor.input_modes()
    }

    pub fn margin_mode(&self) -> bool {
        self.active.cursor.margin_mode()
    }

    // ── cell access ────────────────────────────────────────────────────

    pub fn cells(&self) -> crate::normal_buf::CellsIter<'_> {
        self.active.normal.cells()
    }

    pub fn cell_char(&self, row: usize, col: usize) -> char {
        self.active.normal.cell(row, col).ch
    }

    pub fn cell(&self, row: usize, col: usize) -> &Cell {
        self.active.normal.cell(row, col)
    }

    pub fn cell_at_generation(&self, generation: u64, col: usize) -> Option<&Cell> {
        self.active.normal.cell_at_generation(generation, col)
    }

    pub(crate) fn hyperlink_at_generation(
        &self,
        generation: u64,
        col: usize,
    ) -> Option<(crate::model::HyperlinkId, &str)> {
        let id = self
            .active
            .normal
            .cell_at_generation(generation, col)?
            .hyperlink?;
        Some((id, self.active.hyperlinks.get(id)?.uri.as_str()))
    }

    pub(crate) fn read_buffer(&self) -> &NormalBuf {
        &self.active.normal
    }

    pub(crate) fn read_hyperlink(
        &self,
        id: crate::model::HyperlinkId,
    ) -> Option<(&str, Option<&str>)> {
        let link = self.active.hyperlinks.get(id)?;
        Some((&link.uri, link.id.as_deref()))
    }
    pub(crate) fn open_hyperlink(&mut self, uri: String, external_id: Option<String>) {
        let BufferState {
            normal,
            pen_state,
            hyperlinks,
            ..
        } = &mut self.active;
        let id = hyperlinks.intern(uri, external_id, || {
            let mut reachable: HashSet<_> = normal
                .retained_cells()
                .filter_map(|cell| cell.hyperlink)
                .collect();
            reachable.extend(pen_state.hyperlink_ids());
            reachable
        });
        pen_state.active_hyperlink = Some(id);
    }

    pub(crate) fn close_hyperlink(&mut self) {
        self.active.pen_state.active_hyperlink = None;
    }

    pub fn is_wrapped_at_generation(&self, generation: u64) -> bool {
        self.active
            .normal
            .is_wrapped_at_generation(generation)
            .unwrap_or(false)
    }

    /// Direct cell mutation for test setup.
    #[cfg(test)]
    pub fn cell_mut(&mut self, row: usize, col: usize) -> &mut Cell {
        self.active.normal.cell_mut(row, col)
    }

    #[cfg(test)]
    pub(crate) fn prepare_primary_resize(
        &self,
        requested_rows: usize,
        requested_cols: usize,
    ) -> Result<PreparedPrimaryResize, PreparationError> {
        self.active.prepare_primary_resize_with_viewport(
            requested_rows,
            requested_cols,
            ReflowViewport::PullHistory,
            self.history_limits,
            &self.active.normal,
        )
    }

    pub(super) fn live_cursor_position(&self) -> GenPos {
        self.active.live_cursor_position()
    }

    // ── read-only queries ──────────────────────────────────────────────

    pub fn terminal_snapshot(&self) -> crate::model::TerminalSnapshot {
        self.snapshot_with_storage(Vec::new(), Vec::new())
    }

    /// Only a uniquely owned cached snapshot may lend its vectors for reuse.
    pub(crate) fn refresh_terminal_snapshot(&self, snapshot: &mut crate::model::TerminalSnapshot) {
        let wrapped = std::mem::take(&mut snapshot.wrapped);
        let damage = std::mem::take(&mut snapshot.dirty_ranges);
        *snapshot = self.snapshot_with_storage(wrapped, damage);
    }

    fn snapshot_with_storage(
        &self,
        mut wrapped: Vec<bool>,
        mut dirty_ranges: Vec<DirtyRange>,
    ) -> crate::model::TerminalSnapshot {
        let rows = self.rows();
        wrapped.clear();
        wrapped.extend((0..rows).map(|row| self.is_wrapped(row)));
        self.active.normal.dirty_ranges_into(&mut dirty_ranges);
        let cols = self.cols();
        let cells = self.active.normal.snapshot_cells();
        crate::model::TerminalSnapshot {
            rows,
            cols,
            cells,
            cursor_x: self.cursor_x(),
            cursor_y: self.cursor_y(),
            cursor_visible: self.cursor_visible(),
            cursor_blink: self.cursor_blink(),
            cursor_shape: self.cursor_shape(),
            scroll_count: self.scroll_count(),
            view_offset: self.view_offset(),
            history_start: self.history_start(),
            wrapped,
            is_alt: self.is_alt(),
            input_modes: self.input_modes(),
            dirty_ranges,
        }
    }
    /// State-owner provenance, independent of damage consumption and read-model revisions.
    pub(crate) fn mutation_revisions(&self) -> [Revision; 4] {
        [
            self.active.normal.stamp(),
            self.active.cursor.stamp(),
            self.default_colors.stamp(),
            self.synchronized_output.stamp(),
        ]
    }

    /// Graphics store and placement provenance revisions.
    pub(crate) fn graphics_revisions(&self) -> [Revision; 2] {
        [self.image_store.stamp(), self.graphics_placements.stamp()]
    }

    /// Returns lightweight, viewport-clipped placement descriptors for the active buffer.
    pub fn image_placement_descriptors(&self) -> Vec<ImagePlacementDescriptor> {
        self.active
            .placements
            .descriptors(&self.active.normal, &self.image_store)
    }

    pub fn image_inventory_revision(&self) -> u64 {
        self.image_store.inventory_revision()
    }

    pub fn image_revisions(&self) -> Vec<(u32, u64)> {
        self.image_store.image_revisions()
    }

    pub fn image_data(&self, image_id: u32) -> Option<Arc<DecodedImage>> {
        self.image_store.get_arc(image_id)
    }

    #[cfg(test)]
    pub(crate) fn active_placement_count(&self) -> usize {
        self.active.placements.len()
    }

    #[cfg(test)]
    pub(crate) fn saved_primary_placement_count(&self) -> usize {
        self.saved_primary
            .as_deref()
            .map_or(0, |b| b.placements.len())
    }

    #[cfg(test)]
    pub(crate) fn image_store_stats(&self) -> (usize, usize) {
        (self.image_store.len(), self.image_store.total_bytes())
    }

    /// Releases all session-owned images and buffer-local placements (e.g., on `RIS` or close).
    pub fn clear_graphics(&mut self) {
        let had_images = !self.image_store.is_empty();
        if had_images {
            let _ = self.image_store.clear();
        }
        let mut had_placements = self.active.placements.clear();
        if let Some(primary) = self.saved_primary.as_deref_mut() {
            had_placements |= primary.placements.clear();
        }
        if let Some(alt) = self.parked_alt.as_deref_mut() {
            had_placements |= alt.placements.clear();
        }
        if had_placements {
            self.bump_placements_revision();
        }
    }

    /// Executes a validated Kitty graphics decoder action against `ImageStore` and `PlacementModel`.
    pub fn apply_graphics_action(&mut self, action: GraphicsAction) {
        self.prune_evicted_placements();
        match action {
            GraphicsAction::Reply(bytes) => {
                self.push_reply(&bytes);
            }
            GraphicsAction::Query {
                id,
                image_number,
                quiet,
            } => {
                if quiet == QuietMode::Normal {
                    let reply = format_kitty_reply(id, image_number, None, "OK");
                    self.push_reply(&reply);
                }
            }
            GraphicsAction::Transmit {
                image,
                id,
                image_number,
                quiet,
                display,
            } => {
                let outcome = match self.image_store.insert(id, image_number, image) {
                    Ok(outcome) => outcome,
                    Err(msg) => {
                        if quiet != QuietMode::SuppressAll {
                            let reply = format_kitty_reply(
                                id,
                                image_number,
                                display.and_then(|s| s.placement_id),
                                &format!("EINVAL:{msg}"),
                            );
                            self.push_reply(&reply);
                        }
                        return;
                    }
                };
                self.cascade_remove_evicted_images(&outcome.evicted_ids);
                let mut pid = None;
                if let Some(spec) = display {
                    pid = spec.placement_id;
                    if let Some((img_w, img_h)) = self
                        .image_store
                        .get(outcome.id)
                        .map(|s| (s.image.width, s.image.height))
                    {
                        self.insert_placement_at_cursor(
                            outcome.id,
                            image_number,
                            spec,
                            img_w,
                            img_h,
                        );
                    }
                }
                if quiet == QuietMode::Normal && (id.is_some() || image_number.is_some()) {
                    let reply = format_kitty_reply(Some(outcome.id), image_number, pid, "OK");
                    self.push_reply(&reply);
                }
            }
            GraphicsAction::Place {
                id,
                image_number,
                placement,
                quiet,
            } => {
                let Some(resolved_id) = self.image_store.resolve_id(id, image_number) else {
                    if quiet != QuietMode::SuppressAll {
                        let reply = format_kitty_reply(
                            id,
                            image_number,
                            placement.placement_id,
                            "ENOENT:image not found",
                        );
                        self.push_reply(&reply);
                    }
                    return;
                };
                let (img_w, img_h) = {
                    let stored = self
                        .image_store
                        .touch(resolved_id)
                        .expect("resolved id exists");
                    (stored.image.width, stored.image.height)
                };
                self.insert_placement_at_cursor(resolved_id, image_number, placement, img_w, img_h);
                if quiet == QuietMode::Normal {
                    let reply = format_kitty_reply(
                        Some(resolved_id),
                        image_number,
                        placement.placement_id,
                        "OK",
                    );
                    self.push_reply(&reply);
                }
            }
            GraphicsAction::Delete {
                selector,
                free_data,
                quiet: _,
            } => {
                let cursor_row = self.cursor_y();
                let cursor_col = self.cursor_x();
                let (changed, mut candidates) = self.active.placements.delete(
                    selector,
                    &self.active.normal,
                    cursor_row,
                    cursor_col,
                );
                if changed {
                    self.bump_placements_revision();
                }
                if free_data {
                    match selector {
                        DeleteSelector::ById {
                            id,
                            placement_id: None,
                        } => candidates.push(id),
                        DeleteSelector::ByNumber {
                            image_number,
                            placement_id: None,
                        } => {
                            for (img_id, _) in self.image_store.image_revisions() {
                                if self
                                    .image_store
                                    .get(img_id)
                                    .is_some_and(|s| s.image_number == Some(image_number))
                                {
                                    candidates.push(img_id);
                                }
                            }
                        }
                        DeleteSelector::ByIdRange { min_id, max_id } => {
                            for (img_id, _) in self.image_store.image_revisions() {
                                if (min_id..=max_id).contains(&img_id) {
                                    candidates.push(img_id);
                                }
                            }
                        }
                        _ => {}
                    }
                    let mut referenced = HashSet::new();
                    self.active
                        .placements
                        .collect_referenced_images(&mut referenced);
                    if let Some(primary) = &self.saved_primary {
                        primary
                            .placements
                            .collect_referenced_images(&mut referenced);
                    }
                    if let Some(alt) = &self.parked_alt {
                        alt.placements.collect_referenced_images(&mut referenced);
                    }
                    let _ = self
                        .image_store
                        .remove_unreferenced(&referenced, &candidates);
                }
            }
        }
    }

    fn insert_placement_at_cursor(
        &mut self,
        image_id: u32,
        image_number: Option<u32>,
        spec: crate::graphics::PlacementSpec,
        image_width: u32,
        image_height: u32,
    ) {
        self.enforce_placement_budget();
        self.next_placement_order = self.next_placement_order.wrapping_add(1).max(1);
        let cursor_row = self.cursor_y();
        let cursor_col = self.cursor_x();
        let anchor = if self.active.is_alternate {
            PlacementAnchor::Alternate {
                row: cursor_row,
                col: cursor_col,
            }
        } else {
            let meta = self.active.normal.display_row_metadata(cursor_row);
            PlacementAnchor::Primary {
                line_id: meta.logical_line_id,
                logical_col: meta.logical_start.saturating_add(cursor_col),
            }
        };
        let entry = PlacementEntry::new(
            image_id,
            image_number,
            self.next_placement_order,
            anchor,
            spec,
            image_width,
            image_height,
        );
        let cols = entry.cols;
        let rows = entry.rows;
        self.active.placements.insert(entry);
        self.bump_placements_revision();

        if spec.cursor_movement == CursorMovement::Move {
            self.advance_cursor_for_placement(cols, rows);
        }
    }

    fn advance_cursor_for_placement(&mut self, cols: u32, rows: u32) {
        let total_cols = self.cols();
        let start_col = self.cursor_x();
        for _ in 1..rows {
            self.index();
        }
        let next_col = start_col.saturating_add(cols as usize);
        if next_col < total_cols {
            self.active.cursor.cursor.x = next_col;
        } else {
            self.newline();
        }
        self.active.cursor.clear_pending_wrap();
    }

    fn enforce_placement_budget(&mut self) {
        loop {
            let total = self.active.placements.len()
                + self
                    .saved_primary
                    .as_deref()
                    .map_or(0, |b| b.placements.len())
                + self.parked_alt.as_deref().map_or(0, |b| b.placements.len());
            if total < MAX_ACTIVE_PLACEMENTS {
                break;
            }
            let active_min = self.active.placements.oldest_order();
            let primary_min = self
                .saved_primary
                .as_deref()
                .and_then(|b| b.placements.oldest_order());
            let parked_min = self
                .parked_alt
                .as_deref()
                .and_then(|b| b.placements.oldest_order());

            let evicted = match (active_min, primary_min, parked_min) {
                (Some(a), p, k) if p.is_none_or(|pv| a <= pv) && k.is_none_or(|kv| a <= kv) => {
                    self.active.placements.evict_oldest()
                }
                (_, Some(p), k) if k.is_none_or(|kv| p <= kv) => self
                    .saved_primary
                    .as_deref_mut()
                    .is_some_and(|b| b.placements.evict_oldest()),
                (_, _, Some(_)) => self
                    .parked_alt
                    .as_deref_mut()
                    .is_some_and(|b| b.placements.evict_oldest()),
                _ => false,
            };
            if !evicted {
                break;
            }
            self.bump_placements_revision();
        }
    }

    fn cascade_remove_evicted_images(&mut self, evicted_ids: &[u32]) {
        if evicted_ids.is_empty() {
            return;
        }
        let mut changed = self.active.placements.remove_for_images(evicted_ids);
        if let Some(primary) = self.saved_primary.as_deref_mut() {
            changed |= primary.placements.remove_for_images(evicted_ids);
        }
        if let Some(alt) = self.parked_alt.as_deref_mut() {
            changed |= alt.placements.remove_for_images(evicted_ids);
        }
        if changed {
            self.bump_placements_revision();
        }
    }

    pub(in crate::screen) fn prune_evicted_placements(&mut self) {
        if !self.active.is_alternate
            && self
                .active
                .placements
                .prune_evicted_primary(&self.active.normal)
        {
            self.bump_placements_revision();
        }
    }

    pub(in crate::screen) fn bump_placements_revision(&mut self) {
        *self.graphics_placements = self.graphics_placements.wrapping_add(1);
    }

    pub fn selected_text(&self, bounds: SelectionBounds) -> String {
        match crate::logical_content::selected_text(&self.active.normal, bounds) {
            Ok(text) => text,
            Err(error) => {
                tracing::error!(generation = error.generation, column = error.column, kind = ?error.kind, "selected text decode failed");
                String::new()
            }
        }
    }

    // ── shell integration command anchors ──────────────────────────────

    fn primary_buffer(&self) -> &BufferState {
        self.saved_primary.as_deref().unwrap_or(&self.active)
    }

    /// Returns the latest primary-buffer command status observed via OSC 133 (`C` / `D`).
    pub fn latest_command_status(&self) -> Option<CommandStatus> {
        self.primary_buffer().command_tracker.latest_status()
    }

    pub(crate) fn record_shell_integration_marker(&mut self, marker: ShellIntegrationMarker) {
        if self.active.is_alternate {
            return;
        }
        let cursor_pos = self.active.live_cursor_position();
        let pending_wrap = self.active.cursor.modes.pending_wrap;
        let cursor_anchor = self
            .content_projection()
            .ok()
            .and_then(|projection| projection.cursor_anchor(cursor_pos, pending_wrap));
        let mutation_len = self.active.anchor_mutations.len();
        self.active
            .command_tracker
            .record_marker(marker, cursor_anchor, mutation_len);
    }

    pub(crate) fn reset_shell_integration(&mut self) {
        if self.active.is_alternate {
            return;
        }
        self.active.command_tracker.reset();
    }

    fn scroll_to_command_anchor(
        &mut self,
        projection: &ContentProjection,
        anchor: ContentAnchor,
    ) -> bool {
        let Some(projected) = projection.resolve_cursor(anchor) else {
            return false;
        };
        let live_top = self.active.normal.live_top_generation();
        let target_offset = usize::try_from(live_top.saturating_sub(projected.pos.generation))
            .ok()
            .map_or(0, |offset| offset.min(self.active.normal.scroll_count()));
        let before_offset = self.active.normal.view_offset();
        self.active.normal.set_view_offset(target_offset);
        self.sync_review_anchor();
        self.active.normal.view_offset() != before_offset
    }

    pub(crate) fn previous_prompt(&mut self) -> bool {
        if self.active.is_alternate {
            return false;
        }
        let Ok(projection) = self.content_projection() else {
            return false;
        };
        let live_cursor = self.active.live_cursor_position();
        let Some((anchor, focus_changed)) = self
            .active
            .command_tracker
            .navigate_previous(&projection, live_cursor)
        else {
            return false;
        };
        let scrolled = self.scroll_to_command_anchor(&projection, anchor);
        focus_changed || scrolled
    }

    pub(crate) fn next_prompt(&mut self) -> bool {
        if self.active.is_alternate {
            return false;
        }
        let Ok(projection) = self.content_projection() else {
            return false;
        };
        let Some((anchor, focus_changed)) = self.active.command_tracker.navigate_next() else {
            return false;
        };
        let scrolled = self.scroll_to_command_anchor(&projection, anchor);
        focus_changed || scrolled
    }

    pub(crate) fn resolve_command_output_range(
        &self,
        selection: Option<SelectionBounds>,
    ) -> Option<(GenPos, GenPos)> {
        if self.active.is_alternate {
            return None;
        }
        let projection = self.content_projection().ok()?;
        let live_cursor = self.active.live_cursor_position();
        let live_pending_wrap = self.active.cursor.modes.pending_wrap;
        self.active.command_tracker.resolve_output_range(
            &projection,
            selection,
            live_cursor,
            live_pending_wrap,
        )
    }

    // ── dirty tracking ─────────────────────────────────────────────────

    pub fn dirty_rows(&self) -> Vec<usize> {
        self.active.normal.dirty_rows()
    }

    pub fn dirty_ranges(&self) -> Vec<DirtyRange> {
        self.active.normal.dirty_ranges()
    }

    pub fn clear_dirty(&mut self) {
        self.active.normal.clear_dirty()
    }

    pub fn mark_row_dirty(&mut self, row: usize) {
        self.active.normal.mark_row_dirty(row);
    }

    pub fn mark_rows_dirty(&mut self, start_row: usize, end_row: usize) {
        self.active.normal.mark_rows_dirty(start_row, end_row);
    }

    pub fn mark_range_dirty(&mut self, row: usize, start_col: usize, end_col: usize) {
        self.active.normal.mark_range_dirty(row, start_col, end_col);
    }

    pub fn mark_all_dirty(&mut self) {
        self.active.normal.mark_all_dirty();
    }

    // ── viewport scroll ────────────────────────────────────────────────

    pub fn scroll_up(&mut self, n: usize) {
        self.active.normal.scroll_up(n);
        self.sync_review_anchor();
    }

    pub fn scroll_down(&mut self, n: usize) {
        self.active.normal.scroll_down(n);
        self.sync_review_anchor();
    }

    pub fn scroll_to_bottom(&mut self) {
        self.active.normal.scroll_to_bottom();
        self.sync_review_anchor();
    }

    /// Converts a mouse wheel delta (line or pixel) to row changes and scrolls the primary screen.
    /// Alt-screen wheel events are consumed without scrolling. Returns the signed line count.
    pub fn scroll_wheel(&mut self, dy: f32, is_pixel: bool) -> isize {
        if self.is_alt() {
            return 0;
        }
        let lines = if is_pixel {
            (dy / 20.0) as isize
        } else {
            (dy * 3.0) as isize
        };
        if lines > 0 {
            self.scroll_up(lines as usize);
        } else if lines < 0 {
            self.scroll_down(lines.unsigned_abs());
        }
        lines
    }

    // ── alt screen ─────────────────────────────────────────────────────

    pub fn is_alt(&self) -> bool {
        self.saved_primary.is_some()
    }

    #[cfg(test)]
    pub(crate) fn has_parked_alt(&self) -> bool {
        self.parked_alt.is_some()
    }

    pub fn request_alt_enter(&mut self, clear: bool) {
        self.alt_request = Some(AltScreenAction::Enter { clear });
    }

    pub fn request_alt_exit(&mut self) {
        self.alt_request = Some(AltScreenAction::Exit);
    }

    pub fn alt_request(&self) -> Option<AltScreenAction> {
        self.alt_request
    }

    pub fn take_alt_request(&mut self) -> Option<AltScreenAction> {
        self.alt_request.take()
    }

    /// Standalone buffer switch. Terminal-owned selections use transition_buffer.
    pub fn enter_alt(&mut self, clear: bool) {
        let _ = self.transition_buffer(AltScreenAction::Enter { clear });
    }

    pub fn exit_alt(&mut self) {
        let _ = self.transition_buffer(AltScreenAction::Exit);
    }

    /// The single buffer lifecycle decision, consumed by the pointer owner too.
    pub(crate) fn transition_buffer(
        &mut self,
        action: AltScreenAction,
    ) -> Option<BufferTransition> {
        match action {
            AltScreenAction::Enter { clear } if !self.is_alt() => {
                self.finish_transition_anchors();
                let parked = if clear { None } else { self.parked_alt.take() };
                let restored_parked = parked.is_some();
                let alternate = parked.map(|buffer| *buffer).unwrap_or_else(|| {
                    BufferState::new_alternate(
                        self.rows(),
                        self.cols(),
                        harbor_config::HistoryLimits {
                            max_rows: 0,
                            max_bytes: 0,
                        },
                    )
                });
                self.parked_alt = None;
                let primary = std::mem::replace(&mut self.active, alternate);
                self.saved_primary = Some(Box::new(primary));
                if restored_parked {
                    self.mark_all_dirty();
                }
                self.bump_placements_revision();
                Some(BufferTransition::Entered { restored_parked })
            }
            AltScreenAction::Exit if self.is_alt() => {
                self.finish_transition_anchors();
                if let Some(prepared) = self.deferred_primary_resize.pop()
                    && let Some(primary) = self.saved_primary.as_deref_mut()
                {
                    let _ = primary.commit_resize(prepared);
                }
                let primary = self
                    .saved_primary
                    .take()
                    .expect("active alternate has primary");
                let mut alternate = std::mem::replace(&mut self.active, *primary);
                // Alternate-screen placements never survive alternate-screen exit (ADR 0102).
                let _ = alternate.placements.clear();
                self.parked_alt = Some(Box::new(alternate));
                self.mark_all_dirty();
                self.bump_placements_revision();
                Some(BufferTransition::Exited)
            }
            _ => None,
        }
    }

    // ── cursor movement (delegated) ────────────────────────────────────

    pub fn cursor_up(&mut self, n: usize) {
        self.active.cursor.cursor_up(n);
    }

    pub fn cursor_down(&mut self, n: usize) {
        self.active.cursor.cursor_down(&self.active.normal, n);
    }

    pub fn cursor_left(&mut self, n: usize) {
        self.active.cursor.cursor_left(n);
    }

    pub fn cursor_right(&mut self, n: usize) {
        self.active.cursor.cursor_right(&self.active.normal, n);
    }

    pub fn carriage_return(&mut self) {
        self.active.cursor.carriage_return();
    }

    pub fn backspace(&mut self) {
        self.active.cursor.backspace(&self.active.normal);
    }

    pub fn set_cursor_position(&mut self, row_1_based: usize, col_1_based: usize) {
        self.active
            .cursor
            .set_cursor_position(&self.active.normal, row_1_based, col_1_based);
    }

    pub fn set_cursor_col(&mut self, col_1_based: usize) {
        self.active
            .cursor
            .set_cursor_col(&self.active.normal, col_1_based);
    }

    pub fn set_cursor_row(&mut self, row_1_based: usize) {
        self.active
            .cursor
            .set_cursor_row(&self.active.normal, row_1_based);
    }

    pub fn home_cursor(&mut self) {
        self.active.cursor.home_cursor();
    }

    // ── scroll region / margins ────────────────────────────────────────

    pub fn set_scroll_region(&mut self, top: usize, bottom: usize) {
        self.active
            .cursor
            .set_scroll_region(&self.active.normal, top, bottom);
    }

    pub fn set_left_right_margins(&mut self, left: usize, right: usize) {
        self.active
            .cursor
            .set_left_right_margins(&self.active.normal, left, right);
    }

    // ── modes ──────────────────────────────────────────────────────────

    pub fn set_private_mode(&mut self, param: usize, enabled: bool) {
        match param {
            FocusReporting::MODE => self.focus_reporting.set_enabled(enabled),
            47 => {
                if enabled {
                    self.request_alt_enter(false);
                } else {
                    self.request_alt_exit();
                }
            }
            1047 | 1049 => {
                if enabled {
                    self.request_alt_enter(true);
                } else {
                    self.request_alt_exit();
                }
            }
            1048 => {
                if enabled {
                    self.save_cursor();
                } else {
                    self.restore_cursor();
                }
            }
            SynchronizedOutput::MODE => {
                if enabled {
                    self.synchronized_output.enable();
                } else {
                    self.synchronized_output.disable();
                }
            }
            other => {
                if !self.active.cursor.set_private_mode(other, enabled) {
                    tracing::warn!("unsupported private mode: ?{}", other);
                }
            }
        }
    }

    pub fn set_standard_mode(&mut self, param: usize, enabled: bool) {
        if !self.active.cursor.set_standard_mode(param, enabled) {
            tracing::warn!("unsupported standard mode: {}", param);
        }
    }

    pub(crate) fn mode_status(&self, private: bool, param: usize) -> ModeStatus {
        let enabled = if private {
            match param {
                FocusReporting::MODE => return self.focus_reporting.mode_status(),
                47 | 1047 | 1049 => Some(self.is_alt()),
                1048 => Some(self.active.cursor.cursor.saved.is_some()),
                SynchronizedOutput::MODE => return self.synchronized_output.mode_status(),
                _ => self.active.cursor.private_mode_enabled(param),
            }
        } else {
            self.active.cursor.standard_mode_enabled(param)
        };
        enabled.map(ModeStatus::from).unwrap_or(ModeStatus::Unknown)
    }

    pub fn set_application_keypad(&mut self, enabled: bool) {
        self.active.cursor.set_application_keypad(enabled);
    }

    pub fn kitty_keyboard_flags(&self) -> u8 {
        self.active.cursor.modes.kitty_keyboard.active_effective()
    }

    #[cfg(test)]
    pub(crate) fn kitty_keyboard_raw_flags(&self) -> u8 {
        self.active.cursor.modes.kitty_keyboard.active_raw()
    }

    pub fn push_kitty_keyboard_flags(&mut self, flags: usize) {
        self.active.cursor.modes.kitty_keyboard.push(flags);
    }

    pub fn pop_kitty_keyboard_flags(&mut self, count: usize) {
        self.active.cursor.modes.kitty_keyboard.pop(count);
    }

    pub fn set_kitty_keyboard_flags(&mut self, flags: usize, mode: usize) {
        self.active.cursor.modes.kitty_keyboard.set(flags, mode);
    }

    #[cfg(test)]
    pub(crate) fn kitty_keyboard_stack_len(&self) -> usize {
        self.active.cursor.modes.kitty_keyboard.len()
    }

    pub(crate) fn ordinary_present_eligible(&self) -> bool {
        self.synchronized_output.ordinary_present_eligible()
    }

    pub(crate) fn observe_focus(&mut self, event: crate::TerminalFocusEvent) -> bool {
        self.focus_reporting.observe(event)
    }

    pub(crate) fn clear_synchronized_output(&mut self) {
        self.synchronized_output.clear();
    }

    // ── SGR / charsets / protection ────────────────────────────────────

    pub fn set_sgr(&mut self, params: &Params) {
        self.active.pen_state.set_sgr(params);
    }

    pub fn set_sgr_slice(&mut self, slice: &[Option<usize>]) {
        self.active.pen_state.set_sgr_slice(slice);
    }

    pub fn designate_g0(&mut self, charset: u8) {
        self.active.pen_state.designate_g0(charset);
    }

    pub fn designate_g1(&mut self, charset: u8) {
        self.active.pen_state.designate_g1(charset);
    }

    pub fn designate_g2(&mut self, charset: u8) {
        self.active.pen_state.designate_g2(charset);
    }

    pub fn designate_g3(&mut self, charset: u8) {
        self.active.pen_state.designate_g3(charset);
    }

    pub fn single_shift_2(&mut self) {
        self.active.pen_state.single_shift_2();
    }

    pub fn single_shift_3(&mut self) {
        self.active.pen_state.single_shift_3();
    }

    pub fn set_active_charset(&mut self, active: u8) {
        self.active.pen_state.set_active_charset(active);
    }

    pub fn set_character_protection(&mut self, arg: CharacterProtection) {
        self.active.pen_state.set_character_protection(arg);
    }

    // ── erase ──────────────────────────────────────────────────────────

    pub fn erase_display(&mut self, mode: usize) {
        if mode == 3 {
            // Saved-lines erasure is buffer-local and independent of editing margins.
            self.active.cursor.clear_pending_wrap();
            self.active.normal.clear_scrollback();
            self.active.review_anchor = None;
            if !self.active.is_alternate && !self.active.command_tracker.is_empty() {
                if let Ok(projection) = self.content_projection() {
                    self.active.command_tracker.prune_to_projection(&projection);
                } else {
                    self.active
                        .command_tracker
                        .clear_records_preserving_status();
                }
            }
            self.prune_evicted_placements();
            return;
        }
        let cursor_y = self.cursor_y();
        let cursor_x = self.cursor_x();
        let rows = self.rows();
        let cols = self.cols();
        self.edit_cells(|p, n, c| CellOps::erase_display(p, n, c, mode));
        let pruned = match mode {
            0 => self.active.placements.prune_erased_region(
                &self.active.normal,
                cursor_y,
                cursor_x,
                rows.saturating_sub(1),
                cols.saturating_sub(1),
            ),
            1 => self.active.placements.prune_erased_region(
                &self.active.normal,
                0,
                0,
                cursor_y,
                cursor_x,
            ),
            2 => self.active.placements.prune_erased_region(
                &self.active.normal,
                0,
                0,
                rows.saturating_sub(1),
                cols.saturating_sub(1),
            ),
            _ => false,
        };
        if pruned {
            self.bump_placements_revision();
        }
    }

    pub fn erase_line(&mut self, mode: usize) {
        let cursor_y = self.cursor_y();
        let cursor_x = self.cursor_x();
        let cols = self.cols();
        self.edit_cells(|p, n, c| CellOps::erase_line(p, n, c, mode));
        let pruned = match mode {
            0 => self.active.placements.prune_erased_region(
                &self.active.normal,
                cursor_y,
                cursor_x,
                cursor_y,
                cols.saturating_sub(1),
            ),
            1 => self.active.placements.prune_erased_region(
                &self.active.normal,
                cursor_y,
                0,
                cursor_y,
                cursor_x,
            ),
            2 => self.active.placements.prune_erased_region(
                &self.active.normal,
                cursor_y,
                0,
                cursor_y,
                cols.saturating_sub(1),
            ),
            _ => false,
        };
        if pruned {
            self.bump_placements_revision();
        }
    }

    pub fn erase_chars(&mut self, n: usize) {
        self.edit_cells(|p, n_buf, c| CellOps::erase_chars(p, n_buf, c, n));
    }

    pub fn selective_erase_display(&mut self, mode: usize) {
        self.edit_cells(|p, n, c| CellOps::selective_erase_display(p, n, c, mode));
    }

    pub fn selective_erase_line(&mut self, mode: usize) {
        self.edit_cells(|p, n, c| CellOps::selective_erase_line(p, n, c, mode));
    }

    // ── insert / delete ────────────────────────────────────────────────

    pub fn insert_chars(&mut self, n: usize) {
        let (actual, before) = self.capture_insertion_anchor(n.max(1));
        let inserted_is_meaningful =
            actual > 0 && NormalBuf::fill_is_meaningful(self.active.pen_state.erase_cell());
        if self.edit_cells(|p, n_buf, c| CellOps::insert_chars(p, n_buf, c, n)) {
            self.record_insertion_delta(before, actual, inserted_is_meaningful);
        }
    }

    pub fn delete_chars(&mut self, n: usize) {
        let before = self.capture_edit_anchor(n.max(1), None);
        if self.edit_cells(|p, n_buf, c| CellOps::delete_chars(p, n_buf, c, n)) {
            self.record_deletion_delta(before);
        }
    }

    pub fn insert_lines(&mut self, n: usize) {
        let BufferState {
            normal,
            cursor,
            pen_state,
            ..
        } = &mut self.active;
        CellOps::insert_lines(pen_state, normal, cursor, n);
    }

    pub fn delete_lines(&mut self, n: usize) {
        let BufferState {
            normal,
            cursor,
            pen_state,
            ..
        } = &mut self.active;
        CellOps::delete_lines(pen_state, normal, cursor, n);
    }

    // ── scroll region (CSI S / CSI T) ──────────────────────────────────

    pub fn scroll_up_region(&mut self, n: usize) {
        let BufferState {
            normal,
            cursor,
            pen_state,
            ..
        } = &mut self.active;
        CellOps::scroll_up_region(pen_state, normal, cursor, n);
        self.prune_evicted_placements();
    }

    pub fn scroll_down_region(&mut self, n: usize) {
        let BufferState {
            normal,
            cursor,
            pen_state,
            ..
        } = &mut self.active;
        CellOps::scroll_down_region(pen_state, normal, cursor, n);
    }

    // ── DEC rectangle ops ──────────────────────────────────────────────

    pub fn decera(&mut self, params: &Params) {
        let BufferState {
            normal,
            cursor,
            pen_state,
            ..
        } = &mut self.active;
        CellOps::decera(pen_state, normal, cursor, params);
    }

    pub fn decsera(&mut self, params: &Params) {
        let BufferState {
            normal,
            cursor,
            pen_state,
            ..
        } = &mut self.active;
        CellOps::decsera(pen_state, normal, cursor, params);
    }

    pub fn decfra(&mut self, params: &Params) {
        self.edit_cells(|p, n, c| CellOps::decfra(p, n, c, params));
    }

    pub fn deccra(&mut self, params: &Params) {
        self.edit_cells(|p, n, c| CellOps::deccra(p, n, c, params));
    }

    pub fn deccara(&mut self, params: &Params) {
        self.edit_cells(|_, n, c| CellOps::deccara(n, c, params));
    }

    pub fn decrara(&mut self, params: &Params) {
        self.edit_cells(|_, n, c| CellOps::decrara(n, c, params));
    }

    // ── tab stops ──────────────────────────────────────────────────────

    pub fn set_tab_stop(&mut self) {
        self.active
            .pen_state
            .set_tab_stop(self.active.cursor.cursor.x);
    }

    pub fn clear_tab_stops(&mut self, mode: usize) {
        self.active
            .pen_state
            .clear_tab_stops(self.active.cursor.cursor.x, mode);
    }

    // ── cursor save / restore ──────────────────────────────────────────

    pub fn save_cursor(&mut self) {
        let position = self.live_cursor_position();
        let pending_wrap = self.active.cursor.modes.pending_wrap;
        let anchor = self
            .content_projection()
            .ok()
            .and_then(|projection| projection.cursor_anchor(position, pending_wrap));
        self.active.cursor.save_cursor_position(anchor);
        self.active.pen_state.save_pen();
    }

    pub fn restore_cursor(&mut self) {
        self.active.cursor.restore_cursor_position();
        self.active.pen_state.restore_pen();
    }

    // ── write_char (coordinator) ───────────────────────────────────────

    pub fn write_char(&mut self, ch: char) {
        let anchor_capture = self.tracks_content_anchors().then(|| {
            let (_, right_limit) = self
                .active
                .cursor
                .margins
                .active_bounds(self.active.normal.cols());
            let width =
                CellWriter::effective_input_width(&self.active.normal, &self.active.cursor, ch);
            // Width promotion consumes the neighboring physical cell. Capture its
            // content identity before the writer shifts or overwrites it.
            let promoted_before =
                CellWriter::promotion_base(&self.active.normal, &self.active.cursor, ch)
                    .filter(|&(_, col)| col < right_limit)
                    .and_then(|_| {
                        let dropped = self
                            .active
                            .cursor
                            .modes
                            .insert
                            .then_some((right_limit, right_limit + 1));
                        self.capture_edit_anchor(1, dropped)
                    });
            let cursor_before = self.active.cursor.write_cursor_state();
            let before_generation = self.live_cursor_position().generation;
            let wide_wraps = width == 2
                && self.active.cursor.modes.autowrap
                && self.active.cursor.cursor.x == right_limit;
            let before = if self.active.cursor.modes.insert
                && !self.active.cursor.modes.pending_wrap
                && width > 0
                && !wide_wraps
            {
                self.capture_insertion_anchor(width).1
            } else {
                None
            };
            (promoted_before, cursor_before, before_generation, before)
        });
        let outcome = self.edit_cells(|p, n, c| CellWriter::write_char(p, n, c, ch));
        if !outcome.changed {
            return;
        }
        let cursor_y = self.active.cursor.cursor.y;
        self.active.normal.repair_following_soft_chain(cursor_y);
        self.prune_evicted_placements();
        let Some((promoted_before, cursor_before, before_generation, before)) = anchor_capture
        else {
            return;
        };
        let cursor_after = self.active.cursor.write_cursor_state();
        let inserted_atoms = usize::from(
            outcome.width > 0
                && cursor_after != cursor_before
                && self.live_cursor_position().generation == before_generation,
        );
        if inserted_atoms > 0 {
            self.record_insertion_delta(before, inserted_atoms, true);
        }
        if let Some((row, col)) = outcome.promotion
            && self.active.normal.cell(row, col).grid_width() == 2
        {
            if self.active.cursor.modes.insert {
                if let Some(capture) = promoted_before {
                    if let Some((start, count)) = capture.dropped_atoms {
                        self.active.anchor_mutations.push(AnchorMutation::Delete {
                            line_id: capture.anchor.line_id,
                            start: LogicalAtomOffset(start),
                            end: LogicalAtomOffset(start + count),
                        });
                    }
                    self.active
                        .anchor_mutations
                        .push(AnchorMutation::ReprojectLine(capture.anchor.line_id));
                }
            } else {
                self.record_deletion_delta(promoted_before);
            }
        }
    }

    // ── horizontal_tab (coordinator) ───────────────────────────────────

    pub fn horizontal_tab(&mut self) {
        self.active.cursor.clear_pending_wrap();
        let right_limit = if self.active.cursor.margins.enabled {
            self.active.cursor.margins.right
        } else {
            self.active.normal.cols()
        };
        let mut target = right_limit;
        for col in (self.active.cursor.cursor.x + 1)..=right_limit {
            if col < self.active.pen_state.tab_stops.0.len()
                && self.active.pen_state.tab_stops.0[col]
            {
                target = col;
                break;
            }
        }
        if target > self.active.cursor.cursor.x {
            let spaces = target - self.active.cursor.cursor.x;
            self.edit_cells(|pen_state, normal, cursor| {
                for _ in 0..spaces {
                    CellWriter::write_internal_char(pen_state, normal, cursor, ' ');
                }
            });
        }
        self.active.cursor.clear_pending_wrap();
    }

    /// Moves forward over `steps` tab stops without changing any cells.
    pub fn forward_tab(&mut self, steps: usize) {
        self.active.cursor.clear_pending_wrap();
        let steps = steps.max(1);
        let (left_limit, right_limit) = self
            .active
            .cursor
            .margins
            .active_bounds(self.active.normal.cols());
        let start = self
            .active
            .cursor
            .cursor
            .x
            .saturating_add(1)
            .max(left_limit);

        if start <= right_limit {
            let mut remaining = steps;
            for col in start..=right_limit {
                if self.active.pen_state.tab_stops.0[col] {
                    remaining -= 1;
                    if remaining == 0 {
                        self.active.cursor.cursor.x = col;
                        return;
                    }
                }
            }
        }
        self.active.cursor.cursor.x = right_limit;
    }

    /// Moves backward over `steps` tab stops without changing any cells.
    pub fn backward_tab(&mut self, steps: usize) {
        self.active.cursor.clear_pending_wrap();
        let steps = steps.max(1);
        let (left_limit, right_limit) = self
            .active
            .cursor
            .margins
            .active_bounds(self.active.normal.cols());
        let end = self
            .active
            .cursor
            .cursor
            .x
            .saturating_sub(1)
            .min(right_limit);

        if end >= left_limit {
            let mut remaining = steps;
            for col in (left_limit..=end).rev() {
                if self.active.pen_state.tab_stops.0[col] {
                    remaining -= 1;
                    if remaining == 0 {
                        self.active.cursor.cursor.x = col;
                        return;
                    }
                }
            }
        }
        self.active.cursor.cursor.x = left_limit;
    }

    // ── repeat_char (coordinator) ──────────────────────────────────────

    pub fn repeat_char(&mut self, n: usize) {
        if let Some(ch) = self.active.pen_state.charsets.last_char {
            let n = if n == 0 { 1 } else { n };
            let count = n.min(self.active.normal.cols());
            let BufferState {
                normal,
                cursor,
                pen_state,
                ..
            } = &mut self.active;
            for _ in 0..count {
                CellWriter::write_internal_char(pen_state, normal, cursor, ch);
            }
        }
    }

    // ── newline / line_feed / index (coordinators) ─────────────────────

    pub fn newline(&mut self) {
        self.active.cursor.carriage_return();
        self.index();
    }

    pub fn line_feed(&mut self) {
        if self.active.cursor.modes.line_feed {
            self.active.cursor.carriage_return();
        }
        self.index();
    }

    pub fn index(&mut self) {
        self.active.cursor.clear_pending_wrap();
        let before = self.active.cursor.cursor.y;
        let scrolled = self.active.cursor.index_needs_scroll();
        if scrolled {
            self.scroll_region_up_one();
        } else {
            self.active.cursor.index_advance(&self.active.normal);
        }
        // Only mark the destination row as a new logical line when the cursor
        // actually moved or a scroll occurred; a no-op index (cursor pinned at
        // the bottom below the scroll region) must not clear an existing flag.
        if scrolled || self.active.cursor.cursor.y != before {
            self.active
                .normal
                .begin_hard_line(self.active.cursor.cursor.y);
        }
        self.prune_evicted_placements();
    }

    // ── reverse_index (coordinator) ────────────────────────────────────

    pub fn reverse_index(&mut self) {
        self.active.cursor.clear_pending_wrap();
        let before = self.active.cursor.cursor.y;
        let mut transitioned = false;
        tracing::debug!(
            cursor_y = self.active.cursor.cursor.y,
            scroll_top = self.active.cursor.scroll_region.top,
            scroll_bottom = self.active.cursor.scroll_region.bottom,
            full_screen = (self.active.cursor.scroll_region.top == 0
                && self.active.cursor.scroll_region.bottom == self.active.normal.rows() - 1),
            "reverse_index"
        );

        if self.active.cursor.cursor.y == self.active.cursor.scroll_region.top
            && self.active.cursor.cursor.y <= self.active.cursor.scroll_region.bottom
        {
            transitioned = true;
            let BufferState {
                normal,
                cursor,
                pen_state,
                ..
            } = &mut self.active;
            let top = cursor.scroll_region.top;
            let bottom = cursor.scroll_region.bottom;
            CellOps::scroll_rows_down(pen_state, normal, cursor, top, bottom, 1);
        } else if self.active.cursor.cursor.y > 0 {
            self.active.cursor.cursor.y -= 1;
        }
        if transitioned || self.active.cursor.cursor.y != before {
            self.active
                .normal
                .begin_hard_line(self.active.cursor.cursor.y);
        }
    }
    // ── scroll_region_up_one (coordinator) ─────────────────────────────

    fn scroll_region_up_one(&mut self) {
        let BufferState {
            pen_state,
            normal,
            cursor,
            ..
        } = &mut self.active;
        CellOps::scroll_region_up_one(pen_state, normal, cursor);
    }

    // ── screen alignment / reset ───────────────────────────────────────

    /// Performs DECALN (`ESC # 8`) on the active visible buffer.
    pub fn decaln(&mut self) {
        let cell = Cell {
            ch: 'E',
            ..Cell::default()
        };
        self.active.normal.fill_all_with(cell);
        self.active.cursor.alignment_home();
        self.mark_all_dirty();
    }

    pub fn reset_display(&mut self) {
        self.synchronized_output.clear();
        self.active
            .anchor_mutations
            .push(AnchorMutation::InvalidateAll);
        self.active.review_anchor = None;
        self.focus_reporting.reset_for_ris();
        self.alt_request = None;
        self.saved_primary = None;
        self.deferred_primary_resize.clear();
        self.parked_alt = None;

        let rows = self.active.normal.rows();
        let cols = self.active.normal.cols();
        if self.active.normal.history_limits() != self.history_limits {
            self.active.normal =
                NormalBuf::with_history_limits(rows, cols, self.history_limits).into();
        } else {
            self.active.normal.reset_all_retained();
        }
        self.active.cursor.reset(rows, cols);
        self.active.pen_state.reset(cols);
        self.active.hyperlinks.clear();
        self.active.command_tracker.reset();
        self.clear_graphics();
        self.mark_all_dirty();
    }

    pub fn soft_reset(&mut self) {
        let rows = self.active.normal.rows();
        let cols = self.active.normal.cols();
        self.active.cursor.reset(rows, cols);
        self.active.pen_state.soft_reset();
    }

    // ── misc ───────────────────────────────────────────────────────────

    pub fn row_text(&self, row: usize) -> String {
        self.active.normal.row_text(row)
    }

    /// Returns whether the given display row is a soft-wrapped continuation of
    /// the logical line above. `row` is viewport-relative (0..`rows`) and
    /// view-offset aware — it reports the row currently displayed at that
    /// position, consistent with `cell`/`cells`. Consumers working in
    /// scrollback generation coordinates must map to display rows first.
    pub fn is_wrapped(&self, row: usize) -> bool {
        self.active.normal.is_wrapped(row)
    }

    fn edit_cells<R>(
        &mut self,
        op: impl FnOnce(&mut PenState, &mut NormalBuf, &mut CursorEngine) -> R,
    ) -> R {
        let BufferState {
            normal,
            cursor,
            pen_state,
            ..
        } = &mut self.active;
        op(pen_state, normal, cursor)
    }
}
/// Buffer-local storage, cursor/pen, hyperlinks and anchor evidence only.
#[derive(Debug)]
pub(in crate::screen) struct BufferState {
    pub(in crate::screen) normal: Revisioned<NormalBuf>,
    pub(in crate::screen) anchor_mutations: AnchorMutationBatch,
    pub(in crate::screen) review_anchor: Option<ContentAnchor>,
    pub(in crate::screen) command_tracker: CommandTracker,
    pub(in crate::screen) external_anchor_interest: bool,
    pub(in crate::screen) cursor: Revisioned<CursorEngine>,
    pub(in crate::screen) pen_state: PenState,
    pub(in crate::screen) hyperlinks: HyperlinkRegistry,
    pub(in crate::screen) is_alternate: bool,
    pub(in crate::screen) placements: PlacementModel,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum BufferTransition {
    Entered { restored_parked: bool },
    Exited,
}

impl BufferState {
    pub(in crate::screen) fn new(
        rows: usize,
        cols: usize,
        limits: harbor_config::HistoryLimits,
    ) -> Self {
        Self::with_role(rows, cols, limits, false)
    }

    pub(in crate::screen) fn new_alternate(
        rows: usize,
        cols: usize,
        limits: harbor_config::HistoryLimits,
    ) -> Self {
        Self::with_role(rows, cols, limits, true)
    }

    fn with_role(
        rows: usize,
        cols: usize,
        limits: harbor_config::HistoryLimits,
        is_alternate: bool,
    ) -> Self {
        Self {
            normal: NormalBuf::with_history_limits(rows, cols, limits).into(),
            anchor_mutations: AnchorMutationBatch::default(),
            review_anchor: None,
            command_tracker: CommandTracker::default(),
            external_anchor_interest: false,
            cursor: CursorEngine::new(rows, cols).into(),
            pen_state: PenState::new(cols),
            hyperlinks: HyperlinkRegistry::default(),
            is_alternate,
            placements: PlacementModel::default(),
        }
    }

    pub(in crate::screen) fn rows(&self) -> usize {
        self.normal.rows()
    }

    pub(in crate::screen) fn cols(&self) -> usize {
        self.normal.cols()
    }

    pub(in crate::screen) fn commit_resize(&mut self, prepared: PreparedBufferResize) -> bool {
        self.normal = prepared.normal.into();
        self.cursor = prepared.cursor.into();
        self.pen_state = prepared.pen_state;
        self.hyperlinks = prepared.hyperlinks;
        self.review_anchor = prepared.review_anchor;
        if let Some(command_tracker) = prepared.command_tracker {
            self.command_tracker = command_tracker;
        }
        self.anchor_mutations = AnchorMutationBatch::default();
        if self.is_alternate {
            self.placements
                .clip_alternate_to_bounds(self.normal.rows(), self.normal.cols())
        } else {
            self.placements.prune_evicted_primary(&self.normal)
        }
    }

    pub(in crate::screen) fn live_cursor_position(&self) -> GenPos {
        GenPos::new(
            self.normal.live_top_generation() + self.cursor.cursor.y as u64,
            self.cursor.cursor.x,
        )
    }
}
