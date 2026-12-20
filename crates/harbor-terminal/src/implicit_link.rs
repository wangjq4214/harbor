//! Visible-viewport implicit `http://` / `https://` URL detection.
//!
//! Strictly bounded to the provided [`TerminalSnapshot`] (including consecutive
//! visible soft-wrapped rows via [`TerminalSnapshot::wrapped`]). Never scans
//! scrollback history and never overrides explicit OSC 8 hyperlinks.

use crate::layout::RenderViewport;
use crate::model::{DirtyRange, HyperlinkId, TerminalSnapshot};

/// A bare `http://` or `https://` URL detected in the visible viewport.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ImplicitUrlMatch {
    /// Trimmed URL text joined across visible soft-wrapped rows.
    pub url: String,
    /// Per-row contiguous cell spans covered by this URL.
    pub spans: Vec<DirtyRange>,
}

#[derive(Clone, Copy)]
struct LogicalCell {
    byte_start: usize,
    byte_end: usize,
    row: usize,
    col: usize,
    width: usize,
    has_osc8: bool,
}

/// Returns the explicit OSC 8 hyperlink ID at `(row, col)`, normalizing wide continuations.
pub fn osc8_hyperlink_at(snap: &TerminalSnapshot, row: usize, col: usize) -> Option<HyperlinkId> {
    let (row, col) = normalize_cell_coords(snap, row, col)?;
    snap.cell(row, col).hyperlink()
}

/// Non-clamping pointer hit test against the visible terminal grid.
///
/// Returns `None` when the pointer lies outside the drawable grid area or the
/// grid is empty.
pub fn visible_cell_at_position(
    position: (f32, f32),
    input_scale: f32,
    rows: usize,
    cols: usize,
    viewport: &RenderViewport,
) -> Option<(usize, usize)> {
    if rows == 0
        || cols == 0
        || !input_scale.is_finite()
        || input_scale <= 0.0
        || !viewport.cell_width.is_finite()
        || viewport.cell_width <= 0.0
        || !viewport.line_height.is_finite()
        || viewport.line_height <= 0.0
    {
        return None;
    }
    let px = position.0 * input_scale;
    let py = position.1 * input_scale;
    let origin_x = viewport.allocation_origin.0 + viewport.padding;
    let origin_y = viewport.allocation_origin.1 + viewport.padding;
    let x = px - origin_x;
    let y = py - origin_y;
    let grid_w = cols as f32 * viewport.cell_width;
    let grid_h = rows as f32 * viewport.line_height;
    if !x.is_finite() || !y.is_finite() || x < 0.0 || y < 0.0 || x >= grid_w || y >= grid_h {
        return None;
    }
    let col = (x / viewport.cell_width).floor() as usize;
    let row = (y / viewport.line_height).floor() as usize;
    (row < rows && col < cols).then_some((row, col))
}

/// Detects a bare `http://` or `https://` URL covering visible cell `(row, col)`.
///
/// Explicit OSC 8 hyperlinks always take precedence: returns `None` if the
/// target cell or any cell overlapping the matched URL carries an OSC 8 link.
pub fn implicit_url_at(
    snap: &TerminalSnapshot,
    row: usize,
    col: usize,
) -> Option<ImplicitUrlMatch> {
    let (row, col) = normalize_cell_coords(snap, row, col)?;
    if snap.cell(row, col).hyperlink().is_some() {
        return None;
    }

    let (first_row, last_row) = visible_logical_line_bounds(snap, row);
    let (text, cells) = build_logical_line(snap, first_row, last_row);
    let target_cell = cells.iter().find(|c| c.row == row && c.col == col)?;
    if target_cell.byte_start == target_cell.byte_end {
        return None;
    }

    let bytes = text.as_bytes();
    let mut scan = 0;
    while scan < bytes.len() {
        let Some((scheme_start, scheme_len)) = find_next_scheme(bytes, scan) else {
            break;
        };
        let after_scheme = scheme_start + scheme_len;
        let raw_end = find_candidate_end(&text, after_scheme);
        let trimmed_end = trim_trailing_boundaries(&text, scheme_start, raw_end);
        if has_non_empty_host(&text[after_scheme..trimmed_end])
            && target_cell.byte_start >= scheme_start
            && target_cell.byte_start < trimmed_end
        {
            let mut matched_cells = Vec::new();
            for cell in &cells {
                if cell.byte_end > scheme_start && cell.byte_start < trimmed_end {
                    if cell.has_osc8 {
                        return None;
                    }
                    matched_cells.push(*cell);
                }
            }
            if matched_cells.is_empty() {
                return None;
            }
            let spans = collapse_spans(&matched_cells, snap.cols);
            return Some(ImplicitUrlMatch {
                url: text[scheme_start..trimmed_end].to_owned(),
                spans,
            });
        }
        scan = raw_end.max(after_scheme);
    }
    None
}

fn normalize_cell_coords(
    snap: &TerminalSnapshot,
    row: usize,
    col: usize,
) -> Option<(usize, usize)> {
    if row >= snap.rows || col >= snap.cols {
        return None;
    }
    let col = if snap.cell(row, col).wide_continuation && col > 0 {
        col - 1
    } else {
        col
    };
    Some((row, col))
}

