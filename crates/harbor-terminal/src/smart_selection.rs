//! Semantic double-click token resolution and word-drag snapping.
//!
//! Operates strictly on [`TerminalSnapshot`] within the visible soft-wrapped
//! logical line containing the clicked cell, with no GPU or window dependencies.

use crate::model::{HyperlinkId, TerminalSnapshot};

/// Returns true if `ch` is a CJK character that gets special word-selection
/// semantics: single-character word boundary during word-wise drag, but
/// consecutive grouping during initial word finding.
pub(crate) fn is_cjk(ch: char) -> bool {
    matches!(
        ch,
        '\u{4E00}'..='\u{9FFF}'     // CJK Unified Ideographs
        | '\u{3400}'..='\u{4DBF}'   // CJK Unified Ideographs Extension A
        | '\u{20000}'..='\u{2A6DF}' // CJK Unified Ideographs Extension B
        | '\u{3040}'..='\u{309F}'   // Hiragana
        | '\u{30A0}'..='\u{30FF}'   // Katakana
        | '\u{AC00}'..='\u{D7AF}'   // Hangul Syllables
    )
}

#[derive(Clone, Copy, Debug)]
struct LogicalCell {
    byte_start: usize,
    byte_end: usize,
    generation: u64,
    col: usize,
    end_col: usize,
    ch: char,
    hyperlink: Option<HyperlinkId>,
}

struct LogicalLine {
    text: String,
    cells: Vec<LogicalCell>,
    target_idx: usize,
}

/// Resolves the semantic token range `((start_gen, start_col), (end_gen, end_col))`
/// covering `(generation, col)` on the visible soft-wrapped logical line, or `None`
/// on whitespace, unmatched punctuation, or empty/unmatched delimiter pairs.
pub(crate) fn find_smart_token(
    screen: &TerminalSnapshot,
    generation: u64,
    col: usize,
) -> Option<((u64, usize), (u64, usize))> {
    let line = extract_logical_line(screen, generation, col)?;

    if let Some((start, end)) = smart_token_in_line(&line, line.target_idx) {
        return Some((start, end));
    }

    let clicked = &line.cells[line.target_idx];
    if is_cjk(clicked.ch) {
        let mut left = line.target_idx;
        while left > 0 && is_cjk(line.cells[left - 1].ch) {
            left -= 1;
        }
        let mut right = line.target_idx;
        while right + 1 < line.cells.len() && is_cjk(line.cells[right + 1].ch) {
            right += 1;
        }
        return Some(cell_span_to_coords(&line.cells, left, right));
    }

    None
}

/// Resolves the semantic token range `((start_gen, start_col), (end_gen, end_col))`
/// covering `(generation, col)` on the visible soft-wrapped logical line.
///
/// Falls back to a zero-width selection on whitespace or unmatched delimiters.
pub(crate) fn find_smart_range(
    screen: &TerminalSnapshot,
    generation: u64,
    col: usize,
) -> ((u64, usize), (u64, usize)) {
    if let Some(range) = find_smart_token(screen, generation, col) {
        return range;
    }
    let Some(line) = extract_logical_line(screen, generation, col) else {
        let clamped_col = col.min(screen.cols.saturating_sub(1));
        return ((generation, clamped_col), (generation, clamped_col));
    };
    let clicked = &line.cells[line.target_idx];
    (
        (clicked.generation, clicked.col),
        (clicked.generation, clicked.col),
    )
}

