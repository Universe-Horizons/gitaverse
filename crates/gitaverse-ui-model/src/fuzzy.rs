//! The command palette's fuzzy matcher: the port of `apps/desktop/src/model/fuzzy.ts`.
//!
//! A subsequence match, with bonuses for consecutive characters and word starts.

/// How many items [`fuzzy_filter`] keeps by default (TS `limit = 14`).
pub const FUZZY_LIMIT: usize = 14;

/// The score of `query` against `text`, or `None` when `query` is not a subsequence of `text`
/// (TS `fuzzyScore`). Case is ignored, and so is whitespace in the query. Each matched
/// character scores 1, or 3 right after the previous match, plus 2 after a space or `/`.
pub fn fuzzy_score(text: &str, query: &str) -> Option<u32> {
    let q: Vec<char> = query
        .to_lowercase()
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if q.is_empty() {
        return Some(0);
    }
    let t: Vec<char> = text.to_lowercase().chars().collect();
    let mut i = 0;
    let mut score = 0;
    let mut last: Option<usize> = None;
    for (k, ch) in t.iter().enumerate() {
        if i >= q.len() {
            break;
        }
        if *ch != q[i] {
            continue;
        }
        let prev = if k == 0 { ' ' } else { t[k - 1] };
        let consecutive = last.is_some_and(|l| k == l + 1);
        score += if consecutive { 3 } else { 1 } + if prev == ' ' || prev == '/' { 2 } else { 0 };
        last = Some(k);
        i += 1;
    }
    (i == q.len()).then_some(score)
}

/// The items matching `query`, best first (ties keep their order), at most `limit` of them;
/// every item in order when the query is empty (TS `fuzzyFilter`).
pub fn fuzzy_filter<T: Clone>(
    items: &[T],
    query: &str,
    label: impl Fn(&T) -> &str,
    limit: usize,
) -> Vec<T> {
    let empty = query.chars().all(char::is_whitespace);
    let mut scored: Vec<(u32, usize, &T)> = items
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| fuzzy_score(label(item), query).map(|s| (s, idx, item)))
        .collect();
    if !empty {
        scored.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    }
    scored
        .into_iter()
        .take(limit)
        .map(|(_, _, item)| item.clone())
        .collect()
}

#[cfg(test)]
mod tests;
