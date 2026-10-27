//! Port of `queries/diff-service.test.ts` (the `withWords` cases are unit tests in
//! `src/diff_service.rs`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "test assertions; one-letter names as in the TS suites"
)]

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use gitaverse_app_queries::{CombinedSummaryOptions, DiffService, FileDiffRequestOptions};
use gitaverse_application_testing::queries::{QueryTestSession, changed, repo_builder, session_of};
use gitaverse_domain::{
    ChangeArea, DiffLineKind, DiffOptions, DiffStatus, Oid, RepoRelativePath, Revspec,
    WordDiffSegmentKind,
};
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{DiffParent, DiffSpec};
use gitaverse_testing::read_model::{
    ReadModelMethod, ScenarioBuilder, ScenarioBuilderOptions, ScenarioCommit, changes,
};
use serde_json::json;
use support::{cancelled, code, o, run};

fn history() -> ScenarioBuilder {
    repo_builder()
        .commit(
            "a",
            ScenarioCommit::new()
                .file("a.txt", "one two three\nkeep\n")
                .file("b.txt", "b\n"),
        )
        .commit(
            "b",
            ScenarioCommit::new()
                .file("a.txt", "one 2 three\nkeep\n")
                .file("c.txt", "c\n"),
        )
        .commit(
            "c",
            ScenarioCommit::new()
                .delete("b.txt")
                .file("bin.dat", [0_u8, 1, 2, 0]),
        )
        .worktree(changes(&[
            ("a.txt", Some("one 2 3\nkeep\n")),
            ("wip.txt", Some("w\n")),
        ]))
}

async fn open(b: ScenarioBuilder) -> (QueryTestSession, ScenarioBuilder) {
    let s = session_of(b.build(), None).await;
    (s, b)
}

fn path(p: &str) -> RepoRelativePath {
    RepoRelativePath::parse(p).unwrap()
}

fn commit(oid: Oid) -> DiffSpec {
    DiffSpec::Commit { oid, parent: None }
}

fn none() -> DiffOptions {
    DiffOptions::default()
}

fn rev(s: &str) -> Revspec {
    Revspec::parse(s).unwrap()
}

fn status_char(s: DiffStatus) -> char {
    s.as_char()
}

#[test]
fn lists_the_files_of_a_commit_and_caches_by_object_id_and_options() {
    run(async {
        let (s, b) = open(history()).await;
        let diffs = DiffService::default();
        let spec = commit(b.oid("b"));
        let r = diffs.summary(&s, &spec, &none(), &o()).await.unwrap();
        let files: Vec<(&str, char)> = r
            .files
            .iter()
            .map(|f| (f.path.as_str(), status_char(f.status)))
            .collect();
        assert_eq!(files, [("a.txt", 'M'), ("c.txt", 'A')]);
        diffs.summary(&s, &spec, &none(), &o()).await.unwrap();
        assert_eq!(s.call_count(ReadModelMethod::DiffSummary), 1);
        let first = DiffSpec::Commit {
            oid: b.oid("b"),
            parent: Some(DiffParent::First),
        };
        diffs.summary(&s, &first, &none(), &o()).await.unwrap();
        assert_eq!(s.call_count(ReadModelMethod::DiffSummary), 1);
        let renames = DiffOptions {
            renames: Some(true),
            ..none()
        };
        diffs.summary(&s, &spec, &renames, &o()).await.unwrap();
        assert_eq!(s.call_count(ReadModelMethod::DiffSummary), 2);
        // Commit diffs survive any change: object ids are immutable.
        changed(
            &s,
            &[
                ChangeArea::Refs,
                ChangeArea::Head,
                ChangeArea::Index,
                ChangeArea::Worktree,
            ],
        );
        diffs.summary(&s, &spec, &none(), &o()).await.unwrap();
        assert_eq!(s.call_count(ReadModelMethod::DiffSummary), 2);
        s.dispose().await;
    });
}

