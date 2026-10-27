//! Fuzzy matching for the command palette (port of `search/fuzzy.ts`): case-insensitive
//! subsequence matching with an fzf-style score (word boundaries, camelCase, consecutive runs,
//! basename preference) and the matched ranges for highlighting. Pure and deterministic: the same
//! inputs always give the same score and ranges.
//!
//! Text is compared per UTF-16 code unit, as in TypeScript, after a per-code-point lower-casing
//! that never changes the UTF-16 length (see [`fold_text`]), so ranges index the UTF-16 form of
//! the original string directly.

use std::cell::RefCell;

use serde::Serialize;

use crate::text::{js_words, nfc};

/// A half-open range `[start, end)` of UTF-16 code unit offsets (TS `MatchRange`).
pub type MatchRange = (usize, usize);

/// The outcome of a successful match (TS `FuzzyMatch`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct FuzzyMatch {
    /// Higher is better.
    pub score: i32,
    /// Merged, sorted, non-overlapping ranges of the matched characters of the text.
    pub ranges: Vec<MatchRange>,
}

/// Longest token (in UTF-16 code units) that is matched; longer queries are truncated.
pub(crate) const MAX_TOKEN_LENGTH: usize = 64;
/// Most tokens of a query that are used; the rest is ignored.
pub(crate) const MAX_TOKENS: usize = 8;
/// Texts longer than this (in UTF-16 code units) are scored greedily instead of with the dynamic
/// program.
pub(crate) const MAX_DP_LENGTH: usize = 256;

const SCORE_MATCH: i32 = 16;
const GAP_PENALTY: i32 = 3;
const LEADING_PENALTY: i32 = 1;
const LEADING_PENALTY_CAP: usize = 10;
const CONSECUTIVE_BONUS: i32 = 6;
const EXACT_CASE_BONUS: i32 = 1;
const NAME_BONUS: i32 = 2;
const EXACT_BONUS: i32 = 120;
const PREFIX_BONUS: i32 = 40;

const NEG: i32 = -0x3fff_ffff;

/// One word of a query, as typed and folded (TS `{ raw, folded }` of `queryTokens`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueryToken {
    /// The word as typed (NFC, at most 64 UTF-16 code units).
    pub raw: String,
    /// [`fold_text`] of `raw` (same UTF-16 length).
    pub folded: String,
    raw16: Vec<u16>,
    folded16: Vec<u16>,
}

impl QueryToken {
    /// A token for `raw` (taken as is: not normalised, not truncated).
    pub fn new(raw: &str) -> Self {
        let folded = fold_text(raw);
        Self {
            raw16: raw.encode_utf16().collect(),
            folded16: folded.encode_utf16().collect(),
            raw: raw.to_owned(),
            folded,
        }
    }
}

/// Lower-cases `s` per code point, keeping a code point unchanged when its lower-case form has a
/// different UTF-16 length (so the result always has the UTF-16 length of `s`).
pub fn fold_text(s: &str) -> String {
    if s.is_ascii() {
        return s.to_ascii_lowercase();
    }
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        let low: String = ch.to_lowercase().collect();
        if low.encode_utf16().count() == ch.len_utf16() {
            out.push_str(&low);
        } else {
            out.push(ch);
        }
    }
    out
}

/// [`fold_text`] as UTF-16 code units.
pub(crate) fn fold16(s: &str) -> Vec<u16> {
    fold_text(s).encode_utf16().collect()
}

/// The tokens of a query: NFC, split at white space, folded, at most 8 of at most 64 UTF-16
/// code units each.
///
/// A word is cut before a surrogate pair that would straddle the 64-unit limit (TypeScript
/// keeps the lone high surrogate, which a Rust string cannot hold).
pub fn query_tokens(query: &str) -> Vec<QueryToken> {
    let normalized = nfc(query);
    let mut out = Vec::new();
    for part in js_words(&normalized) {
        out.push(QueryToken::new(truncate_utf16(part, MAX_TOKEN_LENGTH)));
        if out.len() >= MAX_TOKENS {
            break;
        }
    }
    out
}