/// Snaps the moving endpoint during a word-wise (`SelectionGranularity::Word`) drag.
///
/// Preserves single-character CJK boundaries when landing on CJK cells while
/// using semantic token boundaries for non-CJK tokens across soft-wrapped lines.
pub(crate) fn snap_smart_cursor(
    screen: &TerminalSnapshot,
    generation: u64,
    col: usize,
    anchor: (u64, usize),
) -> (u64, usize) {
    let Some(line) = extract_logical_line(screen, generation, col) else {
        let clamped_col = col.min(screen.cols.saturating_sub(1));
        return (generation, clamped_col);
    };

    let forward = (generation, col) >= anchor;
    let mut idx = line.target_idx;

    if forward {
        while idx + 1 < line.cells.len() && is_separator_cell(&line, idx) {
            idx += 1;
        }
        let cell = &line.cells[idx];
        if is_cjk(cell.ch) {
            return (cell.generation, cell.end_col);
        }
        if let Some((_, end)) = smart_token_in_line(&line, idx) {
            return end;
        }
        (cell.generation, cell.end_col)
    } else {
        while idx > 0 && is_separator_cell(&line, idx) {
            idx -= 1;
        }
        let cell = &line.cells[idx];
        if is_cjk(cell.ch) {
            return (cell.generation, cell.col);
        }
        if let Some((start, _)) = smart_token_in_line(&line, idx) {
            return start;
        }
        (cell.generation, cell.col)
    }
}

fn is_separator_cell(line: &LogicalLine, idx: usize) -> bool {
    let cell = &line.cells[idx];
    if is_cjk(cell.ch) || cell.hyperlink.is_some() {
        return false;
    }
    smart_token_in_line(line, idx).is_none()
}

fn extract_logical_line(
    screen: &TerminalSnapshot,
    generation: u64,
    col: usize,
) -> Option<LogicalLine> {
    if screen.rows == 0 || screen.cols == 0 {
        return None;
    }
    let view_start = screen.view_start_generation();
    let row = generation
        .checked_sub(view_start)
        .and_then(|r| usize::try_from(r).ok())?;
    if row >= screen.rows || col >= screen.cols {
        return None;
    }
    if screen.cells.len() < screen.rows * screen.cols {
        return None;
    }

    let row_slice = screen.row(row);
    let mut effective_col = col;
    while effective_col > 0 && row_slice[effective_col].wide_continuation {
        effective_col -= 1;
    }

    let mut first_row = row;
    while first_row > 0 && screen.wrapped.get(first_row).copied().unwrap_or(false) {
        first_row -= 1;
    }
    let mut last_row = row;
    while last_row + 1 < screen.rows && screen.wrapped.get(last_row + 1).copied().unwrap_or(false) {
        last_row += 1;
    }

    let mut text = String::new();
    let mut cells = Vec::new();
    let mut target_idx = None;

    for r in first_row..=last_row {
        let row_gen = view_start + r as u64;
        let row_cells = screen.row(r);
        for (c, cell) in row_cells.iter().enumerate() {
            if cell.wide_continuation {
                continue;
            }
            let mut end_col = c;
            while end_col + 1 < screen.cols && row_cells[end_col + 1].wide_continuation {
                end_col += 1;
            }
            let byte_start = text.len();
            let ch = if cell.ch == '\0' { ' ' } else { cell.ch };
            text.push(ch);
            let suffix = cell.suffix();
            if !suffix.is_empty() {
                text.push_str(suffix);
            }
            let byte_end = text.len();
            if r == row && c == effective_col {
                target_idx = Some(cells.len());
            }
            cells.push(LogicalCell {
                byte_start,
                byte_end,
                generation: row_gen,
                col: c,
                end_col,
                ch,
                hyperlink: cell.hyperlink(),
            });
        }
    }

    Some(LogicalLine {
        text,
        cells,
        target_idx: target_idx?,
    })
}

