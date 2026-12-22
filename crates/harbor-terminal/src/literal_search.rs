//! Cooperative, headless literal search over the bounded retained-content API.
//!
//! `LiteralSearch` is a query/lifetime gate, not a scheduler or session owner.
//! Call `start` for requested work, `SearchJob::step` outside painting, `accept`
//! before publication and `target` again before navigation. Hosts must cancel on
//! actual session close/replacement; shell EOF alone is not a cancellation signal.
//! Store `AcceptedSearch` plus an index, not a bare `ActionTarget`, for later
//! search activation: the neutral target alone does not carry query authorization.
//!
//! Matching is exact, case-sensitive UTF-8 (including overlapping occurrences).
//! Byte occurrences expand outward to complete shared text units; identical
//! expanded ranges are deduplicated. No normalization, regex or source mutation.
//! Soft wraps/pages join; hard breaks, including empty lines, reset the matcher.
//!
//! Limits: 128 query bytes, 1024 result ranges, one `ReadBudget` page per step
//! (default and hard maxima are those of `read_model`). Streaming KMP retains no
//! history text, only a <=128-byte pattern/prefix table and <=129 one-unit proofs
//! (128 at step boundaries). Each result has <=128 row proofs. Joining a match
//! performs <=128 joins, each copying <=128 proofs. Scanning performs <=2 byte
//! comparisons per input byte amortized; counters expose actual work. Cancellation
//! is checked before/after the bounded read, every unit and every 256 scanned
//! bytes. A read/individual bounded range operation is not interruptible. Cancel
//! marks an atomic token immediately; a delayed job releases its bounded resources
//! on its next step or drop. No worker, queue, result archive or retry is retained.
//! These are per-owned-job/result bounds, not permission for an unbounded host
//! queue: a host must drop obsolete jobs/completions instead of archiving them.
//! The suffix deque's allocated capacity is <=256 records (<=129 live); results
//! retain <=1024 records. Allocator bookkeeping is not counted as text payload.
//!
//! Continuations capture a fixed scope end. After output, explicitly rebase the
//! checkpoint and refresh suffix evidence; incompatible content makes work stale,
//! never silently joins revisions. Untouched history can therefore make forward
//! progress under output. Any revision change makes negative coverage partial,
//! even when positive ranges survive validation. Complete means the selected scope
//! at one unchanged revision, not all future output or all history. Stale work
//! needs a fresh explicitly requested job; no hidden full-history restart.
//!
//! ```
//! use harbor_terminal::{Terminal, literal_search::{LiteralSearch, SearchStatus},
//!     read_model::{ReadBudget, ReadScope}};
//! let mut terminal = Terminal::new_headless(2, 4);
//! terminal.put_str("abcdef");
//! let mut search = LiteralSearch::default();
//! let mut job = search.start(&terminal, "cde",
//!     ReadScope::Retained { start_row: 0, row_count: usize::MAX },
//!     ReadBudget::default()).unwrap();
//! while job.step(&terminal) == SearchStatus::Running {}
//! let results = search.accept(&terminal, job.into_results()).unwrap();
//! assert_eq!(results.ranges().len(), 1);
//! assert!(search.target(&terminal, &results, 0).is_some());
//! search.cancel();
//! assert!(search.target(&terminal, &results, 0).is_none());
//! ```

use std::collections::VecDeque;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use regex::{Regex, RegexBuilder};

use crate::Terminal;
use crate::read_model::{
    ActionTarget, ContentRange, ContentVersion, FragmentEnd, LogicalLineId, MAX_READ_ROWS,
    ReadBudget, ReadContinuation, ReadError, ReadScope, RowProof, TargetAction, fresh_identity,
};

