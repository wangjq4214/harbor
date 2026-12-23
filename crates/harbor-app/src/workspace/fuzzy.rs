//! Deterministic, Unicode-safe subsequence fuzzy matching and ranking.

use std::ops::Range;

const BASE_SCORE: i32 = 16;
const CONSECUTIVE_BONUS: i32 = 18;
const WORD_START_BONUS: i32 = 24;
const SEPARATOR_BOUNDARY_BONUS: i32 = 24;
const CAMEL_BOUNDARY_BONUS: i32 = 12;
const GAP_START_PENALTY: i32 = 2;
const GAP_EXTEND_PENALTY: i32 = 1;
const MAX_LEADING_PENALTY: i32 = 12;
const PREFIX_BONUS: i32 = 16;
const EXACT_BONUS: i32 = 32;
const MAX_DP_CELLS: usize = 16_384;

/// A fuzzy match result carrying its ranking score and valid UTF-8 byte-range
/// spans on the original target string (sorted and merged).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FuzzyMatch {
    pub score: i32,
    pub spans: Vec<Range<usize>>,
}

#[derive(Clone, Copy)]
struct FoldedChar {
    folded: char,
    orig_start: usize,
    orig_end: usize,
    bonus: i32,
}

/// Returns `true` when `query` is empty or contains only Unicode whitespace.
pub fn is_empty_query(query: &str) -> bool {
    query.chars().all(char::is_whitespace)
}

/// Matches `query` as a case-insensitive Unicode subsequence of `target`,
/// ignoring whitespace characters in `query`.
///
/// Returns `None` if `query` is empty/whitespace-only or is not a subsequence
/// of `target`.
pub fn fuzzy_match(query: &str, target: &str) -> Option<FuzzyMatch> {
    let query_chars: Vec<char> = query
        .chars()
        .filter(|ch| !ch.is_whitespace())
        .flat_map(char::to_lowercase)
        .collect();
    if query_chars.is_empty() {
        return None;
    }

    let folded = fold_target(target);
    let m = query_chars.len();
    let n = folded.len();
    if m > n {
        return None;
    }

    if !is_subsequence(&query_chars, &folded) {
        return None;
    }

    let (score, matched_indices) = if m.saturating_mul(n) <= MAX_DP_CELLS {
        dp_match(&query_chars, &folded)
    } else {
        greedy_match(&query_chars, &folded)
    };

    let spans = merge_spans(&folded, &matched_indices);
    Some(FuzzyMatch { score, spans })
}

fn fold_target(target: &str) -> Vec<FoldedChar> {
    let mut folded = Vec::with_capacity(target.len());
    let mut prev_orig: Option<char> = None;

    for (byte_idx, orig_ch) in target.char_indices() {
        let orig_end = byte_idx + orig_ch.len_utf8();
        let bonus = boundary_bonus(prev_orig, orig_ch);
        for (part_idx, lc) in orig_ch.to_lowercase().enumerate() {
            folded.push(FoldedChar {
                folded: lc,
                orig_start: byte_idx,
                orig_end,
                bonus: if part_idx == 0 { bonus } else { 0 },
            });
        }
        prev_orig = Some(orig_ch);
    }

    folded
}

fn boundary_bonus(prev: Option<char>, current: char) -> i32 {
    match prev {
        None => WORD_START_BONUS,
        Some(prev) if prev.is_whitespace() || matches!(prev, '-' | '.' | '/' | '_' | ':') => {
            SEPARATOR_BOUNDARY_BONUS
        }
        Some(prev) if prev.is_lowercase() && current.is_uppercase() => CAMEL_BOUNDARY_BONUS,
        Some(_) => 0,
    }
}

fn is_subsequence(query: &[char], target: &[FoldedChar]) -> bool {
    let mut qi = 0;
    for ch in target {
        if ch.folded == query[qi] {
            qi += 1;
            if qi == query.len() {
                return true;
            }
        }
    }
    false
}

