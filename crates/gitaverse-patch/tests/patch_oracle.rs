//! Port of `packages/domain/src/patch/patch-oracle.int.test.ts`.
//!
//! Oracle: real `git apply`, run in an isolated environment (never the user's configuration).
//! For random selections over real `git diff` output (multi-hunk text, CRLF, unicode paths with
//! spaces, files without a final newline, newline added/removed, new, deleted, renamed and
//! mode-changed files), every generated patch must pass `git apply --check` with the flags of its
//! mode, apply, and leave exactly the content the selection describes (computed independently by
//! the test model, without patch text).

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "test code reads golden files, times runs and drives real git; the no-I/O rule \
              (clippy.toml) covers the library"
)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "../src/patch/fixtures/mod.rs"]
mod fixtures;

use std::collections::BTreeMap;
use std::fs;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use fixtures::arb::{arb_selection, change_indices};
use fixtures::content::{Content, apply_patch, content_of, empty_content, expected_after, text_of};
use fixtures::from_git::file_diffs_from_git;
use gitaverse_domain::{DiffStatus, FileDiff, FileEol, NoNewlineAtEof};
// The fixtures reach the crate API through `crate::` paths.
use gitaverse_patch::{
    HunkSelection, PatchAlgebra, PatchMode, RawFileSection, RawHunk, SelectedHunk, parse_patch,
};
use gitaverse_test_support::git_env::IsolatedGitEnv;
use proptest::prelude::*;
use proptest::test_runner::{Config, TestCaseError, TestRunner};

const RUNS: u32 = 40;

fn lines(prefix: &str, n: usize, eol: &str) -> String {
    let mut out = String::new();
    for i in 1..=n {
        out.push_str(prefix);
        out.push(' ');
        out.push_str(&i.to_string());
        out.push_str(eol);
    }
    out
}

const UNICODE: &str = "dir with space/ünïcödé 日本.txt";
const RENAMED_FROM: &str = "old name.txt";
const RENAMED_TO: &str = "moved dir/new name.txt";

/// HEAD content.
fn base() -> BTreeMap<&'static str, String> {
    BTreeMap::from([
        ("plain.txt", lines("line", 40, "\n")),
        ("crlf.txt", lines("row", 12, "\r\n")),
        (UNICODE, "α\nβ\nγ\nδ\nε\n".to_owned()),
        ("no-newline.txt", "a\nb\nc\nd".to_owned()),
        ("add-newline.txt", "p\nq".to_owned()),
        ("drop-newline.txt", "p\nq\n".to_owned()),
        ("gone.txt", "x\ny\nz\n".to_owned()),
        ("run.sh", "#!/bin/sh\necho one\nexit 0\n".to_owned()),
        (RENAMED_FROM, lines("stable rename content", 12, "\n")),
    ])
}

fn edit(text: &str, f: impl FnOnce(&mut Vec<String>)) -> String {
    let nl = text.ends_with('\n');
    let mut ls: Vec<String> = text.split('\n').map(str::to_owned).collect();
    if nl {
        ls.pop();
    }
    f(&mut ls);
    let mut out = ls.join("\n");
    if nl {
        out.push('\n');
    }
    out
}

fn strings(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|x| (*x).to_owned()).collect()
}

/// Worktree content after the user's edits; `None` means deleted.
fn modified() -> BTreeMap<&'static str, Option<String>> {
    let b = base();
    BTreeMap::from([
        (
            "plain.txt",
            Some(edit(&b["plain.txt"], |out| {
                out.splice(1..3, strings(&["changed 2", "changed 3", "inserted"]));
                out.remove(19);
                out.splice(30..30, strings(&["added a", "added b"]));
                out.push("appended".into());
            })),
        ),
        (
            "crlf.txt",
            Some(
                "row 1\r\nROW 2\r\nrow 3\r\nlf only\nrow 4\r\nrow 5\r\nrow 6\r\nrow 7\r\nrow 8\r\nrow 10\r\nrow 11\r\nrow 12\r\nrow 13\r\n"
                    .to_owned(),
            ),
        ),
        (UNICODE, Some("α\nΒ\nγ\nδ δ\nε\nζ\n".to_owned())),
        ("no-newline.txt", Some("a\nB\nc\nD".to_owned())),
        ("add-newline.txt", Some("p\nq\nr\n".to_owned())),
        ("drop-newline.txt", Some("p\nQ\nq".to_owned())),
        ("gone.txt", None),
        ("new file.txt", Some("n1\nn2\nn3\nn4".to_owned())),
        ("run.sh", Some("#!/bin/sh\nset -e\necho one\nexit 0\n".to_owned())),
        (RENAMED_FROM, None),
        (
            RENAMED_TO,
            Some(edit(&b[RENAMED_FROM], |out| {
                out.splice(5..6, strings(&["edited after the move"]));
            })),
        ),
    ])
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    mode: String,
    content: Content,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Index,
    Worktree,
}