fn visible_logical_line_bounds(snap: &TerminalSnapshot, row: usize) -> (usize, usize) {
    let mut first = row;
    // `snap.wrapped[r]` indicates that row `r` is a soft-wrapped continuation of `r - 1`.
    while first > 0 && snap.wrapped.get(first).copied().unwrap_or(false) {
        first -= 1;
    }
    let mut last = row;
    while last + 1 < snap.rows && snap.wrapped.get(last + 1).copied().unwrap_or(false) {
        last += 1;
    }
    (first, last)
}

fn build_logical_line(
    snap: &TerminalSnapshot,
    first_row: usize,
    last_row: usize,
) -> (String, Vec<LogicalCell>) {
    let mut text = String::new();
    let mut cells = Vec::new();
    for r in first_row..=last_row {
        let row_slice = snap.row(r);
        for (c, cell) in row_slice.iter().enumerate() {
            if cell.wide_continuation {
                continue;
            }
            let byte_start = text.len();
            let ch = if cell.ch == '\0' { ' ' } else { cell.ch };
            text.push(ch);
            let suffix = cell.suffix();
            if !suffix.is_empty() {
                text.push_str(suffix);
            }
            let byte_end = text.len();
            let width = (cell.width as usize).max(1);
            cells.push(LogicalCell {
                byte_start,
                byte_end,
                row: r,
                col: c,
                width,
                has_osc8: cell.hyperlink().is_some(),
            });
        }
    }
    (text, cells)
}

fn find_next_scheme(bytes: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut i = from;
    while i + 7 <= bytes.len() {
        let preceded_by_alnum = i > 0 && bytes[i - 1].is_ascii_alphanumeric();
        if !preceded_by_alnum {
            if bytes[i..].len() >= 8 && bytes[i..i + 8].eq_ignore_ascii_case(b"https://") {
                return Some((i, 8));
            }
            if bytes[i..i + 7].eq_ignore_ascii_case(b"http://") {
                return Some((i, 7));
            }
        }
        i += 1;
    }
    None
}

fn find_candidate_end(text: &str, start: usize) -> usize {
    for (offset, ch) in text[start..].char_indices() {
        if is_url_stopper(ch) {
            return start + offset;
        }
    }
    text.len()
}

fn is_url_stopper(ch: char) -> bool {
    ch.is_whitespace()
        || ch.is_ascii_control()
        || matches!(
            ch,
            '<' | '>' | '"' | '\'' | '`' | '{' | '}' | '|' | '\\' | '^'
        )
}

fn trim_trailing_boundaries(text: &str, start: usize, mut end: usize) -> usize {
    loop {
        let slice = &text[start..end];
        let Some(last) = slice.chars().next_back() else {
            break;
        };
        let should_trim = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '"' => true,
            ')' => {
                let open = slice.bytes().filter(|&b| b == b'(').count();
                let close = slice.bytes().filter(|&b| b == b')').count();
                close > open
            }
            ']' => {
                let open = slice.bytes().filter(|&b| b == b'[').count();
                let close = slice.bytes().filter(|&b| b == b']').count();
                close > open
            }
            _ => false,
        };
        if !should_trim {
            break;
        }
        end -= last.len_utf8();
    }
    end
}

fn has_non_empty_host(after_scheme: &str) -> bool {
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    !authority.is_empty() && authority.bytes().all(|b| !b.is_ascii_whitespace())
}

