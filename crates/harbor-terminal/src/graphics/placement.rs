//! Buffer-local image placements, z-order bands, and lightweight projection descriptors.

use std::collections::HashSet;

use crate::normal_buf::{LogicalLineId, NormalBuf};

use super::decoder::{DeleteSelector, PlacementSpec};
use super::store::ImageStore;

/// Maximum active placements allowed across a terminal session.
pub const MAX_ACTIVE_PLACEMENTS: usize = 256;

const DEFAULT_CELL_WIDTH_PX: u32 = 8;
const DEFAULT_CELL_HEIGHT_PX: u32 = 16;

/// Two deterministic z-order rendering bands relative to terminal text.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlacementZBand {
    /// Drawn after cell backgrounds and before terminal text (`z < 0`).
    BelowText,
    /// Drawn after terminal text and decorations (`z >= 0`).
    AboveText,
}

impl PlacementZBand {
    const fn from_z(z: i32) -> Self {
        if z < 0 {
            Self::BelowText
        } else {
            Self::AboveText
        }
    }

    const fn sort_rank(self) -> u8 {
        match self {
            Self::BelowText => 0,
            Self::AboveText => 1,
        }
    }
}

/// Lightweight, renderer-neutral placement descriptor carried in `TerminalProjection`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImagePlacementDescriptor {
    pub image_id: u32,
    pub image_revision: u64,
    pub placement_id: u32,
    pub placement_order: u64,
    pub z_index: i32,
    pub z_band: PlacementZBand,
    /// Viewport-relative top-left cell row (may be negative when scrolled partly above top).
    pub row: i32,
    /// Viewport-relative top-left cell column.
    pub col: i32,
    /// Placement span in terminal cells (unstretched across width reflow).
    pub cols: u32,
    pub rows: u32,
    /// Sub-cell pixel offset (`X`, `Y`).
    pub cell_x_offset: u32,
    pub cell_y_offset: u32,
    /// Source crop rectangle in pixels.
    pub src_x: u32,
    pub src_y: u32,
    pub src_width: u32,
    pub src_height: u32,
    /// Intrinsic image dimensions in pixels.
    pub image_width: u32,
    pub image_height: u32,
    /// Clipped visible cell rectangle within `(0..viewport_rows, 0..viewport_cols)`.
    pub clip_row_start: u32,
    pub clip_row_end: u32,
    pub clip_col_start: u32,
    pub clip_col_end: u32,
}

/// Buffer-specific anchor for an active placement.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum PlacementAnchor {
    /// Primary buffer placement anchored to logical line identity (ADR 0042).
    Primary {
        line_id: LogicalLineId,
        logical_col: usize,
    },
    /// Alternate buffer placement isolated to rectangular grid coordinates (ADR 0102).
    Alternate { row: usize, col: usize },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PlacementEntry {
    pub(crate) image_id: u32,
    pub(crate) image_number: Option<u32>,
    pub(crate) placement_id: u32,
    pub(crate) placement_order: u64,
    pub(crate) anchor: PlacementAnchor,
    pub(crate) spec: PlacementSpec,
    pub(crate) cols: u32,
    pub(crate) rows: u32,
}

impl PlacementEntry {
    pub(crate) fn new(
        image_id: u32,
        image_number: Option<u32>,
        placement_order: u64,
        anchor: PlacementAnchor,
        spec: PlacementSpec,
        image_width: u32,
        image_height: u32,
    ) -> Self {
        let src_x = spec.src_x.min(image_width);
        let src_y = spec.src_y.min(image_height);
        let eff_w = if spec.src_width == 0 {
            image_width.saturating_sub(src_x)
        } else {
            spec.src_width.min(image_width.saturating_sub(src_x))
        };
        let eff_h = if spec.src_height == 0 {
            image_height.saturating_sub(src_y)
        } else {
            spec.src_height.min(image_height.saturating_sub(src_y))
        };
        let cols = spec
            .cols
            .unwrap_or_else(|| eff_w.div_ceil(DEFAULT_CELL_WIDTH_PX).max(1));
        let rows = spec
            .rows
            .unwrap_or_else(|| eff_h.div_ceil(DEFAULT_CELL_HEIGHT_PX).max(1));

        Self {
            image_id,
            image_number,
            placement_id: spec.placement_id.unwrap_or(0),
            placement_order,
            anchor,
            spec,
            cols,
            rows,
        }
    }

    fn resolve_origin(&self, normal: &NormalBuf) -> Option<(i32, i32)> {
        match self.anchor {
            PlacementAnchor::Primary {
                line_id,
                logical_col,
            } => normal.resolve_logical_anchor(line_id, logical_col),
            PlacementAnchor::Alternate { row, col } => Some((row as i32, col as i32)),
        }
    }