/// One `git apply` scenario: where the hunks come from, and the flags its patches are for.
struct Scenario {
    mode: PatchMode,
    side: Side,
    /// `git apply` flags that must accept the patch, before applying.
    checks: &'static [&'static [&'static str]],
    /// Flags used to apply it.
    apply: &'static [&'static str],
    /// Flags that must accept the patch afterwards (it is undoable).
    checks_after: &'static [&'static [&'static str]],
}

const STAGE: Scenario = Scenario {
    mode: PatchMode::Stage,
    side: Side::Index,
    checks: &[&["--check", "--cached"]],
    apply: &["--cached"],
    checks_after: &[&["--check", "--cached", "--reverse"]],
};
const UNSTAGE: Scenario = Scenario {
    mode: PatchMode::Unstage,
    side: Side::Index,
    checks: &[&["--check", "--cached", "--reverse"]],
    apply: &["--cached", "--reverse"],
    checks_after: &[&["--check", "--cached"]],
};
const DISCARD: Scenario = Scenario {
    mode: PatchMode::Discard,
    side: Side::Worktree,
    checks: &[&["--check", "--reverse"]],
    apply: &["--reverse"],
    checks_after: &[&["--check"]],
};
const REVERT: Scenario = Scenario {
    mode: PatchMode::Revert,
    side: Side::Worktree,
    checks: &[
        &["--check", "--reverse"],
        &["--check", "--reverse", "--index"],
        &["--check", "--reverse", "--cached"],
    ],
    apply: &["--reverse"],
    checks_after: &[&["--check"]],
};

const DIFF_ARGS: [&str; 5] = [
    "diff",
    "--no-color",
    "--no-ext-diff",
    "--src-prefix=a/",
    "--dst-prefix=b/",
];

const INTENT: [&str; 5] = ["add", "-N", "--", "new file.txt", RENAMED_TO];
const CHMOD: [&str; 4] = ["update-index", "--chmod=+x", "--", "run.sh"];

/// A repository prepared for one scenario.
struct Fixture {
    env: IsolatedGitEnv,
    repo: PathBuf,
    scenario: &'static Scenario,
    files: Vec<FileDiff>,
}

fn write_worktree(repo: &Path, files: &BTreeMap<&'static str, Option<String>>) {
    for (path, content) in files {
        let target = repo.join(path);
        match content {
            None => {
                let _ = fs::remove_file(&target);
            }
            Some(text) => {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent).unwrap();
                }
                fs::write(&target, text).unwrap();
            }
        }
    }
}

impl Fixture {
    fn new(scenario: &'static Scenario) -> Self {
        let env = IsolatedGitEnv::new();
        let repo = env.init_repo("patch-oracle");
        let base = base();
        let files: Vec<(&str, &[u8])> = base.iter().map(|(p, c)| (*p, c.as_bytes())).collect();
        env.commit_files(&repo, &files, "base");
        let mut fixture = Self {
            env,
            repo,
            scenario,
            files: Vec::new(),
        };
        let diff = fixture.setup();
        fixture.files = file_diffs_from_git(&diff);
        fixture
    }

    fn git(&self, args: &[&str]) -> String {
        String::from_utf8(self.env.run_ok(&self.repo, args).stdout).expect("UTF-8 git output")
    }

