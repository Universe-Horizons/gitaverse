//! Port of `packages/domain/src/conflicts/conflicts-oracle.int.test.ts`: oracle tests against the
//! git under test, in an isolated environment (never the user's configuration).
//!
//! 1. The golden corpus recipes re-run live, so a new git version that writes markers
//!    differently fails here before anyone re-records the corpus.
//! 2. A property over random three-way inputs: `git merge-file` writes the conflicted file in
//!    each style; the parse must be lossless, find exactly as many regions as git reports, and
//!    resolving every region to ours / theirs must equal `merge-file --ours` / `--theirs`.
//!    `--union` is not an oracle for `take_both`: xdiff computes it on differently refined
//!    regions.

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "test code reads golden files, times runs and drives real git; the no-I/O rule \
              (clippy.toml) covers the library"
)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::cell::Cell;
use std::fs;
use std::path::{Path, PathBuf};

use gitaverse_patch::{
    ChunkSelector, ConflictFile, ConflictStyle, ParseConflictsOptions, Resolve, assemble_result,
    has_markers, parse_conflicts, render_conflicts,
};
use gitaverse_test_support::git_env::IsolatedGitEnv;
use proptest::prelude::*;
use proptest::sample::select;
use proptest::test_runner::{Config, TestRunner};
use support::corpus::{capture_case, corpus_case};

const RUNS: u32 = 40;

fn assembled(f: &ConflictFile, ours: bool) -> String {
    let resolved = if ours {
        Resolve::take_ours(f, ChunkSelector::All)
    } else {
        Resolve::take_theirs(f, ChunkSelector::All)
    };
    assemble_result(&resolved.unwrap()).unwrap()
}

fn parsed_or_panic(text: &str, style: ConflictStyle, marker_size: Option<usize>) -> ConflictFile {
    parse_conflicts(text, Some(style), ParseConflictsOptions { marker_size })
        .unwrap_or_else(|e| panic!("{}: {}", e.code(), e.message().fallback))
}

fn utf8(bytes: Vec<u8>) -> String {
    String::from_utf8(bytes).expect("git wrote UTF-8")
}

fn eol(s: &str) -> String {
    if s.is_empty() || s.ends_with('\n') {
        s.to_owned()
    } else {
        format!("{s}\n")
    }
}

fn live_case(name: &str) {
    let env = IsolatedGitEnv::new();
    let c = corpus_case(name);
    let captured = capture_case(&env, &c);
    let text = utf8(captured.conflicted);
    let f = parsed_or_panic(&text, c.style, c.marker_size);
    assert!(f.chunk_count() > 0);
    assert_eq!(render_conflicts(&f), text);
    assert!(has_markers(&text, c.marker_size.unwrap_or(7)));
    assert_eq!(assembled(&f, true), eol(&utf8(captured.favor_ours)));
    assert_eq!(assembled(&f, false), eol(&utf8(captured.favor_theirs)));
}

macro_rules! live_corpus {
    ($($test:ident => $name:literal,)*) => {
        $(
            #[test]
            #[ignore = "real-git"]
            fn $test() {
                live_case($name);
            }
        )*
    };
}

live_corpus! {
    live_merge_basic => "merge-basic",
    live_merge_multi => "merge-multi",
    live_merge_crlf => "merge-crlf",
    live_merge_no_final_newline => "merge-no-final-newline",
    live_diff3_basic => "diff3-basic",
    live_diff3_multi => "diff3-multi",
    live_diff3_crlf => "diff3-crlf",
    live_diff3_no_final_newline => "diff3-no-final-newline",
    live_zdiff3_basic => "zdiff3-basic",
    live_zdiff3_multi => "zdiff3-multi",
    live_zdiff3_crlf => "zdiff3-crlf",
    live_zdiff3_no_final_newline => "zdiff3-no-final-newline",
    live_diff3_unicode => "diff3-unicode",
    live_diff3_delete_vs_modify_lines => "diff3-delete-vs-modify-lines",
    live_merge_marker_size_11 => "merge-marker-size-11",
    live_merge_marker_lookalikes => "merge-marker-lookalikes",
    live_diff3_criss_cross => "diff3-criss-cross",
    live_diff3_rename_labels => "diff3-rename-labels",
    live_diff3_rebase_labels => "diff3-rebase-labels",
    live_merge_cherry_pick_labels => "merge-cherry-pick-labels",
    live_merge_stash_labels => "merge-stash-labels",
    live_diff3_add_add => "diff3-add-add",
}

/// Small alphabet so that random edits collide into conflicts often. Lines that look like
/// markers of other sizes are content everywhere; an exact `=======` is content only on the
/// theirs side (an ours or base line equal to the separator is ambiguous by construction).
const LINES: [&str; 11] = [
    "a", "b", "c", "d", "e", "ß", "日本", "", "  x", "<<<<<<<<", ">>>>>>",
];

fn arb_line() -> impl Strategy<Value = &'static str> + Clone {
    select(&LINES[..])
}

fn arb_theirs_line() -> impl Strategy<Value = &'static str> + Clone {
    prop_oneof![arb_line(), select(&["=======", "||||||| t", "==="][..])]
}

