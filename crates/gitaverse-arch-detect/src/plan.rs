//! Which files to read: the files the detectors want, most certain evidence first, within the
//! budgets of [`Budget`], with a [`Cut`] for every limit that was hit.

use std::collections::BTreeSet;
use std::sync::Arc;

use gitaverse_arch_model::{Cut, FileRole, TreeEntry, Wanted};
use gitaverse_change_map::{PathKind, path_kind};

use crate::walk::is_test_data;
use crate::{Budget, ReadPlan};

/// The limit of a [`Cut`] for files that were not listed.
pub(crate) const LIMIT_FILES_LISTED: &str = "files listed";
/// The limit of a [`Cut`] for files that were not read because of their number.
pub(crate) const LIMIT_FILES_READ: &str = "files read";
/// The limit of a [`Cut`] for files longer than their role's limit.
pub(crate) const LIMIT_FILE_BYTES: &str = "bytes per file";
/// The limit of a [`Cut`] for files beyond the total of bytes.
pub(crate) const LIMIT_TOTAL_BYTES: &str = "bytes in all";

/// The detector crates' choice for `path`: the manifest detectors first (a file both want is
/// read once, as they want it).
pub(crate) fn wanted_by_detectors(path: &str, size: Option<u64>) -> Option<Wanted> {
    gitaverse_arch_manifests::wanted(path, size).or_else(|| gitaverse_arch_code::wanted(path, size))
}

/// A source file that the repository's own rule calls a test: test code says what the tests
/// talk to, not what the program does.
pub(crate) fn is_test_source(path: &str, role: FileRole) -> bool {
    role == FileRole::Source && path_kind(path) == PathKind::Test
}

/// A cut of `left_out` files by `limit`, whose value was `max`.
fn cut(limit: &str, max: impl std::fmt::Display, unit: &str, left_out: u64) -> Cut {
    let were = if left_out == 1 { "was" } else { "were" };
    Cut {
        limit: Arc::from(limit),
        detail: Arc::from(format!(
            "{max} {unit} is the limit ({left_out} {} {were} left out)",
            if left_out == 1 { "file" } else { "files" }
        )),
    }
}

pub(crate) fn plan(tree: &[TreeEntry], budget: &Budget) -> ReadPlan {
    let mut out = ReadPlan::default();

    // The listing budget: the first files by path, whatever order the tree came in.
    let mut listed: Vec<&TreeEntry> = tree.iter().collect();
    listed.sort();
    listed.dedup_by(|a, b| a.path == b.path);
    let max_listed = usize::try_from(budget.max_files_listed).unwrap_or(usize::MAX);
    if listed.len() > max_listed {
        let left_out = u64::try_from(listed.len() - max_listed).unwrap_or(u64::MAX);
        listed.truncate(max_listed);
        out.cuts.push(cut(
            LIMIT_FILES_LISTED,
            budget.max_files_listed,
            "files",
            left_out,
        ));
    }

    // What the detectors want, test data and test code left out.
    let mut wanted: Vec<(Wanted, Option<u64>)> = Vec::new();
    for entry in listed {
        if is_test_data(&entry.path) {
            out.test_data_files += 1;
            continue;
        }
        let Some(w) = wanted_by_detectors(&entry.path, entry.size) else {
            continue;
        };
        if is_test_source(&w.path, w.role) {
            continue;
        }
        wanted.push((w, entry.size));
    }
    wanted.sort_by(|(a, _), (b, _)| (a.role, &a.path).cmp(&(b.role, &b.path)));

    // Bytes per file, by role.
    let mut too_long = 0_u64;
    let mut kept: Vec<(Wanted, Option<u64>)> = Vec::with_capacity(wanted.len());
    for (mut w, size) in wanted {
        let limit = match w.role {
            FileRole::Source => budget.max_source_bytes,
            _ => budget.max_manifest_bytes,
        };
        if size.is_some_and(|s| s > limit) {
            too_long += 1;
            continue;
        }
        w.max_bytes = w.max_bytes.min(limit);
        kept.push((w, size));
    }
    if too_long > 0 {
        out.cuts.push(Cut {
            limit: Arc::from(LIMIT_FILE_BYTES),
            detail: Arc::from(format!(
                "{} bytes per manifest and {} per source file are the limits ({too_long} {} left out)",
                budget.max_manifest_bytes,
                budget.max_source_bytes,
                if too_long == 1 {
                    "file was"
                } else {
                    "files were"
                }
            )),
        });
    }

    // Files read, then bytes in all (a file of unknown size counts for nothing here: the reader
    // stops at its `max_bytes`).
    let max_read = usize::try_from(budget.max_files_read).unwrap_or(usize::MAX);
    if kept.len() > max_read {
        let left_out = u64::try_from(kept.len() - max_read).unwrap_or(u64::MAX);
        kept.truncate(max_read);
        out.cuts.push(cut(
            LIMIT_FILES_READ,
            budget.max_files_read,
            "files",
            left_out,
        ));
    }
    let mut total = 0_u64;
    let mut over = 0_u64;
    for (w, size) in kept {
        let bytes = size.unwrap_or(0).min(w.max_bytes);
        if over > 0 || total.saturating_add(bytes) > budget.max_total_bytes {
            over += 1;
            continue;
        }
        total += bytes;
        out.wanted.push(w);
    }
    if over > 0 {
        out.cuts.push(cut(
            LIMIT_TOTAL_BYTES,
            budget.max_total_bytes,
            "bytes",
            over,
        ));
    }
    out
}

/// How many files of `tree` are test data, and how many are source files a detector wants that
/// the repository's rule calls tests (test data not counted twice).
pub(crate) fn left_out_counts(tree: &[TreeEntry]) -> (u64, u64) {
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    let (mut data, mut code) = (0_u64, 0_u64);
    for entry in tree {
        if !seen.insert(&entry.path) {
            continue;
        }
        if is_test_data(&entry.path) {
            data += 1;
        } else if wanted_by_detectors(&entry.path, entry.size)
            .is_some_and(|w| is_test_source(&w.path, w.role))
        {
            code += 1;
        }
    }
    (data, code)
}

#[cfg(test)]
#[path = "plan_tests.rs"]
mod tests;
