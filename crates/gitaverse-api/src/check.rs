//! The shared parameter rules (the `*Param` schemas of `schemas/common.ts` and the zod
//! refinements every group uses), as checks that add zod issues to an [`Issues`] at its current
//! path (rust-coding-standards.md §14.4). Every group reuses these; none copies them.
//!
//! Lengths are measured as TS measures them (UTF-16 code units, [`js_len`]); messages are the
//! zod texts, or the TS `refine` texts (`invalid object id`).

use gitaverse_domain::{Oid, RefName, RepoId, RepoRelativePath, Revspec};

use crate::envelope::js_len;
use crate::validate::{IssueCode, Issues};

/// Longest repository id, path or cursor (TS `maxPathLength`).
pub const MAX_PATH_LENGTH: usize = 4096;

/// `.min(min)` of a zod string.
pub fn min_len(issues: &mut Issues, s: &str, min: usize) {
    issues.check(
        js_len(s) >= min,
        IssueCode::TooSmall,
        format!("String must contain at least {min} character(s)"),
    );
}

/// `.max(max)` of a zod string.
pub fn max_len(issues: &mut Issues, s: &str, max: usize) {
    issues.check(
        js_len(s) <= max,
        IssueCode::TooBig,
        format!("String must contain at most {max} character(s)"),
    );
}

/// `.min(min).max(max)` of a zod string.
pub fn len_between(issues: &mut Issues, s: &str, min: usize, max: usize) {
    min_len(issues, s, min);
    max_len(issues, s, max);
}

/// `.max(max)` of a zod array.
pub fn max_items(issues: &mut Issues, len: usize, max: usize) {
    issues.check(
        len <= max,
        IssueCode::TooBig,
        format!("Array must contain at most {max} element(s)"),
    );
}

/// `.min(min)` of a zod array.
pub fn min_items(issues: &mut Issues, len: usize, min: usize) {
    issues.check(
        len >= min,
        IssueCode::TooSmall,
        format!("Array must contain at least {min} element(s)"),
    );
}

/// `.min(min)` of a zod number.
pub fn at_least<T: PartialOrd + std::fmt::Display + Copy>(issues: &mut Issues, n: T, min: T) {
    let ok = n >= min;
    issues.check(
        ok,
        IssueCode::TooSmall,
        format!("Number must be greater than or equal to {min}"),
    );
}

/// `.max(max)` of a zod number.
pub fn at_most<T: PartialOrd + std::fmt::Display + Copy>(issues: &mut Issues, n: T, max: T) {
    let ok = n <= max;
    issues.check(
        ok,
        IssueCode::TooBig,
        format!("Number must be less than or equal to {max}"),
    );
}

/// `.min(min).max(max)` of a zod number.
pub fn between<T: PartialOrd + std::fmt::Display + Copy>(
    issues: &mut Issues,
    n: T,
    min: T,
    max: T,
) {
    at_least(issues, n, min);
    at_most(issues, n, max);
}

/// `.positive()` of a zod number.
pub fn positive<T: PartialOrd + Default + Copy>(issues: &mut Issues, n: T) {
    issues.check(
        n > T::default(),
        IssueCode::TooSmall,
        "Number must be greater than 0",
    );
}

/// A `refine` check with the TS message.
pub fn refine(issues: &mut Issues, ok: bool, message: &str) {
    issues.check(ok, IssueCode::Custom, message);
}

/// `repoIdParam`: a repository id as issued by `repos.open` (1 to 4096 characters, no
/// whitespace or control characters).
pub fn repo_id(issues: &mut Issues, s: &str) {
    len_between(issues, s, 1, MAX_PATH_LENGTH);
    refine(issues, RepoId::parse(s).is_ok(), "invalid repository id");
}

/// `oidParam`: a full object id (40 or 64 hex digits, any case).
pub fn oid(issues: &mut Issues, s: &str) {
    refine(issues, Oid::parse(s).is_ok(), "invalid object id");
}