fn smart_token_in_line(
    line: &LogicalLine,
    target_idx: usize,
) -> Option<((u64, usize), (u64, usize))> {
    let cells = &line.cells;
    let target = &cells[target_idx];

    // 1. Explicit OSC 8 hyperlink.
    if let Some(id) = target.hyperlink {
        let mut left = target_idx;
        while left > 0 && cells[left - 1].hyperlink == Some(id) {
            left -= 1;
        }
        let mut right = target_idx;
        while right + 1 < cells.len() && cells[right + 1].hyperlink == Some(id) {
            right += 1;
        }
        return Some(cell_span_to_coords(cells, left, right));
    }

    // 2. URLs.
    if let Some((byte_start, byte_end)) = find_url_byte_range(&line.text, target.byte_start) {
        return byte_span_to_coords(cells, byte_start, byte_end);
    }

    // 3. Local file & directory paths (including optional :line or :line:col).
    if let Some((byte_start, byte_end)) = find_path_byte_range(&line.text, target.byte_start) {
        return byte_span_to_coords(cells, byte_start, byte_end);
    }

    // 4. Email, UUID, IPv4[:port], host:port.
    if let Some((byte_start, byte_end)) =
        find_structured_token_byte_range(&line.text, target.byte_start)
    {
        return byte_span_to_coords(cells, byte_start, byte_end);
    }

    // 5. Quoted & paired-bracket spans (triggered ONLY when clicking the delimiter itself).
    if let Some((left, right)) = find_delimiter_inner_span(cells, target_idx) {
        return Some(cell_span_to_coords(cells, left, right));
    }

    // 6. Compound identifiers (kebab-case, dotted, ::, snake_case, alphanumeric).
    if let Some((left, right)) = find_compound_identifier_span(cells, target_idx) {
        return Some(cell_span_to_coords(cells, left, right));
    }

    None
}

fn cell_span_to_coords(
    cells: &[LogicalCell],
    left: usize,
    right: usize,
) -> ((u64, usize), (u64, usize)) {
    let start = &cells[left];
    let end = &cells[right];
    ((start.generation, start.col), (end.generation, end.end_col))
}

fn byte_span_to_coords(
    cells: &[LogicalCell],
    byte_start: usize,
    byte_end: usize,
) -> Option<((u64, usize), (u64, usize))> {
    let left = cells
        .iter()
        .position(|c| c.byte_end > byte_start && c.byte_start < byte_end)?;
    let right = cells
        .iter()
        .rposition(|c| c.byte_end > byte_start && c.byte_start < byte_end)?;
    Some(cell_span_to_coords(cells, left, right))
}

// ── Tier 2: URL detection ────────────────────────────────────────────────────

const URL_SCHEMES: &[&[u8]] = &[
    b"https://",
    b"http://",
    b"file://",
    b"ftps://",
    b"ftp://",
    b"ssh://",
    b"git://",
    b"wss://",
    b"ws://",
    b"mailto:",
];

fn find_url_byte_range(text: &str, target_byte: usize) -> Option<(usize, usize)> {
    let bytes = text.as_bytes();
    let mut scan = 0;
    while scan < bytes.len() {
        let (scheme_start, scheme_len) = find_next_url_scheme(bytes, scan)?;
        let after_scheme = scheme_start + scheme_len;
        let raw_end = find_url_candidate_end(text, after_scheme);
        let trimmed_end = trim_url_trailing_boundaries(text, scheme_start, raw_end);
        let body = &text[after_scheme..trimmed_end];
        let is_mailto = bytes[scheme_start..after_scheme].eq_ignore_ascii_case(b"mailto:");
        let valid = if is_mailto {
            is_valid_email(body)
        } else if bytes[scheme_start..after_scheme].eq_ignore_ascii_case(b"file://") {
            !body.is_empty() && body.bytes().all(|b| !b.is_ascii_whitespace())
        } else {
            has_non_empty_host(body)
        };
        if valid && target_byte >= scheme_start && target_byte < trimmed_end {
            return Some((scheme_start, trimmed_end));
        }
        scan = raw_end.max(after_scheme);
    }
    None
}

pub(crate) fn find_next_url_scheme(bytes: &[u8], from: usize) -> Option<(usize, usize)> {
    let mut i = from;
    while i < bytes.len() {
        let preceded_by_alnum = i > 0 && bytes[i - 1].is_ascii_alphanumeric();
        if !preceded_by_alnum {
            for &scheme in URL_SCHEMES {
                if bytes[i..].len() >= scheme.len()
                    && bytes[i..i + scheme.len()].eq_ignore_ascii_case(scheme)
                {
                    return Some((i, scheme.len()));
                }
            }
        }
        i += 1;
    }
    None
}

