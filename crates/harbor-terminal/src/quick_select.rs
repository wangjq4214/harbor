//! Visible-viewport Quick Select / Hints token detection and prefix-free labeler.
//!
//! Operates strictly on [`TerminalSnapshot`] within visible soft-wrapped logical
//! lines (`snap.wrapped`), with no GPU or window dependencies.

use std::cmp::Reverse;
use std::net::Ipv6Addr;
use std::str::FromStr;

use crate::model::{DirtyRange, TerminalSnapshot};
use crate::smart_selection::{
    find_next_url_scheme, find_url_candidate_end, has_non_empty_host, is_path_candidate,
    is_path_stopper, is_valid_email, is_valid_ipv4_with_optional_port, is_valid_port,
    is_valid_uuid, line_col_suffix_len, trim_path_trailing, trim_url_trailing_boundaries,
};

/// Built-in home-row-first lowercase hint alphabet.
pub const DEFAULT_QUICK_SELECT_ALPHABET: &str = "asdfghjklqwertyuiopzxcvbnm";

/// Semantic category of a Quick Select hint match, ordered by overlap precedence.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum QuickSelectKind {
    Url,
    Path,
    Uuid,
    Ip,
    GitSha,
}

/// A single in-grid Quick Select hint character replacing an underlying cell.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QuickSelectHintCell {
    pub row: usize,
    pub col: usize,
    pub ch: char,
    pub matched: bool,
}

/// Maps `label` characters onto the leading grid cells of `spans`, preserving
/// soft-wrap boundaries and marking indices `< matched_len` as already typed.
pub fn hint_cells_for_match(
    spans: &[DirtyRange],
    label: &str,
    matched_len: usize,
) -> Vec<QuickSelectHintCell> {
    let mut positions = spans
        .iter()
        .flat_map(|span| (span.start_col..span.end_col).map(move |col| (span.row, col)));
    let mut out = Vec::with_capacity(label.chars().count());
    for (idx, ch) in label.chars().enumerate() {
        let Some((row, col)) = positions.next() else {
            break;
        };
        out.push(QuickSelectHintCell {
            row,
            col,
            ch,
            matched: idx < matched_len,
        });
    }
    out
}

/// A visible token detected by Quick Select along with its assigned hint label and spans.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct QuickSelectMatch {
    pub label: String,
    pub text: String,
    pub kind: QuickSelectKind,
    pub spans: Vec<DirtyRange>,
}