fn collapse_spans(cells: &[LogicalCell], cols: usize) -> Vec<DirtyRange> {
    let mut spans: Vec<DirtyRange> = Vec::new();
    for cell in cells {
        let start_col = cell.col;
        let end_col = cell.col.saturating_add(cell.width).min(cols);
        if start_col >= end_col {
            continue;
        }
        if let Some(last) = spans.last_mut()
            && last.row == cell.row
            && last.end_col >= start_col
        {
            last.end_col = last.end_col.max(end_col);
        } else {
            spans.push(DirtyRange {
                row: cell.row,
                start_col,
                end_col,
            });
        }
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SnapshotCells;
    use crate::model::{CursorShape, InputModes};
    use crate::screen::Cell;

    fn snapshot_from_rows(lines: &[&str], wrapped: Vec<bool>) -> TerminalSnapshot {
        let rows = lines.len();
        let cols = lines.iter().map(|s| s.chars().count()).max().unwrap_or(1);
        let mut cells = vec![Cell::default(); rows * cols];
        for (r, line) in lines.iter().enumerate() {
            for (c, ch) in line.chars().enumerate() {
                cells[r * cols + c].ch = ch;
            }
        }
        TerminalSnapshot {
            rows,
            cols,
            cells: SnapshotCells::from_grid(cells, cols),
            cursor_x: 0,
            cursor_y: 0,
            cursor_visible: false,
            cursor_blink: false,
            cursor_shape: CursorShape::Block,
            scroll_count: 0,
            view_offset: 0,
            history_start: 0,
            wrapped,
            is_alt: false,
            input_modes: InputModes::default(),
            dirty_ranges: Vec::new(),
        }
    }

    #[test]
    fn matches_http_https_and_case_insensitive_schemes_and_rejects_bare_scheme() {
        let snap = snapshot_from_rows(
            &[
                "see http://example.test and HTTPS://example.test/ok",
                "bare https:// and http:// are ignored",
            ],
            vec![false, false],
        );
        let m1 = implicit_url_at(&snap, 0, 6).expect("http url");
        assert_eq!(m1.url, "http://example.test");
        assert_eq!(
            m1.spans,
            vec![DirtyRange {
                row: 0,
                start_col: 4,
                end_col: 23,
            }]
        );
        let m2 = implicit_url_at(&snap, 0, 32).expect("HTTPS url");
        assert_eq!(m2.url, "HTTPS://example.test/ok");
        assert_eq!(implicit_url_at(&snap, 1, 7), None);
        assert_eq!(implicit_url_at(&snap, 1, 20), None);
    }

    #[test]
    fn trims_trailing_punctuation_and_balances_brackets_and_parens() {
        let snap = snapshot_from_rows(
            &[
                "(https://example.test/a).",
                "https://en.wikipedia.org/wiki/Rust_(programming_language),",
                "http://[::1]:8080/path!",
                "check https://example.test/q?a=1;:?",
            ],
            vec![false, false, false, false],
        );
        assert_eq!(
            implicit_url_at(&snap, 0, 5).unwrap().url,
            "https://example.test/a"
        );
        assert_eq!(
            implicit_url_at(&snap, 1, 10).unwrap().url,
            "https://en.wikipedia.org/wiki/Rust_(programming_language)"
        );
        assert_eq!(
            implicit_url_at(&snap, 2, 10).unwrap().url,
            "http://[::1]:8080/path"
        );
        assert_eq!(
            implicit_url_at(&snap, 3, 10).unwrap().url,
            "https://example.test/q?a=1"
        );
    }

    #[test]
    fn joins_soft_wrapped_rows_and_does_not_join_hard_breaks() {
        let snap = snapshot_from_rows(
            &[
                "https://example.te",
                "st/very/long/path/",
                "segment_after_wrap",
                "https://hard.test/",
                "not_joined/path   ",
            ],
            // `wrapped[r] == true` means row `r` continues row `r - 1`.
            vec![false, true, true, false, false],
        );
        let from_top = implicit_url_at(&snap, 0, 3).expect("from top wrapped row");
        let from_mid = implicit_url_at(&snap, 1, 5).expect("from mid wrapped row");
        let from_bot = implicit_url_at(&snap, 2, 4).expect("from bot wrapped row");
        assert_eq!(
            from_top.url,
            "https://example.test/very/long/path/segment_after_wrap"
        );
        assert_eq!(from_top, from_mid);
        assert_eq!(from_mid, from_bot);
        assert_eq!(from_top.spans.len(), 3);

        let hard = implicit_url_at(&snap, 3, 3).expect("hard-wrapped url");
        assert_eq!(hard.url, "https://hard.test/");
        assert_eq!(implicit_url_at(&snap, 4, 2), None);
    }

    #[test]
    fn explicit_osc8_takes_precedence_over_implicit_url() {
        let mut snap = snapshot_from_rows(&["https://example.test/a"], vec![false]);
        let mut cells: Vec<Cell> = snap.cells.iter().cloned().collect();
        let id = HyperlinkId::from_u32(1).expect("nonzero id");
        cells[4].set_hyperlink(Some(id));
        snap.cells = SnapshotCells::from_grid(cells, snap.cols);
        assert_eq!(implicit_url_at(&snap, 0, 4), None);
        // Any cell overlapping an OSC 8 link yields to OSC 8.
        assert_eq!(implicit_url_at(&snap, 0, 0), None);
        assert_eq!(osc8_hyperlink_at(&snap, 0, 4), Some(id));
    }

    #[test]
    fn visible_cell_hit_test_does_not_clamp_outside_grid() {
        let viewport = RenderViewport::with_padding(10.0, 20.0, 0.0);
        assert_eq!(
            visible_cell_at_position((15.0, 25.0), 1.0, 3, 5, &viewport),
            Some((1, 1))
        );
        assert_eq!(
            visible_cell_at_position((-1.0, 5.0), 1.0, 3, 5, &viewport),
            None
        );
        assert_eq!(
            visible_cell_at_position((50.0, 5.0), 1.0, 3, 5, &viewport),
            None
        );
        assert_eq!(
            visible_cell_at_position((5.0, 60.0), 1.0, 3, 5, &viewport),
            None
        );
        let padded = RenderViewport::with_padding(10.0, 20.0, 8.0);
        assert_eq!(
            visible_cell_at_position((5.0, 5.0), 1.0, 3, 5, &padded),
            None
        );
        assert_eq!(
            visible_cell_at_position((18.0, 28.0), 1.0, 3, 5, &padded),
            Some((1, 1))
        );
    }
}
