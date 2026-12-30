use std::borrow::Borrow;

use crate::logical_content::{self, LogicalGlyph, LogicalLine};
use crate::normal_buf::{CellSource, CellState, NormalBuf, ProducerLiveBoundary};
use crate::screen::Cell;

use super::flat_rows::FlatProjectedRows;
use super::projection::ProjectedCell;
use super::{
    CursorRetention, PreparationError, ReflowPosition, ReflowedAtom, RejoinedLiveSuffix,
    analyze_rejoined_live_suffix, cursor_retained_glyph_count,
};

pub(super) struct PackedLine {
    pub(super) atoms: Vec<ReflowedAtom>,
    pub(super) rejoined_live: Option<RejoinedLiveSuffix>,
    pub(super) first_live_row: Option<usize>,
    pub(super) atom_count: usize,
}

#[inline]
fn is_ordinary_trimmable_space(cell: &Cell, state: CellState, default_cell: &Cell) -> bool {
    cell == default_cell && state.is_explicit()
}

#[inline]
fn is_live_geometry_glyph(
    cell: &Cell,
    generation: u64,
    top: u64,
    last_source_row: Option<u64>,
) -> bool {
    generation < top
        || last_source_row.is_some_and(|last| generation < last)
        || cell.ch != ' '
        || !cell.suffix().is_empty()
        || cell.protected
        || cell.hyperlink().is_some()
}

/// Computes `(geometry_count, retained_count)` for a logical line using the
/// shared trimming and live-boundary semantics of both row counting and packing.
fn line_extents(
    line: &LogicalLine<&Cell>,
    live_boundary: Option<u64>,
    cursor_floor: usize,
) -> (usize, usize) {
    let default_cell = Cell::default();
    let visible_end = line
        .glyphs
        .iter()
        .rposition(|logical| {
            !is_ordinary_trimmable_space(
                logical.glyph.cell,
                logical.glyph.cell_state,
                &default_cell,
            )
        })
        .map_or(0, |index| index + 1);
    let retained_count = visible_end.max(cursor_floor);
    // The full retained extent still owns the styles we can paint. ConPTY's
    // live geometry ends at text/cursors/already-wrapped prefixes, not styles.
    // History remains fully reflowed and the live-top split remains explicit.
    let geometry_count = live_boundary.map_or(retained_count, |top| {
        // An already soft-wrapped source prefix is producer geometry even if
        // its last cells are spaces. Only the FINAL source row has a trimmable
        // tail; erasing the prefix's footprint disagrees with ConPTY reflow.
        let last_source_row = line.generations.last().copied();
        let geometry_end = line
            .glyphs
            .iter()
            .rposition(|logical| {
                is_live_geometry_glyph(
                    logical.glyph.cell,
                    logical.source_span.generation,
                    top,
                    last_source_row,
                )
            })
            .map_or(0, |index| index + 1);
        geometry_end.max(cursor_floor)
    });
    // A wrapForced prefix can contain ordinary blanks which the generic
    // retention policy trims. Keep that producer footprint in live reflow too.
    (geometry_count, retained_count.max(geometry_count))
}

#[inline]
pub(super) fn should_pre_evict(
    skip_until_gen: Option<u64>,
    last_generation: u64,
    record_line: bool,
    has_cursor: bool,
    has_producer_boundary: bool,
    touches_live: bool,
) -> bool {
    skip_until_gen.is_some_and(|cut| last_generation < cut)
        && !record_line
        && !has_cursor
        && !has_producer_boundary
        && !touches_live
}