#[derive(Clone, Copy)]
struct LogicalCell {
    byte_start: usize,
    byte_end: usize,
    row: usize,
    col: usize,
    width: usize,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct CandidateSpan {
    start: usize,
    end: usize,
    kind: QuickSelectKind,
}

/// Generates `count` strictly prefix-free 1–2 character hint labels from `alphabet`.
///
/// Labels are filled so shorter 1-character labels are emitted first (up to `n - k`
/// single-character labels, where `k` prefixes expand to 2-character labels).
/// Counts exceeding `n * n` are capped to `n * n`.
pub fn assign_hint_labels(count: usize, alphabet: &str) -> Vec<String> {
    if count == 0 {
        return Vec::new();
    }
    let mut chars = Vec::new();
    for ch in alphabet.chars() {
        let lower = ch.to_ascii_lowercase();
        if lower.is_ascii_lowercase() && !chars.contains(&lower) {
            chars.push(lower);
        }
    }
    let n = chars.len();
    if n == 0 {
        return Vec::new();
    }
    if n == 1 {
        return vec![chars[0].to_string()];
    }

    let total = count.min(n * n);
    let prefix_count = if total <= n {
        0
    } else {
        (total - n).div_ceil(n - 1)
    };
    let single_count = n - prefix_count;

    let mut labels = Vec::with_capacity(total);
    for &ch in &chars[..single_count] {
        if labels.len() == total {
            break;
        }
        labels.push(ch.to_string());
    }
    for &prefix in &chars[single_count..] {
        for &second in &chars {
            if labels.len() == total {
                break;
            }
            let mut label = String::with_capacity(2);
            label.push(prefix);
            label.push(second);
            labels.push(label);
        }
        if labels.len() == total {
            break;
        }
    }
    labels
}

/// Extracts non-overlapping Quick Select matches from the visible [`TerminalSnapshot`].
///
/// Rows `< skip_top_rows` (e.g. sticky prompt header rows) are excluded. Matches are
/// ordered bottom-to-top so recent terminal output receives the shortest home-row labels.
pub fn extract_quick_select_matches(
    snap: &TerminalSnapshot,
    skip_top_rows: usize,
) -> Vec<QuickSelectMatch> {
    if snap.rows == 0 || snap.cols == 0 || skip_top_rows >= snap.rows {
        return Vec::new();
    }
    if snap.cells.len() < snap.rows * snap.cols {
        return Vec::new();
    }

    let mut matches = Vec::new();
    let mut row = skip_top_rows;
    while row < snap.rows {
        let mut last_row = row;
        while last_row + 1 < snap.rows && snap.wrapped.get(last_row + 1).copied().unwrap_or(false) {
            last_row += 1;
        }
        let (text, cells) = build_logical_line(snap, row, last_row);
        if !text.is_empty() && !cells.is_empty() {
            let candidates = collect_line_candidates(&text);
            let accepted = resolve_non_overlapping(candidates);
            for span in accepted {
                let Some(spans) =
                    byte_span_to_dirty_ranges(&cells, span.start, span.end, snap.cols)
                else {
                    continue;
                };
                if spans.is_empty() {
                    continue;
                }
                matches.push(QuickSelectMatch {
                    label: String::new(),
                    text: text[span.start..span.end].to_owned(),
                    kind: span.kind,
                    spans,
                });
            }
        }
        row = last_row + 1;
    }

    // Order bottom-to-top (descending first row, ascending start column within a row).
    matches.sort_by(|a, b| {
        let (a_row, a_col) = a.spans.first().map_or((0, 0), |s| (s.row, s.start_col));
        let (b_row, b_col) = b.spans.first().map_or((0, 0), |s| (s.row, s.start_col));
        b_row.cmp(&a_row).then_with(|| a_col.cmp(&b_col))
    });

    let max_labels = DEFAULT_QUICK_SELECT_ALPHABET.len().pow(2);
    matches.truncate(max_labels);
    let labels = assign_hint_labels(matches.len(), DEFAULT_QUICK_SELECT_ALPHABET);
    for (item, label) in matches.iter_mut().zip(labels) {
        item.label = label;
    }
    matches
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
            let mut width = (cell.width as usize).max(1);
            while c + width < snap.cols && row_slice[c + width].wide_continuation {
                width += 1;
            }
            let byte_start = text.len();
            let ch = if cell.ch == '\0' { ' ' } else { cell.ch };
            text.push(ch);
            let suffix = cell.suffix();
            if !suffix.is_empty() {
                text.push_str(suffix);
            }
            let byte_end = text.len();
            cells.push(LogicalCell {
                byte_start,
                byte_end,
                row: r,
                col: c,
                width,
            });
        }
    }
    (text, cells)
}

fn collect_line_candidates(text: &str) -> Vec<CandidateSpan> {
    let mut candidates = Vec::new();
    collect_url_candidates(text, &mut candidates);
    collect_path_candidates(text, &mut candidates);
    collect_uuid_and_ipv4_candidates(text, &mut candidates);
    collect_ipv6_candidates(text, &mut candidates);
    collect_git_sha_candidates(text, &mut candidates);
    candidates
}

fn resolve_non_overlapping(mut candidates: Vec<CandidateSpan>) -> Vec<CandidateSpan> {
    candidates.sort_by_key(|c| (c.kind, c.start, Reverse(c.end.saturating_sub(c.start))));
    let mut accepted: Vec<CandidateSpan> = Vec::new();
    for candidate in candidates {
        if candidate.start >= candidate.end {
            continue;
        }
        let overlaps = accepted
            .iter()
            .any(|other| candidate.start < other.end && other.start < candidate.end);
        if !overlaps {
            accepted.push(candidate);
        }
    }
    accepted.sort_by_key(|c| c.start);
    accepted
}