fn dp_match(query: &[char], target: &[FoldedChar]) -> (i32, Vec<usize>) {
    let m = query.len();
    let n = target.len();
    let neg_inf = i32::MIN / 4;

    let mut prev_best = vec![neg_inf; n];
    let mut curr_best = vec![neg_inf; n];
    let mut prev_first = vec![0usize; n];
    let mut curr_first = vec![0usize; n];
    let mut prev_idx = vec![usize::MAX; m * n];

    // Row 0: match first query char anywhere.
    for j in 0..n {
        if target[j].folded == query[0] {
            let leading = (j as i32).min(MAX_LEADING_PENALTY);
            prev_best[j] = BASE_SCORE + target[j].bonus - leading;
            prev_first[j] = j;
        }
    }

    // Rows 1..m: affine gap DP with consecutive match bonus.
    // Skipping g = j - k - 1 >= 1 chars costs GAP_START_PENALTY + g * GAP_EXTEND_PENALTY.
    // With GAP_START_PENALTY = 2 and GAP_EXTEND_PENALTY = 1:
    //   gap_cost(k, j) = 2 + (j - k - 1) = (1 + j) - k
    // So maximizing (prev_best[k] - gap_cost(k, j)) over k <= j - 2 is equivalent to
    // maximizing (prev_best[k] + k * GAP_EXTEND_PENALTY) incrementally.
    for (i, &q_ch) in query.iter().enumerate().skip(1) {
        curr_best.fill(neg_inf);
        let mut best_gap_key = neg_inf;
        let mut best_gap_k = usize::MAX;
        let row_offset = i * n;

        for j in i..n {
            if j >= 2 {
                let k = j - 2;
                if prev_best[k] > neg_inf {
                    let key = prev_best[k] + (k as i32) * GAP_EXTEND_PENALTY;
                    // Prefer larger k on ties for tighter spans.
                    if best_gap_k == usize::MAX || key >= best_gap_key {
                        best_gap_key = key;
                        best_gap_k = k;
                    }
                }
            }

            if target[j].folded != q_ch {
                continue;
            }

            let mut best_score = neg_inf;
            let mut best_k = usize::MAX;

            // Consecutive transition from k = j - 1.
            if prev_best[j - 1] > neg_inf {
                let cand = prev_best[j - 1] + BASE_SCORE + CONSECUTIVE_BONUS + target[j].bonus;
                best_score = cand;
                best_k = j - 1;
            }

            // Gap transition from best k <= j - 2.
            if best_gap_k != usize::MAX {
                let gap_len = (j - best_gap_k - 1) as i32;
                let gap_cost = GAP_START_PENALTY + gap_len * GAP_EXTEND_PENALTY;
                let cand = prev_best[best_gap_k] - gap_cost + BASE_SCORE + target[j].bonus;
                if cand > best_score {
                    best_score = cand;
                    best_k = best_gap_k;
                }
            }

            if best_k != usize::MAX {
                curr_best[j] = best_score;
                curr_first[j] = prev_first[best_k];
                prev_idx[row_offset + j] = best_k;
            }
        }

        std::mem::swap(&mut prev_best, &mut curr_best);
        std::mem::swap(&mut prev_first, &mut curr_first);
    }

    // Select best ending index, preferring earlier j on ties.
    let mut final_score = neg_inf;
    let mut end_j = 0usize;
    for j in (m - 1)..n {
        if prev_best[j] <= neg_inf {
            continue;
        }
        let end_bonus = if prev_first[j] == 0 && j == m - 1 {
            if m == n { EXACT_BONUS } else { PREFIX_BONUS }
        } else {
            0
        };
        let total = prev_best[j] + end_bonus;
        if total > final_score {
            final_score = total;
            end_j = j;
        }
    }

    let mut matched = vec![0usize; m];
    let mut j = end_j;
    for i in (0..m).rev() {
        matched[i] = j;
        if i > 0 {
            j = prev_idx[i * n + j];
        }
    }

    (final_score, matched)
}

fn greedy_match(query: &[char], target: &[FoldedChar]) -> (i32, Vec<usize>) {
    let mut matched = Vec::with_capacity(query.len());
    let mut qi = 0;
    let mut score = 0;
    let mut prev_j: Option<usize> = None;

    for (j, ch) in target.iter().enumerate() {
        if ch.folded == query[qi] {
            match prev_j {
                None => {
                    score += BASE_SCORE + ch.bonus - (j as i32).min(MAX_LEADING_PENALTY);
                }
                Some(pj) if pj + 1 == j => {
                    score += BASE_SCORE + CONSECUTIVE_BONUS + ch.bonus;
                }
                Some(pj) => {
                    let gap_len = (j - pj - 1) as i32;
                    let gap_cost = GAP_START_PENALTY + gap_len * GAP_EXTEND_PENALTY;
                    score += BASE_SCORE + ch.bonus - gap_cost;
                }
            }
            matched.push(j);
            prev_j = Some(j);
            qi += 1;
            if qi == query.len() {
                break;
            }
        }
    }

    if matched.first() == Some(&0) && matched.last() == Some(&(query.len() - 1)) {
        if query.len() == target.len() {
            score += EXACT_BONUS;
        } else {
            score += PREFIX_BONUS;
        }
    }

    (score, matched)
}