    /// Prepares the repository and returns the diff the hunks come from.
    fn setup(&self) -> String {
        write_worktree(&self.repo, &modified());
        let mut diff: Vec<&str> = DIFF_ARGS.to_vec();
        match self.scenario.mode {
            PatchMode::Stage => {
                self.git(&INTENT);
                // Index 100755, worktree 100644: the index -> worktree diff carries a mode change.
                self.git(&CHMOD);
                diff.push("-M");
            }
            PatchMode::Unstage => {
                self.git(&["add", "-A"]);
                self.git(&CHMOD);
                diff.extend(["--cached", "-M"]);
            }
            PatchMode::Discard => {
                self.git(&INTENT);
                diff.push("-M");
            }
            PatchMode::Revert => {
                self.git(&["add", "-A"]);
                self.git(&CHMOD);
                self.git(&["commit", "-q", "-m", "edits"]);
                // `--chmod=+x` changed only the index: without this checkout the worktree's
                // `run.sh` stays 100644 until the first `reset()`, so a first case that picks
                // `run.sh` failed `git apply --check --reverse --index` ("does not match
                // index") while later cases passed. Start from the state `reset()` restores.
                self.git(&["reset", "-q", "--hard", "HEAD"]);
                diff.extend(["-M", "HEAD~1", "HEAD"]);
            }
        }
        self.git(&diff)
    }

    /// Restores the prepared state after one run.
    fn reset(&self) {
        match self.scenario.mode {
            PatchMode::Stage => {
                self.git(&["read-tree", "HEAD"]);
                self.git(&INTENT);
                self.git(&CHMOD);
            }
            PatchMode::Unstage => {
                self.git(&["reset", "-q"]);
                self.git(&["add", "-A"]);
                self.git(&CHMOD);
            }
            PatchMode::Discard => write_worktree(&self.repo, &modified()),
            PatchMode::Revert => {
                self.git(&["reset", "-q", "--hard", "HEAD"]);
                self.git(&["clean", "-fdq"]);
            }
        }
    }

    /// Runs `git apply -v <args>` on `patch`. Fails when git rejects it, and also when git had to
    /// look for a hunk elsewhere (`succeeded at N (offset K lines)`): generated hunk positions
    /// must be exact, not merely close enough for git's search.
    fn check(&self, args: &[&str], patch: &str) {
        let mut argv = vec!["apply", "-v"];
        argv.extend_from_slice(args);
        let r = self
            .env
            .run_with_stdin(&self.repo, &argv, Some(patch.as_bytes()));
        let lower = r.stderr.to_lowercase();
        assert!(
            r.code == 0 && !lower.contains("offset") && !lower.contains("fuzz"),
            "git apply {} rejected the patch:\n{}\n---\n{patch}",
            args.join(" "),
            r.stderr
        );
    }

    fn index_entry(&self, path: &str) -> Option<Entry> {
        let spec = format!(":(literal){path}");
        let out = self.git(&["ls-files", "-s", "-z", "--", &spec]);
        if out.is_empty() {
            return None;
        }
        let meta = out.split('\t').next().unwrap();
        let mut parts = meta.split(' ');
        let mode = parts.next().unwrap().to_owned();
        let oid = parts.next().unwrap();
        Some(Entry {
            mode,
            content: content_of(&self.git(&["cat-file", "blob", oid])),
        })
    }

    fn worktree_entry(&self, path: &str) -> Option<Entry> {
        let bytes = fs::read(self.repo.join(path)).ok()?;
        Some(Entry {
            mode: String::new(),
            content: content_of(&String::from_utf8(bytes).expect("UTF-8 fixture")),
        })
    }

    fn read(&self, path: &str) -> Option<Entry> {
        match self.scenario.side {
            Side::Index => self.index_entry(path),
            Side::Worktree => self.worktree_entry(path),
        }
    }

    fn by_path(&self, path: &str) -> &FileDiff {
        self.files
            .iter()
            .find(|f| f.summary.path.as_str() == path)
            .unwrap_or_else(|| panic!("no diff for {path}"))
    }
}

