//! The primitives of `schemas.ts` (`relPath`, `nativePath`, `absPath`, `refText`, `text`,
//! `shortText`, `contextParam`, `stashIndex`, `pathList`, ...) as checks that add zod issues
//! at the current path of an [`Issues`] (rust-coding-standards.md §14.4). The shared rules
//! (`repoIdParam`, `oidParam`, the zod bounds) come from [`gitaverse_api::check`].
//!
//! Lengths count UTF-16 code units, as zod does; messages are the TS `refine` texts.

use gitaverse_api::{Issues, check};
use gitaverse_application::LocalPathList;
use gitaverse_domain::{RepoPath, RepoRelativePath};

/// Longest path accepted (TS `maxPath`).
pub const MAX_PATH: usize = 4096;
/// Longest free text (messages, patches; TS `text`).
pub const MAX_TEXT: usize = 1_000_000;
/// Longest short text (stash messages, keys, URLs; TS `shortText`).
pub const MAX_SHORT_TEXT: usize = 4096;
/// Longest branch, tag or revision name (TS `refText`).
pub const MAX_REF_TEXT: usize = 1024;
/// Most paths in one list (TS `pathList`).
pub const MAX_PATHS: usize = 100_000;
/// Most names (branches, tags, stash indices, object ids) in one list.
pub const MAX_NAMES: usize = 10_000;
/// Largest stash index (TS `stashIndex`).
pub const MAX_STASH_INDEX: u32 = 1_000_000;
/// Largest diff context (TS `contextParam`).
pub const MAX_CONTEXT: u32 = 1000;

/// The path notation of a command shape (TS `commandShapes(path)`): repository-relative for
/// `commands.run` ([`Relative`]), native or absolute for the convenience methods ([`Native`]),
/// whose services convert them.
pub trait PathRule {
    /// Checks one path.
    fn check(issues: &mut Issues, s: &str);
}

/// Repository-relative paths (TS `relPath`): what the pipeline accepts.
#[derive(Debug)]
pub enum Relative {}

/// Paths in the client's notation (TS `nativePath`): repository-relative, native or absolute.
#[derive(Debug)]
pub enum Native {}

impl PathRule for Relative {
    fn check(issues: &mut Issues, s: &str) {
        rel_path(issues, s);
    }
}

impl PathRule for Native {
    fn check(issues: &mut Issues, s: &str) {
        native_path(issues, s);
    }
}

fn has_nul(s: &str) -> bool {
    s.contains('\0')
}

/// True for a valid repository-relative path; a trailing `/` of a directory is allowed (TS
/// `isRelativePath`).
pub fn is_relative_path(s: &str) -> bool {
    let trimmed = if s.ends_with('/') {
        s.trim_end_matches('/')
    } else {
        s
    };
    !trimmed.is_empty() && RepoRelativePath::parse(trimmed).is_ok()
}

/// `relPath`: a repository-relative path (forward slashes, no `..`, not absolute).
pub fn rel_path(issues: &mut Issues, s: &str) {
    check::len_between(issues, s, 1, MAX_PATH);
    check::refine(issues, is_relative_path(s), "invalid repository path");
}

/// `nativePath`: a path in the client's notation, without NUL.
pub fn native_path(issues: &mut Issues, s: &str) {
    check::len_between(issues, s, 1, MAX_PATH);
    check::refine(issues, !has_nul(s), "NUL in path");
}

/// `absPath`: an absolute host path (POSIX or Windows style), never resolved against the core
/// process's working directory.
pub fn abs_path(issues: &mut Issues, s: &str) {
    check::len_between(issues, s, 1, MAX_PATH);
    check::refine(
        issues,
        RepoPath::parse(s).is_ok(),
        "an absolute path without NUL",
    );
}

/// 1 to 10 000 absolute host paths.
pub fn abs_paths(issues: &mut Issues, paths: &[String]) {
    check::min_items(issues, paths.len(), 1);
    check::max_items(issues, paths.len(), MAX_NAMES);
    check::each(issues, paths, |i, p| abs_path(i, p));
}

/// `refText`: a branch, tag, remote-tracking or revision name (the handler validates it fully).
pub fn ref_text(issues: &mut Issues, s: &str) {
    check::len_between(issues, s, 1, MAX_REF_TEXT);
    check::refine(issues, !has_nul(s), "NUL in name");
}