/// Returns a safe generation cutoff strictly after which retained rows are
/// guaranteed to fill the ADR 0075 row or byte budget, allowing earlier
/// complete untracked logical lines to skip packing into `FlatProjectedRows`.
pub(super) fn compute_pre_eviction_cutoff(
    normal: &NormalBuf,
    active_count: usize,
    target_rows: usize,
    cols: usize,
    live_boundary: Option<u64>,
    limits: harbor_config::HistoryLimits,
) -> Option<u64> {
    if active_count == 0 {
        return None;
    }
    let default_cell = Cell::default();
    let budget = limits.max_rows.saturating_add(target_rows);
    let history_start = normal.history_start();
    let mut accumulated_rows = 0usize;
    let mut accumulated_history_bytes = 0usize;
    let mut next_wrapped = false;
    for offset in (0..active_count).rev() {
        let row = normal.retained_row(history_start + offset as u64)?;
        let generation = row.generation;
        let is_wrapped = row.metadata.soft_wrapped;
        if live_boundary.is_some_and(|top| generation >= top) {
            next_wrapped = is_wrapped;
            continue;
        }
        let in_soft_run =
            if !is_wrapped && !next_wrapped && logical_content::is_simple_ascii_row(row) {
                let ext = row.metadata.meaningful_extent.min(row.cells.len());
                let retained = if live_boundary.is_some() {
                    ext
                } else {
                    row.cells[..ext]
                        .iter()
                        .zip(&row.cell_state[..ext])
                        .rposition(|(cell, state)| {
                            !is_ordinary_trimmable_space(cell, *state, &default_cell)
                        })
                        .map_or(0, |index| index + 1)
                };
                let out_rows = retained.div_ceil(cols).max(1);
                if accumulated_rows >= target_rows {
                    accumulated_history_bytes = accumulated_history_bytes.saturating_add(retained);
                }
                accumulated_rows = accumulated_rows.saturating_add(out_rows);
                false
            } else if !is_wrapped {
                // Every logical line produces at least 1 output row.
                accumulated_rows = accumulated_rows.saturating_add(1);
                false
            } else {
                true
            };
        next_wrapped = is_wrapped;
        // Stop only at a complete logical-line boundary (after a non-wrapped row).
        let row_budget = if live_boundary.is_some() {
            limits.max_rows
        } else {
            budget
        };
        if !in_soft_run
            && (accumulated_rows >= row_budget || accumulated_history_bytes > limits.max_bytes)
        {
            return (offset > 0).then_some(generation);
        }
    }
    None
}

fn simple_ascii_retained_and_geometry(
    row: crate::normal_buf::RetainedRow<'_>,
    live_boundary: Option<u64>,
) -> (usize, usize, usize) {
    let ext = row.metadata.meaningful_extent.min(row.cells.len());
    let default_cell = Cell::default();
    let visible_end = row.cells[..ext]
        .iter()
        .zip(&row.cell_state[..ext])
        .rposition(|(cell, state)| !is_ordinary_trimmable_space(cell, *state, &default_cell))
        .map_or(0, |index| index + 1);
    let geometry_count = match live_boundary {
        None => visible_end,
        Some(top) if row.generation < top => ext,
        Some(_) => row.cells[..ext]
            .iter()
            .rposition(|cell| cell.ch != ' ')
            .map_or(0, |index| index + 1),
    };
    let retained_count = visible_end.max(geometry_count);
    (ext, geometry_count, retained_count)
}

pub(super) fn count_simple_ascii_rows(
    row: crate::normal_buf::RetainedRow<'_>,
    cols: usize,
    live_boundary: Option<u64>,
) -> usize {
    let (_, geometry_count, retained_count) =
        simple_ascii_retained_and_geometry(row, live_boundary);
    if retained_count == 0 {
        return 1;
    }
    let mut rows = 0usize;
    let mut cursor = 0usize;
    while cursor < retained_count {
        rows += 1;
        cursor = (cursor + cols).min(retained_count);
        if cursor >= geometry_count {
            break;
        }
    }
    rows
}

pub(super) fn count_line_rows(
    line: &LogicalLine<&Cell>,
    cols: usize,
    live_boundary: Option<u64>,
) -> Result<usize, PreparationError> {
    let (geometry_count, retained_count) = line_extents(line, live_boundary, 0);
    let mut rows = 1usize;
    let mut used = 0usize;
    for (atom_count, logical) in line.glyphs[..retained_count].iter().enumerate() {
        let expected_offset = line
            .atom_start
            .0
            .checked_add(atom_count)
            .ok_or(PreparationError::ArithmeticOverflow)?;
        if logical.atom_offset.0 != expected_offset {
            return Err(PreparationError::Invariant(
                "non-monotonic logical atom offset",
            ));
        }
        validate_glyph(&logical.glyph)?;
        let width = usize::from(logical.glyph.width);
        let remaining = cols.saturating_sub(used);
        if atom_count >= geometry_count && width > remaining {
            break;
        }
        if width > remaining {
            rows = rows
                .checked_add(1)
                .ok_or(PreparationError::ArithmeticOverflow)?;
            used = 0;
        }
        used = used
            .checked_add(width)
            .ok_or(PreparationError::ArithmeticOverflow)?;
    }
    Ok(rows)
}