fn is_whole(file: &FileDiff, sel: &HunkSelection) -> bool {
    file.hunks.iter().enumerate().all(|(i, h)| {
        let changes = change_indices(h);
        match sel.hunks.iter().find(|x| x.index == i) {
            None => changes.is_empty(),
            Some(e) => e
                .lines
                .as_ref()
                .is_none_or(|ls| changes.iter().all(|j| ls.contains(j))),
        }
    })
}

fn has_change(file: &FileDiff, sel: &HunkSelection) -> bool {
    sel.hunks.iter().any(|e| {
        let Some(h) = file.hunks.get(e.index) else {
            return false;
        };
        let changes = change_indices(h);
        match &e.lines {
            None => !changes.is_empty(),
            Some(ls) => ls.iter().any(|i| changes.contains(i)),
        }
    })
}

/// Whether `file.path` exists after applying the selection.
fn present_after(file: &FileDiff, whole: bool, forward: bool) -> bool {
    if !whole {
        return true;
    }
    if forward {
        file.summary.status != DiffStatus::Deleted
    } else {
        !matches!(
            file.summary.status,
            DiffStatus::Added | DiffStatus::Renamed | DiffStatus::Copied
        )
    }
}

fn the_fixture_diff_covers_every_shape_under_test(scenario: &'static Scenario) {
    let fx = Fixture::new(scenario);
    assert!(fx.by_path("plain.txt").hunks.len() >= 3);
    assert_eq!(fx.by_path("crlf.txt").eol, FileEol::Mixed);
    assert_eq!(fx.by_path(UNICODE).summary.status, DiffStatus::Modified);
    let nn = |old, new| NoNewlineAtEof { old, new };
    assert_eq!(
        fx.by_path("no-newline.txt").no_newline_at_eof,
        nn(true, true)
    );
    assert_eq!(
        fx.by_path("add-newline.txt").no_newline_at_eof,
        nn(true, false)
    );
    assert_eq!(
        fx.by_path("drop-newline.txt").no_newline_at_eof,
        nn(false, true)
    );
    assert_eq!(fx.by_path("gone.txt").summary.status, DiffStatus::Deleted);
    assert_eq!(fx.by_path("new file.txt").summary.status, DiffStatus::Added);
    if scenario.mode != PatchMode::Discard {
        let run = &fx.by_path("run.sh").summary;
        assert_ne!(run.mode_new, run.mode_old);
    }
    if !matches!(scenario.mode, PatchMode::Stage | PatchMode::Discard) {
        assert_eq!(fx.by_path(RENAMED_TO).summary.status, DiffStatus::Renamed);
    }
}

fn one_run(fx: &Fixture, file: &FileDiff, sel: &HunkSelection) -> Result<(), TestCaseError> {
    let s = fx.scenario;
    let forward = s.mode.is_forward();
    let patch = PatchAlgebra::build(file, sel, s.mode)
        .unwrap_or_else(|e| panic!("build failed: {}", e.message().key));
    let whole = is_whole(file, sel);
    let real_path = if forward {
        file.summary
            .orig_path
            .as_ref()
            .unwrap_or(&file.summary.path)
    } else {
        &file.summary.path
    };
    let before = fx.read(real_path.as_str());
    for flags in s.checks {
        fx.check(flags, &patch);
    }
    fx.check(s.apply, &patch);
    for flags in s.checks_after {
        fx.check(flags, &patch);
    }
    let after = fx.read(file.summary.path.as_str());
    if !present_after(file, whole, forward) {
        prop_assert_eq!(after, None);
        return Ok(());
    }
    let after = after.expect("the file exists after applying");
    let base_content = before
        .as_ref()
        .map_or_else(empty_content, |b| b.content.clone());
    let expected = expected_after(file, &base_content, sel, forward);
    prop_assert_eq!(text_of(&after.content), text_of(&expected));
    // The strict model applier (exact positions, exact markers) agrees with git.
    let strict = apply_patch(&base_content, &patch, !forward);
    prop_assert_eq!(text_of(&strict), text_of(&expected));
    if s.side == Side::Index
        && file.summary.status == DiffStatus::Modified
        && let (Some(old), Some(new)) = (&file.summary.mode_old, &file.summary.mode_new)
    {
        let target = if forward { new } else { old };
        let want = if whole {
            target.clone()
        } else {
            before.as_ref().map(|b| b.mode.clone()).unwrap_or_default()
        };
        prop_assert_eq!(&after.mode, &want);
    }
    // Applying `reverse(P)` with the flags that applied `P` restores the real side.
    let undo = PatchAlgebra::reverse(&patch)
        .unwrap_or_else(|e| panic!("reverse failed: {}", e.message().key));
    let mut check_undo: Vec<&str> = vec!["--check"];
    check_undo.extend_from_slice(s.apply);
    fx.check(&check_undo, &undo);
    fx.check(s.apply, &undo);
    if let Some(before) = before {
        let restored = fx.read(real_path.as_str());
        let restored = restored.map_or_else(empty_content, |r| r.content);
        prop_assert_eq!(text_of(&restored), text_of(&before.content));
    }
    Ok(())
}