fn collect_url_candidates(text: &str, out: &mut Vec<CandidateSpan>) {
    let bytes = text.as_bytes();
    let mut scan = 0;
    while scan < bytes.len() {
        let Some((scheme_start, scheme_len)) = find_next_url_scheme(bytes, scan) else {
            break;
        };
        let after_scheme = scheme_start + scheme_len;
        let raw_end = find_url_candidate_end(text, after_scheme);
        let trimmed_end = trim_url_trailing_boundaries(text, scheme_start, raw_end);
        if trimmed_end > after_scheme {
            let body = &text[after_scheme..trimmed_end];
            let scheme = &bytes[scheme_start..after_scheme];
            let valid = if scheme.eq_ignore_ascii_case(b"mailto:") {
                is_valid_email(body)
            } else if scheme.eq_ignore_ascii_case(b"file://") {
                !body.is_empty() && body.bytes().all(|b| !b.is_ascii_whitespace())
            } else {
                has_non_empty_host(body)
            };
            if valid {
                out.push(CandidateSpan {
                    start: scheme_start,
                    end: trimmed_end,
                    kind: QuickSelectKind::Url,
                });
            }
        }
        scan = raw_end.max(after_scheme);
    }
}

fn collect_path_candidates(text: &str, out: &mut Vec<CandidateSpan>) {
    for (chunk_start, chunk_end) in split_non_stopper_chunks(text, is_path_stopper) {
        let (start, end) = strip_flag_assignment(text, chunk_start, chunk_end);
        let end = trim_path_trailing(text, start, end);
        if start >= end {
            continue;
        }
        for (seg_start, seg_end) in split_colon_path_segments(text, start, end) {
            let seg_end = trim_path_trailing(text, seg_start, seg_end);
            if seg_start < seg_end && is_path_candidate(&text[seg_start..seg_end]) {
                out.push(CandidateSpan {
                    start: seg_start,
                    end: seg_end,
                    kind: QuickSelectKind::Path,
                });
            }
        }
    }
}

fn split_colon_path_segments(text: &str, start: usize, end: usize) -> Vec<(usize, usize)> {
    let slice = &text[start..end];
    let bytes = slice.as_bytes();
    let has_drive_prefix = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/');
    let suffix_len = line_col_suffix_len(slice);
    let body_end_rel = slice.len() - suffix_len;

    let mut split_points = Vec::new();
    for (rel, b) in bytes[..body_end_rel].iter().enumerate() {
        if *b == b':' && !(has_drive_prefix && rel == 1) {
            split_points.push(start + rel);
        }
    }
    if split_points.is_empty() {
        return vec![(start, end)];
    }

    let mut segments = Vec::with_capacity(split_points.len() + 1);
    let mut seg_start = start;
    for colon_abs in split_points {
        if seg_start < colon_abs {
            segments.push((seg_start, colon_abs));
        }
        seg_start = colon_abs + 1;
    }
    if seg_start < end {
        segments.push((seg_start, end));
    }
    segments
}

fn collect_uuid_and_ipv4_candidates(text: &str, out: &mut Vec<CandidateSpan>) {
    let stopper = |ch: char| is_path_stopper(ch) || ch == '/' || ch == '\\';
    for (chunk_start, chunk_end) in split_non_stopper_chunks(text, stopper) {
        let (start, mut end) = strip_flag_assignment(text, chunk_start, chunk_end);
        while end > start {
            let Some(last) = text[start..end].chars().next_back() else {
                break;
            };
            if matches!(last, '.' | ',' | ';' | ':' | '!' | '?') {
                end -= last.len_utf8();
            } else {
                break;
            }
        }
        if start >= end {
            continue;
        }
        let candidate = &text[start..end];
        if is_valid_uuid(candidate) {
            out.push(CandidateSpan {
                start,
                end,
                kind: QuickSelectKind::Uuid,
            });
        } else if is_valid_ipv4_with_optional_port(candidate) {
            out.push(CandidateSpan {
                start,
                end,
                kind: QuickSelectKind::Ip,
            });
        }
    }
}