/// The longest prefix of `s` of at most `max` UTF-16 code units that ends on a character.
fn truncate_utf16(s: &str, max: usize) -> &str {
    let mut units = 0;
    for (at, ch) in s.char_indices() {
        units += ch.len_utf16();
        if units > max {
            return s.get(..at).unwrap_or(s);
        }
    }
    s
}

fn is_lower(c: u16) -> bool {
    (97..=122).contains(&c)
}
fn is_upper(c: u16) -> bool {
    (65..=90).contains(&c)
}
fn is_digit(c: u16) -> bool {
    (48..=57).contains(&c)
}
fn is_word_char(c: u16) -> bool {
    is_lower(c) || is_upper(c) || is_digit(c) || c > 0x7f
}

/// Bonus for a match at `j`, by the character class transition from `j - 1`.
fn boundary_bonus(text: &[u16], j: usize) -> i32 {
    if j == 0 {
        return 10;
    }
    let prev = text[j - 1];
    let cur = text[j];
    if prev == 47 || prev == 92 {
        return 10; // / and \
    }
    if !is_word_char(prev) {
        return if is_word_char(cur) { 8 } else { 0 };
    }
    if is_lower(prev) && is_upper(cur) {
        return 7;
    }
    if !is_digit(prev) && is_digit(cur) {
        return 4;
    }
    0
}

/// Index where the last path segment of `text` starts (0 when it has no separator).
pub(crate) fn name_start_of(text: &[u16]) -> usize {
    text.iter()
        .rposition(|&c| c == 47 || c == 92)
        .map_or(0, |at| at + 1)
}

/// Whether `needle` is a subsequence of `hay` (both folded), per code point.
#[cfg(test)]
pub(crate) fn is_subsequence(needle: &str, hay: &str) -> bool {
    let n: Vec<u16> = needle.encode_utf16().collect();
    let h: Vec<u16> = hay.encode_utf16().collect();
    is_subsequence16(&n, &h)
}

fn is_high_surrogate(c: u16) -> bool {
    (0xd800..0xdc00).contains(&c)
}
fn is_low_surrogate(c: u16) -> bool {
    (0xdc00..0xe000).contains(&c)
}

/// [`is_subsequence`] on UTF-16 code units: each code point of `needle` (one unit or a surrogate
/// pair) must occur in `hay` after the previous one (TS `hay.indexOf(ch, from)`).
fn is_subsequence16(needle: &[u16], hay: &[u16]) -> bool {
    let mut from = 0;
    let mut i = 0;
    while i < needle.len() {
        let width = if is_high_surrogate(needle[i])
            && needle.get(i + 1).copied().is_some_and(is_low_surrogate)
        {
            2
        } else {
            1
        };
        let ch = &needle[i..i + width];
        let Some(rest) = hay.get(from..) else {
            return false;
        };
        let Some(at) = rest.windows(width).position(|w| w == ch) else {
            return false;
        };
        from += at + width;
        i += width;
    }
    true
}

/// Reusable dynamic-programming buffers (per thread, as the TS module-level arrays).
#[derive(Default)]
struct Scratch {
    matrix: Vec<i32>,
    from: Vec<i32>,
    bonuses: Vec<i32>,
}

impl Scratch {
    fn ensure(&mut self, size: usize, n: usize) {
        if self.matrix.len() < size {
            self.matrix.resize(size, 0);
            self.from.resize(size, 0);
        }
        if self.bonuses.len() < n {
            self.bonuses.resize(n, 0);
        }
    }
}

thread_local! {
    static SCRATCH: RefCell<Scratch> = RefCell::new(Scratch::default());
}

/// Converts a small offset (at most [`MAX_DP_LENGTH`] or a capped penalty) to a score.
fn small(x: usize) -> i32 {
    i32::try_from(x).unwrap_or(i32::MAX)
}

