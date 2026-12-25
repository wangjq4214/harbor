//! Transactional multi-buffer screen resize and selection projection.

use std::collections::HashSet;
use std::sync::OnceLock;

use crate::command_tracker::CommandTracker;
use crate::content_anchor::{Affinity, ContentAnchor, ContentProjection};
use crate::normal_buf::NormalBuf;
use crate::primary_reflow::{
    AnchorTracking, CursorRetention, PreparationError, PreparedPrimaryResize, PreparedProjection,
    ReflowViewport,
};
use crate::selection_model::GenPos;

use super::cursor::CursorEngine;
use super::edit::PenState;
use super::hyperlink::HyperlinkRegistry;
use super::{BufferState, Screen};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum BufferRole {
    Primary,
    Alternate,
}

#[derive(Debug)]
struct RectangularSelectionProjection {
    source: ContentProjection,
    source_live_top: u64,
    target_live_top: u64,
    rows: usize,
    cols: usize,
    retained_cells: Vec<bool>,
}

/// Buffer-level result of preparing one resize role, before shared session state.
#[derive(Debug)]
struct RoleBuffers {
    normal: NormalBuf,
    projection: Option<ContentProjection>,
    cursor: CursorEngine,
    review_anchor: Option<ContentAnchor>,
    command_tracker: Option<CommandTracker>,
    rectangular_selection: Option<RectangularSelectionProjection>,
}

#[derive(Debug)]
pub(super) struct PreparedBufferResize {
    pub(super) normal: NormalBuf,
    pub(super) review_anchor: Option<ContentAnchor>,
    pub(super) command_tracker: Option<CommandTracker>,
    pub(super) cursor: CursorEngine,
    pub(super) pen_state: PenState,
    pub(super) hyperlinks: HyperlinkRegistry,
    projection: OnceLock<Option<ContentProjection>>,
    rectangular_selection: Option<RectangularSelectionProjection>,
}

#[derive(Debug)]
pub(crate) struct PreparedScreenResize {
    history_limits: harbor_config::HistoryLimits,
    active: PreparedBufferResize,
    immediate_saved_primary: Vec<PreparedBufferResize>,
    saved_primary: Vec<PreparedBufferResize>,
    deferred_primary_source: Option<ContentProjection>,
    parked_alt: Vec<PreparedBufferResize>,
}

impl PreparedBufferResize {
    pub(crate) fn snapshot(&self, source: &Screen) -> crate::model::TerminalSnapshot {
        let rows = self.normal.rows();
        let cols = self.normal.cols();
        let mut snapshot = source.terminal_snapshot();
        snapshot.rows = rows;
        snapshot.cols = cols;
        snapshot.cells = self.normal.snapshot_cells();
        snapshot.cursor_x = self.cursor.cursor_x();
        snapshot.cursor_y = self.cursor.cursor_y(&self.normal);
        snapshot.scroll_count = self.normal.scroll_count();
        snapshot.view_offset = self.normal.view_offset();
        snapshot.history_start = self.normal.history_start();
        snapshot.wrapped = (0..rows).map(|r| self.normal.is_wrapped(r)).collect();
        snapshot.dirty_ranges = self.normal.dirty_ranges();
        snapshot
    }

    fn projection(&self) -> Option<&ContentProjection> {
        self.projection
            .get_or_init(|| ContentProjection::build(&self.normal).ok())
            .as_ref()
    }

    fn project_selection(&self, anchor: ContentAnchor) -> Option<(GenPos, ContentAnchor)> {
        let position = if let Some(rectangular) = &self.rectangular_selection {
            let source = rectangular.source.resolve_selection(anchor)?;
            let row = usize::try_from(source.generation.checked_sub(rectangular.source_live_top)?)
                .ok()?;
            if row >= rectangular.rows || source.col >= rectangular.cols {
                return None;
            }
            let index = row.checked_mul(rectangular.cols)?.checked_add(source.col)?;
            if !rectangular
                .retained_cells
                .get(index)
                .copied()
                .unwrap_or(false)
            {
                return None;
            }
            GenPos::new(
                rectangular
                    .target_live_top
                    .checked_add(u64::try_from(row).ok()?)?,
                source.col,
            )
        } else {
            self.projection()?.resolve_selection(anchor)?
        };
        let refreshed = self.projection()?.to_anchor(position, anchor.affinity)?;
        Some((position, refreshed))
    }
}

