//! The cited lines of an evidence, with context, from a file's text.

use gitaverse_app_analysis::secrets::secret_path_rule;
use gitaverse_arch_detect::env_names_only;

use crate::records::Excerpt;

/// Lines of context before and after the cited lines.
pub(crate) const CONTEXT_LINES: u32 = 3;

/// The most characters of one line.
pub(crate) const MAX_LINE_CHARS: usize = 400;

/// The largest file an excerpt reads.
pub(crate) const MAX_EXCERPT_BYTES: u64 = 2 * 1024 * 1024;

/// True when the values of the file at `path` must be masked: a path the credential rules name,
/// or a file name starting with `.env`.
pub(crate) fn masks(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    secret_path_rule(path).is_some() || name.starts_with(".env")
}

/// The excerpt of `text` (the file at `path`): lines `start` (1-based) to `start + lines - 1`
/// with [`CONTEXT_LINES`] of context on each side, each cut at [`MAX_LINE_CHARS`] characters.
/// The cited range is clamped to the file (an evidence may be older than the file). The values
/// of a masked file are removed first (`env_names_only`).
pub(crate) fn excerpt_of(path: &str, text: &str, start: u32, lines: u32) -> Excerpt {
    let masked = masks(path);
    let owned;
    let text = if masked {
        owned = env_names_only(text);
        owned.as_str()
    } else {
        text
    };
    let all: Vec<&str> = text
        .split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect();
    // A final line end does not start one more line.
    let total = if text.is_empty() {
        0
    } else if text.ends_with('\n') {
        all.len().saturating_sub(1)
    } else {
        all.len()
    };
    let total = u32::try_from(total).unwrap_or(u32::MAX);
    let cited_start = start.max(1).min(total.max(1));
    let cited_end = start.max(1).saturating_add(lines.max(1) - 1).min(total);
    let cited_lines = if total == 0 || cited_end < cited_start {
        0
    } else {
        cited_end - cited_start + 1
    };
    let first_line = cited_start.saturating_sub(CONTEXT_LINES).max(1);
    let last_line = if cited_lines == 0 {
        total.min(cited_start.saturating_add(CONTEXT_LINES))
    } else {
        total.min(cited_end.saturating_add(CONTEXT_LINES))
    };
    let lines: Vec<String> = all
        .iter()
        .skip(usize::try_from(first_line - 1).unwrap_or(usize::MAX))
        .take(usize::try_from(last_line.saturating_sub(first_line - 1)).unwrap_or(usize::MAX))
        .map(|l| l.chars().take(MAX_LINE_CHARS).collect())
        .collect();
    Excerpt {
        path: path.to_owned(),
        first_line,
        lines,
        cited_start,
        cited_lines,
        masked,
    }
}

#[cfg(test)]
#[path = "excerpt_tests.rs"]
mod tests;