fn collect_ipv6_candidates(text: &str, out: &mut Vec<CandidateSpan>) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'[' {
            if let Some(rel_close) = text[i + 1..].find(']') {
                let close = i + 1 + rel_close;
                let inner = &text[i + 1..close];
                if inner.contains(':') && Ipv6Addr::from_str(inner).is_ok() {
                    let mut end = close + 1;
                    if bytes.get(end) == Some(&b':') {
                        let port_start = end + 1;
                        let mut port_end = port_start;
                        while port_end < bytes.len() && bytes[port_end].is_ascii_digit() {
                            port_end += 1;
                        }
                        if is_valid_port(&text[port_start..port_end]) {
                            end = port_end;
                        }
                    }
                    out.push(CandidateSpan {
                        start: i,
                        end,
                        kind: QuickSelectKind::Ip,
                    });
                    i = end;
                    continue;
                }
            }
            i += 1;
            continue;
        }

        if bytes[i].is_ascii_hexdigit() || bytes[i] == b':' {
            let prev_ok = i == 0 || !is_ipv6_boundary_char(bytes[i - 1]);
            let mut end = i;
            while end < bytes.len() && (bytes[end].is_ascii_hexdigit() || bytes[end] == b':') {
                end += 1;
            }
            let next_ok = end == bytes.len() || !is_ipv6_boundary_char(bytes[end]);
            let slice = &text[i..end];
            if prev_ok
                && next_ok
                && slice.bytes().filter(|&b| b == b':').count() >= 2
                && Ipv6Addr::from_str(slice).is_ok()
            {
                out.push(CandidateSpan {
                    start: i,
                    end,
                    kind: QuickSelectKind::Ip,
                });
            }
            i = end.max(i + 1);
            continue;
        }

        let ch_len = text[i..].chars().next().map_or(1, char::len_utf8);
        i += ch_len;
    }
}

fn is_ipv6_boundary_char(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.'
}

fn collect_git_sha_candidates(text: &str, out: &mut Vec<CandidateSpan>) {
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_hexdigit() {
            let prev_ok = i == 0 || (!bytes[i - 1].is_ascii_alphanumeric() && bytes[i - 1] != b'_');
            let mut end = i;
            while end < bytes.len() && bytes[end].is_ascii_hexdigit() {
                end += 1;
            }
            let next_ok =
                end == bytes.len() || (!bytes[end].is_ascii_alphanumeric() && bytes[end] != b'_');
            let len = end - i;
            if prev_ok
                && next_ok
                && (7..=40).contains(&len)
                && !bytes[i..end].iter().all(u8::is_ascii_digit)
            {
                out.push(CandidateSpan {
                    start: i,
                    end,
                    kind: QuickSelectKind::GitSha,
                });
            }
            i = end;
        } else {
            let ch_len = text[i..].chars().next().map_or(1, char::len_utf8);
            i += ch_len;
        }
    }
}

fn split_non_stopper_chunks(text: &str, stop: fn(char) -> bool) -> Vec<(usize, usize)> {
    let mut chunks = Vec::new();
    let mut start = None;
    for (idx, ch) in text.char_indices() {
        if stop(ch) {
            if let Some(s) = start.take() {
                chunks.push((s, idx));
            }
        } else if start.is_none() {
            start = Some(idx);
        }
    }
    if let Some(s) = start {
        chunks.push((s, text.len()));
    }
    chunks
}

fn strip_flag_assignment(text: &str, start: usize, end: usize) -> (usize, usize) {
    let chunk = &text[start..end];
    if let Some(eq_rel) = chunk.find('=') {
        let prefix = &chunk[..eq_rel];
        if !prefix.contains('/') && !prefix.contains('\\') && start + eq_rel + 1 < end {
            return (start + eq_rel + 1, end);
        }
    }
    (start, end)
}