impl PreparedScreenResize {
    pub(crate) fn snapshot(&self, source: &Screen) -> crate::model::TerminalSnapshot {
        self.active.snapshot(source)
    }

    pub(crate) fn project_active_selection(
        &self,
        anchor: ContentAnchor,
    ) -> Option<(GenPos, ContentAnchor)> {
        self.active.project_selection(anchor)
    }

    pub(crate) fn project_saved_primary_selection(
        &self,
        anchor: ContentAnchor,
    ) -> Option<(GenPos, ContentAnchor)> {
        if let Some(source) = &self.deferred_primary_source {
            let position = source.resolve_selection(anchor)?;
            return Some((position, source.to_anchor(position, anchor.affinity)?));
        }
        self.saved_primary.first()?.project_selection(anchor)
    }

    pub(crate) fn project_parked_alt_selection(
        &self,
        anchor: ContentAnchor,
    ) -> Option<(GenPos, ContentAnchor)> {
        self.parked_alt.first()?.project_selection(anchor)
    }

    pub(crate) fn has_saved_primary(&self) -> bool {
        !self.saved_primary.is_empty()
    }

    pub(crate) fn has_parked_alt(&self) -> bool {
        !self.parked_alt.is_empty()
    }
}

impl Screen {
    pub(crate) fn prepare_resize(
        &self,
        rows: usize,
        cols: usize,
    ) -> Result<PreparedScreenResize, PreparationError> {
        self.prepare_resize_with_viewport(rows, cols, ReflowViewport::PullHistory)
    }

    pub(crate) fn prepare_resize_with_viewport(
        &self,
        rows: usize,
        cols: usize,
        viewport: ReflowViewport,
    ) -> Result<PreparedScreenResize, PreparationError> {
        self.prepare_resize_with_history(rows, cols, viewport, self.history_limits)
    }

    pub(crate) fn prepare_resize_with_history(
        &self,
        rows: usize,
        cols: usize,
        viewport: ReflowViewport,
        limits: harbor_config::HistoryLimits,
    ) -> Result<PreparedScreenResize, PreparationError> {
        let rows = rows.max(1);
        let cols = cols.max(2);
        let role = if self.is_alt() {
            BufferRole::Alternate
        } else {
            BufferRole::Primary
        };
        let active = self
            .active
            .prepare_resize_for_role(rows, cols, role, viewport, limits, None)?;
        let mut immediate_saved_primary = Vec::new();
        let mut saved_primary = Vec::new();
        let mut deferred_primary_source = None;
        if let Some(saved) = self.saved_primary.as_deref() {
            saved_primary
                .try_reserve_exact(1)
                .map_err(|_| PreparationError::AllocationFailed)?;
            if viewport == ReflowViewport::PreserveLiveTop {
                if limits != saved.normal.history_limits() {
                    immediate_saved_primary
                        .try_reserve_exact(1)
                        .map_err(|_| PreparationError::AllocationFailed)?;
                    immediate_saved_primary.push(saved.prepare_resize_for_role(
                        saved.rows(),
                        saved.cols(),
                        BufferRole::Primary,
                        viewport,
                        limits,
                        None,
                    )?);
                }
                let source = immediate_saved_primary
                    .first()
                    .map_or(&*saved.normal, |p| &p.normal);
                deferred_primary_source = Some(ContentProjection::build(source)?);
                // Deferred geometry must use the already-trimmed source, never resurrect
                // content evicted by the immediate accepted shrink.
                saved_primary.push(saved.prepare_resize_for_role(
                    rows,
                    cols,
                    BufferRole::Primary,
                    viewport,
                    limits,
                    Some(source),
                )?);
            } else {
                saved_primary.push(saved.prepare_resize_for_role(
                    rows,
                    cols,
                    BufferRole::Primary,
                    viewport,
                    limits,
                    None,
                )?);
            }
        }
        let mut parked_alt = Vec::new();
        if let Some(alt) = self.parked_alt.as_deref() {
            parked_alt
                .try_reserve_exact(1)
                .map_err(|_| PreparationError::AllocationFailed)?;
            parked_alt.push(alt.prepare_resize_for_role(
                rows,
                cols,
                BufferRole::Alternate,
                viewport,
                limits,
                None,
            )?);
        }

        Ok(PreparedScreenResize {
            history_limits: limits,
            active,
            immediate_saved_primary,
            saved_primary,
            deferred_primary_source,
            parked_alt,
        })
    }