/// Fast path for untracked, single-row, unwrapped simple ASCII lines.
/// Copies borrowed cell pointers directly into compact `FlatProjectedRows`
/// without constructing `LogicalLineGlyph` entries.
pub(super) fn pack_simple_ascii_row<'a>(
    row: crate::normal_buf::RetainedRow<'a>,
    cols: usize,
    live_boundary: Option<u64>,
    output: &mut FlatProjectedRows<'a>,
) -> Result<Option<usize>, PreparationError> {
    let (_, geometry_count, retained_count) =
        simple_ascii_retained_and_geometry(row, live_boundary);
    let mut logical_start = row.metadata.logical_start;
    let mut logical_atom_start = row.metadata.logical_atom_start;
    let mut cur_row = output.push_blank(
        row.metadata.logical_line_id,
        logical_start,
        logical_atom_start,
        false,
        false,
    )?;
    if retained_count == 0 {
        return Ok(None);
    }
    output.try_reserve_cells(retained_count)?;
    let first_live_row = live_boundary
        .is_some_and(|top| row.generation >= top)
        .then_some(cur_row);
    let mut cursor = 0usize;
    while cursor < retained_count {
        let chunk_end = (cursor + cols).min(retained_count);
        let chunk_len = chunk_end - cursor;
        for cell in &row.cells[cursor..chunk_end] {
            output.cells.push(ProjectedCell::Source(cell));
        }
        output
            .cell_state
            .extend_from_slice(&row.cell_state[cursor..chunk_end]);
        output.metadata[cur_row].meaningful_extent = chunk_len;
        output.row_source_bytes[cur_row] = chunk_len;
        cursor = chunk_end;
        if cursor >= retained_count || cursor >= geometry_count {
            break;
        }
        logical_start = logical_start
            .checked_add(chunk_len)
            .ok_or(PreparationError::ArithmeticOverflow)?;
        logical_atom_start = logical_atom_start
            .checked_add(chunk_len)
            .ok_or(PreparationError::ArithmeticOverflow)?;
        cur_row = output.push_blank(
            row.metadata.logical_line_id,
            logical_start,
            logical_atom_start,
            true,
            false,
        )?;
    }
    Ok(first_live_row)
}

