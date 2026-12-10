//! The export's pure steps: the target a choice names, the files of a plan as kinds and numbers,
//! and the lint of the documents an export is about to write.

use gitaverse_arch_export::{
    END_MARKER, ExportTarget, FileChange, FileWrite, START_MARKER, choose_target, lint,
};
use gitaverse_kernel::{AppError, ErrorCode, Message, Result};

use crate::model::ExportPrefs;
use crate::paths::check_document_path;
use crate::records::{ExportChange, ExportChoice, ExportFile, MAX_SINCE_CHARS};

/// The README's path.
pub(crate) const README: &str = "README.md";

/// The document of [`ExportChoice::Docs`].
pub(crate) const DOCS_PATH: &str = "docs/architecture.md";

/// The export crate's kind of change as this crate's record (variant for variant).
pub(crate) fn change_of(change: FileChange) -> ExportChange {
    match change {
        FileChange::NewFile => ExportChange::NewFile,
        FileChange::RegionAdded => ExportChange::RegionAdded,
        FileChange::RegionReplaced => ExportChange::RegionReplaced,
        FileChange::LinkAdded => ExportChange::LinkAdded,
        FileChange::LinkReplaced => ExportChange::LinkReplaced,
        FileChange::Unchanged => ExportChange::Unchanged,
    }
}

/// The number of lines of `text`.
pub(crate) fn line_count(text: &str) -> u32 {
    u32::try_from(text.lines().count()).unwrap_or(u32::MAX)
}

/// One planned file as kinds and numbers.
pub(crate) fn file_of(write: &FileWrite) -> ExportFile {
    ExportFile {
        path: write.path.clone(),
        exists: write.before.is_some(),
        change: change_of(write.change),
        lines: line_count(&write.after),
        region_lines: write.region_lines,
    }
}

/// `prefs` without a saved target that is not a Markdown path inside the folder.
pub(crate) fn sane_prefs(prefs: &ExportPrefs) -> ExportPrefs {
    let mut prefs = prefs.clone();
    if prefs
        .target
        .as_deref()
        .is_some_and(|t| t != README && check_document_path(t).is_err())
    {
        prefs.target = None;
    }
    prefs
}

/// The choice that `choose_target` recommends for `readme` and `prefs`. The README is measured
/// without the generated region it may hold already: its size is the user's own text, so an
/// export into a short README stays there when it is exported again.
pub(crate) fn recommended(readme: Option<&str>, prefs: &ExportPrefs) -> ExportChoice {
    let own = readme.map(|text| match region_of(text) {
        Some(region) => text.replacen(region, "", 1),
        None => text.to_owned(),
    });
    match choose_target(own.as_deref(), prefs) {
        ExportTarget::Readme => ExportChoice::Readme,
        ExportTarget::Docs { path } if path == DOCS_PATH => ExportChoice::Docs,
        ExportTarget::Docs { path } => ExportChoice::Other(path),
    }
}

/// The target of `choice`.
///
/// # Errors
///
/// `InvalidArgument` for a custom path that is not a Markdown path inside the folder.
pub(crate) fn target_of(choice: &ExportChoice) -> Result<ExportTarget> {
    match choice {
        ExportChoice::Readme => Ok(ExportTarget::Readme),
        ExportChoice::Docs => Ok(ExportTarget::Docs {
            path: DOCS_PATH.to_owned(),
        }),
        ExportChoice::Other(path) => {
            check_document_path(path)?;
            if path == README {
                Ok(ExportTarget::Readme)
            } else {
                Ok(ExportTarget::Docs { path: path.clone() })
            }
        }
    }
}

/// The repository-relative path of the document `target` writes, and its folder.
pub(crate) fn document_of(target: &ExportTarget) -> (&str, &str) {
    match target {
        ExportTarget::Readme => (README, ""),
        ExportTarget::Docs { path } => {
            (path.as_str(), path.rsplit_once('/').map_or("", |(d, _)| d))
        }
    }
}

/// Checks the label of an export's baseline: one line of 1 to [`MAX_SINCE_CHARS`] characters.
///
/// # Errors
///
/// `InvalidArgument` (`architecture.export.since`) for an empty label, a label with a line break
/// or another control character, and a longer one.
pub(crate) fn check_since(since: &str) -> Result<()> {
    let one_line = !since
        .chars()
        .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}');
    let len = since.chars().count();
    if one_line && (1..=MAX_SINCE_CHARS).contains(&len) {
        return Ok(());
    }
    Err(AppError::new(
        ErrorCode::InvalidArgument,
        Message::new(
            "architecture.export.since",
            "The baseline of \"What changed\" must be one line of 1 to {max} characters.",
        )
        .with_param("max", MAX_SINCE_CHARS.to_string()),
    ))
}

/// The generated region of `text`, from the start marker to the end marker; `None` when it has
/// none.
fn region_of(text: &str) -> Option<&str> {
    let start = text.find(START_MARKER)?;
    let end = text.find(END_MARKER)?;
    text.get(start..end.checked_add(END_MARKER.len())?)
}

/// Checks the generated region of every file `writes` changes with `lint`: a diagram that would
/// not render is never written.
///
/// # Errors
///
/// `Internal` (`architecture.export.lint`) naming the file, the block and the rule of the first
/// issue.
pub(crate) fn check_documents(writes: &[FileWrite]) -> Result<()> {
    for w in writes {
        if w.change == FileChange::Unchanged {
            continue;
        }
        let Some(region) = region_of(&w.after) else {
            continue;
        };
        if let Some(issue) = lint(region).first() {
            return Err(AppError::new(
                ErrorCode::Internal,
                Message::new(
                    "architecture.export.lint",
                    "Diagram {block} of {path} would not render: it breaks the rule {rule}.",
                )
                .with_param("path", w.path.clone())
                .with_param("block", issue.block.to_string())
                .with_param("rule", issue.rule),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "export_tests.rs"]
mod tests;