    pub(crate) fn commit_resize(&mut self, prepared: PreparedScreenResize) {
        let PreparedScreenResize {
            history_limits,
            active,
            mut immediate_saved_primary,
            mut saved_primary,
            deferred_primary_source,
            mut parked_alt,
        } = prepared;
        let mut placements_changed = self.active.commit_resize(active);
        self.history_limits = history_limits;
        if deferred_primary_source.is_some() {
            if let (Some(primary), Some(prepared)) = (
                self.saved_primary.as_deref_mut(),
                immediate_saved_primary.pop(),
            ) {
                placements_changed |= primary.commit_resize(prepared);
            }
            self.deferred_primary_resize = saved_primary;
        } else {
            self.deferred_primary_resize.clear();
            match (self.saved_primary.as_deref_mut(), saved_primary.pop()) {
                (Some(buffer), Some(prepared)) => {
                    placements_changed |= buffer.commit_resize(prepared);
                }
                (None, None) => {}
                _ => debug_assert!(false, "saved primary changed during resize preparation"),
            }
        }
        match (self.parked_alt.as_deref_mut(), parked_alt.pop()) {
            (Some(buffer), Some(prepared)) => {
                placements_changed |= buffer.commit_resize(prepared);
            }
            (None, None) => {}
            _ => debug_assert!(false, "parked alternate changed during resize preparation"),
        }
        if placements_changed {
            self.bump_placements_revision();
        }
    }

    /// Resizes this standalone model through the same detached preparation path as `Terminal`.
    ///
    /// Callers that also own a PTY should use `Terminal` so PTY and model commit transactionally.
    pub fn resize(&mut self, rows: usize, cols: usize) {
        match self.prepare_resize(rows, cols) {
            Ok(prepared) => self.commit_resize(prepared),
            Err(error) => {
                tracing::error!(?error, "failed to prepare standalone screen resize");
            }
        }
    }
}