pub(crate) fn find_url_candidate_end(text: &str, start: usize) -> usize {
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

pub(crate) fn trim_url_trailing_boundaries(text: &str, start: usize, mut end: usize) -> usize {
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

pub(crate) fn has_non_empty_host(after_scheme: &str) -> bool {
    let authority = after_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or_default();
    !authority.is_empty() && authority.bytes().all(|b| !b.is_ascii_whitespace())
}

// ── Tier 3: Local file & directory paths ─────────────────────────────────────

pub(crate) fn is_path_stopper(ch: char) -> bool {
    ch.is_whitespace()
        || ch.is_ascii_control()
        || matches!(
            ch,
            '"' | '\'' | '`' | '<' | '>' | '{' | '}' | '(' | ')' | '[' | ']' | '|' | ';' | ','
        )
}

fn extract_chunk_bounds(
    text: &str,
    target_byte: usize,
    stop: fn(char) -> bool,
) -> Option<(usize, usize)> {
    let current = text[target_byte..].chars().next()?;
    if stop(current) || is_cjk(current) {
        return None;
    }

    let mut start = target_byte;
    for (offset, ch) in text[..target_byte].char_indices().rev() {
        if stop(ch) || is_cjk(ch) {
            break;
        }
        start = offset;
    }

    let mut end = target_byte + current.len_utf8();
    for (offset, ch) in text[end..].char_indices() {
        if stop(ch) || is_cjk(ch) {
            break;
        }
        end += ch.len_utf8();
        let _ = offset;
    }

    Some((start, end))
}

pub(crate) fn trim_path_trailing(text: &str, start: usize, mut end: usize) -> usize {
    while end > start {
        let slice = &text[start..end];
        let Some(last) = slice.chars().next_back() else {
            break;
        };
        let trim = match last {
            ':' | '!' | '?' => true,
            '.' => {
                !(slice.ends_with("/.")
                    || slice.ends_with("\\.")
                    || slice.ends_with("/..")
                    || slice.ends_with("\\.."))
            }
            _ => false,
        };
        if !trim {
            break;
        }
        end -= last.len_utf8();
    }
    end
}

fn split_flag_assignment(
    text: &str,
    start: usize,
    end: usize,
    target_byte: usize,
) -> Option<(usize, usize)> {
    let chunk = &text[start..end];
    if let Some(eq_rel) = chunk.find('=') {
        let prefix = &chunk[..eq_rel];
        let eq_abs = start + eq_rel;
        if !prefix.contains('/') && !prefix.contains('\\') {
            return (target_byte > eq_abs).then_some((eq_abs + 1, end));
        }
    }
    Some((start, end))
}

fn find_path_byte_range(text: &str, target_byte: usize) -> Option<(usize, usize)> {
    let (raw_start, raw_end) = extract_chunk_bounds(text, target_byte, is_path_stopper)?;
    let (start, mut end) = split_flag_assignment(text, raw_start, raw_end, target_byte)?;
    end = trim_path_trailing(text, start, end);
    if target_byte < start || target_byte >= end {
        return None;
    }

    // Handle colon-delimited path lists like `/usr/bin:/usr/local/bin` while preserving
    // Windows drive letters (`C:\...`) and trailing `:line` / `:line:col` suffixes.
    let (start, end) = isolate_colon_separated_path(text, start, end, target_byte);
    let end = trim_path_trailing(text, start, end);
    if target_byte < start || target_byte >= end {
        return None;
    }

    let candidate = &text[start..end];
    is_path_candidate(candidate).then_some((start, end))
}

fn isolate_colon_separated_path(
    text: &str,
    start: usize,
    end: usize,
    target_byte: usize,
) -> (usize, usize) {
    let slice = &text[start..end];
    let bytes = slice.as_bytes();
    let has_drive_prefix = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/');

    // Collect colons that are NOT part of a drive prefix or trailing :line[:col].
    let suffix_len = line_col_suffix_len(slice);
    let body_end_rel = slice.len() - suffix_len;

    let mut split_points = Vec::new();
    for (rel, b) in bytes[..body_end_rel].iter().enumerate() {
        if *b == b':' {
            if has_drive_prefix && rel == 1 {
                continue;
            }
            split_points.push(start + rel);
        }
    }

    if split_points.is_empty() {
        return (start, end);
    }

    let mut seg_start = start;
    for &colon_abs in &split_points {
        if target_byte < colon_abs {
            return (seg_start, colon_abs);
        }
        if target_byte == colon_abs {
            // Clicking directly on a path-list separator ':' shouldn't merge paths.
            return (colon_abs, colon_abs);
        }
        seg_start = colon_abs + 1;
    }
    (seg_start, end)
}

pub(crate) fn line_col_suffix_len(s: &str) -> usize {
    let bytes = s.as_bytes();
    let Some(last_colon) = s.rfind(':') else {
        return 0;
    };
    let tail = &bytes[last_colon + 1..];
    if tail.is_empty() || !tail.iter().all(|b| b.is_ascii_digit()) {
        return 0;
    }
    // Check for optional second `:line` before `:col`.
    if let Some(prev_colon) = s[..last_colon].rfind(':') {
        let mid = &bytes[prev_colon + 1..last_colon];
        if !mid.is_empty() && mid.iter().all(|b| b.is_ascii_digit()) {
            return s.len() - prev_colon;
        }
    }
    s.len() - last_colon
}

pub(crate) fn is_path_candidate(s: &str) -> bool {
    if s.contains("://") {
        return false;
    }
    let bytes = s.as_bytes();

    // Windows drive path: `C:\...` or `C:/...`
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/')
    {
        return true;
    }

    // UNC path: `\\server\share...`
    if let Some(rest) = s.strip_prefix(r"\\") {
        if let Some((server, share)) = rest.split_once('\\') {
            return !server.is_empty() && !share.is_empty();
        }
        return false;
    }

    // Unix / home / dot-relative path prefixes with at least one meaningful char.
    if s.starts_with('/')
        || s.starts_with("~/")
        || s.starts_with("~\\")
        || s.starts_with("./")
        || s.starts_with(".\\")
        || s.starts_with("../")
        || s.starts_with("..\\")
    {
        return s.len() >= 2
            && s.chars()
                .any(|c| c.is_alphanumeric() || c == '_' || c == '~');
    }

    // General relative path containing '/' or '\' with meaningful content.
    if let Some((left, right)) = s.split_once(['/', '\\']) {
        let has_content = |part: &str| part.chars().any(|c| c.is_alphanumeric() || c == '_');
        return has_content(left) || has_content(right);
    }

    false
}

// ── Tier 4: Email, UUID, IPv4[:port], host:port ──────────────────────────────

fn is_structured_stopper(ch: char) -> bool {
    is_path_stopper(ch) || ch == '/' || ch == '\\'
}

fn trim_structured_trailing(text: &str, start: usize, mut end: usize) -> usize {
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
    end
}

fn find_structured_token_byte_range(text: &str, target_byte: usize) -> Option<(usize, usize)> {
    let (raw_start, raw_end) = extract_chunk_bounds(text, target_byte, is_structured_stopper)?;
    let (start, mut end) = split_flag_assignment(text, raw_start, raw_end, target_byte)?;
    end = trim_structured_trailing(text, start, end);
    if target_byte < start || target_byte >= end {
        return None;
    }

    let candidate = &text[start..end];
    if is_valid_email(candidate)
        || is_valid_uuid(candidate)
        || is_valid_ipv4_with_optional_port(candidate)
        || is_valid_host_port(candidate)
    {
        Some((start, end))
    } else {
        None
    }
}

pub(crate) fn is_valid_email(s: &str) -> bool {
    let Some((local, domain)) = s.split_once('@') else {
        return false;
    };
    if local.is_empty()
        || local.starts_with('.')
        || local.ends_with('.')
        || !local
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'%' | b'+' | b'-'))
    {
        return false;
    }
    if !domain.contains('.') {
        return false;
    }
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let valid_labels = labels.iter().all(|label| {
        !label.is_empty()
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-')
    });
    let tld_valid = labels
        .last()
        .is_some_and(|tld| tld.len() >= 2 && tld.bytes().all(|b| b.is_ascii_alphabetic()));
    valid_labels && tld_valid
}