    fn intersects_cell(&self, normal: &NormalBuf, target_row: i32, target_col: i32) -> bool {
        let Some((row, col)) = self.resolve_origin(normal) else {
            return false;
        };
        let row_end = row.saturating_add_unsigned(self.rows);
        let col_end = col.saturating_add_unsigned(self.cols);
        target_row >= row && target_row < row_end && target_col >= col && target_col < col_end
    }

    fn intersects_row(&self, normal: &NormalBuf, target_row: i32) -> bool {
        let Some((row, _)) = self.resolve_origin(normal) else {
            return false;
        };
        let row_end = row.saturating_add_unsigned(self.rows);
        target_row >= row && target_row < row_end
    }

    fn intersects_col(&self, normal: &NormalBuf, target_col: i32) -> bool {
        let Some((_, col)) = self.resolve_origin(normal) else {
            return false;
        };
        let col_end = col.saturating_add_unsigned(self.cols);
        target_col >= col && target_col < col_end
    }

    fn is_visible_in_viewport(&self, normal: &NormalBuf) -> bool {
        let Some((row, col)) = self.resolve_origin(normal) else {
            return false;
        };
        let v_rows = normal.rows() as i32;
        let v_cols = normal.cols() as i32;
        let row_end = row.saturating_add_unsigned(self.rows);
        let col_end = col.saturating_add_unsigned(self.cols);
        row.max(0) < row_end.min(v_rows) && col.max(0) < col_end.min(v_cols)
    }
}

/// Buffer-local collection of active Kitty graphics placements.
#[derive(Clone, Debug, Default)]
pub(crate) struct PlacementModel {
    entries: Vec<PlacementEntry>,
}

impl PlacementModel {
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    pub(crate) fn oldest_order(&self) -> Option<u64> {
        self.entries.iter().map(|e| e.placement_order).min()
    }

    pub(crate) fn evict_oldest(&mut self) -> bool {
        let Some((idx, _)) = self
            .entries
            .iter()
            .enumerate()
            .min_by_key(|(_, e)| e.placement_order)
        else {
            return false;
        };
        self.entries.remove(idx);
        true
    }

    /// Inserts a placement, replacing any existing one with the same non-zero `(image_id, placement_id)`.
    pub(crate) fn insert(&mut self, entry: PlacementEntry) {
        if entry.placement_id != 0 {
            self.entries.retain(|existing| {
                !(existing.image_id == entry.image_id
                    && existing.placement_id == entry.placement_id)
            });
        }
        self.entries.push(entry);
    }