fn char_bonus(text: &[u16], j: usize, name_start: usize) -> i32 {
    boundary_bonus(text, j) + if j >= name_start { NAME_BONUS } else { 0 }
}

/// A token's score and the matched code unit offsets.
struct TokenMatch {
    score: i32,
    positions: Vec<usize>,
}

/// Scores one token against one text (`folded` is `fold16(text)`), or `None` when the token is
/// not a subsequence of the text.
fn match_token(
    text: &[u16],
    folded: &[u16],
    token: &QueryToken,
    name_start: usize,
    want_positions: bool,
) -> Option<TokenMatch> {
    let q = &token.folded16;
    let m = q.len();
    let n = folded.len();
    if m == 0 || m > n || !is_subsequence16(q, folded) {
        return None;
    }
    let mut result = if n <= MAX_DP_LENGTH {
        dp(text, folded, token, name_start, want_positions)
    } else {
        greedy(text, folded, token, name_start, want_positions)
    }?;
    if n == m && folded == q.as_slice() {
        result.score += EXACT_BONUS;
    } else if folded.starts_with(q)
        || (name_start > 0 && folded.get(name_start..).is_some_and(|f| f.starts_with(q)))
    {
        result.score += PREFIX_BONUS;
    }
    Some(result)
}

fn dp(
    text: &[u16],
    folded: &[u16],
    token: &QueryToken,
    name_start: usize,
    want_positions: bool,
) -> Option<TokenMatch> {
    let q = &token.folded16;
    let raw = &token.raw16;
    let m = q.len();
    let n = folded.len();
    SCRATCH.with_borrow_mut(|s| {
        s.ensure(m * n, n);
        let Scratch {
            matrix,
            from,
            bonuses,
        } = s;
        for (j, b) in bonuses.iter_mut().enumerate().take(n) {
            *b = char_bonus(text, j, name_start);
        }
        for (i, &qc) in q.iter().enumerate() {
            let exact_q = raw.get(i).copied();
            let row = i * n;
            let mut run = NEG;
            let mut run_at: i32 = -1;
            for j in 0..n {
                if i > 0 && j > 0 {
                    // `run` covers matches of q[i-1] at k <= j-2 (the adjacent k = j-1 is handled
                    // below), discounted by one gap penalty per skipped character except the one
                    // applied at use.
                    if run > NEG {
                        run -= GAP_PENALTY;
                    }
                    let candidate = if j >= 2 { matrix[row - n + j - 2] } else { NEG };
                    if candidate > NEG && candidate >= run {
                        run = candidate;
                        run_at = small(j - 2);
                    }
                }
                if folded[j] != qc {
                    matrix[row + j] = NEG;
                    from[row + j] = -1;
                    continue;
                }
                let base = SCORE_MATCH
                    + bonuses[j]
                    + if Some(text[j]) == exact_q {
                        EXACT_CASE_BONUS
                    } else {
                        0
                    };
                if i == 0 {
                    matrix[row + j] = base - small(j.min(LEADING_PENALTY_CAP)) * LEADING_PENALTY;
                    from[row + j] = -1;
                    continue;
                }
                let mut best = NEG;
                let mut best_from = -1;
                if j > 0 {
                    let adj = matrix[row - n + j - 1];
                    if adj > NEG {
                        best = adj + CONSECUTIVE_BONUS;
                        best_from = small(j - 1);
                    }
                }
                if run > NEG && run - GAP_PENALTY > best {
                    best = run - GAP_PENALTY;
                    best_from = run_at;
                }
                if best > NEG {
                    matrix[row + j] = base + best;
                    from[row + j] = best_from;
                } else {
                    matrix[row + j] = NEG;
                    from[row + j] = -1;
                }
            }
        }
        let last = (m - 1) * n;
        let mut best_score = NEG;
        let mut best_j = None;
        for j in 0..n {
            let v = matrix[last + j];
            if v > best_score {
                best_score = v;
                best_j = Some(j);
            }
        }
        let best_j = best_j?;
        if !want_positions {
            return Some(TokenMatch {
                score: best_score,
                positions: Vec::new(),
            });
        }
        let mut positions = vec![0; m];
        let mut j = best_j;
        for i in (0..m).rev() {
            positions[i] = j;
            if i > 0 {
                j = usize::try_from(from[i * n + j]).ok()?;
            }
        }
        Some(TokenMatch {
            score: best_score,
            positions,
        })
    })
}

