//! The golden cases of the extractor: `tests/golden/<case>/` holds `diff.patch` (the change, as
//! `git diff` prints it, with the files' real paths), `old/<path>` and `new/<path>` (the whole
//! files on each side), `evidence.expected.json` (the extractor's output) and, for the score
//! test, `truth.txt` (the changed symbols a person listed).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    dead_code,
    unreachable_pub,
    reason = "test support: reads the golden files"
)]

use std::fs;
use std::path::{Path, PathBuf};

use gitaverse_code_evidence::ChangedFile;
use gitaverse_domain::{DiffStatus, FileDiff};
use gitaverse_git_parsers::{StreamingParser, UnifiedDiffParser, UnifiedDiffParserOptions};
use gitaverse_test_support::golden::golden_dir;

/// One golden case, loaded.
pub struct Case {
    pub name: String,
    pub dir: PathBuf,
    pub diffs: Vec<FileDiff>,
    pub texts: Vec<(Option<String>, Option<String>)>,
}

impl Case {
    /// The changed files of the case, borrowing its texts.
    pub fn files(&self) -> Vec<ChangedFile<'_>> {
        self.diffs
            .iter()
            .zip(&self.texts)
            .map(|(d, (old, new))| ChangedFile {
                path: d.summary.path.as_str(),
                orig_path: d
                    .summary
                    .orig_path
                    .as_ref()
                    .map(gitaverse_domain::RepoRelativePath::as_str),
                status: d.summary.status,
                old_text: old.as_deref(),
                new_text: new.as_deref(),
                hunks: &d.hunks,
            })
            .collect()
    }

    /// A file of the case directory.
    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }
}

/// The golden root.
pub fn root() -> PathBuf {
    golden_dir(env!("CARGO_MANIFEST_DIR"), "")
}

fn read_opt(path: &Path) -> Option<String> {
    fs::read_to_string(path).ok()
}

/// Every case, by name.
pub fn cases() -> Vec<Case> {
    let mut names: Vec<String> = fs::read_dir(root())
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| e.path().join("diff.patch").is_file())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names.into_iter().map(|n| load(&n)).collect()
}

/// One case.
pub fn load(name: &str) -> Case {
    let dir = root().join(name);
    let patch = fs::read(dir.join("diff.patch")).unwrap();
    let diffs = UnifiedDiffParser::new(UnifiedDiffParserOptions::default())
        .parse_all(&patch)
        .unwrap_or_else(|e| panic!("{name}: diff.patch does not parse: {e:?}"));
    let texts = diffs
        .iter()
        .map(|d| {
            let path = d.summary.path.as_str();
            let orig = d.summary.orig_path.as_ref().map_or(path, |p| p.as_str());
            let old = (d.summary.status != DiffStatus::Added)
                .then(|| read_opt(&dir.join("old").join(orig)))
                .flatten();
            let new = (d.summary.status != DiffStatus::Deleted)
                .then(|| read_opt(&dir.join("new").join(path)))
                .flatten();
            (old, new)
        })
        .collect();
    Case {
        name: name.to_owned(),
        dir,
        diffs,
        texts,
    }
}

/// Whether the expected files are being recorded (`GOLDEN_RECORD=1`).
pub fn recording() -> bool {
    std::env::var_os("GOLDEN_RECORD").is_some_and(|v| v == "1")
}