    pub(crate) fn clear(&mut self) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        self.entries.clear();
        true
    }

    /// Removes all placements bound to any image ID in `evicted_ids`.
    pub(crate) fn remove_for_images(&mut self, evicted_ids: &[u32]) -> bool {
        if self.entries.is_empty() || evicted_ids.is_empty() {
            return false;
        }
        let before = self.entries.len();
        self.entries
            .retain(|entry| !evicted_ids.contains(&entry.image_id));
        self.entries.len() != before
    }

    /// Reclaims primary placements whose anchor line has been evicted from `normal`.
    pub(crate) fn prune_evicted_primary(&mut self, normal: &NormalBuf) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        let before = self.entries.len();
        self.entries.retain(|entry| match entry.anchor {
            PlacementAnchor::Primary { line_id, .. } => normal.contains_logical_line(line_id),
            PlacementAnchor::Alternate { .. } => true,
        });
        self.entries.len() != before
    }

    /// Drops alternate-screen placements whose origin fell out of bounds on rectangular resize.
    pub(crate) fn clip_alternate_to_bounds(&mut self, rows: usize, cols: usize) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        let before = self.entries.len();
        self.entries.retain(|entry| match entry.anchor {
            PlacementAnchor::Alternate { row, col } => row < rows && col < cols,
            PlacementAnchor::Primary { .. } => true,
        });
        self.entries.len() != before
    }

    /// Drops active-buffer placements anchored in cells cleared by ED/EL.
    pub(crate) fn prune_erased_region(
        &mut self,
        normal: &NormalBuf,
        start_row: usize,
        start_col: usize,
        end_row: usize,
        end_col: usize,
    ) -> bool {
        if self.entries.is_empty() {
            return false;
        }
        let before = self.entries.len();
        self.entries.retain(|entry| {
            let Some((row, col)) = entry.resolve_origin(normal) else {
                return false;
            };
            if row < 0 || col < 0 {
                return true;
            }
            let r = row as usize;
            let c = col as usize;
            let erased = if r < start_row || r > end_row {
                false
            } else if start_row == end_row {
                c >= start_col && c <= end_col
            } else if r == start_row {
                c >= start_col
            } else if r == end_row {
                c <= end_col
            } else {
                true
            };
            !erased
        });
        self.entries.len() != before
    }

    /// Applies an `a=d` delete selector and returns `(changed, affected_image_ids)`.
    pub(crate) fn delete(
        &mut self,
        selector: DeleteSelector,
        normal: &NormalBuf,
        cursor_row: usize,
        cursor_col: usize,
    ) -> (bool, Vec<u32>) {
        if self.entries.is_empty() {
            return (false, Vec::new());
        }
        let mut affected = Vec::new();
        let mut retained = Vec::with_capacity(self.entries.len());
        for entry in self.entries.drain(..) {
            let matches = match selector {
                DeleteSelector::All => entry.is_visible_in_viewport(normal),
                DeleteSelector::ById { id, placement_id } => {
                    entry.image_id == id && placement_id.is_none_or(|pid| entry.placement_id == pid)
                }
                DeleteSelector::ByNumber {
                    image_number,
                    placement_id,
                } => {
                    entry.image_number == Some(image_number)
                        && placement_id.is_none_or(|pid| entry.placement_id == pid)
                }
                DeleteSelector::AtPosition { x, y } => entry.intersects_cell(
                    normal,
                    y.saturating_sub(1) as i32,
                    x.saturating_sub(1) as i32,
                ),
                DeleteSelector::AtCursor => {
                    entry.intersects_cell(normal, cursor_row as i32, cursor_col as i32)
                }
                DeleteSelector::AtColumn { x } => {
                    entry.intersects_col(normal, x.saturating_sub(1) as i32)
                }
                DeleteSelector::AtRow { y } => {
                    entry.intersects_row(normal, y.saturating_sub(1) as i32)
                }
                DeleteSelector::AtZIndex { z } => entry.spec.z_index == z,
                DeleteSelector::ByIdRange { min_id, max_id } => {
                    (min_id..=max_id).contains(&entry.image_id)
                }
            };
            if matches {
                affected.push(entry.image_id);
            } else {
                retained.push(entry);
            }
        }
        let changed = !affected.is_empty();
        self.entries = retained;
        (changed, affected)
    }

    pub(crate) fn collect_referenced_images(&self, out: &mut HashSet<u32>) {
        for entry in &self.entries {
            out.insert(entry.image_id);
        }
    }

    /// Produces sorted, viewport-clipped placement descriptors without cloning pixel blobs.
    pub(crate) fn descriptors(
        &self,
        normal: &NormalBuf,
        images: &ImageStore,
    ) -> Vec<ImagePlacementDescriptor> {
        if self.entries.is_empty() {
            return Vec::new();
        }
        let v_rows = normal.rows() as i32;
        let v_cols = normal.cols() as i32;
        let mut out = Vec::with_capacity(self.entries.len());

        for entry in &self.entries {
            let Some(stored) = images.get(entry.image_id) else {
                continue;
            };
            let Some((row, col)) = entry.resolve_origin(normal) else {
                continue;
            };
            let row_end = row.saturating_add_unsigned(entry.rows);
            let col_end = col.saturating_add_unsigned(entry.cols);

            let clip_row_start = row.max(0).min(v_rows) as u32;
            let clip_row_end = row_end.max(0).min(v_rows) as u32;
            let clip_col_start = col.max(0).min(v_cols) as u32;
            let clip_col_end = col_end.max(0).min(v_cols) as u32;

            if clip_row_start >= clip_row_end || clip_col_start >= clip_col_end {
                continue;
            }

            let src_x = entry.spec.src_x.min(stored.image.width);
            let src_y = entry.spec.src_y.min(stored.image.height);
            let max_w = stored.image.width.saturating_sub(src_x);
            let max_h = stored.image.height.saturating_sub(src_y);
            let src_width = if entry.spec.src_width == 0 {
                max_w
            } else {
                entry.spec.src_width.min(max_w)
            };
            let src_height = if entry.spec.src_height == 0 {
                max_h
            } else {
                entry.spec.src_height.min(max_h)
            };

            out.push(ImagePlacementDescriptor {
                image_id: entry.image_id,
                image_revision: stored.revision,
                placement_id: entry.placement_id,
                placement_order: entry.placement_order,
                z_index: entry.spec.z_index,
                z_band: PlacementZBand::from_z(entry.spec.z_index),
                row,
                col,
                cols: entry.cols,
                rows: entry.rows,
                cell_x_offset: entry.spec.cell_x_offset,
                cell_y_offset: entry.spec.cell_y_offset,
                src_x,
                src_y,
                src_width,
                src_height,
                image_width: stored.image.width,
                image_height: stored.image.height,
                clip_row_start,
                clip_row_end,
                clip_col_start,
                clip_col_end,
            });
        }

        out.sort_unstable_by_key(|desc| {
            (desc.z_band.sort_rank(), desc.z_index, desc.placement_order)
        });
        out
    }
}