/// `refNameParam`: a full ref name (`refs/heads/main`, 1 to 1024 characters).
pub fn ref_name(issues: &mut Issues, s: &str) {
    len_between(issues, s, 1, 1024);
    refine(issues, RefName::parse(s).is_ok(), "invalid ref name");
}

/// `revspecParam`: a revision (1 to 1024 characters, no leading `-`, no control characters).
pub fn revspec(issues: &mut Issues, s: &str) {
    len_between(issues, s, 1, 1024);
    refine(issues, Revspec::parse(s).is_ok(), "invalid revision");
}

/// `repoRelativePathParam`: a repository-relative path (1 to 4096 characters, forward slashes,
/// no `..`, not absolute).
pub fn repo_relative_path(issues: &mut Issues, s: &str) {
    len_between(issues, s, 1, MAX_PATH_LENGTH);
    refine(
        issues,
        RepoRelativePath::parse(s).is_ok(),
        "invalid repository-relative path",
    );
}

/// `graphHandleParam`: a graph handle id (1 to 256 characters).
pub fn graph_handle(issues: &mut Issues, s: &str) {
    len_between(issues, s, 1, 256);
}

/// `cursorParam`: an opaque paging cursor (1 to 4096 characters).
pub fn cursor(issues: &mut Issues, s: &str) {
    len_between(issues, s, 1, MAX_PATH_LENGTH);
}

/// `pathString` of `schemas/methods.ts`: a file-system path given by a client (1 to 4096
/// characters).
pub fn path_string(issues: &mut Issues, s: &str) {
    len_between(issues, s, 1, MAX_PATH_LENGTH);
}

/// Runs `check` on every item at its index.
pub fn each<T>(issues: &mut Issues, items: &[T], mut check: impl FnMut(&mut Issues, &T)) {
    for (i, item) in items.iter().enumerate() {
        issues.index(i, |issues| check(issues, item));
    }
}

/// Runs `check` on `value` at field `name` when it is present.
pub fn optional<T>(
    issues: &mut Issues,
    name: &str,
    value: Option<&T>,
    check: impl FnOnce(&mut Issues, &T),
) {
    if let Some(value) = value {
        issues.field(name, |issues| check(issues, value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(f: impl FnOnce(&mut Issues)) -> Vec<String> {
        let mut issues = Issues::new();
        f(&mut issues);
        issues.into_vec().into_iter().map(|i| i.path).collect()
    }

    #[test]
    fn ids_names_revisions_and_paths() {
        assert!(paths(|i| oid(i, &"a".repeat(40))).is_empty());
        assert!(paths(|i| oid(i, &"A".repeat(40))).is_empty());
        assert!(paths(|i| oid(i, &"b".repeat(64))).is_empty());
        assert_eq!(paths(|i| oid(i, &"g".repeat(40))), ["(root)"]);
        assert_eq!(paths(|i| ref_name(i, "refs/heads/a..b")), ["(root)"]);
        assert_eq!(paths(|i| revspec(i, "--output=x")), ["(root)"]);
        assert_eq!(paths(|i| repo_id(i, "with space")).len(), 1);
        assert_eq!(paths(|i| repo_id(i, "")).len(), 2);
        for bad in ["/abs", "../up", "a/../b", ""] {
            assert!(!paths(|i| repo_relative_path(i, bad)).is_empty(), "{bad}");
        }
        for good in ["dir with space/ñ ü.txt", "a/b/c", ".hidden", "emoji 🚀.md"] {
            assert!(paths(|i| repo_relative_path(i, good)).is_empty(), "{good}");
        }
    }

    #[test]
    fn lengths_count_utf16_code_units() {
        // One astral character is two UTF-16 code units, as in TS.
        assert_eq!(paths(|i| max_len(i, "🚀", 1)).len(), 1);
        assert!(paths(|i| max_len(i, "é", 1)).is_empty());
        assert_eq!(paths(|i| between(i, 0_u32, 1, 3)).len(), 1);
        assert_eq!(paths(|i| positive(i, 0_u64)).len(), 1);
        assert_eq!(paths(|i| max_items(i, 4, 3)).len(), 1);
        assert_eq!(paths(|i| min_items(i, 0, 1)).len(), 1);
    }
}