/// Leftmost-greedy scoring of long texts (no dynamic program).
fn greedy(
    text: &[u16],
    folded: &[u16],
    token: &QueryToken,
    name_start: usize,
    want_positions: bool,
) -> Option<TokenMatch> {
    let q = &token.folded16;
    let mut positions = Vec::new();
    let mut at: Option<usize> = None;
    let mut score = 0;
    for (i, &qc) in q.iter().enumerate() {
        let start = at.map_or(0, |a| a + 1);
        let next = start + folded.get(start..)?.iter().position(|&c| c == qc)?;
        score += SCORE_MATCH + char_bonus(text, next, name_start);
        if Some(&text[next]) == token.raw16.get(i) {
            score += EXACT_CASE_BONUS;
        }
        match at {
            None => score -= small(next.min(LEADING_PENALTY_CAP)) * LEADING_PENALTY,
            Some(a) if next == a + 1 => score += CONSECUTIVE_BONUS,
            Some(a) => score -= small(next - a - 1) * GAP_PENALTY,
        }
        if want_positions {
            positions.push(next);
        }
        at = Some(next);
    }
    Some(TokenMatch { score, positions })
}

/// Merges code unit positions (in any order, repeats allowed) into sorted half-open ranges.
pub(crate) fn ranges_of(positions: &[usize]) -> Vec<MatchRange> {
    let mut sorted = positions.to_vec();
    sorted.sort_unstable();
    sorted.dedup();
    let mut out: Vec<MatchRange> = Vec::new();
    for p in sorted {
        match out.last_mut() {
            Some(last) if last.1 == p => last.1 = p + 1,
            _ => out.push((p, p + 1)),
        }
    }
    out
}

/// Matches every token against `text` (all must match; their scores add up), or `None` when
/// some token does not match. Ranges are UTF-16 code unit offsets into `text`.
pub fn fuzzy_match(text: &str, tokens: &[QueryToken]) -> Option<FuzzyMatch> {
    fuzzy_match_with(text, tokens, true)
}

/// [`fuzzy_match`], computing the ranges only when `with_ranges` (TS `withRanges`).
pub(crate) fn fuzzy_match_with(
    text: &str,
    tokens: &[QueryToken],
    with_ranges: bool,
) -> Option<FuzzyMatch> {
    let units: Vec<u16> = text.encode_utf16().collect();
    fuzzy_match16(&units, &fold16(text), tokens, with_ranges)
}

/// [`fuzzy_match`] on UTF-16 text and its fold (TS `fuzzyMatch(text, tokens, folded,
/// withRanges)`).
pub(crate) fn fuzzy_match16(
    text: &[u16],
    folded: &[u16],
    tokens: &[QueryToken],
    with_ranges: bool,
) -> Option<FuzzyMatch> {
    if tokens.is_empty() {
        return Some(FuzzyMatch {
            score: 0,
            ranges: Vec::new(),
        });
    }
    let name_start = name_start_of(text);
    let mut score = 0;
    let mut positions = Vec::new();
    for t in tokens {
        let r = match_token(text, folded, t, name_start, with_ranges)?;
        score += r.score;
        if with_ranges {
            positions.extend(r.positions);
        }
    }
    Some(FuzzyMatch {
        score,
        ranges: if with_ranges {
            ranges_of(&positions)
        } else {
            Vec::new()
        },
    })
}

#[cfg(test)]
mod props;
#[cfg(test)]
mod tests;