#[test]
fn worktree_diffs_are_cached_until_the_worktree_index_or_head_moves() {
    run(async {
        let (s, _) = open(history()).await;
        let diffs = DiffService::default();
        let r = diffs
            .summary(&s, &DiffSpec::Worktree, &none(), &o())
            .await
            .unwrap();
        assert!(r.files.iter().any(|f| f.path.as_str() == "a.txt"));
        diffs
            .summary(&s, &DiffSpec::Worktree, &none(), &o())
            .await
            .unwrap();
        assert_eq!(s.call_count(ReadModelMethod::DiffSummary), 1);
        changed(&s, &[ChangeArea::Refs]);
        diffs
            .summary(&s, &DiffSpec::Worktree, &none(), &o())
            .await
            .unwrap();
        assert_eq!(s.call_count(ReadModelMethod::DiffSummary), 1);
        changed(&s, &[ChangeArea::Worktree]);
        diffs
            .summary(&s, &DiffSpec::Worktree, &none(), &o())
            .await
            .unwrap();
        assert_eq!(s.call_count(ReadModelMethod::DiffSummary), 2);
        diffs
            .summary(&s, &DiffSpec::Index, &none(), &o())
            .await
            .unwrap();
        diffs
            .summary(&s, &DiffSpec::Head, &none(), &o())
            .await
            .unwrap();
        let _ = diffs
            .summary(
                &s,
                &DiffSpec::CommitVsWorktree {
                    oid: Oid::parse(&"a".repeat(40)).unwrap(),
                },
                &none(),
                &o(),
            )
            .await;
        assert_eq!(s.call_count(ReadModelMethod::DiffSummary), 5);
        s.dispose().await;
    });
}

#[test]
fn a_live_read_racing_with_a_worktree_change_is_not_stored() {
    run(async {
        let (s, _) = open(history()).await;
        let first = Arc::new(AtomicBool::new(true));
        let core = s.core().clone();
        s.recorder.before("diff.summary", move |_| {
            if first.swap(false, Ordering::SeqCst) {
                core.generations.bump(&[ChangeArea::Worktree]);
            }
            async {}
        });
        let diffs = DiffService::default();
        diffs
            .summary(&s, &DiffSpec::Worktree, &none(), &o())
            .await
            .unwrap();
        diffs
            .summary(&s, &DiffSpec::Worktree, &none(), &o())
            .await
            .unwrap();
        assert_eq!(s.call_count(ReadModelMethod::DiffSummary), 2);
        s.dispose().await;
    });
}

#[test]
fn resolves_a_range_to_object_ids_first_cached_by_ids_stash_diffs_are_not_cached() {
    run(async {
        let (s, b) = open(history().stash(None, changes(&[("a.txt", Some("stash\n"))]))).await;
        let diffs = DiffService::default();
        let range = DiffSpec::Range {
            from: rev("HEAD~2"),
            to: rev("HEAD"),
        };
        let r = diffs.summary(&s, &range, &none(), &o()).await.unwrap();
        let paths: Vec<&str> = r.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["a.txt", "b.txt", "bin.dat", "c.txt"]);
        let call = s.calls_of("diff.summary").last().cloned().unwrap();
        assert_eq!(
            call.args[0],
            json!({"kind": "range", "from": b.oid("a").as_str(), "to": b.oid("c").as_str()})
        );
        diffs
            .summary(
                &s,
                &DiffSpec::Range {
                    from: Revspec::from(b.oid("a")),
                    to: rev("main"),
                },
                &none(),
                &o(),
            )
            .await
            .unwrap();
        assert_eq!(s.call_count(ReadModelMethod::DiffSummary), 1);
        assert_eq!(s.call_count(ReadModelMethod::LogRevParse), 4);
        diffs
            .summary(&s, &DiffSpec::Stash { index: 0 }, &none(), &o())
            .await
            .unwrap();
        diffs
            .summary(&s, &DiffSpec::Stash { index: 0 }, &none(), &o())
            .await
            .unwrap();
        assert_eq!(s.call_count(ReadModelMethod::DiffSummary), 3);
        s.dispose().await;
    });
}