pub(crate) fn is_valid_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 36 {
        return false;
    }
    for (i, &ch) in b.iter().enumerate() {
        if matches!(i, 8 | 13 | 18 | 23) {
            if ch != b'-' {
                return false;
            }
        } else if !ch.is_ascii_hexdigit() {
            return false;
        }
    }
    true
}

pub(crate) fn is_valid_port(s: &str) -> bool {
    !s.is_empty()
        && s.bytes().all(|b| b.is_ascii_digit())
        && s.parse::<u16>().is_ok_and(|port| port > 0)
}

pub(crate) fn is_valid_ipv4_with_optional_port(s: &str) -> bool {
    let ip_part = match s.split_once(':') {
        Some((ip, port)) => {
            if !is_valid_port(port) {
                return false;
            }
            ip
        }
        None => s,
    };
    let octets: Vec<&str> = ip_part.split('.').collect();
    octets.len() == 4
        && octets.iter().all(|oct| {
            !oct.is_empty()
                && oct.len() <= 3
                && oct.bytes().all(|b| b.is_ascii_digit())
                && oct.parse::<u8>().is_ok()
        })
}

fn is_valid_host_port(s: &str) -> bool {
    let Some((host, port)) = s.split_once(':') else {
        return false;
    };
    if !is_valid_port(port) || host.is_empty() {
        return false;
    }
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    let labels: Vec<&str> = host.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
        && labels
            .last()
            .is_some_and(|tld| tld.bytes().any(|b| b.is_ascii_alphabetic()))
}

