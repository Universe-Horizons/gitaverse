//! Markdown table helpers shared by the traceability check and the crate-graph check (the
//! `cells` and `isSeparator` helpers of `packages/tooling/src/traceability.ts`).

use std::sync::LazyLock;

use regex::Regex;

/// The cells of a Markdown table line, trimmed; empty when the line is not a table row.
///
/// One leading and one trailing `|` are removed before splitting, as in TypeScript.
pub(crate) fn cells(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let Some(rest) = trimmed.strip_prefix('|') else {
        return Vec::new();
    };
    let rest = rest.strip_suffix('|').unwrap_or(rest);
    rest.split('|').map(|c| c.trim().to_owned()).collect()
}

static SEPARATOR_CELL: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new("^:?-{3,}:?$").ok());

/// True for the `|---|:---:|` line under a table header.
pub(crate) fn is_separator(row: &[String]) -> bool {
    let Some(re) = SEPARATOR_CELL.as_ref() else {
        return false;
    };
    !row.is_empty() && row.iter().all(|c| re.is_match(c))
}

/// The `` `quoted` `` spans of `text`, in order.
pub(crate) fn backticked(text: &str) -> Vec<&str> {
    text.split('`').skip(1).step_by(2).collect()
}

/// `text` without its parenthesised remarks (nesting allowed), and the remarks.
pub(crate) fn strip_parentheses(text: &str) -> (String, Vec<String>) {
    let mut kept = String::new();
    let mut remarks = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    for ch in text.chars() {
        match ch {
            '(' => {
                if depth > 0 {
                    current.push(ch);
                }
                depth += 1;
            }
            ')' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    remarks.push(std::mem::take(&mut current));
                } else {
                    current.push(ch);
                }
            }
            _ if depth > 0 => current.push(ch),
            _ => kept.push(ch),
        }
    }
    (kept, remarks)
}

/// `text` split at `separator` outside parentheses.
pub(crate) fn split_top_level(text: &str, separator: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0;
    for (i, ch) in text.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth = depth.saturating_sub(1),
            c if c == separator && depth == 0 => {
                parts.push(&text[start..i]);
                start = i + c.len_utf8();
            }
            _ => {}
        }
    }
    parts.push(&text[start..]);
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cells_split_a_table_row_and_ignore_other_lines() {
        assert_eq!(cells("| a | b |"), vec!["a", "b"]);
        assert_eq!(cells("  |a|b"), vec!["a", "b"]);
        assert!(
            cells("text | not a row").is_empty(),
            "{:?}",
            cells("text | not a row")
        );
        assert_eq!(cells("|"), vec![""]);
    }

    #[test]
    fn separator_rows_are_dashes_with_optional_colons() {
        assert!(is_separator(&cells("|---|:---:|---:|")));
        assert!(!is_separator(&cells("|--|---|")));
        assert!(!is_separator(&[]));
    }

    #[test]
    fn backticked_spans_are_returned_in_order() {
        assert_eq!(backticked("a `b` c `d-e` f"), vec!["b", "d-e"]);
        assert!(backticked("none").is_empty(), "{:?}", backticked("none"));
    }

    #[test]
    fn parentheses_are_stripped_and_kept_as_remarks() {
        let (kept, remarks) = strip_parentheses("a, b (and its parts), c (x (y))");
        assert_eq!(kept, "a, b , c ");
        assert_eq!(remarks, vec!["and its parts", "x (y)"]);
    }

    #[test]
    fn top_level_split_ignores_separators_in_parentheses() {
        assert_eq!(
            split_top_level("a, b (c, d), e", ','),
            vec!["a", " b (c, d)", " e"]
        );
    }
}