#[test]
fn propagates_unknown_revisions_and_engine_errors() {
    run(async {
        let (s, _) = open(history()).await;
        let diffs = DiffService::default();
        let bad_range = DiffSpec::Range {
            from: rev("nope"),
            to: rev("HEAD"),
        };
        assert_eq!(
            code(diffs.summary(&s, &bad_range, &none(), &o()).await),
            ErrorCode::UnknownRevision
        );
        assert_eq!(
            code(
                diffs
                    .summary(
                        &s,
                        &commit(Oid::parse(&"d".repeat(40)).unwrap()),
                        &none(),
                        &o()
                    )
                    .await
            ),
            ErrorCode::UnknownRevision
        );
        s.model
            .fail_next(ReadModelMethod::DiffSummary, ErrorCode::GitFailed);
        assert_eq!(
            code(diffs.summary(&s, &DiffSpec::Index, &none(), &o()).await),
            ErrorCode::GitFailed
        );
        assert_eq!(
            code(
                diffs
                    .summary(&s, &DiffSpec::Index, &none(), &cancelled())
                    .await
            ),
            ErrorCode::Cancelled
        );
        s.dispose().await;
    });
}

#[test]
fn returns_hunks_with_intraline_word_pairs_cached() {
    run(async {
        let (s, b) = open(history()).await;
        let diffs = DiffService::default();
        let spec = commit(b.oid("b"));
        let r = diffs
            .file(
                &s,
                &spec,
                &path("a.txt"),
                &FileDiffRequestOptions::default(),
                &o(),
            )
            .await
            .unwrap();
        let kinds: Vec<DiffLineKind> = r
            .diff
            .hunks
            .iter()
            .flat_map(|h| h.lines.iter().map(|l| l.kind))
            .collect();
        assert_eq!(
            kinds,
            [DiffLineKind::Del, DiffLineKind::Add, DiffLineKind::Context]
        );
        let words = r.words.as_ref().unwrap();
        assert_eq!(words.len(), 1);
        assert_eq!((words[0].del_index, words[0].add_index), (0, 1));
        assert!(
            words[0]
                .segments
                .iter()
                .any(|x| x.kind == WordDiffSegmentKind::Add && x.text == "2")
        );
        diffs
            .file(
                &s,
                &spec,
                &path("a.txt"),
                &FileDiffRequestOptions::default(),
                &o(),
            )
            .await
            .unwrap();
        assert_eq!(s.call_count(ReadModelMethod::DiffFile), 1);
        let plain = diffs
            .file(
                &s,
                &spec,
                &path("a.txt"),
                &FileDiffRequestOptions {
                    intraline: Some(false),
                    ..FileDiffRequestOptions::default()
                },
                &o(),
            )
            .await
            .unwrap();
        assert_eq!(plain.words, None);
        assert_eq!(s.call_count(ReadModelMethod::DiffFile), 2);
        s.dispose().await;
    });
}

#[test]
fn binary_files_get_no_words_a_missing_path_is_not_found() {
    run(async {
        let (s, b) = open(history()).await;
        let diffs = DiffService::default();
        let spec = commit(b.oid("c"));
        let bin = diffs
            .file(
                &s,
                &spec,
                &path("bin.dat"),
                &FileDiffRequestOptions::default(),
                &o(),
            )
            .await
            .unwrap();
        assert!(bin.diff.summary.binary);
        assert_eq!(bin.words, None);
        assert_eq!(
            code(
                diffs
                    .file(
                        &s,
                        &spec,
                        &path("zzz"),
                        &FileDiffRequestOptions::default(),
                        &o()
                    )
                    .await
            ),
            ErrorCode::NotFound
        );
        s.dispose().await;
    });
}

#[test]
fn worktree_file_diffs_are_live() {
    run(async {
        let (s, _) = open(history()).await;
        let diffs = DiffService::default();
        let opts = FileDiffRequestOptions::default();
        let r = diffs
            .file(&s, &DiffSpec::Worktree, &path("a.txt"), &opts, &o())
            .await
            .unwrap();
        assert_eq!(r.words.map(|w| w.len()), Some(1));
        diffs
            .file(&s, &DiffSpec::Worktree, &path("a.txt"), &opts, &o())
            .await
            .unwrap();
        assert_eq!(s.call_count(ReadModelMethod::DiffFile), 1);
        changed(&s, &[ChangeArea::Index]);
        diffs
            .file(&s, &DiffSpec::Worktree, &path("a.txt"), &opts, &o())
            .await
            .unwrap();
        assert_eq!(s.call_count(ReadModelMethod::DiffFile), 2);
        s.model
            .fail_next(ReadModelMethod::DiffFile, ErrorCode::GitFailed);
        changed(&s, &[ChangeArea::Index]);
        assert_eq!(
            code(
                diffs
                    .file(&s, &DiffSpec::Worktree, &path("a.txt"), &opts, &o())
                    .await
            ),
            ErrorCode::GitFailed
        );
        // TS also tries a range whose revision is not a valid revspec (`x y`); `Revspec::parse`
        // already refuses it, so the range below names an unknown revision instead.
        let bad = DiffSpec::Range {
            from: rev("nope"),
            to: rev("HEAD"),
        };
        assert!(
            diffs
                .file(&s, &bad, &path("a.txt"), &opts, &o())
                .await
                .is_err()
        );
        s.dispose().await;
    });
}

