//! Deterministic case-insensitive subsequence fuzzy matching for palette filtering.

use std::ops::Range;

const MATCH_BASE: i32 = 10;
const CONSECUTIVE_BONUS: i32 = 16;
const START_OF_STRING_BONUS: i32 = 20;
const WORD_BOUNDARY_BONUS: i32 = 14;
const CAMEL_BOUNDARY_BONUS: i32 = 10;
const GAP_OPEN_PENALTY: i32 = 3;
const GAP_EXTEND_PENALTY: i32 = 1;
const MAX_LEADING_PENALTY: i32 = 15;
const NEG_INF: i32 = i32::MIN / 4;

/// A subsequence match result with a deterministic score and merged original byte ranges.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FuzzyMatch {
    pub score: i32,
    pub matched_ranges: Vec<Range<usize>>,
}

struct CandChar {
    ch: char,
    byte_range: Range<usize>,
    is_word_boundary: bool,
    is_camel_boundary: bool,
}

fn is_separator(ch: char) -> bool {
    matches!(ch, ' ' | '-' | '_' | '.' | '/' | ':' | '(' | ')')
}

fn merge_ranges(mut ranges: Vec<Range<usize>>) -> Vec<Range<usize>> {
    ranges.sort_by_key(|range| (range.start, range.end));
    let mut merged: Vec<Range<usize>> = Vec::with_capacity(ranges.len());
    for range in ranges {
        if range.start >= range.end {
            continue;
        }
        if let Some(last) = merged.last_mut()
            && range.start <= last.end
        {
            last.end = last.end.max(range.end);
        } else {
            merged.push(range);
        }
    }
    merged
}