// ── Tier 5: Quoted & paired-bracket spans ────────────────────────────────────

fn find_delimiter_inner_span(cells: &[LogicalCell], target_idx: usize) -> Option<(usize, usize)> {
    let ch = cells[target_idx].ch;
    if matches!(ch, '"' | '\'' | '`') {
        let mut indices = Vec::new();
        for (i, cell) in cells.iter().enumerate() {
            if cell.ch == ch && !is_backslash_escaped(cells, i) {
                indices.push(i);
            }
        }
        for &[open, close] in indices.as_chunks::<2>().0 {
            if target_idx == open || target_idx == close {
                return (open + 1 < close).then_some((open + 1, close - 1));
            }
        }
        return None;
    }

    if let Some((open_ch, close_ch, is_open)) = bracket_pair_for(ch) {
        if is_open {
            let mut depth = 1usize;
            for (i, cell) in cells.iter().enumerate().skip(target_idx + 1) {
                if cell.ch == open_ch {
                    depth += 1;
                } else if cell.ch == close_ch {
                    depth -= 1;
                    if depth == 0 {
                        return (target_idx + 1 < i).then_some((target_idx + 1, i - 1));
                    }
                }
            }
        } else {
            let mut depth = 1usize;
            for i in (0..target_idx).rev() {
                if cells[i].ch == close_ch {
                    depth += 1;
                } else if cells[i].ch == open_ch {
                    depth -= 1;
                    if depth == 0 {
                        return (i + 1 < target_idx).then_some((i + 1, target_idx - 1));
                    }
                }
            }
        }
        return None;
    }

    None
}

fn is_backslash_escaped(cells: &[LogicalCell], idx: usize) -> bool {
    let mut backslashes = 0usize;
    let mut i = idx;
    while i > 0 && cells[i - 1].ch == '\\' {
        backslashes += 1;
        i -= 1;
    }
    backslashes % 2 == 1
}