#[derive(Debug, Clone)]
struct Edit {
    at: usize,
    del: usize,
    ins: Vec<&'static str>,
}

fn arb_edits(
    line: impl Strategy<Value = &'static str> + Clone,
) -> impl Strategy<Value = Vec<Edit>> {
    prop::collection::vec(
        (
            0..=16_usize,
            0..=3_usize,
            prop::collection::vec(line, 0..=3),
        )
            .prop_map(|(at, del, ins)| Edit { at, del, ins }),
        0..=4,
    )
}

fn apply_edits(base: &[&'static str], edits: &[Edit]) -> Vec<&'static str> {
    let mut out = base.to_vec();
    for e in edits {
        let at = e.at.min(out.len());
        let end = (at + e.del).min(out.len());
        out.splice(at..end, e.ins.iter().copied());
    }
    out
}

#[derive(Debug, Clone)]
struct Case {
    base: Vec<&'static str>,
    ours: Vec<Edit>,
    theirs: Vec<Edit>,
    crlf: bool,
    marker_size: usize,
}

fn arb_case() -> impl Strategy<Value = Case> {
    (
        prop::collection::vec(arb_line(), 0..=14),
        arb_edits(arb_line()),
        arb_edits(arb_theirs_line()),
        any::<bool>(),
        select(&[7_usize, 7, 7, 3, 10][..]),
    )
        .prop_map(|(base, ours, theirs, crlf, marker_size)| Case {
            base,
            ours,
            theirs,
            crlf,
            marker_size,
        })
}

struct MergeFile<'a> {
    env: &'a IsolatedGitEnv,
    repo: PathBuf,
}

impl MergeFile<'_> {
    /// `git merge-file -p <args> ours base theirs` in `dir`: the output and the exit code (the
    /// number of conflicts).
    fn run(&self, args: &[&str], dir: &Path) -> (String, i32) {
        let file = |name: &str| dir.join(name).to_string_lossy().into_owned();
        let (ours, base, theirs) = (file("ours"), file("base"), file("theirs"));
        let mut argv = vec!["merge-file", "-p"];
        argv.extend_from_slice(args);
        argv.extend([ours.as_str(), base.as_str(), theirs.as_str()]);
        let r = self.env.run(&self.repo, &argv);
        assert!(
            (0..128).contains(&r.code),
            "git merge-file failed: {}",
            r.stderr
        );
        (utf8(r.stdout), r.code)
    }
}

#[test]
#[ignore = "real-git"]
fn parse_is_lossless_counts_git_regions_and_quick_resolve_equals_ours_theirs() {
    let env = IsolatedGitEnv::new();
    let repo = env.init_repo("merge-file-oracle");
    let mf = MergeFile {
        env: &env,
        repo: repo.clone(),
    };
    let counter = Cell::new(0_usize);
    let mut runner = TestRunner::new(Config::with_cases(RUNS));
    runner
        .run(&arb_case(), |c| {
            let eol = if c.crlf { "\r\n" } else { "\n" };
            let join = |ls: &[&str]| -> String { ls.iter().flat_map(|l| [*l, eol]).collect() };
            let dir = repo.join(format!("oracle-{}", counter.get()));
            counter.set(counter.get() + 1);
            fs::create_dir_all(&dir).unwrap();
            fs::write(dir.join("base"), join(&c.base)).unwrap();
            fs::write(dir.join("ours"), join(&apply_edits(&c.base, &c.ours))).unwrap();
            fs::write(dir.join("theirs"), join(&apply_edits(&c.base, &c.theirs))).unwrap();
            let size = format!("--marker-size={}", c.marker_size);
            let labels = [
                "-L",
                "HEAD",
                "-L",
                "merged common ancestors",
                "-L",
                "feature/x",
            ];
            let favor_ours = mf.run(&["--ours", &size], &dir).0;
            let favor_theirs = mf.run(&["--theirs", &size], &dir).0;
            for style in [
                ConflictStyle::Merge,
                ConflictStyle::Diff3,
                ConflictStyle::Zdiff3,
            ] {
                let flag = format!("--{}", style.as_str());
                let mut args: Vec<&str> = Vec::new();
                if style != ConflictStyle::Merge {
                    args.push(&flag);
                }
                args.push(&size);
                args.extend(labels);
                let (out, code) = mf.run(&args, &dir);
                let f = parsed_or_panic(&out, style, Some(c.marker_size));
                prop_assert_eq!(render_conflicts(&f), out.clone());
                prop_assert_eq!(f.chunk_count(), usize::try_from(code).unwrap());
                for ch in f.chunks() {
                    prop_assert_eq!(ch.labels.ours.as_deref(), Some("HEAD"));
                    prop_assert_eq!(ch.labels.theirs.as_deref(), Some("feature/x"));
                    if style != ConflictStyle::Merge {
                        prop_assert_eq!(ch.labels.base.as_deref(), Some("merged common ancestors"));
                    }
                }
                prop_assert_eq!(assembled(&f, true), favor_ours.clone());
                prop_assert_eq!(assembled(&f, false), favor_theirs.clone());
                prop_assert_eq!(has_markers(&out, c.marker_size), code > 0);
            }
            Ok(())
        })
        .unwrap();
}