/// Matches `query` as a case-insensitive subsequence of `candidate`.
///
/// An empty query matches with score `0` and no highlight ranges. Non-empty queries use
/// deterministic dynamic programming to maximize consecutive, start-of-string, word-boundary,
/// and camelCase alignment scores while returning merged UTF-8 byte ranges in `candidate`.
pub fn fuzzy_match(query: &str, candidate: &str) -> Option<FuzzyMatch> {
    if query.is_empty() {
        return Some(FuzzyMatch {
            score: 0,
            matched_ranges: Vec::new(),
        });
    }

    let query_chars: Vec<char> = query.chars().flat_map(char::to_lowercase).collect();
    let mut cand_chars = Vec::with_capacity(candidate.len());
    let mut prev_orig: Option<char> = None;
    for (byte_idx, orig_ch) in candidate.char_indices() {
        let byte_range = byte_idx..byte_idx + orig_ch.len_utf8();
        let word_boundary = prev_orig.is_none_or(is_separator);
        let camel_boundary =
            prev_orig.is_some_and(|prev| prev.is_lowercase() && orig_ch.is_uppercase());
        for (sub_idx, lower_ch) in orig_ch.to_lowercase().enumerate() {
            cand_chars.push(CandChar {
                ch: lower_ch,
                byte_range: byte_range.clone(),
                is_word_boundary: sub_idx == 0 && word_boundary,
                is_camel_boundary: sub_idx == 0 && camel_boundary,
            });
        }
        prev_orig = Some(orig_ch);
    }

    let q_len = query_chars.len();
    let c_len = cand_chars.len();
    if q_len > c_len {
        return None;
    }

    // Fast subsequence existence check before allocating DP tables.
    let mut qi = 0;
    for cand in &cand_chars {
        if cand.ch == query_chars[qi] {
            qi += 1;
            if qi == q_len {
                break;
            }
        }
    }
    if qi < q_len {
        return None;
    }

    let total = q_len * c_len;
    let mut best_match = vec![NEG_INF; total];
    let mut best_skip = vec![NEG_INF; total];
    let mut prev_was_match = vec![false; total];
    let mut skip_from_match = vec![false; total];

    let idx = |i: usize, j: usize| i * c_len + j;

    for (j, cand) in cand_chars.iter().enumerate() {
        let boundary_bonus = if j == 0 {
            START_OF_STRING_BONUS
        } else if cand.is_word_boundary {
            WORD_BOUNDARY_BONUS
        } else if cand.is_camel_boundary {
            CAMEL_BOUNDARY_BONUS
        } else {
            0
        };
        if cand.ch == query_chars[0] {
            let leading_penalty = (j as i32).min(MAX_LEADING_PENALTY);
            best_match[idx(0, j)] = MATCH_BASE
                .saturating_add(boundary_bonus)
                .saturating_sub(leading_penalty);
        }
        if j > 0 {
            let from_match = best_match[idx(0, j - 1)].saturating_sub(GAP_OPEN_PENALTY);
            let from_skip = best_skip[idx(0, j - 1)].saturating_sub(GAP_EXTEND_PENALTY);
            if from_match >= from_skip && best_match[idx(0, j - 1)] > NEG_INF {
                best_skip[idx(0, j)] = from_match;
                skip_from_match[idx(0, j)] = true;
            } else if best_skip[idx(0, j - 1)] > NEG_INF {
                best_skip[idx(0, j)] = from_skip;
                skip_from_match[idx(0, j)] = false;
            }
        }
    }

    for (i, &q_ch) in query_chars.iter().enumerate().skip(1) {
        for (j, cand) in cand_chars.iter().enumerate().skip(i) {
            if cand.ch == q_ch {
                let boundary_bonus = if cand.is_word_boundary {
                    WORD_BOUNDARY_BONUS
                } else if cand.is_camel_boundary {
                    CAMEL_BOUNDARY_BONUS
                } else {
                    0
                };
                let pos_score = MATCH_BASE.saturating_add(boundary_bonus);
                let prev_m = best_match[idx(i - 1, j - 1)];
                let prev_s = best_skip[idx(i - 1, j - 1)];
                let consec = if prev_m > NEG_INF {
                    prev_m
                        .saturating_add(pos_score)
                        .saturating_add(CONSECUTIVE_BONUS)
                } else {
                    NEG_INF
                };
                let non_consec = if prev_s > NEG_INF {
                    prev_s.saturating_add(pos_score)
                } else {
                    NEG_INF
                };
                if consec > NEG_INF || non_consec > NEG_INF {
                    if consec >= non_consec {
                        best_match[idx(i, j)] = consec;
                        prev_was_match[idx(i, j)] = true;
                    } else {
                        best_match[idx(i, j)] = non_consec;
                        prev_was_match[idx(i, j)] = false;
                    }
                }
            }
            if j > i {
                let prev_m = best_match[idx(i, j - 1)];
                let prev_s = best_skip[idx(i, j - 1)];
                let from_match = if prev_m > NEG_INF {
                    prev_m.saturating_sub(GAP_OPEN_PENALTY)
                } else {
                    NEG_INF
                };
                let from_skip = if prev_s > NEG_INF {
                    prev_s.saturating_sub(GAP_EXTEND_PENALTY)
                } else {
                    NEG_INF
                };
                if from_match > NEG_INF || from_skip > NEG_INF {
                    if from_match >= from_skip {
                        best_skip[idx(i, j)] = from_match;
                        skip_from_match[idx(i, j)] = true;
                    } else {
                        best_skip[idx(i, j)] = from_skip;
                        skip_from_match[idx(i, j)] = false;
                    }
                }
            }
        }
    }

    let last_i = q_len - 1;
    let mut best_score = NEG_INF;
    let mut best_j = 0;
    for j in last_i..c_len {
        let score = best_match[idx(last_i, j)];
        if score > best_score {
            best_score = score;
            best_j = j;
        }
    }
    if best_score <= NEG_INF {
        return None;
    }

    let mut raw_ranges = Vec::with_capacity(q_len);
    let mut i = last_i;
    let mut j = best_j;
    loop {
        raw_ranges.push(cand_chars[j].byte_range.clone());
        if i == 0 {
            break;
        }
        let consecutive = prev_was_match[idx(i, j)];
        i -= 1;
        j -= 1;
        if !consecutive {
            while !skip_from_match[idx(i, j)] {
                j -= 1;
            }
            j -= 1;
        }
    }

    Some(FuzzyMatch {
        score: best_score,
        matched_ranges: merge_ranges(raw_ranges),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn highlighted_slices<'a>(text: &'a str, m: &FuzzyMatch) -> Vec<&'a str> {
        m.matched_ranges.iter().map(|r| &text[r.clone()]).collect()
    }

    #[test]
    fn empty_query_matches_with_zero_score_and_no_highlights() {
        let m = fuzzy_match("", "Reload configuration").unwrap();
        assert_eq!(m.score, 0);
        assert!(m.matched_ranges.is_empty());
    }

    #[test]
    fn subsequence_non_matches_return_none() {
        assert!(fuzzy_match("xyz", "New tab").is_none());
        assert!(fuzzy_match("tbnew", "New tab").is_none());
        assert!(fuzzy_match("longerquery", "short").is_none());
    }

    #[test]
    fn case_insensitive_subsequence_and_unicode_ranges_are_utf8_safe() {
        let m = fuzzy_match("rld", "Reload configuration").unwrap();
        assert_eq!(
            highlighted_slices("Reload configuration", &m),
            ["R", "l", "d"]
        );

        let cjk = "工作 shell";
        let m = fuzzy_match("工sh", cjk).unwrap();
        assert_eq!(highlighted_slices(cjk, &m), ["工", "sh"]);

        // Multi-char Unicode case-folding ('İ' -> "i\u{307}") maps back cleanly to the original UTF-8 span.
        let dotted = "İstanbul";
        let m = fuzzy_match("i\u{307}s", dotted).unwrap();
        assert_eq!(highlighted_slices(dotted, &m), ["İs"]);
    }

    #[test]
    fn ranking_prefers_prefix_and_word_boundaries_over_scattered_subsequences() {
        let prefix = fuzzy_match("new", "New tab").unwrap().score;
        let substring = fuzzy_match("new", "Open new window").unwrap().score;
        let word_boundary = fuzzy_match("nt", "New tab").unwrap().score;
        let scattered = fuzzy_match("nt", "Next terminal").unwrap().score;
        let camel = fuzzy_match("nt", "newTab").unwrap().score;
        let mid_word = fuzzy_match("nt", "newtab").unwrap().score;

        assert!(prefix > substring, "{prefix} <= {substring}");
        assert!(word_boundary > scattered, "{word_boundary} <= {scattered}");
        assert!(camel > mid_word, "{camel} <= {mid_word}");
    }

    #[test]
    fn adjacent_and_overlapping_matches_merge_into_contiguous_ranges() {
        let m = fuzzy_match("NeW TaB", "New tab").unwrap();
        assert_eq!(m.matched_ranges, vec![0..7]);
    }
}
