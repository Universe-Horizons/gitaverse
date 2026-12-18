//! Where an export goes and what it does to each file: the region between the markers is
//! replaced or appended, the README's link line is added or replaced, and every byte outside
//! the markers is kept.

use std::collections::BTreeMap;

use gitaverse_arch_model::{ArchModel, ExportPrefs, ExportSections};
use gitaverse_kernel::{AppError, ErrorCode, Message, Result};

use crate::text::encode_path;
use crate::{
    Changes, END_MARKER, ExportTarget, FileChange, FileWrite, LINK_END_MARKER, LINK_START_MARKER,
    START_MARKER, lint, render,
};

/// The README's path.
const README: &str = "README.md";

/// The document's path when the README does not take the region.
const DOCS_PATH: &str = "docs/architecture.md";

/// A README this long or longer sends the region to its own document.
const README_MAX_LINES: usize = 150;

pub(crate) fn choose_target(readme: Option<&str>, prefs: &ExportPrefs) -> ExportTarget {
    if let Some(target) = &prefs.target {
        return if target.as_ref() == README {
            ExportTarget::Readme
        } else {
            ExportTarget::Docs {
                path: target.to_string(),
            }
        };
    }
    match readme {
        Some(text)
            if text.lines().count() < README_MAX_LINES
                && (text.contains(START_MARKER) || !text.contains(LINK_START_MARKER)) =>
        {
            ExportTarget::Readme
        }
        _ => ExportTarget::Docs {
            path: DOCS_PATH.to_owned(),
        },
    }
}

pub(crate) fn plan_export(
    model: &ArchModel,
    sections: ExportSections,
    target: &ExportTarget,
    existing: &BTreeMap<String, Option<String>>,
    changes: Option<&Changes<'_>>,
) -> Result<Vec<FileWrite>> {
    let current = |path: &str| existing.get(path).cloned().flatten();
    // A README whose markers do not pair is refused whatever the target: writing a link (or the
    // region) beside a dangling marker would leave a file in which the next export could not
    // tell the generated text from the user's own.
    if let Some(readme) = current(README) {
        splice(&readme, START_MARKER, END_MARKER, "", README)?;
        splice(&readme, LINK_START_MARKER, LINK_END_MARKER, "", README)?;
    }
    let (doc_path, doc_dir) = match target {
        ExportTarget::Readme => (README.to_owned(), String::new()),
        ExportTarget::Docs { path } => {
            let dir = path.rsplit_once('/').map_or("", |(d, _)| d).to_owned();
            (path.clone(), dir)
        }
    };
    let region = render(model, &sections, &doc_dir, changes);
    let issues = lint(&region);
    if let Some(first) = issues.first() {
        return Err(AppError::new(
            ErrorCode::InvalidArgument,
            Message::new(
                "architecture.export.lint",
                "A generated diagram breaks the rule {rule} (block {block}, line {line}).",
            )
            .with_param("rule", first.rule)
            .with_param("block", first.block.to_string())
            .with_param("line", first.line.to_string()),
        ));
    }
    let region = region.trim_end_matches('\n');
    let region_lines = u32::try_from(region.lines().count()).unwrap_or(u32::MAX);
    let mut out = Vec::new();

    let before = current(&doc_path);
    let (after, change) = if let Some(text) = &before {
        match splice(text, START_MARKER, END_MARKER, region, &doc_path)? {
            Some(spliced) => (spliced, FileChange::RegionReplaced),
            None => (append(text, region), FileChange::RegionAdded),
        }
    } else {
        let title = match target {
            ExportTarget::Readme if !model.system.name.trim().is_empty() => {
                format!("# {}\n\n", model.system.name.trim())
            }
            ExportTarget::Readme => String::new(),
            ExportTarget::Docs { .. } => "# Architecture\n\n".to_owned(),
        };
        (format!("{title}{region}\n"), FileChange::NewFile)
    };
    out.push(write(doc_path.clone(), before, after, change, region_lines));

    if let ExportTarget::Docs { path } = target
        && let Some(readme) = current(README)
    {
        let link = format!(
            "{LINK_START_MARKER}\nSee [Architecture]({}).\n{LINK_END_MARKER}",
            encode_path(path)
        );
        let link = with_line_ends(&link, &readme);
        let (after, change) =
            match splice(&readme, LINK_START_MARKER, LINK_END_MARKER, &link, README)? {
                Some(spliced) => (spliced, FileChange::LinkReplaced),
                None => (append(&readme, &link), FileChange::LinkAdded),
            };
        out.push(write(README.to_owned(), Some(readme), after, change, 1));
    }
    Ok(out)
}

fn write(
    path: String,
    before: Option<String>,
    after: String,
    change: FileChange,
    region_lines: u32,
) -> FileWrite {
    let change = if before.as_deref() == Some(after.as_str()) {
        FileChange::Unchanged
    } else {
        change
    };
    FileWrite {
        path,
        before,
        after,
        change,
        region_lines,
    }
}

/// True when the text's first line ends with CRLF.
fn uses_crlf(text: &str) -> bool {
    text.find('\n')
        .is_some_and(|i| i > 0 && text.as_bytes().get(i - 1) == Some(&b'\r'))
}

/// `region` with the line ends of `text` (CRLF when its first line ends so).
fn with_line_ends(region: &str, text: &str) -> String {
    if uses_crlf(text) {
        region.replace('\n', "\r\n")
    } else {
        region.to_owned()
    }
}

/// `text` with `region` after a blank line (or alone when `text` is empty), and a final line end.
pub(crate) fn append(text: &str, region: &str) -> String {
    let eol = if uses_crlf(text) { "\r\n" } else { "\n" };
    let region = with_line_ends(region, text);
    if text.is_empty() {
        return format!("{region}{eol}");
    }
    let mut out = text.to_owned();
    if !out.ends_with('\n') {
        out.push_str(eol);
    }
    out.push_str(eol);
    out.push_str(&region);
    out.push_str(eol);
    out
}

/// `text` with everything from `start` to the end of `end` replaced by `region` (given with
/// `\n` line ends, written with the text's own); `None` when `text` holds neither marker.
///
/// # Errors
///
/// `ErrorCode::InvalidArgument` naming `path` when the markers are unbalanced: one without the
/// other, the end before the start, or either twice.
pub(crate) fn splice(
    text: &str,
    start: &str,
    end: &str,
    region: &str,
    path: &str,
) -> Result<Option<String>> {
    let starts = text.matches(start).count();
    let ends = text.matches(end).count();
    if starts == 0 && ends == 0 {
        return Ok(None);
    }
    let unbalanced = || {
        AppError::new(
            ErrorCode::InvalidArgument,
            Message::new(
                "architecture.export.markers",
                "{path} has an architecture start marker without its end marker, or the reverse.",
            )
            .with_param("path", path.to_owned()),
        )
        .with_path(path)
    };
    if starts != 1 || ends != 1 {
        return Err(unbalanced());
    }
    let (Some(s), Some(e)) = (text.find(start), text.find(end)) else {
        return Err(unbalanced());
    };
    if e < s {
        return Err(unbalanced());
    }
    let (Some(head), Some(tail)) = (text.get(..s), text.get(e + end.len()..)) else {
        return Err(unbalanced());
    };
    Ok(Some(format!(
        "{head}{}{tail}",
        with_line_ends(region, text)
    )))
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
