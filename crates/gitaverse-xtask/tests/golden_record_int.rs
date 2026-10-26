//! Integration (I): `golden-record` re-records the git-parsers corpus into a temporary
//! directory with the git under test. When the checked-in corpus has a folder for that git
//! version, every recorded file must equal the checked-in one byte for byte (the TypeScript
//! recorder wrote those), and every checked-in file must have been recorded.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use gitaverse_xtask::golden::{ParsersOptions, record_parsers_corpus};
use gitaverse_xtask::repo_root;

fn files_under(root: &Path) -> BTreeSet<PathBuf> {
    let mut out = BTreeSet::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stack.push(path);
            } else {
                out.insert(path.strip_prefix(root).unwrap().to_path_buf());
            }
        }
    }
    out
}

#[test]
#[ignore = "real-git"]
fn re_recording_the_parsers_corpus_reproduces_the_checked_in_files() {
    let out = tempfile::tempdir().unwrap();
    let summary = record_parsers_corpus(&ParsersOptions {
        git: None,
        packages_root: out.path().to_path_buf(),
        filters: Vec::new(),
    })
    .unwrap();
    assert!(summary.failed.is_empty(), "{:?}", summary.failed);
    assert!(summary.recorded.len() >= 75, "{}", summary.recorded.len());

    let src = repo_root().join("packages/git-cli-parsers/src");
    let recorded_root = out.path().join("git-cli-parsers/src");
    let recorded = files_under(&recorded_root);
    let checked_in: BTreeSet<PathBuf> = files_under(&src)
        .into_iter()
        .filter(|p| {
            p.components()
                .any(|c| c.as_os_str() == summary.folder.as_str())
                && p.components().any(|c| c.as_os_str() == "__golden__")
        })
        .collect();
    if checked_in.is_empty() {
        // A git version without a checked-in corpus: recording is all that can be checked.
        return;
    }
    assert_eq!(
        recorded, checked_in,
        "recorded and checked-in file sets differ"
    );
    let mut differ = Vec::new();
    for rel in &recorded {
        if fs::read(recorded_root.join(rel)).unwrap() != fs::read(src.join(rel)).unwrap() {
            differ.push(rel.display().to_string());
        }
    }
    assert!(
        differ.is_empty(),
        "files differ from the checked-in corpus: {differ:?}"
    );
}

#[test]
#[ignore = "real-git"]
fn a_filter_records_only_the_matching_cases() {
    let out = tempfile::tempdir().unwrap();
    let summary = record_parsers_corpus(&ParsersOptions {
        git: None,
        packages_root: out.path().to_path_buf(),
        filters: vec!["status/status-empty".to_owned()],
    })
    .unwrap();
    assert_eq!(summary.recorded, vec!["status/status-empty"]);
    let files = files_under(out.path());
    let names: Vec<String> = files
        .iter()
        .filter_map(|p| p.file_name()?.to_str().map(str::to_owned))
        .collect();
    assert_eq!(
        names,
        vec!["status-empty.expected.json", "status-empty.input"]
    );
}
