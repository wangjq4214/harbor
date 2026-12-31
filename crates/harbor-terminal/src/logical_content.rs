//! Shared interpretation of retained physical rows as logical terminal content.

use std::fmt;

use crate::model::{SelectionBounds, SelectionMode};
use crate::normal_buf::{CellState, LogicalLineId, NormalBuf, RetainedRow};
use crate::screen::Cell;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct LogicalAtomOffset(pub usize);

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct SourceSpan {
    pub(crate) generation: u64,
    pub(crate) start_col: usize,
    pub(crate) end_col: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct LogicalGlyph<C = Cell> {
    pub(crate) cell: C,
    pub(crate) width: u8,
    pub(crate) cell_state: CellState,
    pub(crate) continuation_state: Option<CellState>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct LogicalLineGlyph<C = Cell> {
    pub(crate) atom_offset: LogicalAtomOffset,
    pub(crate) source_span: SourceSpan,
    pub(crate) glyph: LogicalGlyph<C>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct LogicalLine<C = Cell> {
    pub(crate) line_id: LogicalLineId,
    pub(crate) head_truncated: bool,
    pub(crate) atom_start: LogicalAtomOffset,
    pub(crate) cell_start: usize,
    pub(crate) generations: Vec<u64>,
    pub(crate) glyphs: Vec<LogicalLineGlyph<C>>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) enum LogicalAtom<C = Cell> {
    Glyph {
        line_id: LogicalLineId,
        atom_offset: LogicalAtomOffset,
        source_span: SourceSpan,
        glyph: LogicalGlyph<C>,
    },
    HardBreak {
        after_generation: u64,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum DecodeErrorKind {
    OrphanWideContinuation,
    MissingWideContinuation,
    InconsistentSoftWrap,
    InconsistentLogicalLine,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct DecodeError {
    pub(crate) generation: u64,
    pub(crate) column: usize,
    pub(crate) kind: DecodeErrorKind,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "logical content decode failed at generation {}, column {}: {:?}",
            self.generation, self.column, self.kind
        )
    }
}

/// Visit borrowed content when only positions/metadata are needed.
pub(crate) fn visit<'a>(
    normal: &'a NormalBuf,
    emit: impl FnMut(LogicalAtom<&'a Cell>) -> Result<(), DecodeError>,
) -> Result<(), DecodeError> {
    visit_active(
        normal,
        normal.scroll_count() + normal.rows(),
        |cell| cell,
        emit,
    )
}

#[cfg(test)]
pub(crate) fn decode(normal: &NormalBuf) -> Result<Vec<LogicalAtom>, DecodeError> {
    decode_active(normal, normal.scroll_count() + normal.rows())
}

#[cfg(test)]
pub(crate) fn decode_active(
    normal: &NormalBuf,
    active_count: usize,
) -> Result<Vec<LogicalAtom>, DecodeError> {
    let mut atoms = Vec::new();
    visit_active(normal, active_count, Cell::clone, |atom| {
        atoms.push(atom);
        Ok(())
    })?;
    Ok(atoms)
}

/// Share interpretation/validation between owned reads and borrowed reflow.
/// Only the caller that needs owned payloads clones cells.
fn visit_active<'a, C>(
    normal: &'a NormalBuf,
    active_count: usize,
    mut map_cell: impl FnMut(&'a Cell) -> C,
    mut emit: impl FnMut(LogicalAtom<C>) -> Result<(), DecodeError>,
) -> Result<(), DecodeError> {
    let mut previous: Option<RetainedRow<'_>> = None;
    let mut atom_offset = 0usize;

    for row in normal.retained_rows_bounded(active_count) {
        if let Some(prior) = previous {
            if row.metadata.soft_wrapped {
                let expected_start = prior
                    .metadata
                    .logical_start
                    .checked_add(prior.metadata.meaningful_extent);
                if row.metadata.logical_line_id != prior.metadata.logical_line_id
                    || expected_start != Some(row.metadata.logical_start)
                    || row.metadata.logical_atom_start != atom_offset
                {
                    return Err(DecodeError {
                        generation: row.generation,
                        column: 0,
                        kind: DecodeErrorKind::InconsistentSoftWrap,
                    });
                }
            } else {
                emit(LogicalAtom::HardBreak {
                    after_generation: prior.generation,
                })?;
                atom_offset = row.metadata.logical_atom_start;
            }
        } else {
            if row.metadata.soft_wrapped && !row.metadata.head_truncated {
                return Err(DecodeError {
                    generation: row.generation,
                    column: 0,
                    kind: DecodeErrorKind::InconsistentSoftWrap,
                });
            }
            atom_offset = row.metadata.logical_atom_start;
        }

        decode_row(row, &mut atom_offset, &mut map_cell, &mut emit)?;
        previous = Some(row);
    }

    Ok(())
}

/// Shared validation/width for one retained text unit, without copying its suffix.
pub(crate) fn row_glyph_width(row: RetainedRow<'_>, col: usize) -> Result<u8, DecodeError> {
    let extent = row.metadata.meaningful_extent.min(row.cells.len());
    let cell = &row.cells[col];
    let width = cell.grid_width();
    let kind = if cell.wide_continuation {
        Some(DecodeErrorKind::OrphanWideContinuation)
    } else if width == 2 && (col + 1 >= extent || !row.cells[col + 1].wide_continuation) {
        Some(DecodeErrorKind::MissingWideContinuation)
    } else {
        None
    };
    if let Some(kind) = kind {
        return Err(DecodeError {
            generation: row.generation,
            column: col,
            kind,
        });
    }
    Ok(if width == 2 { 2 } else { 1 })
}
fn decode_row<'a, C>(
    row: RetainedRow<'a>,
    atom_offset: &mut usize,
    map_cell: &mut impl FnMut(&'a Cell) -> C,
    emit: &mut impl FnMut(LogicalAtom<C>) -> Result<(), DecodeError>,
) -> Result<(), DecodeError> {
    let extent = row.metadata.meaningful_extent.min(row.cells.len());
    let mut col = 0;
    while col < extent {
        let width = row_glyph_width(row, col)?;
        let cell = &row.cells[col];
        emit(LogicalAtom::Glyph {
            line_id: row.metadata.logical_line_id,
            atom_offset: LogicalAtomOffset(*atom_offset),
            source_span: SourceSpan {
                generation: row.generation,
                start_col: col,
                end_col: col + usize::from(width - 1),
            },
            glyph: LogicalGlyph {
                cell: map_cell(cell),
                width,
                cell_state: row.cell_state[col],
                continuation_state: (width == 2).then(|| row.cell_state[col + 1]),
            },
        })?;
        *atom_offset += 1;
        col += usize::from(width);
    }
    Ok(())
}
#[cfg(test)]
pub(crate) fn decode_lines(normal: &NormalBuf) -> Result<Vec<LogicalLine>, DecodeError> {
    decode_lines_active(normal, normal.scroll_count() + normal.rows())
}

#[cfg(test)]
pub(crate) fn decode_lines_active(
    normal: &NormalBuf,
    active_count: usize,
) -> Result<Vec<LogicalLine>, DecodeError> {
    decode_lines_with(normal, active_count, Cell::clone)
}

/// Reflow borrows payloads until final materialization into independent storage.
#[cfg(test)]
pub(crate) fn project_lines_active(
    normal: &NormalBuf,
    active_count: usize,
) -> Result<Vec<LogicalLine<&Cell>>, DecodeError> {
    decode_lines_with(normal, active_count, |cell| cell)
}

/// Borrowed item emitted by [`visit_lines_or_simple_rows_active`].
pub(crate) enum DecodedItem<'line, 'buf> {
    SimpleAsciiRow(RetainedRow<'buf>),
    Line(&'line mut LogicalLine<&'buf Cell>),
}

/// True when a row contains only ordinary single-width ASCII cells with no
/// cold metadata, continuations, isolated marks, or protection flags.
#[inline]
pub(crate) fn is_simple_ascii_row(row: RetainedRow<'_>) -> bool {
    let ext = row.metadata.meaningful_extent;
    if ext > row.cells.len() {
        return false;
    }
    row.cells[..ext].iter().all(|cell| {
        cell.width == 1
            && cell.ch.is_ascii()
            && !cell.wide_continuation
            && !cell.isolated_mark
            && cell.extra.is_none()
            && !cell.protected
    })
}

/// Streams single-row unwrapped simple ASCII rows directly without building
/// `LogicalLineGlyph` entries, falling back to the reusable `LogicalLine`
/// scratch buffer for wrapped or complex lines.
pub(crate) fn visit_lines_or_simple_rows_active<'a, E>(
    normal: &'a NormalBuf,
    active_count: usize,
    mut on_item: impl FnMut(DecodedItem<'_, 'a>) -> Result<(), E>,
) -> Result<(), E>
where
    E: From<DecodeError>,
{
    let mut previous: Option<RetainedRow<'_>> = None;
    let mut atom_offset = 0usize;
    let mut line = LogicalLine {
        line_id: LogicalLineId(0),
        head_truncated: false,
        atom_start: LogicalAtomOffset(0),
        cell_start: 0,
        generations: Vec::with_capacity(4),
        glyphs: Vec::with_capacity(normal.cols()),
    };

    let mut rows = normal.retained_rows_bounded(active_count).peekable();
    while let Some(row) = rows.next() {
        let next_wrapped = rows.peek().is_some_and(|next| next.metadata.soft_wrapped);
        if previous.is_none()
            && !row.metadata.soft_wrapped
            && !row.metadata.head_truncated
            && !next_wrapped
            && is_simple_ascii_row(row)
        {
            on_item(DecodedItem::SimpleAsciiRow(row))?;
            continue;
        }
        if let Some(prior) = previous {
            if row.metadata.soft_wrapped {
                let expected_start = prior
                    .metadata
                    .logical_start
                    .checked_add(prior.metadata.meaningful_extent);
                if row.metadata.logical_line_id != prior.metadata.logical_line_id
                    || expected_start != Some(row.metadata.logical_start)
                    || row.metadata.logical_atom_start != atom_offset
                {
                    return Err(DecodeError {
                        generation: row.generation,
                        column: 0,
                        kind: DecodeErrorKind::InconsistentSoftWrap,
                    }
                    .into());
                }
                line.head_truncated |= row.metadata.head_truncated;
                line.generations.push(row.generation);
            } else {
                on_item(DecodedItem::Line(&mut line))?;
                line.generations.clear();
                line.glyphs.clear();
                if !row.metadata.head_truncated && !next_wrapped && is_simple_ascii_row(row) {
                    previous = None;
                    on_item(DecodedItem::SimpleAsciiRow(row))?;
                    continue;
                }
                line.line_id = row.metadata.logical_line_id;
                line.head_truncated = row.metadata.head_truncated;
                line.atom_start = LogicalAtomOffset(row.metadata.logical_atom_start);
                line.cell_start = row.metadata.logical_start;
                line.generations.push(row.generation);
                atom_offset = row.metadata.logical_atom_start;
            }
        } else {
            if row.metadata.soft_wrapped && !row.metadata.head_truncated {
                return Err(DecodeError {
                    generation: row.generation,
                    column: 0,
                    kind: DecodeErrorKind::InconsistentSoftWrap,
                }
                .into());
            }
            line.line_id = row.metadata.logical_line_id;
            line.head_truncated = row.metadata.head_truncated;
            line.atom_start = LogicalAtomOffset(row.metadata.logical_atom_start);
            line.cell_start = row.metadata.logical_start;
            line.generations.push(row.generation);
            atom_offset = row.metadata.logical_atom_start;
        }

        decode_row(row, &mut atom_offset, &mut |cell| cell, &mut |atom| {
            if let LogicalAtom::Glyph {
                line_id,
                atom_offset,
                source_span,
                glyph,
            } = atom
            {
                let expected_offset = line.atom_start.0.checked_add(line.glyphs.len());
                if line.line_id != line_id || expected_offset != Some(atom_offset.0) {
                    return Err(DecodeError {
                        generation: source_span.generation,
                        column: source_span.start_col,
                        kind: DecodeErrorKind::InconsistentLogicalLine,
                    });
                }
                line.glyphs.push(LogicalLineGlyph {
                    atom_offset,
                    source_span,
                    glyph,
                });
            }
            Ok(())
        })?;
        previous = Some(row);
    }

    if previous.is_some() {
        on_item(DecodedItem::Line(&mut line))?;
    }

    Ok(())
}

/// Streams borrowed logical lines one at a time using a single reusable scratch buffer.
#[cfg(test)]
#[allow(dead_code)]
pub(crate) fn visit_lines_active<'a, E>(
    normal: &'a NormalBuf,
    active_count: usize,
    mut on_line: impl FnMut(&mut LogicalLine<&'a Cell>) -> Result<(), E>,
) -> Result<(), E>
where
    E: From<DecodeError>,
{
    let mut previous: Option<RetainedRow<'_>> = None;
    let mut atom_offset = 0usize;
    let mut line = LogicalLine {
        line_id: LogicalLineId(0),
        head_truncated: false,
        atom_start: LogicalAtomOffset(0),
        cell_start: 0,
        generations: Vec::with_capacity(4),
        glyphs: Vec::with_capacity(normal.cols()),
    };

    for row in normal.retained_rows_bounded(active_count) {
        if let Some(prior) = previous {
            if row.metadata.soft_wrapped {
                let expected_start = prior
                    .metadata
                    .logical_start
                    .checked_add(prior.metadata.meaningful_extent);
                if row.metadata.logical_line_id != prior.metadata.logical_line_id
                    || expected_start != Some(row.metadata.logical_start)
                    || row.metadata.logical_atom_start != atom_offset
                {
                    return Err(DecodeError {
                        generation: row.generation,
                        column: 0,
                        kind: DecodeErrorKind::InconsistentSoftWrap,
                    }
                    .into());
                }
                line.head_truncated |= row.metadata.head_truncated;
                line.generations.push(row.generation);
            } else {
                on_line(&mut line)?;
                line.generations.clear();
                line.glyphs.clear();
                line.line_id = row.metadata.logical_line_id;
                line.head_truncated = row.metadata.head_truncated;
                line.atom_start = LogicalAtomOffset(row.metadata.logical_atom_start);
                line.cell_start = row.metadata.logical_start;
                line.generations.push(row.generation);
                atom_offset = row.metadata.logical_atom_start;
            }
        } else {
            if row.metadata.soft_wrapped && !row.metadata.head_truncated {
                return Err(DecodeError {
                    generation: row.generation,
                    column: 0,
                    kind: DecodeErrorKind::InconsistentSoftWrap,
                }
                .into());
            }
            line.line_id = row.metadata.logical_line_id;
            line.head_truncated = row.metadata.head_truncated;
            line.atom_start = LogicalAtomOffset(row.metadata.logical_atom_start);
            line.cell_start = row.metadata.logical_start;
            line.generations.push(row.generation);
            atom_offset = row.metadata.logical_atom_start;
        }

        decode_row(row, &mut atom_offset, &mut |cell| cell, &mut |atom| {
            if let LogicalAtom::Glyph {
                line_id,
                atom_offset,
                source_span,
                glyph,
            } = atom
            {
                let expected_offset = line.atom_start.0.checked_add(line.glyphs.len());
                if line.line_id != line_id || expected_offset != Some(atom_offset.0) {
                    return Err(DecodeError {
                        generation: source_span.generation,
                        column: source_span.start_col,
                        kind: DecodeErrorKind::InconsistentLogicalLine,
                    });
                }
                line.glyphs.push(LogicalLineGlyph {
                    atom_offset,
                    source_span,
                    glyph,
                });
            }
            Ok(())
        })?;
        previous = Some(row);
    }

    if previous.is_some() {
        on_line(&mut line)?;
    }

    Ok(())
}

#[cfg(test)]
fn decode_lines_with<'a, C>(
    normal: &'a NormalBuf,
    active_count: usize,
    map_cell: impl FnMut(&'a Cell) -> C,
) -> Result<Vec<LogicalLine<C>>, DecodeError> {
    let last_generation = normal
        .retained_rows_bounded(active_count)
        .last()
        .map_or(0, |row| row.generation);
    let mut lines = Vec::new();

    for (index, row) in normal.retained_rows_bounded(active_count).enumerate() {
        if index == 0 || !row.metadata.soft_wrapped {
            lines.push(LogicalLine {
                line_id: row.metadata.logical_line_id,
                head_truncated: row.metadata.head_truncated,
                atom_start: LogicalAtomOffset(row.metadata.logical_atom_start),
                cell_start: row.metadata.logical_start,
                generations: vec![row.generation],
                glyphs: Vec::new(),
            });
        } else if let Some(line) = lines.last_mut() {
            line.head_truncated |= row.metadata.head_truncated;
            line.generations.push(row.generation);
        }
    }

    let mut line_index = 0usize;
    visit_active(normal, active_count, map_cell, |atom| {
        match atom {
            LogicalAtom::HardBreak { after_generation } => {
                line_index = line_index.checked_add(1).ok_or(DecodeError {
                    generation: after_generation,
                    column: 0,
                    kind: DecodeErrorKind::InconsistentLogicalLine,
                })?;
                if line_index >= lines.len() {
                    return Err(DecodeError {
                        generation: after_generation,
                        column: 0,
                        kind: DecodeErrorKind::InconsistentLogicalLine,
                    });
                }
            }
            LogicalAtom::Glyph {
                line_id,
                atom_offset,
                source_span,
                glyph,
            } => {
                let Some(line) = lines.get_mut(line_index) else {
                    return Err(DecodeError {
                        generation: source_span.generation,
                        column: source_span.start_col,
                        kind: DecodeErrorKind::InconsistentLogicalLine,
                    });
                };
                let expected_offset = line.atom_start.0.checked_add(line.glyphs.len());
                if line.line_id != line_id || expected_offset != Some(atom_offset.0) {
                    return Err(DecodeError {
                        generation: source_span.generation,
                        column: source_span.start_col,
                        kind: DecodeErrorKind::InconsistentLogicalLine,
                    });
                }
                line.glyphs.push(LogicalLineGlyph {
                    atom_offset,
                    source_span,
                    glyph,
                });
            }
        }
        Ok(())
    })?;

    if !lines.is_empty() && line_index + 1 != lines.len() {
        return Err(DecodeError {
            generation: last_generation,
            column: 0,
            kind: DecodeErrorKind::InconsistentLogicalLine,
        });
    }

    Ok(lines)
}

pub(crate) fn selected_text(
    normal: &NormalBuf,
    bounds: SelectionBounds,
) -> Result<String, DecodeError> {
    if bounds.mode == SelectionMode::Block {
        return selected_block_text(normal, bounds);
    }
    if (bounds.start_row, bounds.start_col) > (bounds.end_row, bounds.end_col) {
        return Ok(String::new());
    }

    let retained_count = normal.scroll_count() + normal.rows();
    let first_generation = normal.history_start();
    let last_generation = first_generation + retained_count as u64 - 1;
    let selected_start = bounds.start_row.max(first_generation);
    let selected_end = bounds.end_row.min(last_generation);
    if selected_start > selected_end {
        return Ok(String::new());
    }

    let mut text = String::new();
    let last_col = normal.cols().saturating_sub(1);
    // Visit the complete stream: corruption outside the selection must still fail.
    visit(normal, |atom| {
        match atom {
            LogicalAtom::Glyph {
                source_span, glyph, ..
            } if source_span.generation >= selected_start
                && source_span.generation <= selected_end =>
            {
                let start_col = if source_span.generation == bounds.start_row {
                    bounds.start_col
                } else {
                    0
                };
                let end_col = if source_span.generation == bounds.end_row {
                    bounds.end_col.min(last_col)
                } else {
                    last_col
                };
                if source_span.start_col >= start_col && source_span.start_col <= end_col {
                    text.push_str(&glyph.cell.raw_text());
                }
            }
            LogicalAtom::HardBreak { after_generation }
                if after_generation >= selected_start && after_generation < selected_end =>
            {
                text.push('\n');
            }
            _ => {}
        }
        Ok(())
    })?;
    Ok(text)
}

fn selected_block_text(normal: &NormalBuf, bounds: SelectionBounds) -> Result<String, DecodeError> {
    if bounds.start_row > bounds.end_row || bounds.start_col > bounds.end_col {
        return Ok(String::new());
    }

    let retained_count = normal.scroll_count() + normal.rows();
    if retained_count == 0 {
        visit(normal, |_| Ok(()))?;
        return Ok(String::new());
    }
    let first_generation = normal.history_start();
    let last_generation = first_generation + retained_count as u64 - 1;
    let selected_start = bounds.start_row.max(first_generation);
    let selected_end = bounds.end_row.min(last_generation);
    let last_col = normal.cols().saturating_sub(1);
    let left_col = bounds.start_col;
    let right_col = bounds.end_col.min(last_col);
    if selected_start > selected_end || left_col > right_col {
        // Visit the complete stream: corruption outside the selection must still fail.
        visit(normal, |_| Ok(()))?;
        return Ok(String::new());
    }

    let mut row_texts = vec![String::new(); (selected_end - selected_start + 1) as usize];
    // Visit the complete stream: corruption outside the selection must still fail.
    visit(normal, |atom| {
        if let LogicalAtom::Glyph {
            source_span, glyph, ..
        } = atom
            && source_span.generation >= selected_start
            && source_span.generation <= selected_end
            && source_span.start_col >= left_col
            && source_span.start_col <= right_col
        {
            row_texts[(source_span.generation - selected_start) as usize]
                .push_str(&glyph.cell.raw_text());
        }
        Ok(())
    })?;

    let mut text = String::new();
    for (idx, row) in row_texts.iter().enumerate() {
        if idx > 0 {
            text.push('\n');
        }
        text.push_str(row.trim_end_matches(' '));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use std::num::NonZeroU32;

    use harbor_config::Color;

    use super::*;
    use crate::model::{CellAttrs, HyperlinkId};

    #[test]
    fn selection_validates_corruption_outside_bounds_without_partial_success() {
        for invalid_row in [0, 2] {
            let mut normal = NormalBuf::new(3, 4);
            normal.write_meaningful_cell(
                1,
                0,
                Cell {
                    ch: 'x',
                    ..Cell::default()
                },
            );
            normal.write_meaningful_cell(
                invalid_row,
                0,
                Cell {
                    ch: '界',
                    ..Cell::default()
                },
            );
            let bounds = SelectionBounds {
                start_row: 1,
                start_col: 0,
                end_row: 1,
                end_col: 3,
                mode: crate::model::SelectionMode::Linear,
            };
            assert_eq!(
                selected_text(&normal, bounds).unwrap_err(),
                DecodeError {
                    generation: invalid_row as u64,
                    column: 0,
                    kind: DecodeErrorKind::MissingWideContinuation,
                }
            );
            let empty = SelectionBounds {
                start_row: 8,
                end_row: 9,
                ..bounds
            };
            assert_eq!(selected_text(&normal, empty).unwrap(), "");
        }
    }

    #[test]
    fn selection_preserves_suffix_spaces_and_soft_wrap_without_owned_decode() {
        let mut normal = NormalBuf::new(2, 4);
        let mut cell = Cell {
            ch: 'a',
            ..Cell::default()
        };
        cell.set_suffix("\u{301}".into());
        normal.write_meaningful_cell(0, 0, cell);
        normal.write_meaningful_cell(0, 1, Cell::default());
        let source = normal.live_row_metadata(0);
        normal.write_meaningful_cell(
            1,
            0,
            Cell {
                ch: 'b',
                ..Cell::default()
            },
        );
        normal.continue_logical_line(1, source, normal.live_row_logical_atom_count(0));
        let bounds = SelectionBounds {
            start_row: 0,
            start_col: 0,
            end_row: 1,
            end_col: 3,
            mode: crate::model::SelectionMode::Linear,
        };
        assert_eq!(selected_text(&normal, bounds).unwrap(), "a\u{301} b");
    }

    #[test]
    fn bounded_line_decode_handles_empty_prefix_and_later_invalid_rows() {
        let mut normal = NormalBuf::new(2, 4);
        normal.write_meaningful_cell(
            0,
            0,
            Cell {
                ch: 'x',
                ..Cell::default()
            },
        );
        normal.write_meaningful_cell(
            1,
            0,
            Cell {
                ch: '界',
                ..Cell::default()
            },
        );

        assert!(decode_lines_active(&normal, 0).unwrap().is_empty());
        let prefix = decode_lines_active(&normal, 1).unwrap();
        assert_eq!(prefix.len(), 1);
        assert_eq!(prefix[0].generations, [0]);
        assert_eq!(prefix[0].glyphs[0].glyph.cell.ch, 'x');
        assert_eq!(
            decode_lines_active(&normal, 2).unwrap_err(),
            DecodeError {
                generation: 1,
                column: 0,
                kind: DecodeErrorKind::MissingWideContinuation,
            }
        );
    }

    #[test]
    fn decode_preserves_payload_offsets_and_soft_wrapped_identity() {
        let mut normal = NormalBuf::new(2, 4);
        let mut attrs = CellAttrs::default();
        attrs.set(CellAttrs::BOLD);
        let hyperlink = HyperlinkId::from_nonzero(NonZeroU32::new(7).unwrap());
        let mut styled = Cell {
            ch: 'A',
            fg: Color::Named(1),
            attrs,
            protected: true,
            ..Cell::default()
        };
        styled.set_hyperlink(Some(hyperlink));
        normal.write_meaningful_cell(0, 0, styled.clone());
        normal.write_meaningful_cell(0, 1, Cell::default());
        let source = normal.live_row_metadata(0);
        normal.write_meaningful_cell(
            1,
            0,
            Cell {
                ch: '界',
                ..Cell::default()
            },
        );
        normal.write_meaningful_cell(
            1,
            1,
            Cell {
                wide_continuation: true,
                ..Cell::default()
            },
        );
        normal.continue_logical_line(1, source, normal.live_row_logical_atom_count(0));

        let atoms = decode(&normal).unwrap();

        assert_eq!(atoms.len(), 3);
        let LogicalAtom::Glyph {
            line_id,
            atom_offset,
            source_span,
            glyph,
        } = atoms[0].clone()
        else {
            panic!("expected glyph");
        };
        assert_eq!(line_id, source.logical_line_id);
        assert_eq!(atom_offset, LogicalAtomOffset(0));
        assert_eq!(
            source_span,
            SourceSpan {
                generation: 0,
                start_col: 0,
                end_col: 0,
            }
        );
        assert_eq!(glyph.cell, styled);
        assert_eq!(glyph.width, 1);

        let LogicalAtom::Glyph {
            atom_offset, glyph, ..
        } = atoms[1].clone()
        else {
            panic!("expected blank glyph");
        };
        assert_eq!(atom_offset, LogicalAtomOffset(1));
        assert_eq!(glyph.cell.ch, ' ');
        assert!(glyph.cell_state.is_meaningful());

        let LogicalAtom::Glyph {
            line_id,
            atom_offset,
            source_span,
            glyph,
        } = atoms[2].clone()
        else {
            panic!("expected wide glyph");
        };
        assert_eq!(line_id, source.logical_line_id);
        assert_eq!(atom_offset, LogicalAtomOffset(2));
        assert_eq!(
            source_span,
            SourceSpan {
                generation: 1,
                start_col: 0,
                end_col: 1,
            }
        );
        assert_eq!(glyph.cell.ch, '界');
        assert!(!glyph.cell.wide_continuation);
        assert_eq!(glyph.width, 2);
    }

    #[test]
    fn decode_emits_hard_breaks_for_consecutive_empty_rows() {
        let normal = NormalBuf::new(3, 2);

        assert_eq!(
            decode(&normal).unwrap(),
            vec![
                LogicalAtom::HardBreak {
                    after_generation: 0
                },
                LogicalAtom::HardBreak {
                    after_generation: 1
                },
            ]
        );
    }

    #[test]
    fn decode_rejects_wide_corruption_and_inconsistent_soft_wraps() {
        let mut orphan = NormalBuf::new(1, 2);
        orphan.write_meaningful_cell(
            0,
            0,
            Cell {
                wide_continuation: true,
                ..Cell::default()
            },
        );
        assert_eq!(
            decode(&orphan).unwrap_err(),
            DecodeError {
                generation: 0,
                column: 0,
                kind: DecodeErrorKind::OrphanWideContinuation,
            }
        );

        let mut missing = NormalBuf::new(1, 2);
        missing.write_meaningful_cell(
            0,
            0,
            Cell {
                ch: '界',
                ..Cell::default()
            },
        );
        assert_eq!(
            decode(&missing).unwrap_err().kind,
            DecodeErrorKind::MissingWideContinuation
        );

        let mut inconsistent = NormalBuf::new(2, 2);
        inconsistent.set_wrapped(1, true);
        assert_eq!(
            decode(&inconsistent).unwrap_err().kind,
            DecodeErrorKind::InconsistentSoftWrap
        );
    }

    #[test]
    fn selection_allocations_do_not_clone_unselected_suffix_payloads() {
        use crate::primary_reflow::allocation_probe::measure;
        let mut costs = Vec::new();
        for suffix in ["", "\u{301}".repeat(128).as_str()] {
            let mut normal = NormalBuf::new(2, 4);
            normal.write_meaningful_cell(
                0,
                0,
                Cell {
                    ch: 'x',
                    ..Cell::default()
                },
            );
            let mut cell = Cell {
                ch: 'a',
                ..Cell::default()
            };
            cell.set_suffix(suffix.into());
            normal.write_meaningful_cell(1, 0, cell);
            let bounds = SelectionBounds {
                start_row: 0,
                start_col: 0,
                end_row: 0,
                end_col: 0,
                mode: crate::model::SelectionMode::Linear,
            };
            let (text, stats) = measure(|| selected_text(&normal, bounds).unwrap());
            assert_eq!(text, "x");
            costs.push((stats.calls, stats.allocated_bytes));
        }
        assert_eq!(costs[0], costs[1]);
    }

    #[test]
    fn decode_preserves_absolute_atom_offsets_for_truncated_mixed_width_suffix() {
        let mut normal = NormalBuf::new(2, 4);
        normal.write_meaningful_cell(
            0,
            0,
            Cell {
                ch: '界',
                ..Cell::default()
            },
        );
        normal.write_meaningful_cell(
            0,
            1,
            Cell {
                wide_continuation: true,
                ..Cell::default()
            },
        );
        normal.write_meaningful_cell(
            0,
            2,
            Cell {
                ch: 'x',
                ..Cell::default()
            },
        );
        normal.set_wrapped(0, true);
        normal.set_head_truncated(0, true);
        normal.set_logical_starts(0, 5, 3);
        let source = normal.live_row_metadata(0);
        normal.write_meaningful_cell(
            1,
            0,
            Cell {
                ch: 'y',
                ..Cell::default()
            },
        );
        normal.continue_logical_line(1, source, normal.live_row_logical_atom_count(0));

        let line = decode_lines(&normal).unwrap().pop().unwrap();
        assert!(line.head_truncated);
        assert_eq!(line.atom_start, LogicalAtomOffset(3));
        assert_eq!(line.cell_start, 5);
        assert_eq!(
            line.glyphs
                .iter()
                .map(|glyph| glyph.atom_offset)
                .collect::<Vec<_>>(),
            vec![
                LogicalAtomOffset(3),
                LogicalAtomOffset(4),
                LogicalAtomOffset(5)
            ]
        );
        assert_eq!(normal.live_row_metadata(1).logical_atom_start, 5);
    }
    #[test]
    fn physical_selection_uses_wide_lead_and_preserves_empty_line_count() {
        let mut normal = NormalBuf::new(3, 3);
        normal.write_meaningful_cell(
            0,
            0,
            Cell {
                ch: '界',
                ..Cell::default()
            },
        );
        normal.write_meaningful_cell(
            0,
            1,
            Cell {
                wide_continuation: true,
                ..Cell::default()
            },
        );

        let lead_only = SelectionBounds {
            start_row: 0,
            start_col: 0,
            end_row: 0,
            end_col: 0,
            mode: crate::model::SelectionMode::Linear,
        };
        let continuation_only = SelectionBounds {
            start_row: 0,
            start_col: 1,
            end_row: 0,
            end_col: 1,
            mode: crate::model::SelectionMode::Linear,
        };
        let all_rows = SelectionBounds {
            start_row: 0,
            start_col: 0,
            end_row: 2,
            end_col: 2,
            mode: crate::model::SelectionMode::Linear,
        };

        assert_eq!(selected_text(&normal, lead_only).unwrap(), "界");
        assert_eq!(selected_text(&normal, continuation_only).unwrap(), "");
        assert_eq!(selected_text(&normal, all_rows).unwrap(), "界\n\n");
    }

    #[test]
    fn selected_text_decodes_generation_order_after_ring_eviction() {
        let mut normal = NormalBuf::new(3, 2);
        normal.write_meaningful_cell(
            1,
            0,
            Cell {
                ch: 'Z',
                ..Cell::default()
            },
        );
        for _ in 0..=normal.max_scrollback() {
            normal.scroll_up_full_screen(1, Cell::default());
        }
        let first = normal.history_start();

        let text = selected_text(
            &normal,
            SelectionBounds {
                start_row: first,
                start_col: 0,
                end_row: first,
                end_col: 1,
                mode: crate::model::SelectionMode::Linear,
            },
        )
        .unwrap();

        assert_eq!(first, 1);
        assert_eq!(text, "Z");
    }

    #[test]
    fn block_selected_text_preserves_internal_spaces_trims_trailing_and_splits_wrapped_rows() {
        let mut normal = NormalBuf::new(4, 10);
        // Row 0: "  a b     " (cols 0..=9)
        for (col, ch) in "  a b     ".chars().enumerate() {
            normal.write_meaningful_cell(
                0,
                col,
                Cell {
                    ch,
                    ..Cell::default()
                },
            );
        }
        // Row 1: short row "hi"
        for (col, ch) in "hi".chars().enumerate() {
            normal.write_meaningful_cell(
                1,
                col,
                Cell {
                    ch,
                    ..Cell::default()
                },
            );
        }
        // Row 2: soft-wrapped continuation of row 1 "0123456789"
        let source = normal.live_row_metadata(1);
        for (col, ch) in "0123456789".chars().enumerate() {
            normal.write_meaningful_cell(
                2,
                col,
                Cell {
                    ch,
                    ..Cell::default()
                },
            );
        }
        normal.continue_logical_line(2, source, normal.live_row_logical_atom_count(1));
        // Row 3: "  x   y   "
        for (col, ch) in "  x   y   ".chars().enumerate() {
            normal.write_meaningful_cell(
                3,
                col,
                Cell {
                    ch,
                    ..Cell::default()
                },
            );
        }

        let bounds = SelectionBounds::block(0, 1, 3, 6);
        assert_eq!(
            selected_text(&normal, bounds).unwrap(),
            " a b\ni\n123456\n x   y"
        );
    }

    #[test]
    fn block_selected_text_uses_lead_cell_inclusion_for_wide_chars_and_emoji() {
        let mut normal = NormalBuf::new(2, 6);
        // Row 0: "a界b😀" -> col0:'a', col1..=2:'界', col3:'b', col4..=5:'😀'
        normal.write_meaningful_cell(
            0,
            0,
            Cell {
                ch: 'a',
                ..Cell::default()
            },
        );
        normal.write_meaningful_cell(
            0,
            1,
            Cell {
                ch: '界',
                ..Cell::default()
            },
        );
        normal.write_meaningful_cell(
            0,
            2,
            Cell {
                wide_continuation: true,
                ..Cell::default()
            },
        );
        normal.write_meaningful_cell(
            0,
            3,
            Cell {
                ch: 'b',
                ..Cell::default()
            },
        );
        normal.write_meaningful_cell(
            0,
            4,
            Cell {
                ch: '😀',
                ..Cell::default()
            },
        );
        normal.write_meaningful_cell(
            0,
            5,
            Cell {
                wide_continuation: true,
                ..Cell::default()
            },
        );
        // Row 1: "012345"
        for (col, ch) in "012345".chars().enumerate() {
            normal.write_meaningful_cell(
                1,
                col,
                Cell {
                    ch,
                    ..Cell::default()
                },
            );
        }

        // Left edge cuts continuation of '界' (col 2): excluded.
        // Right edge hits lead of '😀' (col 4): included.
        let bounds = SelectionBounds::block(0, 2, 1, 4);
        assert_eq!(selected_text(&normal, bounds).unwrap(), "b😀\n234");
    }

    #[test]
    fn block_selection_validates_corruption_outside_bounds_without_partial_success() {
        let mut normal = NormalBuf::new(3, 4);
        normal.write_meaningful_cell(
            1,
            0,
            Cell {
                ch: 'x',
                ..Cell::default()
            },
        );
        normal.write_meaningful_cell(
            2,
            0,
            Cell {
                ch: '界',
                ..Cell::default()
            },
        );

        let bounds = SelectionBounds::block(0, 0, 1, 2);
        assert_eq!(
            selected_text(&normal, bounds).unwrap_err(),
            DecodeError {
                generation: 2,
                column: 0,
                kind: DecodeErrorKind::MissingWideContinuation,
            }
        );

        let out_of_range = SelectionBounds::block(8, 0, 9, 2);
        assert_eq!(
            selected_text(&normal, out_of_range).unwrap_err(),
            DecodeError {
                generation: 2,
                column: 0,
                kind: DecodeErrorKind::MissingWideContinuation,
            }
        );
    }
}