impl BufferState {
    pub(super) fn prepare_primary_resize_with_viewport(
        &self,
        requested_rows: usize,
        requested_cols: usize,
        viewport: ReflowViewport,
        limits: harbor_config::HistoryLimits,
        normal_source: &NormalBuf,
    ) -> Result<PreparedPrimaryResize, PreparationError> {
        #[cfg(test)]
        FULL_PRIMARY_REFLOW_CALLS.with(|count| count.set(count.get() + 1));
        let cursor_floor = Some(
            self.cursor
                .cursor
                .y
                .max(self.cursor.cursor.saved.as_ref().map_or(0, |s| s.cursor_y)),
        );
        let live_cursor_pos = self.live_cursor_position();
        let source_live_top = checked_live_top(&self.normal)?;
        let mut tracked_gens = Vec::with_capacity(4);
        let mut tracked_lines = Vec::with_capacity(2);
        tracked_gens.push(live_cursor_pos.generation);
        let fallback_generation = if self
            .normal
            .live_row_metadata(self.cursor.cursor.y)
            .meaningful_extent
            == 0
        {
            let active_visible = self
                .normal
                .active_retained_row_count(cursor_floor)
                .saturating_sub(self.normal.scroll_count());
            let fallback_row = active_visible.min(self.normal.rows()).saturating_sub(1);
            let generation = source_live_top
                .checked_add(
                    u64::try_from(fallback_row)
                        .map_err(|_| PreparationError::ArithmeticOverflow)?,
                )
                .ok_or(PreparationError::ArithmeticOverflow)?;
            tracked_gens.push(generation);
            Some(generation)
        } else {
            None
        };
        let mut retention = vec![CursorRetention::Position(live_cursor_pos)];
        let live_top = self.normal.live_top_generation();
        let saved_anchor_resolved = match self.cursor.cursor.saved.as_ref() {
            None => None,
            Some(saved) => {
                if let Some(anchor) = saved.anchor {
                    let applied = self.anchor_mutations.apply(anchor);
                    if let Some(applied_anchor) = applied {
                        retention.push(CursorRetention::Anchor(applied_anchor));
                        tracked_lines.push(applied_anchor.line_id);
                    }
                    Some(Some(applied))
                } else {
                    let saved_gen = live_top.saturating_add(saved.cursor_y as u64);
                    retention.push(CursorRetention::Position(GenPos::new(
                        saved_gen,
                        saved.cursor_x,
                    )));
                    tracked_gens.push(saved_gen);
                    Some(None)
                }
            }
        };
        let review_anchor_resolved = if self.normal.view_offset() == 0 {
            None
        } else if let Some(anchor) = self.review_anchor {
            let applied = self.anchor_mutations.apply(anchor);
            if let Some(applied_anchor) = applied {
                tracked_lines.push(applied_anchor.line_id);
            }
            Some(Some(applied))
        } else {
            let generation = self.normal.history_start()
                + self
                    .normal
                    .scroll_count()
                    .saturating_sub(self.normal.view_offset()) as u64;
            tracked_gens.push(generation);
            Some(None)
        };
        let prepared = PreparedPrimaryResize::prepare_geometry_with_tracking(
            normal_source,
            requested_rows,
            requested_cols,
            cursor_floor,
            viewport,
            &retention,
            limits,
            AnchorTracking::Only {
                generations: &tracked_gens,
                line_ids: &tracked_lines,
            },
        )?;
        let live_cursor = prepared
            .source_cursor_anchor(live_cursor_pos, self.cursor.modes.pending_wrap)
            .ok_or(PreparationError::UnresolvedLiveCursor)?;
        let target_live_top = checked_live_top(prepared.normal())?;
        let target_live_end = target_live_top
            .checked_add(
                u64::try_from(requested_rows.max(1))
                    .map_err(|_| PreparationError::ArithmeticOverflow)?,
            )
            .ok_or(PreparationError::ArithmeticOverflow)?;
        let live_is_retained = prepared
            .project_cursor(live_cursor)
            .is_some_and(|projection| {
                projection.position.generation >= target_live_top
                    && projection.position.generation < target_live_end
            });
        let live_cursor =
            if !live_is_retained && let Some(fallback_generation) = fallback_generation {
                prepared
                    .source_cursor_anchor(
                        GenPos::new(
                            fallback_generation,
                            self.cursor
                                .cursor
                                .x
                                .min(self.normal.cols().saturating_sub(1)),
                        ),
                        false,
                    )
                    .ok_or(PreparationError::UnresolvedLiveCursor)?
            } else {
                live_cursor
            };
        let saved_cursor = match (self.cursor.cursor.saved.as_ref(), saved_anchor_resolved) {
            (None, _) | (_, None) => PreparedProjection::Absent,
            (Some(_), Some(Some(anchor))) => {
                anchor.map_or(PreparedProjection::Invalid, PreparedProjection::Projected)
            }
            (Some(saved), Some(None)) => prepared
                .source_cursor_anchor(
                    GenPos::new(
                        live_top.saturating_add(saved.cursor_y as u64),
                        saved.cursor_x,
                    ),
                    saved.pending_wrap,
                )
                .map_or(PreparedProjection::Invalid, PreparedProjection::Projected),
        };
        let review = match review_anchor_resolved {
            None => PreparedProjection::Absent,
            Some(Some(anchor)) => {
                anchor.map_or(PreparedProjection::Invalid, PreparedProjection::Projected)
            }
            Some(None) => {
                let generation = self.normal.history_start()
                    + self
                        .normal
                        .scroll_count()
                        .saturating_sub(self.normal.view_offset()) as u64;
                prepared
                    .source_anchor(GenPos::new(generation, 0), Affinity::Before)
                    .map_or(PreparedProjection::Invalid, PreparedProjection::Projected)
            }
        };

        prepared.attach_screen_anchors(live_cursor, saved_cursor, review)
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_resize_for_role(
        &self,
        rows: usize,
        cols: usize,
        role: BufferRole,
        viewport: ReflowViewport,
        limits: harbor_config::HistoryLimits,
        normal_source: Option<&NormalBuf>,
    ) -> Result<PreparedBufferResize, PreparationError> {
        let RoleBuffers {
            mut normal,
            projection,
            cursor,
            review_anchor,
            command_tracker,
            rectangular_selection,
        } = self.prepare_role_buffers(role, rows, cols, viewport, limits, normal_source)?;
        normal.mark_all_dirty();
        let pen_state = self.pen_state.prepare_resize(cols)?;
        let hyperlinks = if self.hyperlinks.is_empty() {
            self.hyperlinks.prepare_retained(&HashSet::new())?
        } else {
            let mut reachable = HashSet::new();
            let reachable_cells = normal
                .retained_rows()
                .flat_map(|row| row.cells.iter())
                .filter(|cell| cell.hyperlink().is_some())
                .count();
            reachable
                .try_reserve(
                    reachable_cells
                        .checked_add(2)
                        .ok_or(PreparationError::ArithmeticOverflow)?,
                )
                .map_err(|_| PreparationError::AllocationFailed)?;
            reachable.extend(
                normal
                    .retained_rows()
                    .flat_map(|row| row.cells.iter())
                    .filter_map(|cell| cell.hyperlink()),
            );
            reachable.extend(pen_state.hyperlink_ids());
            self.hyperlinks.prepare_retained(&reachable)?
        };

        let projection_cell = OnceLock::new();
        if let Some(proj) = projection {
            let _ = projection_cell.set(Some(proj));
        }

        Ok(PreparedBufferResize {
            normal,
            review_anchor,
            command_tracker,
            cursor,
            pen_state,
            hyperlinks,
            projection: projection_cell,
            rectangular_selection,
        })
    }

    /// Prepares only the role-owned buffer contents; callers share session-level state.
    fn prepare_role_buffers(
        &self,
        role: BufferRole,
        rows: usize,
        cols: usize,
        viewport: ReflowViewport,
        limits: harbor_config::HistoryLimits,
        normal_source: Option<&NormalBuf>,
    ) -> Result<RoleBuffers, PreparationError> {
        match role {
            BufferRole::Primary => {
                self.prepare_primary_buffer(rows, cols, viewport, limits, normal_source)
            }
            BufferRole::Alternate => self.prepare_alternate_buffer(rows, cols),
        }
    }

    /// Primary resize, or a geometry-preserving retrim of the history budget.
    fn prepare_primary_buffer(
        &self,
        rows: usize,
        cols: usize,
        viewport: ReflowViewport,
        limits: harbor_config::HistoryLimits,
        normal_source: Option<&NormalBuf>,
    ) -> Result<RoleBuffers, PreparationError> {
        if rows == self.rows() && cols == self.cols() && limits != self.normal.history_limits() {
            let normal = normal_source
                .unwrap_or(&self.normal)
                .prepare_history_limits(limits)?;
            let needs_command_tracker = !self.is_alternate() && !self.command_tracker.is_empty();
            let projection = (normal.view_offset() != 0 || needs_command_tracker)
                .then(|| ContentProjection::build(&normal))
                .transpose()?;
            let review_anchor = if normal.view_offset() == 0 {
                None
            } else {
                let projection = projection.as_ref().expect("projection built for review");
                self.review_anchor
                    .filter(|anchor| projection.resolve_selection(*anchor).is_some())
                    .or_else(|| projection.oldest_anchor())
            };
            let command_tracker = needs_command_tracker.then(|| {
                let projection = projection
                    .as_ref()
                    .expect("projection built for command tracker");
                self.command_tracker
                    .reprojected(&self.anchor_mutations, projection)
            });
            return Ok(RoleBuffers {
                normal,
                projection,
                cursor: (*self.cursor).clone(),
                review_anchor,
                command_tracker,
                rectangular_selection: None,
            });
        }
        if cols == self.cols()
            && rows != self.rows()
            && normal_source.is_none()
            && let Some(roles) =
                self.try_prepare_height_only_primary_buffer(rows, viewport, limits)?
        {
            return Ok(roles);
        }
        let prepared = self.prepare_primary_resize_with_viewport(
            rows,
            cols,
            viewport,
            limits,
            normal_source.unwrap_or(&self.normal),
        )?;
        let (normal, live_cursor, saved_cursor, review) = prepared.into_screen_parts();
        let needs_command_tracker = !self.is_alternate() && !self.command_tracker.is_empty();
        let needs_projection = matches!(saved_cursor, PreparedProjection::Projected(_))
            || matches!(review, PreparedProjection::Projected(_))
            || needs_command_tracker;
        let projection = needs_projection
            .then(|| ContentProjection::build(&normal))
            .transpose()?;
        let live_top = checked_live_top(&normal)?;
        let mut cursor = (*self.cursor).clone();
        cursor.clamp_to_grid(rows, cols);
        let PreparedProjection::Projected(live) = live_cursor else {
            return Err(PreparationError::UnresolvedLiveCursor);
        };
        cursor.cursor.y = usize::try_from(live.position.generation - live_top)
            .map_err(|_| PreparationError::ArithmeticOverflow)?;
        cursor.cursor.x = live.position.col;
        cursor.modes.pending_wrap = live.pending_wrap;
        match saved_cursor {
            PreparedProjection::Projected(projected) => {
                if let Some(saved) = cursor.cursor.saved.as_mut() {
                    let projection = projection
                        .as_ref()
                        .expect("projection built for saved cursor");
                    saved.cursor_y = usize::try_from(projected.position.generation - live_top)
                        .map_err(|_| PreparationError::ArithmeticOverflow)?;
                    saved.cursor_x = projected.position.col;
                    saved.pending_wrap = projected.pending_wrap;
                    saved.anchor =
                        projection.cursor_anchor(projected.position, projected.pending_wrap);
                }
            }
            PreparedProjection::Absent | PreparedProjection::Invalid => {
                cursor.cursor.saved = None;
            }
        }
        let review_anchor = match review {
            PreparedProjection::Projected(position) => projection
                .as_ref()
                .expect("projection built for review")
                .to_anchor(position, Affinity::Before),
            PreparedProjection::Absent | PreparedProjection::Invalid => None,
        };
        let command_tracker = needs_command_tracker.then(|| {
            let projection = projection
                .as_ref()
                .expect("projection built for command tracker");
            self.command_tracker
                .reprojected(&self.anchor_mutations, projection)
        });
        Ok(RoleBuffers {
            normal,
            projection,
            cursor,
            review_anchor,
            command_tracker,
            rectangular_selection: None,
        })
    }

    fn try_prepare_height_only_primary_buffer(
        &self,
        rows: usize,
        viewport: ReflowViewport,
        limits: harbor_config::HistoryLimits,
    ) -> Result<Option<RoleBuffers>, PreparationError> {
        let cursor_floor = Some(
            self.cursor
                .cursor
                .y
                .max(self.cursor.cursor.saved.as_ref().map_or(0, |s| s.cursor_y)),
        );
        let active_count = self.normal.active_retained_row_count(cursor_floor);
        let source_history_start = self.normal.history_start();
        let source_live_top = checked_live_top(&self.normal)?;
        let live_cursor_pos = self.live_cursor_position();

        let needs_saved_anchor = self
            .cursor
            .cursor
            .saved
            .as_ref()
            .is_some_and(|s| s.anchor.is_some());
        let needs_review_anchor = self.normal.view_offset() != 0 && self.review_anchor.is_some();
        let source_projection = (needs_saved_anchor || needs_review_anchor)
            .then(|| ContentProjection::build(&self.normal))
            .transpose()?;

        let saved_resolved: Option<Option<(GenPos, bool)>> = match self.cursor.cursor.saved.as_ref()
        {
            None => None,
            Some(saved) => {
                if let Some(anchor) = saved.anchor {
                    let applied = self.anchor_mutations.apply(anchor);
                    let resolved = applied.and_then(|a| {
                        source_projection
                            .as_ref()
                            .and_then(|p| p.resolve_cursor(a))
                            .map(|proj| (proj.pos, proj.pending_wrap))
                    });
                    Some(resolved)
                } else {
                    Some(Some((
                        GenPos::new(
                            source_live_top.saturating_add(saved.cursor_y as u64),
                            saved.cursor_x,
                        ),
                        saved.pending_wrap,
                    )))
                }
            }
        };

        let review_resolved: Option<Option<GenPos>> = if self.normal.view_offset() == 0 {
            None
        } else if let Some(anchor) = self.review_anchor {
            let applied = self.anchor_mutations.apply(anchor);
            let resolved = applied.and_then(|a| {
                source_projection
                    .as_ref()
                    .and_then(|p| p.resolve_selection(a))
            });
            Some(resolved)
        } else {
            let generation = source_history_start
                + self
                    .normal
                    .scroll_count()
                    .saturating_sub(self.normal.view_offset()) as u64;
            Some(Some(GenPos::new(generation, 0)))
        };

        let mut cursor_floors = [(0usize, 0usize); 2];
        let mut cursor_floors_len = 0usize;
        if let Ok(row_idx) = usize::try_from(
            live_cursor_pos
                .generation
                .saturating_sub(source_history_start),
        ) && live_cursor_pos.generation >= source_history_start
        {
            cursor_floors[cursor_floors_len] = (row_idx, live_cursor_pos.col);
            cursor_floors_len += 1;
        }
        if let Some(Some((saved_pos, _))) = saved_resolved
            && saved_pos.generation >= source_history_start
            && let Ok(row_idx) = usize::try_from(saved_pos.generation - source_history_start)
        {
            cursor_floors[cursor_floors_len] = (row_idx, saved_pos.col);
            cursor_floors_len += 1;
        }

        let Some(prepared) = self.normal.prepare_height_only_resize(
            rows,
            active_count,
            viewport == ReflowViewport::PreserveLiveTop,
            limits,
            &cursor_floors[..cursor_floors_len],
        )?
        else {
            return Ok(None);
        };

        let mut normal = prepared.normal;
        let dropped_rows = prepared.dropped_rows;
        let generation_base = prepared.generation_base;
        let target_rows = rows.max(1);
        let cols = self.normal.cols();
        let target_live_top = checked_live_top(&normal)?;
        let target_live_end = target_live_top
            .checked_add(
                u64::try_from(target_rows).map_err(|_| PreparationError::ArithmeticOverflow)?,
            )
            .ok_or(PreparationError::ArithmeticOverflow)?;

        let map_gen = |old_gen: u64| -> Option<u64> {
            let old_idx = usize::try_from(old_gen.checked_sub(source_history_start)?).ok()?;
            if old_idx >= active_count {
                return None;
            }
            let new_idx = old_idx.checked_sub(dropped_rows)?;
            let new_gen = generation_base.checked_add(u64::try_from(new_idx).ok()?)?;
            (new_gen < target_live_end).then_some(new_gen)
        };
        let is_live =
            |generation: u64| generation >= target_live_top && generation < target_live_end;
        let map_pending_wrap = |new_gen: u64, col: usize, pending: bool| -> bool {
            if !pending {
                return false;
            }
            let extent = normal
                .retained_row(new_gen)
                .map_or(0, |r| r.metadata.meaningful_extent);
            col < extent
        };

        let live_projected = map_gen(live_cursor_pos.generation)
            .filter(|&g| is_live(g))
            .map(|g| {
                (
                    GenPos::new(g, live_cursor_pos.col.min(cols.saturating_sub(1))),
                    map_pending_wrap(g, live_cursor_pos.col, self.cursor.modes.pending_wrap),
                )
            })
            .or_else(|| {
                if self
                    .normal
                    .live_row_metadata(self.cursor.cursor.y)
                    .meaningful_extent
                    == 0
                {
                    let active_visible = active_count.saturating_sub(self.normal.scroll_count());
                    let fallback_row = active_visible.min(self.normal.rows()).saturating_sub(1);
                    let fallback_gen =
                        source_live_top.checked_add(u64::try_from(fallback_row).ok()?)?;
                    let new_gen = map_gen(fallback_gen).filter(|&g| is_live(g))?;
                    Some((
                        GenPos::new(new_gen, self.cursor.cursor.x.min(cols.saturating_sub(1))),
                        false,
                    ))
                } else {
                    None
                }
            });
        let Some((live_pos, live_pending_wrap)) = live_projected else {
            return Err(PreparationError::UnresolvedLiveCursor);
        };

        let saved_projected = match saved_resolved {
            Some(Some((old_pos, old_pending))) => map_gen(old_pos.generation)
                .filter(|&g| is_live(g))
                .map(|g| {
                    (
                        GenPos::new(g, old_pos.col.min(cols.saturating_sub(1))),
                        map_pending_wrap(g, old_pos.col, old_pending),
                    )
                }),
            None | Some(None) => None,
        };

        let review_pos = match review_resolved {
            None => None,
            Some(Some(old_pos)) => {
                let mapped = map_gen(old_pos.generation).map_or_else(
                    || GenPos::new(generation_base, 0),
                    |g| {
                        if g >= target_live_top {
                            GenPos::new(target_live_top, 0)
                        } else {
                            GenPos::new(g, old_pos.col.min(cols.saturating_sub(1)))
                        }
                    },
                );
                Some(mapped)
            }
            Some(None) => Some(GenPos::new(generation_base, 0)),
        };

        let view_offset = match review_pos {
            Some(pos) if pos.generation < target_live_top => {
                usize::try_from(target_live_top - pos.generation)
                    .map_err(|_| PreparationError::ArithmeticOverflow)?
            }
            _ => 0,
        };
        normal.set_view_offset(view_offset);

        let needs_command_tracker = !self.is_alternate() && !self.command_tracker.is_empty();
        let needs_projection =
            saved_projected.is_some() || review_pos.is_some() || needs_command_tracker;
        let projection = needs_projection
            .then(|| ContentProjection::build(&normal))
            .transpose()?;

        let mut cursor = (*self.cursor).clone();
        cursor.clamp_to_grid(rows, cols);
        cursor.cursor.y = usize::try_from(live_pos.generation - target_live_top)
            .map_err(|_| PreparationError::ArithmeticOverflow)?;
        cursor.cursor.x = live_pos.col;
        cursor.modes.pending_wrap = live_pending_wrap;
        match saved_projected {
            Some((pos, pending_wrap)) => {
                if let Some(saved) = cursor.cursor.saved.as_mut() {
                    let projection = projection
                        .as_ref()
                        .expect("projection built for saved cursor");
                    saved.cursor_y = usize::try_from(pos.generation - target_live_top)
                        .map_err(|_| PreparationError::ArithmeticOverflow)?;
                    saved.cursor_x = pos.col;
                    saved.pending_wrap = pending_wrap;
                    saved.anchor = projection.cursor_anchor(pos, pending_wrap);
                }
            }
            None => {
                cursor.cursor.saved = None;
            }
        }
        let review_anchor = review_pos.and_then(|pos| {
            projection
                .as_ref()
                .expect("projection built for review")
                .to_anchor(pos, Affinity::Before)
        });
        let command_tracker = needs_command_tracker.then(|| {
            let projection = projection
                .as_ref()
                .expect("projection built for command tracker");
            self.command_tracker
                .reprojected(&self.anchor_mutations, projection)
        });

        Ok(Some(RoleBuffers {
            normal,
            projection,
            cursor,
            review_anchor,
            command_tracker,
            rectangular_selection: None,
        }))
    }

    /// Alternate resize is rectangular: retained cells keep their position and content.
    fn prepare_alternate_buffer(
        &self,
        rows: usize,
        cols: usize,
    ) -> Result<RoleBuffers, PreparationError> {
        let normal = self.normal.prepare_rectangular_resize(rows, cols)?;
        let projection = ContentProjection::build(&normal)?;
        let source_projection = ContentProjection::build(&self.normal)?;
        let source_live_top = checked_live_top(&self.normal)?;
        let target_live_top = normal.history_start();
        let copied_rows = self.normal.rows().min(rows);
        let copied_cols = self.normal.cols().min(cols);
        let retained_count = copied_rows
            .checked_mul(copied_cols)
            .ok_or(PreparationError::ArithmeticOverflow)?;
        let mut retained_cells = Vec::new();
        retained_cells
            .try_reserve_exact(retained_count)
            .map_err(|_| PreparationError::AllocationFailed)?;
        for row in 0..copied_rows {
            let source_generation = source_live_top
                .checked_add(u64::try_from(row).map_err(|_| PreparationError::ArithmeticOverflow)?)
                .ok_or(PreparationError::ArithmeticOverflow)?;
            let target_generation = target_live_top
                .checked_add(u64::try_from(row).map_err(|_| PreparationError::ArithmeticOverflow)?)
                .ok_or(PreparationError::ArithmeticOverflow)?;
            for col in 0..copied_cols {
                retained_cells.push(
                    self.normal.cell_at_generation(source_generation, col)
                        == normal.cell_at_generation(target_generation, col),
                );
            }
        }
        let rectangular_selection = Some(RectangularSelectionProjection {
            source: source_projection,
            source_live_top,
            target_live_top,
            rows: copied_rows,
            cols: copied_cols,
            retained_cells,
        });
        let mut cursor = (*self.cursor).clone();
        cursor.clamp_to_grid(rows, cols);
        let live_top = normal.history_start();
        if let Some(saved) = cursor.cursor.saved.as_mut() {
            let saved_position = GenPos::new(
                live_top
                    .checked_add(
                        u64::try_from(saved.cursor_y)
                            .map_err(|_| PreparationError::ArithmeticOverflow)?,
                    )
                    .ok_or(PreparationError::ArithmeticOverflow)?,
                saved.cursor_x,
            );
            saved.anchor = projection.cursor_anchor(saved_position, saved.pending_wrap);
        }
        Ok(RoleBuffers {
            normal,
            projection: Some(projection),
            cursor,
            review_anchor: None,
            command_tracker: None,
            rectangular_selection,
        })
    }
}

#[cfg(test)]
std::thread_local! {
    pub(super) static FULL_PRIMARY_REFLOW_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn checked_live_top(normal: &NormalBuf) -> Result<u64, PreparationError> {
    normal
        .history_start()
        .checked_add(
            u64::try_from(normal.scroll_count())
                .map_err(|_| PreparationError::ArithmeticOverflow)?,
        )
        .ok_or(PreparationError::ArithmeticOverflow)
}