#[test]
fn unions_the_commits_and_optionally_the_wip_changes_sorted_by_path() {
    run(async {
        let (s, b) = open(history()).await;
        let diffs = DiffService::default();
        let summary = |r: gitaverse_domain::Diff| -> Vec<(String, char)> {
            r.files
                .iter()
                .map(|f| (f.path.as_str().to_owned(), status_char(f.status)))
                .collect()
        };
        let no_wip = CombinedSummaryOptions::default();
        let with_wip = CombinedSummaryOptions {
            include_wip: true,
            ..CombinedSummaryOptions::default()
        };
        let r = diffs
            .combined_summary(&s, &[b.oid("c"), b.oid("b"), b.oid("c")], &no_wip, &o())
            .await
            .unwrap();
        let own = |v: &[(&str, char)]| -> Vec<(String, char)> {
            v.iter().map(|(p, c)| ((*p).to_owned(), *c)).collect()
        };
        assert_eq!(
            summary(r),
            own(&[
                ("a.txt", 'M'),
                ("b.txt", 'D'),
                ("bin.dat", 'A'),
                ("c.txt", 'A')
            ])
        );
        let wip = diffs
            .combined_summary(&s, &[b.oid("c")], &with_wip, &o())
            .await
            .unwrap();
        // The commit's entry wins for a path changed in both; WIP-only paths are added.
        assert_eq!(
            summary(wip),
            own(&[
                ("a.txt", 'M'),
                ("b.txt", 'D'),
                ("bin.dat", 'A'),
                ("wip.txt", 'A')
            ])
        );
        let only_wip = diffs
            .combined_summary(&s, &[], &with_wip, &o())
            .await
            .unwrap();
        let paths: Vec<String> = summary(only_wip).into_iter().map(|(p, _)| p).collect();
        assert_eq!(paths, ["a.txt", "wip.txt"]);
        assert_eq!(
            code(diffs.combined_summary(&s, &[], &no_wip, &o()).await),
            ErrorCode::InvalidArgument
        );
        s.dispose().await;
    });
}

#[test]
fn propagates_errors_of_either_side_a_bare_repository_ignores_include_wip() {
    run(async {
        let (s, b) = open(history()).await;
        let diffs = DiffService::default();
        let with_wip = CombinedSummaryOptions {
            include_wip: true,
            ..CombinedSummaryOptions::default()
        };
        s.model
            .fail_next(ReadModelMethod::DiffCombinedSummary, ErrorCode::GitFailed);
        assert_eq!(
            code(
                diffs
                    .combined_summary(&s, &[b.oid("b")], &with_wip, &o())
                    .await
            ),
            ErrorCode::GitFailed
        );
        changed(&s, &[ChangeArea::Worktree]);
        s.model
            .fail_next(ReadModelMethod::DiffSummary, ErrorCode::IndexLocked);
        assert_eq!(
            code(
                diffs
                    .combined_summary(&s, &[b.oid("b")], &with_wip, &o())
                    .await
            ),
            ErrorCode::IndexLocked
        );
        let bare_builder = ScenarioBuilder::with_options(ScenarioBuilderOptions {
            path: Some("/r.git".into()),
            bare: true,
            ..ScenarioBuilderOptions::default()
        })
        .commit("a", ScenarioCommit::new().file("x", "x\n"));
        let bare = session_of(bare_builder.build(), None).await;
        let oid = bare_builder.oid("a");
        let r = diffs
            .combined_summary(&bare, &[oid], &with_wip, &o())
            .await
            .unwrap();
        let paths: Vec<&str> = r.files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["x"]);
        bare.dispose().await;
        s.dispose().await;
    });
}