pub const MAX_QUERY_BYTES: usize = MAX_READ_ROWS;
pub const MAX_SEARCH_RESULTS: usize = 1024;
pub const CANCEL_SCAN_BYTES: usize = 256;
pub const MAX_LOGICAL_LINE_BYTES: usize = 64 * 1024;
pub const REGEX_SIZE_LIMIT: usize = 64 * 1024;
pub const REGEX_DFA_SIZE_LIMIT: usize = 64 * 1024;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SearchOptions {
    pub case_sensitive: bool,
    pub regex: bool,
}

impl Default for SearchOptions {
    fn default() -> Self {
        Self {
            case_sensitive: true,
            regex: false,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct QueryId(u64);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SearchProvenance {
    pub query: QueryId,
    /// Original consistency point, including engine/session, buffer and generation.
    pub content: ContentVersion,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum QueryError {
    Empty,
    TooLong,
    InvalidBudget,
    InvalidRegex,
    RegexTooLarge,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PartialReason {
    ContentChanged,
    ResultLimit,
    LineBufferLimit,
    Read(ReadError),
    /// Exhausted the stream's byte-position representation; never wrap offsets.
    PositionLimit,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SearchStatus {
    Running,
    Complete,
    Partial(PartialReason),
    Stale,
    Cancelled,
}

/// Per-step work, not cumulative history coverage. Copy/row counts describe
/// successful pages; a failed boundary read exposes no page counters, but still
/// obeys the submitted hard budget. `read_calls` includes that failed attempt.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct SearchWork {
    /// At most one read (strict or explicitly rebased) per step.
    pub read_calls: usize,
    pub rows_visited: usize,
    pub copied_units: usize,
    pub copied_payload_bytes: usize,
    pub scanned_bytes: usize,
    pub comparisons: usize,
    pub range_refreshes: usize,
    pub range_joins: usize,
}

/// Owned completion or partial progress. Fields cannot be forged into provenance.
/// This is NOT actionable until accepted, nor is acceptance perpetual validity.
#[derive(Debug)]
pub struct SearchResults {
    provenance: SearchProvenance,
    observed: ContentVersion,
    scope: ReadScope,
    selected_rows: Option<usize>,
    scope_clipped: bool,
    status: SearchStatus,
    ranges: Vec<ContentRange>,
}

impl SearchResults {
    pub fn provenance(&self) -> SearchProvenance {
        self.provenance
    }
    pub fn observed_version(&self) -> ContentVersion {
        self.observed
    }
    pub fn scope(&self) -> ReadScope {
        self.scope
    }
    pub fn selected_rows(&self) -> Option<usize> {
        self.selected_rows
    }
    pub fn scope_clipped(&self) -> bool {
        self.scope_clipped
    }
    pub fn status(&self) -> SearchStatus {
        self.status
    }
    pub fn ranges(&self) -> &[ContentRange] {
        &self.ranges
    }
}

/// Prepared presentation data. Revalidate at every later publication/navigation;
/// callers must never treat a stored range or this wrapper as a permanent lease.
#[derive(Debug)]
pub struct AcceptedSearch(SearchResults);

impl AcceptedSearch {
    pub fn results(&self) -> &SearchResults {
        &self.0
    }
    pub fn ranges(&self) -> &[ContentRange] {
        self.0.ranges()
    }
    /// Consumes the wrapper for re-publication through `LiteralSearch::accept`.
    pub fn into_results(self) -> SearchResults {
        self.0
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Rejection {
    ObsoleteQuery,
    WrongContent,
    StaleWork,
    StaleText,
}

struct CurrentQuery {
    provenance: SearchProvenance,
    cancelled: Arc<AtomicBool>,
}

/// Retains one current ID/token, not a query string or prior jobs/results.
#[derive(Default)]
pub struct LiteralSearch {
    current: Option<CurrentQuery>,
}

impl LiteralSearch {
    /// Invalid input leaves the current query intact. Starting valid work cancels
    /// the previous query; the returned job can be moved, but is not cloneable.
    pub fn start(
        &mut self,
        terminal: &Terminal,
        query: &str,
        scope: ReadScope,
        budget: ReadBudget,
    ) -> Result<SearchJob, QueryError> {
        self.start_with_options(terminal, query, SearchOptions::default(), scope, budget)
    }

    /// Starts a bounded search with explicit case-sensitivity and regex options.
    /// Exact case-sensitive literal searches retain the streaming KMP path.
    /// Invalid or oversized patterns leave the current query intact.
    pub fn start_with_options(
        &mut self,
        terminal: &Terminal,
        query: &str,
        options: SearchOptions,
        scope: ReadScope,
        budget: ReadBudget,
    ) -> Result<SearchJob, QueryError> {
        if query.is_empty() {
            return Err(QueryError::Empty);
        }
        if query.len() > MAX_QUERY_BYTES {
            return Err(QueryError::TooLong);
        }
        budget.validate().map_err(|_| QueryError::InvalidBudget)?;
        let mode = if options.case_sensitive && !options.regex {
            let pattern = query.as_bytes().to_vec();
            let mut prefix = vec![0; pattern.len()];
            let mut matched = 0;
            for i in 1..pattern.len() {
                while matched > 0 && pattern[i] != pattern[matched] {
                    matched = prefix[matched - 1];
                }
                if pattern[i] == pattern[matched] {
                    matched += 1;
                }
                prefix[i] = matched;
            }
            ScanMode::Kmp(KmpState {
                pattern,
                prefix,
                matched: 0,
                bytes: 0,
                recent: VecDeque::new(),
            })
        } else {
            let pattern = if options.regex {
                query.to_owned()
            } else {
                regex::escape(query)
            };
            let compiled = RegexBuilder::new(&pattern)
                .case_insensitive(!options.case_sensitive)
                .size_limit(REGEX_SIZE_LIMIT)
                .dfa_size_limit(REGEX_DFA_SIZE_LIMIT)
                .build()
                .map_err(|err| match err {
                    regex::Error::CompiledTooBig(_) => QueryError::RegexTooLarge,
                    _ => QueryError::InvalidRegex,
                })?;
            ScanMode::Regex(RegexState {
                regex: compiled,
                text: String::new(),
                units: Vec::new(),
                overflowed: false,
                any_line_overflowed: false,
            })
        };
        self.cancel();
        let provenance = SearchProvenance {
            query: QueryId(fresh_identity()),
            content: terminal.content_version(),
        };
        let cancelled = Arc::new(AtomicBool::new(false));
        self.current = Some(CurrentQuery {
            provenance,
            cancelled: cancelled.clone(),
        });
        Ok(SearchJob {
            cancelled,
            budget,
            work: SearchWork::default(),
            results: SearchResults {
                provenance,
                observed: provenance.content,
                scope,
                selected_rows: None,
                scope_clipped: false,
                status: SearchStatus::Running,
                ranges: Vec::new(),
            },
            scan: Some(ScanState {
                mode,
                continuation: None,
            }),
        })
    }

    /// Also use for session close/replacement. Does not infer shell/process EOF.
    pub fn cancel(&mut self) {
        if let Some(old) = self.current.take() {
            old.cancelled.store(true, Ordering::Release);
        }
    }

    fn eligible(&self, terminal: &Terminal, results: &SearchResults) -> Result<(), Rejection> {
        let current = self.current.as_ref().ok_or(Rejection::ObsoleteQuery)?;
        if current.provenance != results.provenance {
            return Err(Rejection::ObsoleteQuery);
        }
        if !results
            .provenance
            .content
            .same_generation(terminal.content_version())
        {
            return Err(Rejection::WrongContent);
        }
        if matches!(
            results.status,
            SearchStatus::Stale | SearchStatus::Cancelled
        ) {
            return Err(Rejection::StaleWork);
        }
        Ok(())
    }

    /// Bounded by 1024 ranges * 128 row proofs, with no source decoding. A single
    /// invalid range rejects the batch; callers may request fresh bounded work.
    /// Unchanged positive ranges may survive unrelated output, but old negative
    /// coverage can never be promoted to complete at a new revision.
    pub fn accept(
        &self,
        terminal: &Terminal,
        mut results: SearchResults,
    ) -> Result<AcceptedSearch, Rejection> {
        self.eligible(terminal, &results)?;
        for range in &mut results.ranges {
            *range = terminal
                .refresh_content_range(range)
                .ok_or(Rejection::StaleText)?;
        }
        results.observed = terminal.content_version();
        if results.status == SearchStatus::Complete
            && results.observed != results.provenance.content
        {
            results.status = SearchStatus::Partial(PartialReason::ContentChanged);
        }
        Ok(AcceptedSearch(results))
    }

    /// Neutral navigation data only; never moves a cursor, opens or executes.
    /// Checks live query/session/buffer/generation and text again, not just anchors.
    pub fn target(
        &self,
        terminal: &Terminal,
        results: &AcceptedSearch,
        index: usize,
    ) -> Option<ActionTarget> {
        self.eligible(terminal, &results.0).ok()?;
        let range = terminal.refresh_content_range(results.ranges().get(index)?)?;
        Some(ActionTarget {
            range,
            action: TargetAction::Navigate,
        })
    }
}

impl Drop for LiteralSearch {
    fn drop(&mut self) {
        self.cancel();
    }
}

#[derive(Clone, Copy)]
struct RecentUnit {
    end_byte: u64,
    line: LogicalLineId,
    atom_offset: usize,
    proof: RowProof,
}

struct KmpState {
    pattern: Vec<u8>,
    prefix: Vec<usize>,
    matched: usize,
    bytes: u64,
    recent: VecDeque<RecentUnit>,
}

#[derive(Clone, Copy)]
struct LineUnit {
    start_byte: usize,
    end_byte: usize,
    line: LogicalLineId,
    atom_offset: usize,
    proof: RowProof,
}

struct RegexState {
    regex: Regex,
    text: String,
    units: Vec<LineUnit>,
    overflowed: bool,
    any_line_overflowed: bool,
}

enum ScanMode {
    Kmp(KmpState),
    Regex(RegexState),
}

struct ScanState {
    mode: ScanMode,
    continuation: Option<ReadContinuation>,
}

/// No Terminal reference, full-page cache or full-history copy is retained.
/// `step` does one page; dropping is immediate bounded resource reclamation.
pub struct SearchJob {
    cancelled: Arc<AtomicBool>,
    budget: ReadBudget,
    scan: Option<ScanState>,
    results: SearchResults,
    work: SearchWork,
}

impl SearchJob {
    pub fn status(&self) -> SearchStatus {
        self.results.status
    }
    pub fn last_work(&self) -> SearchWork {
        self.work
    }

    fn stop(&mut self, status: SearchStatus) -> SearchStatus {
        self.results.status = status;
        self.scan = None;
        if matches!(status, SearchStatus::Cancelled | SearchStatus::Stale) {
            self.results.ranges = Vec::new();
        }
        status
    }

    /// Consumes the job, releasing pattern/suffix/continuation. Running results
    /// explicitly retain Running coverage; they are never complete no-match.
    pub fn into_results(mut self) -> SearchResults {
        if self.cancelled.load(Ordering::Acquire) {
            self.stop(SearchStatus::Cancelled);
        }
        self.results
    }

    pub fn step(&mut self, terminal: &Terminal) -> SearchStatus {
        let token = self.cancelled.clone();
        self.step_inner(terminal, || token.load(Ordering::Acquire))
    }

    // Injectable observation makes cancellation during a synchronous page/scan
    // deterministic in tests; production always observes the shared atomic token.
    fn step_inner(
        &mut self,
        terminal: &Terminal,
        mut cancelled: impl FnMut() -> bool,
    ) -> SearchStatus {
        self.work = SearchWork::default();
        if self.status() != SearchStatus::Running {
            return self.status();
        }
        if cancelled() {
            return self.stop(SearchStatus::Cancelled);
        }
        if !self
            .results
            .provenance
            .content
            .same_generation(terminal.content_version())
        {
            return self.stop(SearchStatus::Stale);
        }
        let scan = self.scan.as_mut().expect("running scan");
        if self.results.observed != terminal.content_version() {
            // Every retained suffix proof must survive before cross-page matching.
            match &mut scan.mode {
                ScanMode::Kmp(kmp) => {
                    for unit in &kmp.recent {
                        self.work.range_refreshes += 1;
                        if !terminal.valid_row_proof(unit.proof) {
                            return self.stop(SearchStatus::Stale);
                        }
                    }
                }
                ScanMode::Regex(state) => {
                    for unit in &state.units {
                        self.work.range_refreshes += 1;
                        if !terminal.valid_row_proof(unit.proof) {
                            return self.stop(SearchStatus::Stale);
                        }
                    }
                }
            }
            if let Some(cursor) = &scan.continuation {
                let Ok(rebased) = terminal.rebase_content_read(cursor) else {
                    return self.stop(SearchStatus::Stale);
                };
                scan.continuation = Some(rebased);
            }
        }
        self.results.observed = terminal.content_version();
        self.work.read_calls = 1;
        let page = match &scan.continuation {
            Some(cursor) => terminal.continue_content_scan(cursor, self.budget),
            None => terminal.scan_content(self.results.scope, self.budget),
        };
        let page = match page {
            Ok(page) => page,
            Err(ReadError::StaleContinuation) => return self.stop(SearchStatus::Stale),
            Err(error) => return self.stop(SearchStatus::Partial(PartialReason::Read(error))),
        };
        self.work.rows_visited = page.rows_visited;
        self.work.copied_units = page.copied_units;
        self.work.copied_payload_bytes = page.copied_payload_bytes;
        self.results.selected_rows = Some(page.selected_rows);
        self.results.scope_clipped = page.scope_clipped;
        if cancelled() {
            return self.stop(SearchStatus::Cancelled);
        }
        let scan = self.scan.as_mut().expect("running scan");
        let finished = page.continuation.is_none();
        match &mut scan.mode {
            ScanMode::Kmp(kmp) => {
                let text_bytes = page.text.as_bytes();
                for fragment in &page.fragments {
                    // Guard logical adjacency as well as version proofs. Empty fragments
                    // do not invent searchable characters or a missing retained prefix.
                    if let Some(previous) = kmp.recent.back()
                        && (previous.line != fragment.line
                            || previous.atom_offset + 1 != fragment.atom_start)
                    {
                        kmp.reset_line();
                    }
                    for i in 0..fragment.unit_len {
                        if cancelled() {
                            return self.stop(SearchStatus::Cancelled);
                        }
                        let unit_idx = fragment.unit_start + i;
                        let byte_start = if unit_idx == 0 {
                            0
                        } else {
                            page.unit_ends[unit_idx - 1] as usize
                        };
                        let byte_end = page.unit_ends[unit_idx] as usize;
                        let unit_bytes = &text_bytes[byte_start..byte_end];
                        let Some(end_byte) = kmp.bytes.checked_add(unit_bytes.len() as u64) else {
                            return self.stop(SearchStatus::Partial(PartialReason::PositionLimit));
                        };
                        kmp.recent.push_back(RecentUnit {
                            end_byte,
                            line: fragment.line,
                            atom_offset: fragment.atom_start + i,
                            proof: fragment.proof,
                        });
                        for &byte in unit_bytes {
                            if self.work.scanned_bytes.is_multiple_of(CANCEL_SCAN_BYTES)
                                && cancelled()
                            {
                                return self.stop(SearchStatus::Cancelled);
                            }
                            self.work.scanned_bytes += 1;
                            kmp.bytes += 1;
                            let start = kmp.bytes.saturating_sub(kmp.pattern.len() as u64);
                            while kmp
                                .recent
                                .front()
                                .is_some_and(|unit| unit.end_byte <= start)
                            {
                                kmp.recent.pop_front();
                            }
                            loop {
                                self.work.comparisons += 1;
                                if byte == kmp.pattern[kmp.matched] {
                                    kmp.matched += 1;
                                    break;
                                }
                                if kmp.matched == 0 {
                                    break;
                                }
                                kmp.matched = kmp.prefix[kmp.matched - 1];
                            }
                            if kmp.matched == kmp.pattern.len() {
                                let first = *kmp.recent.front().expect("matched source");
                                let last = *kmp.recent.back().expect("matched source");
                                let mut rows = vec![first.proof];
                                for unit in kmp.recent.iter().skip(1) {
                                    self.work.range_joins += 1;
                                    if rows.last() != Some(&unit.proof) {
                                        rows.push(unit.proof);
                                    }
                                }
                                let range = ContentRange::from_unit_proofs(
                                    page.version,
                                    first.line,
                                    first.atom_offset,
                                    last.atom_offset + 1,
                                    rows,
                                );
                                if !self.results.ranges.last().is_some_and(|last| {
                                    last.start() == range.start() && last.end() == range.end()
                                }) {
                                    self.results.ranges.push(range);
                                    if self.results.ranges.len() == MAX_SEARCH_RESULTS {
                                        return self.stop(SearchStatus::Partial(
                                            PartialReason::ResultLimit,
                                        ));
                                    }
                                }
                                kmp.matched = kmp.prefix[kmp.matched - 1];
                            }
                        }
                    }
                    if matches!(
                        fragment.end,
                        FragmentEnd::HardBreak | FragmentEnd::RetainedEnd
                    ) {
                        kmp.reset_line();
                    }
                }
            }
            ScanMode::Regex(state) => {
                for fragment in &page.fragments {
                    if let Some(previous) = state.units.last()
                        && (previous.line != fragment.line
                            || previous.atom_offset + 1 != fragment.atom_start)
                        && let Some(stop) = flush_regex_line(
                            state,
                            page.version,
                            &mut self.results.ranges,
                            &mut self.work,
                            &mut cancelled,
                        )
                    {
                        return self.stop(stop);
                    }
                    for i in 0..fragment.unit_len {
                        if cancelled() {
                            return self.stop(SearchStatus::Cancelled);
                        }
                        let unit_idx = fragment.unit_start + i;
                        let byte_start = if unit_idx == 0 {
                            0
                        } else {
                            page.unit_ends[unit_idx - 1] as usize
                        };
                        let byte_end = page.unit_ends[unit_idx] as usize;
                        let unit_text = &page.text[byte_start..byte_end];
                        self.work.scanned_bytes += unit_text.len();
                        if !state.overflowed {
                            let fits = state
                                .text
                                .len()
                                .checked_add(unit_text.len())
                                .is_some_and(|len| len <= MAX_LOGICAL_LINE_BYTES);
                            if fits {
                                let start_byte = state.text.len();
                                state.text.push_str(unit_text);
                                let end_byte = state.text.len();
                                state.units.push(LineUnit {
                                    start_byte,
                                    end_byte,
                                    line: fragment.line,
                                    atom_offset: fragment.atom_start + i,
                                    proof: fragment.proof,
                                });
                            } else {
                                state.overflowed = true;
                                state.any_line_overflowed = true;
                                state.text.clear();
                                state.units.clear();
                            }
                        }
                    }
                    if matches!(
                        fragment.end,
                        FragmentEnd::HardBreak | FragmentEnd::RetainedEnd
                    ) && let Some(stop) = flush_regex_line(
                        state,
                        page.version,
                        &mut self.results.ranges,
                        &mut self.work,
                        &mut cancelled,
                    ) {
                        return self.stop(stop);
                    }
                }
                if finished
                    && let Some(stop) = flush_regex_line(
                        state,
                        page.version,
                        &mut self.results.ranges,
                        &mut self.work,
                        &mut cancelled,
                    )
                {
                    return self.stop(stop);
                }
            }
        }
        scan.continuation = page.continuation;
        if cancelled() {
            return self.stop(SearchStatus::Cancelled);
        }
        if finished {
            let line_overflowed = matches!(
                &scan.mode,
                ScanMode::Regex(state) if state.any_line_overflowed
            );
            let status = if self.results.observed != self.results.provenance.content {
                SearchStatus::Partial(PartialReason::ContentChanged)
            } else if line_overflowed {
                SearchStatus::Partial(PartialReason::LineBufferLimit)
            } else {
                SearchStatus::Complete
            };
            return self.stop(status);
        }
        self.status()
    }
}

impl KmpState {
    fn reset_line(&mut self) {
        self.matched = 0;
        self.bytes = 0;
        self.recent.clear();
    }
}

fn flush_regex_line(
    state: &mut RegexState,
    version: ContentVersion,
    ranges: &mut Vec<ContentRange>,
    work: &mut SearchWork,
    cancelled: &mut impl FnMut() -> bool,
) -> Option<SearchStatus> {
    if state.overflowed || state.text.is_empty() {
        state.text.clear();
        state.units.clear();
        state.overflowed = false;
        return None;
    }
    let mut pos = 0;
    let mut last_cancel_pos = 0;
    while pos <= state.text.len() {
        if pos.saturating_sub(last_cancel_pos) >= CANCEL_SCAN_BYTES {
            last_cancel_pos = pos;
            if cancelled() {
                state.text.clear();
                state.units.clear();
                state.overflowed = false;
                return Some(SearchStatus::Cancelled);
            }
        }
        let Some(matched) = state.regex.find_at(&state.text, pos) else {
            break;
        };
        if cancelled() {
            state.text.clear();
            state.units.clear();
            state.overflowed = false;
            return Some(SearchStatus::Cancelled);
        }
        if matched.start() == matched.end() {
            let Some(ch) = state.text[matched.end()..].chars().next() else {
                break;
            };
            pos = matched.end() + ch.len_utf8();
            continue;
        }
        let start_idx = state
            .units
            .partition_point(|unit| unit.end_byte <= matched.start());
        let Some(first) = state.units.get(start_idx) else {
            pos = matched.end();
            continue;
        };
        let mut rows = vec![first.proof];
        let mut last_atom_offset = first.atom_offset;
        let mut unjoinable = false;
        for unit in &state.units[start_idx + 1..] {
            if unit.start_byte >= matched.end() {
                break;
            }
            work.range_joins += 1;
            if rows.last() != Some(&unit.proof) {
                if rows.len() == MAX_READ_ROWS {
                    unjoinable = true;
                    break;
                }
                rows.push(unit.proof);
            }
            last_atom_offset = unit.atom_offset;
        }
        if unjoinable {
            state.any_line_overflowed = true;
        } else {
            let range = ContentRange::from_unit_proofs(
                version,
                first.line,
                first.atom_offset,
                last_atom_offset + 1,
                rows,
            );
            if !ranges
                .last()
                .is_some_and(|last| last.start() == range.start() && last.end() == range.end())
            {
                ranges.push(range);
                if ranges.len() == MAX_SEARCH_RESULTS {
                    state.text.clear();
                    state.units.clear();
                    state.overflowed = false;
                    return Some(SearchStatus::Partial(PartialReason::ResultLimit));
                }
            }
        }
        pos = matched.end();
    }
    state.text.clear();
    state.units.clear();
    state.overflowed = false;
    None
}

#[cfg(test)]
mod tests;