fn bracket_pair_for(ch: char) -> Option<(char, char, bool)> {
    match ch {
        '(' => Some(('(', ')', true)),
        ')' => Some(('(', ')', false)),
        '[' => Some(('[', ']', true)),
        ']' => Some(('[', ']', false)),
        '{' => Some(('{', '}', true)),
        '}' => Some(('{', '}', false)),
        '<' => Some(('<', '>', true)),
        '>' => Some(('<', '>', false)),
        _ => None,
    }
}

// ── Tier 6: Compound identifiers ─────────────────────────────────────────────

fn is_non_cjk_word_char(ch: char) -> bool {
    (ch == '_' || ch.is_alphanumeric()) && !is_cjk(ch)
}

fn find_compound_identifier_span(
    cells: &[LogicalCell],
    target_idx: usize,
) -> Option<(usize, usize)> {
    let ch = cells[target_idx].ch;
    let seed_candidates: [Option<usize>; 4] = if is_non_cjk_word_char(ch) {
        [Some(target_idx), None, None, None]
    } else if matches!(ch, '-' | '.' | ':') {
        [
            target_idx
                .checked_add(1)
                .filter(|&i| i < cells.len() && is_non_cjk_word_char(cells[i].ch)),
            target_idx
                .checked_sub(1)
                .filter(|&i| is_non_cjk_word_char(cells[i].ch)),
            target_idx
                .checked_add(2)
                .filter(|&i| ch == ':' && i < cells.len() && is_non_cjk_word_char(cells[i].ch)),
            target_idx
                .checked_sub(2)
                .filter(|&i| ch == ':' && is_non_cjk_word_char(cells[i].ch)),
        ]
    } else {
        return None;
    };

    for seed in seed_candidates.into_iter().flatten() {
        let (left, right) = scan_compound_from_seed(cells, seed);
        if left <= target_idx && target_idx <= right {
            return Some((left, right));
        }
    }
    None
}

fn scan_compound_from_seed(cells: &[LogicalCell], seed_idx: usize) -> (usize, usize) {
    let mut left = seed_idx;
    loop {
        if left > 0 && is_non_cjk_word_char(cells[left - 1].ch) {
            left -= 1;
        } else if left >= 2
            && matches!(cells[left - 1].ch, '-' | '.')
            && is_non_cjk_word_char(cells[left - 2].ch)
        {
            left -= 2;
        } else if left >= 3
            && cells[left - 1].ch == ':'
            && cells[left - 2].ch == ':'
            && is_non_cjk_word_char(cells[left - 3].ch)
        {
            left -= 3;
        } else {
            break;
        }
    }

    // Optional leading CLI flag dashes (`-f`, `--no-default-features`) or dotfile prefix (`.env`).
    if left >= 2
        && cells[left - 1].ch == '-'
        && cells[left - 2].ch == '-'
        && (left == 2 || (cells[left - 3].ch != '-' && !is_non_cjk_word_char(cells[left - 3].ch)))
    {
        left -= 2;
    } else if left >= 1
        && ((cells[left - 1].ch == '-'
            && (left == 1
                || (cells[left - 2].ch != '-' && !is_non_cjk_word_char(cells[left - 2].ch))))
            || (cells[left - 1].ch == '.'
                && (left == 1
                    || (cells[left - 2].ch != '.' && !is_non_cjk_word_char(cells[left - 2].ch)))))
    {
        left -= 1;
    }

    let mut right = seed_idx;
    loop {
        if right + 1 < cells.len() && is_non_cjk_word_char(cells[right + 1].ch) {
            right += 1;
        } else if right + 2 < cells.len()
            && matches!(cells[right + 1].ch, '-' | '.')
            && is_non_cjk_word_char(cells[right + 2].ch)
        {
            right += 2;
        } else if right + 3 < cells.len()
            && cells[right + 1].ch == ':'
            && cells[right + 2].ch == ':'
            && is_non_cjk_word_char(cells[right + 3].ch)
        {
            right += 3;
        } else {
            break;
        }
    }

    (left, right)
}
