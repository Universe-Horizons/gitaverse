//! What every detector shares: the files of a run, evidence, notes and command text.

use std::collections::BTreeSet;
use std::sync::Arc;

use gitaverse_arch_model::{
    Confidence, Evidence, Note, NoteKind, SourceFile, TreeEntry, guard_matched,
};
use regex::Regex;

use crate::files::{FileKind, classify};
use crate::lines::span;

/// The input of one run: every path of the tree, and the files read, by path.
pub(crate) struct Input<'a> {
    /// Every repository-relative path of the tree and of the files read.
    pub(crate) paths: BTreeSet<&'a str>,
    /// The files read, sorted by path, one per path.
    pub(crate) files: Vec<&'a SourceFile>,
}

impl<'a> Input<'a> {
    /// Indexes `tree` and `files`; the order of either does not matter.
    pub(crate) fn new(tree: &'a [TreeEntry], files: &'a [SourceFile]) -> Self {
        let mut sorted: Vec<&SourceFile> = files.iter().collect();
        sorted.sort_by(|a, b| a.path.cmp(&b.path).then_with(|| a.text.cmp(&b.text)));
        sorted.dedup_by(|a, b| a.path == b.path);
        let mut paths: BTreeSet<&str> = tree.iter().map(|e| &*e.path).collect();
        paths.extend(sorted.iter().map(|f| &*f.path));
        Self {
            paths,
            files: sorted,
        }
    }

    /// The files read of one of `kinds`, by path.
    pub(crate) fn files_of(&self, kinds: &[FileKind]) -> Vec<&'a SourceFile> {
        self.files
            .iter()
            .copied()
            .filter(|f| classify(&f.path).is_some_and(|k| kinds.contains(&k)))
            .collect()
    }

    /// Whether the tree or the files read hold a file of one of `kinds`.
    pub(crate) fn has_any(&self, kinds: &[FileKind]) -> bool {
        self.paths
            .iter()
            .any(|p| classify(p).is_some_and(|k| kinds.contains(&k)))
    }

    /// Whether the tree holds `path`.
    pub(crate) fn has_path(&self, path: &str) -> bool {
        self.paths.contains(path)
    }

    /// Whether the file at `path` was read.
    pub(crate) fn was_read(&self, path: &str) -> bool {
        self.files.binary_search_by(|f| (*f.path).cmp(path)).is_ok()
    }
}

/// Evidence in `path` at lines `first..=last` (none when `first` is 0); `matched` goes through
/// [`guard_matched`].
pub(crate) fn evidence(
    path: &str,
    (first, last): (u32, u32),
    detector: &str,
    matched: &str,
    confidence: Confidence,
) -> Evidence {
    Evidence {
        path: Arc::from(path),
        lines: span(first, last),
        matched: guard_matched(matched),
        detector: Arc::from(detector),
        confidence,
    }
}

/// The note for a file that could not be parsed: it adds nothing to the facts.
pub(crate) fn unreadable(path: &str, line: u32, detector: &str, format: &str) -> Note {
    Note {
        kind: NoteKind::Coverage,
        text: Arc::from(format!(
            "{path} is not valid {format} (line {line}), so nothing was read from it"
        )),
        about: Vec::new(),
        evidence: vec![evidence(
            path,
            (line, line),
            detector,
            &format!("invalid {format}"),
            Confidence::Exact,
        )],
    }
}

/// A command as a fact keeps it: leading `NAME=value` assignments (and an `env` or `cross-env`
/// in front of them) removed, so no value of an environment entry is kept; white space
/// collapsed; credential-looking text redacted. `None` when nothing is left.
pub(crate) fn clean_command(command: &str) -> Option<Arc<str>> {
    let mut rest = command.trim_start();
    for prefix in ["cross-env ", "env "] {
        if let Some(after) = rest.strip_prefix(prefix)
            && starts_with_assignment(after.trim_start())
        {
            rest = after.trim_start();
        }
    }
    while starts_with_assignment(rest) {
        rest = skip_assignment(rest).trim_start();
    }
    let collapsed = rest.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    Some(Arc::from(gitaverse_kernel::redact(&collapsed).as_ref()))
}

fn starts_with_assignment(text: &str) -> bool {
    let name_len = text
        .char_indices()
        .take_while(|(i, c)| c.is_ascii_alphabetic() || *c == '_' || (*i > 0 && c.is_ascii_digit()))
        .count();
    name_len > 0 && text.get(name_len..).is_some_and(|r| r.starts_with('='))
}

/// `text` after its first word, `NAME=value`, with a quoted value read to its closing quote.
fn skip_assignment(text: &str) -> &str {
    let Some(eq) = text.find('=') else {
        return "";
    };
    let value = text.get(eq + 1..).unwrap_or("");
    let mut quote: Option<char> = None;
    for (i, c) in value.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            None if c == '"' || c == '\'' => quote = Some(c),
            None if c.is_whitespace() => return value.get(i..).unwrap_or(""),
            Some(_) | None => {}
        }
    }
    ""
}

/// True for a name of an environment variable (`[A-Za-z_][A-Za-z0-9_]*`).
pub(crate) fn is_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// A name as people read it: every interpolation `expression` matches (its first group holds the
/// interpolation's text) becomes `per <path>`, the first match of `context` in it (`per
/// expression` when there is none). Runs of spaces become one; text that neither pattern reads
/// stays as written. Shared by the GitHub Actions (`${{ matrix.os }}`) and GitLab CI
/// (`$[[ inputs.env ]]`) detectors.
pub(crate) fn readable(name: &str, expression: Option<&Regex>, context: Option<&Regex>) -> String {
    let (Some(expression), Some(context)) = (expression, context) else {
        return name.to_owned();
    };
    let replaced = expression.replace_all(name, |c: &regex::Captures<'_>| {
        let inner = c.get(1).map_or("", |m| m.as_str());
        let path = context.find(inner).map_or("expression", |m| m.as_str());
        format!("per {path}")
    });
    replaced.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Pushes `item` unless an equal one is already there.
pub(crate) fn push_unique<T: PartialEq>(list: &mut Vec<T>, item: T) {
    if !list.contains(&item) {
        list.push(item);
    }
}

#[cfg(test)]
#[path = "common_tests.rs"]
mod tests;