/// `text`: free text up to 1 MB, without NUL.
pub fn text(issues: &mut Issues, s: &str) {
    check::max_len(issues, s, MAX_TEXT);
    check::refine(issues, !has_nul(s), "NUL in text");
}

/// `textMin1`: non-empty free text.
pub fn text_min1(issues: &mut Issues, s: &str) {
    check::len_between(issues, s, 1, MAX_TEXT);
    check::refine(issues, !has_nul(s), "NUL in text");
}

/// `shortText`: up to 4096 characters, without NUL.
pub fn short_text(issues: &mut Issues, s: &str) {
    check::max_len(issues, s, MAX_SHORT_TEXT);
    check::refine(issues, !has_nul(s), "NUL in text");
}

/// `shortTextMin1`: non-empty short text.
pub fn short_text_min1(issues: &mut Issues, s: &str) {
    check::len_between(issues, s, 1, MAX_SHORT_TEXT);
    check::refine(issues, !has_nul(s), "NUL in text");
}

/// `contextParam`: diff context lines, 0 to 1000.
pub fn context(issues: &mut Issues, n: u32) {
    check::at_most(issues, n, MAX_CONTEXT);
}

/// `stashIndex`: 0 to 1 000 000.
pub fn stash_index(issues: &mut Issues, n: u32) {
    check::at_most(issues, n, MAX_STASH_INDEX);
}

/// `z.array(path).min(1).max(100_000)` with the path rule `P`.
pub fn path_array<P: PathRule>(issues: &mut Issues, paths: &[String]) {
    check::min_items(issues, paths.len(), 1);
    check::max_items(issues, paths.len(), MAX_PATHS);
    check::each(issues, paths, |i, p| P::check(i, p));
}

/// `pathList(path)`: `'all'` or a path array. zod reports the issues of the array member of
/// the union (its refinements are not fatal), so they are reported as they are.
pub fn path_list<P: PathRule>(issues: &mut Issues, list: &LocalPathList) {
    if let LocalPathList::Paths(paths) = list {
        path_array::<P>(issues, paths);
    }
}

/// A list of names (`refText` each), 1 to 10 000 of them.
pub fn ref_texts(issues: &mut Issues, names: &[String]) {
    check::min_items(issues, names.len(), 1);
    check::max_items(issues, names.len(), MAX_NAMES);
    check::each(issues, names, |i, n| ref_text(i, n));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn count(f: impl FnOnce(&mut Issues)) -> usize {
        let mut issues = Issues::new();
        f(&mut issues);
        issues.issues().len()
    }

    #[test]
    fn paths_follow_the_ts_rules() {
        assert!(is_relative_path("dir/"));
        assert!(is_relative_path("a/b.txt"));
        assert!(!is_relative_path("/"));
        assert!(!is_relative_path(""));
        assert!(!is_relative_path("a/../../b"));
        assert_eq!(count(|i| rel_path(i, "")), 2);
        assert_eq!(count(|i| native_path(i, "C:\\x")), 0);
        assert_eq!(count(|i| native_path(i, "a\0")), 1);
        assert_eq!(count(|i| abs_path(i, "rel")), 1);
        assert_eq!(count(|i| abs_path(i, "/abs")), 0);
    }

    #[test]
    fn texts_and_numbers_are_bounded() {
        assert_eq!(count(|i| ref_text(i, "")), 1);
        assert_eq!(count(|i| ref_text(i, "a\0b")), 1);
        assert_eq!(count(|i| text(i, "")), 0);
        assert_eq!(count(|i| text_min1(i, "")), 1);
        assert_eq!(count(|i| short_text(i, &"x".repeat(4097))), 1);
        assert_eq!(count(|i| short_text_min1(i, "x\0")), 1);
        assert_eq!(count(|i| context(i, 1001)), 1);
        assert_eq!(count(|i| stash_index(i, 1_000_001)), 1);
        assert_eq!(count(|i| ref_texts(i, &[])), 1);
        assert_eq!(count(|i| path_list::<Relative>(i, &LocalPathList::All)), 0);
    }
}