fn accepts_and_applies_every_generated_patch_exactly(scenario: &'static Scenario) {
    let fx = Fixture::new(scenario);
    let files = Arc::new(fx.files.clone());
    let pick_files = Arc::clone(&files);
    let filter_files = Arc::clone(&files);
    let strategy = (0..files.len())
        .prop_flat_map(move |i| (Just(i), arb_selection(&pick_files[i])))
        .prop_filter("the selection changes something", move |(i, sel)| {
            has_change(&filter_files[*i], sel)
        });
    let mut runner = TestRunner::new(Config::with_cases(RUNS));
    runner
        .run(&strategy, |(i, sel)| {
            let outcome = catch_unwind(AssertUnwindSafe(|| one_run(&fx, &files[i], &sel)));
            fx.reset();
            match outcome {
                Ok(result) => result,
                Err(panic) => resume_unwind(panic),
            }
        })
        .unwrap();
}

fn whole_file_selections_of_every_file_apply(scenario: &'static Scenario) {
    let fx = Fixture::new(scenario);
    for file in &fx.files {
        let sel = HunkSelection {
            path: file.summary.path.clone(),
            hunks: (0..file.hunks.len()).map(SelectedHunk::whole).collect(),
        };
        let patch = PatchAlgebra::build(file, &sel, scenario.mode)
            .unwrap_or_else(|e| panic!("{}: {}", file.summary.path, e.message().key));
        let outcome = catch_unwind(AssertUnwindSafe(|| {
            for flags in scenario.checks {
                fx.check(flags, &patch);
            }
            fx.check(scenario.apply, &patch);
        }));
        fx.reset();
        if let Err(panic) = outcome {
            resume_unwind(panic);
        }
    }
}

macro_rules! scenario_tests {
    ($($scenario:ident: $covers:ident, $applies:ident, $whole:ident;)*) => {
        $(
            #[test]
            #[ignore = "real-git"]
            fn $covers() {
                the_fixture_diff_covers_every_shape_under_test(&$scenario);
            }

            #[test]
            #[ignore = "real-git"]
            fn $applies() {
                accepts_and_applies_every_generated_patch_exactly(&$scenario);
            }

            #[test]
            #[ignore = "real-git"]
            fn $whole() {
                whole_file_selections_of_every_file_apply(&$scenario);
            }
        )*
    };
}

scenario_tests! {
    STAGE: stage_the_fixture_diff_covers_every_shape_under_test,
        stage_accepts_and_applies_every_generated_patch_exactly,
        stage_whole_file_selections_of_every_file_apply;
    UNSTAGE: unstage_the_fixture_diff_covers_every_shape_under_test,
        unstage_accepts_and_applies_every_generated_patch_exactly,
        unstage_whole_file_selections_of_every_file_apply;
    DISCARD: discard_the_fixture_diff_covers_every_shape_under_test,
        discard_accepts_and_applies_every_generated_patch_exactly,
        discard_whole_file_selections_of_every_file_apply;
    REVERT: revert_the_fixture_diff_covers_every_shape_under_test,
        revert_accepts_and_applies_every_generated_patch_exactly,
        revert_whole_file_selections_of_every_file_apply;
}