fn merge_spans(target: &[FoldedChar], matched_indices: &[usize]) -> Vec<Range<usize>> {
    let mut spans: Vec<Range<usize>> = Vec::with_capacity(matched_indices.len());
    for &idx in matched_indices {
        let range = target[idx].orig_start..target[idx].orig_end;
        if let Some(last) = spans.last_mut()
            && range.start <= last.end
        {
            last.end = last.end.max(range.end);
            continue;
        }
        spans.push(range);
    }
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_valid_spans(target: &str, spans: &[Range<usize>]) {
        let mut prev_end = 0;
        for (i, span) in spans.iter().enumerate() {
            assert!(span.start < span.end, "empty span in {target:?}: {span:?}");
            assert!(
                span.end <= target.len(),
                "out-of-bounds span in {target:?}: {span:?}"
            );
            assert!(
                target.is_char_boundary(span.start) && target.is_char_boundary(span.end),
                "non-char-boundary span in {target:?}: {span:?}"
            );
            if i > 0 {
                assert!(
                    span.start > prev_end,
                    "unmerged adjacent/overlapping spans in {target:?}: {spans:?}"
                );
            }
            prev_end = span.end;
        }
    }

    fn highlighted_text<'a>(target: &'a str, spans: &[Range<usize>]) -> Vec<&'a str> {
        spans.iter().map(|r| &target[r.clone()]).collect()
    }

    #[test]
    fn empty_and_whitespace_only_queries_return_none() {
        assert!(is_empty_query(""));
        assert!(is_empty_query("   \t\n\u{00a0}"));
        assert!(!is_empty_query(" a "));
        assert_eq!(fuzzy_match("", "New tab"), None);
        assert_eq!(fuzzy_match("   \t ", "New tab"), None);
    }

    #[test]
    fn subsequence_ignores_query_whitespace_and_rejects_non_subsequence() {
        for query in ["nt", "newtab", "new tab", "  New   Tab  "] {
            let m = fuzzy_match(query, "New tab").expect("should match New tab");
            assert_valid_spans("New tab", &m.spans);
        }
        assert_eq!(
            highlighted_text("New tab", &fuzzy_match("nt", "New tab").unwrap().spans),
            ["N", "t"]
        );
        assert_eq!(
            highlighted_text("New tab", &fuzzy_match("new tab", "New tab").unwrap().spans),
            ["New", "tab"]
        );
        assert_eq!(fuzzy_match("tn", "New tab"), None);
        assert_eq!(fuzzy_match("zzz", "New tab"), None);
    }

    #[test]
    fn ranking_rewards_exact_prefix_boundary_consecutive_and_tight_spans() {
        let exact = fuzzy_match("tab", "tab").unwrap();
        let prefix = fuzzy_match("tab", "tabs").unwrap();
        let word_boundary = fuzzy_match("tab", "New tab").unwrap();
        let mid_word = fuzzy_match("tab", "stable").unwrap();
        let scattered = fuzzy_match("tab", "txayb").unwrap();

        assert!(exact.score > prefix.score, "exact > prefix");
        assert!(prefix.score > word_boundary.score, "prefix > word_boundary");
        assert!(
            word_boundary.score > mid_word.score,
            "word_boundary > mid_word"
        );
        assert!(mid_word.score > scattered.score, "consecutive > scattered");
    }

    #[test]
    fn dp_prefers_contiguous_word_over_scattered_prefix() {
        let target = "Toggle compact tab rail";
        let m = fuzzy_match("tab", target).expect("should match");
        assert_valid_spans(target, &m.spans);
        assert_eq!(highlighted_text(target, &m.spans), ["tab"]);
    }

    #[test]
    fn separator_and_camel_case_boundaries_and_span_tightness() {
        let target = "Split left/right";
        let m = fuzzy_match("sp lr", target).expect("should match");
        assert_valid_spans(target, &m.spans);
        assert_eq!(highlighted_text(target, &m.spans), ["Sp", "l", "r"]);

        let tight = fuzzy_match("abc", "a_bc").unwrap();
        let loose = fuzzy_match("abc", "a____b____c").unwrap();
        assert!(tight.score > loose.score);

        let camel = fuzzy_match("cb", "copyBuffer").unwrap();
        assert_valid_spans("copyBuffer", &camel.spans);
        assert_eq!(highlighted_text("copyBuffer", &camel.spans), ["c", "B"]);
    }

    #[test]
    fn unicode_multibyte_and_length_changing_case_folds_stay_valid() {
        let cjk = "工作 shell";
        let m = fuzzy_match("工sh", cjk).expect("CJK + ASCII match");
        assert_valid_spans(cjk, &m.spans);
        assert_eq!(highlighted_text(cjk, &m.spans), ["工", "sh"]);

        // 'İ' (U+0130, 2 UTF-8 bytes) folds to "i\u{0307}" (2 chars, 3 UTF-8 bytes).
        let dotted = "İstanbul terminal";
        let m = fuzzy_match("is", dotted).expect("Turkish dotted I match");
        assert_valid_spans(dotted, &m.spans);
        assert_eq!(highlighted_text(dotted, &m.spans), ["İs"]);

        let m_full = fuzzy_match("i\u{0307}t", dotted).expect("full folded char match");
        assert_valid_spans(dotted, &m_full.spans);
        assert_eq!(highlighted_text(dotted, &m_full.spans), ["İ", "t"]);

        // Combining mark target.
        let combined = "Cafe\u{0301} shell";
        let m = fuzzy_match("cs", combined).expect("combining mark match");
        assert_valid_spans(combined, &m.spans);
        assert_eq!(highlighted_text(combined, &m.spans), ["C", "s"]);
    }

    #[test]
    fn large_target_uses_greedy_fallback_safely() {
        let target = "a".repeat(500) + "target_end";
        let query = "a".repeat(40) + "end";
        let m = fuzzy_match(&query, &target).expect("greedy match");
        assert_valid_spans(&target, &m.spans);
    }
}
