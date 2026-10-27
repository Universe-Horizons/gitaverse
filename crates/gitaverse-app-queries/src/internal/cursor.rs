//! Opaque paging cursors: `<tag>.<part>.<part>...`, every part `[A-Za-z0-9_-]` (object ids, hex
//! generation keys and decimal offsets). Cursors are produced and consumed only by the service
//! that issued them; anything malformed is `InvalidArgument` (port of
//! `queries/internal/cursor.ts`).

use gitaverse_kernel::{AppError, Result};

use super::call::{invalid_argument, num};

/// Longest cursor accepted.
const MAX_CURSOR_LEN: usize = 4096;

fn is_part(p: &str) -> bool {
    !p.is_empty()
        && p.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

/// Joins `parts` under `tag`. Every part must match `[A-Za-z0-9_-]+` (a defect otherwise).
pub(crate) fn encode_cursor(tag: &str, parts: &[String]) -> String {
    let mut out = tag.to_owned();
    for p in parts {
        debug_assert!(is_part(p), "cursor part {p:?}");
        out.push('.');
        out.push_str(p);
    }
    out
}

/// Splits a cursor issued by [`encode_cursor`] with the same `tag` and `arity` parts.
///
/// # Errors
///
/// `InvalidArgument` for a foreign, truncated or malformed cursor.
pub(crate) fn decode_cursor(cursor: &str, tag: &str, arity: usize) -> Result<Vec<String>> {
    let parts: Vec<&str> = cursor.split('.').collect();
    if parts.len() != arity + 1
        || parts.first() != Some(&tag)
        || !parts.iter().all(|p| is_part(p))
        || cursor.len() > MAX_CURSOR_LEN
    {
        return Err(invalid_cursor());
    }
    Ok(parts.iter().skip(1).map(|p| (*p).to_owned()).collect())
}

/// The `InvalidArgument` failure of a malformed cursor.
pub(crate) fn invalid_cursor() -> AppError {
    invalid_argument("error.query.cursor", "The page cursor is not valid.", &[])
}

/// A non-negative integer written in canonical decimal (at most 15 digits, so a safe integer),
/// or `None`.
pub(crate) fn parse_count(text: &str) -> Option<u64> {
    let canonical = text == "0"
        || (!text.is_empty()
            && text.len() <= 15
            && !text.starts_with('0')
            && text.bytes().all(|b| b.is_ascii_digit()));
    if canonical { text.parse().ok() } else { None }
}

/// Validates a page size: an integer in `1..=max`, `fallback` when absent.
///
/// # Errors
///
/// `InvalidArgument` (`error.query.pageSize`, parameter `max`) outside the range.
pub(crate) fn page_size(limit: Option<u32>, fallback: u32, max: u32) -> Result<u32> {
    match limit {
        None => Ok(fallback),
        Some(n) if (1..=max).contains(&n) => Ok(n),
        Some(_) => Err(invalid_argument(
            "error.query.pageSize",
            "The page size must be between 1 and {max}.",
            &[("max", num(max))],
        )),
    }
}