pub(super) fn pack_line<'a>(
    line: &LogicalLine<&'a Cell>,
    cols: usize,
    live_boundary: Option<u64>,
    producer_boundary: Option<ProducerLiveBoundary>,
    retained_cursors: &[CursorRetention],
    record_atoms: bool,
    output: &mut FlatProjectedRows<'a>,
) -> Result<PackedLine, PreparationError> {
    let mut logical_start = line.cell_start;
    let mut cur_row = output.push_blank(
        line.line_id,
        logical_start,
        line.atom_start.0,
        line.head_truncated,
        line.head_truncated,
    )?;
    let mut atoms = Vec::new();
    let mut atom_count = 0usize;
    let mut last_atom_generation: Option<u64> = None;
    let mut first_live_row: Option<usize> = None;

    // Only explicit, undecorated spaces at the *logical* end are disposable.
    let cursor_floor = cursor_retained_glyph_count(line, retained_cursors);
    let (geometry_count, retained_count) = line_extents(line, live_boundary, cursor_floor);
    let producer_atom_offset = live_boundary
        .filter(|&top| cursor_floor == 0 && line.generations.contains(&top))
        .and_then(|top| {
            if let Some(boundary) = producer_boundary
                && boundary.logical_line_id == line.line_id
            {
                line.glyphs[..geometry_count]
                    .iter()
                    .any(|logical| logical.atom_offset.0 >= boundary.atom_offset)
                    .then_some(boundary.atom_offset)
            } else if line.generations.iter().any(|&generation| generation < top) {
                line.glyphs[..geometry_count]
                    .iter()
                    .find(|logical| logical.source_span.generation >= top)
                    .map(|logical| logical.atom_offset.0)
            } else {
                None
            }
        });
    let rejoined_live = producer_atom_offset.and_then(|offset| {
        analyze_rejoined_live_suffix(&line.glyphs, retained_count, geometry_count, offset, cols)
    });
    if record_atoms {
        atoms
            .try_reserve_exact(retained_count)
            .map_err(|_| PreparationError::AllocationFailed)?;
    }

    let slice = &line.glyphs[..retained_count];
    let mut cursor = 0usize;
    while cursor < slice.len() {
        let logical = &slice[cursor];
        let expected_offset = line
            .atom_start
            .0
            .checked_add(atom_count)
            .ok_or(PreparationError::ArithmeticOverflow)?;
        if logical.atom_offset.0 != expected_offset {
            return Err(PreparationError::Invariant(
                "non-monotonic logical atom offset",
            ));
        }
        let glyph = &logical.glyph;
        validate_glyph(glyph)?;
        let width = usize::from(glyph.width);
        let used = output.metadata[cur_row].meaningful_extent;
        let remaining = cols
            .checked_sub(used)
            .ok_or(PreparationError::ArithmeticOverflow)?;
        let starts_live_viewport = rejoined_live.is_none()
            && live_boundary.is_some_and(|top| {
                logical.source_span.generation == top
                    && last_atom_generation.is_some_and(|prev| prev < top)
            });
        // Keep trailing styles only while they fit. Never wrap just to paint
        // a suffix ConPTY excludes from its cooked-input resize geometry.
        // A history/live boundary still starts a distinct producer row.
        if atom_count >= geometry_count && width > remaining && !starts_live_viewport {
            break;
        }
        if width > remaining || starts_live_viewport {
            logical_start = logical_start
                .checked_add(used)
                .ok_or(PreparationError::ArithmeticOverflow)?;
            cur_row = output.push_blank(
                line.line_id,
                logical_start,
                logical.atom_offset.0,
                true,
                false,
            )?;
        }
        if first_live_row.is_none()
            && live_boundary.is_some_and(|top| logical.source_span.generation >= top)
        {
            first_live_row = Some(cur_row);
        }

        // Only ordinary single-column scalars participate. The run ends at a
        // source-row boundary (hence never crosses the ConPTY live boundary),
        // a target edge, or a complex glyph. Cursor-bearing lines stay scalar.
        if cursor_floor == 0 && is_simple_glyph(glyph) {
            let col = output.metadata[cur_row].meaningful_extent;
            let max_run = (cols - col).min(slice.len() - cursor);
            let mut run_len = 1usize;
            while run_len < max_run {
                let next = &slice[cursor + run_len];
                if next.source_span.generation != logical.source_span.generation
                    || !is_simple_glyph(&next.glyph)
                {
                    break;
                }
                run_len += 1;
            }
            // Prove the largest offset once before the unchecked inner additions.
            expected_offset
                .checked_add(run_len - 1)
                .ok_or(PreparationError::ArithmeticOverflow)?;
            output.try_reserve_cells(run_len)?;
            for (index, next) in slice[cursor..cursor + run_len].iter().enumerate() {
                if next.atom_offset.0 != expected_offset + index {
                    return Err(PreparationError::Invariant(
                        "non-monotonic logical atom offset",
                    ));
                }
                output.cells.push(ProjectedCell::Source(next.glyph.cell));
                output.cell_state.push(next.glyph.cell_state);
                if record_atoms {
                    atoms.push(ReflowedAtom {
                        atom_offset: next.atom_offset,
                        source_span: next.source_span,
                        position: ReflowPosition {
                            row: cur_row,
                            col: col + index,
                        },
                        end_col: col + index,
                    });
                }
            }
            output.metadata[cur_row].meaningful_extent = col + run_len;
            output.row_source_bytes[cur_row] += run_len;
            atom_count += run_len;
            last_atom_generation = Some(logical.source_span.generation);
            cursor += run_len;
            continue;
        }

        let col = output.metadata[cur_row].meaningful_extent;
        output.try_reserve_cells(width)?;
        output.cells.push(ProjectedCell::Source(logical.glyph.cell));
        output.cell_state.push(glyph.cell_state);
        if width == 2 {
            output.cells.push(ProjectedCell::Continuation(glyph.cell));
            output.cell_state.push(
                glyph
                    .continuation_state
                    .ok_or(PreparationError::Invariant("wide glyph provenance missing"))?,
            );
        }
        output.metadata[cur_row].meaningful_extent = col
            .checked_add(width)
            .ok_or(PreparationError::ArithmeticOverflow)?;
        output.row_source_bytes[cur_row] += glyph.cell.source_bytes();
        if record_atoms {
            atoms.push(ReflowedAtom {
                atom_offset: logical.atom_offset,
                source_span: logical.source_span,
                position: ReflowPosition { row: cur_row, col },
                end_col: col + width - 1,
            });
        }
        atom_count += 1;
        last_atom_generation = Some(logical.source_span.generation);
        cursor += 1;
    }

    Ok(PackedLine {
        atoms,
        rejoined_live,
        first_live_row,
        atom_count,
    })
}

/// ASCII gives a cheap, exact width proof; style is copied without reinterpreting
/// it. Complex text, protected cells and hyperlink identities stay on the scalar
/// path. Also retain the scalar validator's blank-provenance check.
fn is_simple_glyph<C: Borrow<Cell>>(glyph: &LogicalGlyph<C>) -> bool {
    let cell = glyph.cell.borrow();
    glyph.width == 1
        && cell.width == 1
        && cell.ch.is_ascii()
        && !cell.wide_continuation
        && !cell.isolated_mark
        && cell.suffix().is_empty()
        && !cell.protected
        && cell.hyperlink().is_none()
}

pub(super) fn validate_glyph<C: Borrow<Cell>>(
    glyph: &LogicalGlyph<C>,
) -> Result<(), PreparationError> {
    let cell = glyph.cell.borrow();
    if !matches!(glyph.width, 1 | 2) {
        return Err(PreparationError::Invariant("unsupported glyph width"));
    }
    if glyph.width != cell.grid_width() {
        return Err(PreparationError::Invariant(
            "glyph width disagrees with payload",
        ));
    }
    Ok(())
}