fn byte_span_to_dirty_ranges(
    cells: &[LogicalCell],
    byte_start: usize,
    byte_end: usize,
    cols: usize,
) -> Option<Vec<DirtyRange>> {
    let mut spans: Vec<DirtyRange> = Vec::new();
    for cell in cells {
        if cell.byte_end > byte_start && cell.byte_start < byte_end {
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
    }
    (!spans.is_empty()).then_some(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{CursorShape, InputModes};
    use crate::screen::Cell;
    use crate::snapshot::SnapshotCells;

    fn snapshot_from_rows(lines: &[&str], wrapped: Vec<bool>) -> TerminalSnapshot {
        let rows = lines.len();
        let cols = lines
            .iter()
            .map(|s| s.chars().count())
            .max()
            .unwrap_or(1)
            .max(1);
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
    fn assign_hint_labels_are_strictly_prefix_free_across_counts() {
        for count in [0, 1, 10, 26, 27, 50, 200, 676] {
            let labels = assign_hint_labels(count, DEFAULT_QUICK_SELECT_ALPHABET);
            assert_eq!(labels.len(), count);
            for (i, a) in labels.iter().enumerate() {
                assert!(!a.is_empty() && a.len() <= 2);
                for (j, b) in labels.iter().enumerate() {
                    if i != j {
                        assert!(
                            !b.starts_with(a.as_str()),
                            "count={count}: {a:?} is a prefix of {b:?}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn detects_all_five_categories_and_resolves_overlaps_deterministically() {
        let snap = snapshot_from_rows(
            &[
                "url: (https://example.test/a?sha=deadbeef).",
                r"win: C:\Users\dev\repo\main.rs:42:10, unix: ./crates/harbor-app/src/lib.rs",
                "uuid: 550e8400-e29b-41d4-a716-446655440000 ip: 127.0.0.1:8080 ipv6: [::1]:9000",
                "sha: a1b2c3d full: 0123456789abcdef0123456789abcdef01234567 num: 12345678",
            ],
            vec![false, false, false, false],
        );

        let matches = extract_quick_select_matches(&snap, 0);
        let texts: Vec<&str> = matches.iter().map(|m| m.text.as_str()).collect();
        assert!(texts.contains(&"https://example.test/a?sha=deadbeef"));
        assert!(texts.contains(&r"C:\Users\dev\repo\main.rs:42:10"));
        assert!(texts.contains(&"./crates/harbor-app/src/lib.rs"));
        assert!(texts.contains(&"550e8400-e29b-41d4-a716-446655440000"));
        assert!(texts.contains(&"127.0.0.1:8080"));
        assert!(texts.contains(&"[::1]:9000"));
        assert!(texts.contains(&"a1b2c3d"));
        assert!(texts.contains(&"0123456789abcdef0123456789abcdef01234567"));
        // Pure decimal 12345678 must NOT be matched as a Git SHA, and UUID/URL sub-hex must not duplicate.
        assert!(!texts.contains(&"12345678"));
        assert!(!texts.contains(&"deadbeef"));
        assert!(!texts.contains(&"550e8400"));

        // Bottom-to-top ordering gives shortest label ('a') to bottom row first match.
        let bottom_first = matches.first().expect("bottom match");
        assert_eq!(bottom_first.label, "a");
        assert_eq!(bottom_first.text, "a1b2c3d");
    }

    #[test]
    fn stitches_soft_wrapped_tokens_and_respects_skip_top_rows() {
        let snap = snapshot_from_rows(
            &[
                "https://sticky.ex/hdr",
                "https://wrap.example/",
                "very/long/path/token ",
            ],
            vec![false, false, true],
        );

        let skipped = extract_quick_select_matches(&snap, 1);
        assert_eq!(skipped.len(), 1);
        assert_eq!(skipped[0].text, "https://wrap.example/very/long/path/token");
        assert_eq!(skipped[0].spans.len(), 2);
        assert_eq!(skipped[0].spans[0].row, 1);
        assert_eq!(skipped[0].spans[1].row, 2);
    }

    #[test]
    fn handles_wide_chars_and_continuation_cells() {
        let mut snap = snapshot_from_rows(&["AB https://example.test/ok"], vec![false]);
        let mut cells: Vec<Cell> = snap.cells.iter().cloned().collect();
        cells[0] = Cell {
            ch: '中',
            width: 2,
            ..Cell::default()
        };
        cells[1] = Cell {
            ch: ' ',
            wide_continuation: true,
            ..Cell::default()
        };
        snap.cells = SnapshotCells::from_grid(cells, snap.cols);

        let matches = extract_quick_select_matches(&snap, 0);
        assert_eq!(matches.len(), 1);
        assert_eq!(matches[0].text, "https://example.test/ok");
        assert_eq!(
            matches[0].spans,
            vec![DirtyRange {
                row: 0,
                start_col: 3,
                end_col: 26,
            }]
        );
    }

    #[test]
    fn hint_cells_for_match_tracks_prefix_and_soft_wrap_boundaries() {
        let spans = vec![
            DirtyRange {
                row: 2,
                start_col: 79,
                end_col: 80,
            },
            DirtyRange {
                row: 3,
                start_col: 0,
                end_col: 5,
            },
        ];
        let cells = hint_cells_for_match(&spans, "sa", 1);
        assert_eq!(
            cells,
            vec![
                QuickSelectHintCell {
                    row: 2,
                    col: 79,
                    ch: 's',
                    matched: true,
                },
                QuickSelectHintCell {
                    row: 3,
                    col: 0,
                    ch: 'a',
                    matched: false,
                },
            ]
        );
    }
}
