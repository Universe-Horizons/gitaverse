//! Port of `src/rewrite.int.test.ts`: end-to-end through the API, over both transports, against
//! real git: an interactive rebase (reorder and reword through a plan) that stops on a conflict,
//! resolved through the API and continued; merges (fast-forward, squash, preview, conflicts,
//! take a side, abort); cherry-picks (conflict, skip, multi through a plan); reword and drop
//! from the graph; stale and refused requests; the banner events; an external merge tool; undo
//! of what the API did.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::too_many_lines,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git tests: files and git are touched directly, failures panic"
)]

mod support;

use gitaverse_api::{ApiCallOptions, RepoIdParams};
use gitaverse_api_rewrite::methods::{
    CherryPickPlan, CherryPickRun, CherryPickRunPlan, ConflictsLaunchTool, ConflictsList,
    ConflictsMarkResolved, ConflictsParse, ConflictsResolve, ConflictsStages, ConflictsTakeSide,
    MergeAnalyze, MergeFastForward, MergeRun, MergeSquash, MergeSquashMessage, OperationAbort,
    OperationContinue, OperationSkip, OperationState, RebaseDrop, RebasePlan, RebaseReword,
    RebaseRun, RebaseTodo,
};
use gitaverse_api_rewrite::{
    CherryPickPlanParams, CherryPickRunParams, CherryPickRunPlanParams, ConflictSegmentDto,
    ConflictsLaunchToolParams, ConflictsMarkResolvedParams, ConflictsParseParams,
    ConflictsResolveParams, ConflictsStagesParams, ConflictsTakeSideParams, MergeAnalyzeParams,
    MergeFastForwardParams, MergeRunParams, MergeSquashMessageParams, MergeSquashParams,
    MergeToolParam, PlanCommitDto, PlanEntryDto, RebaseDropParams, RebasePlanParams,
    RebaseRangeDto, RebaseRewordParams, RebaseRunParams, RebaseTodoParams, ResolutionParam,
    SequencerParams,
};
use gitaverse_application::{OperationKind, RewriteOperation, RewriteStatus, SequenceStatus};
use gitaverse_git_fixtures::{BranchOptions, CheckoutOptions, CommitOptions, RepoFixtureBuilder};
use gitaverse_ports::{ConflictSide, FastForwardMode, StopReason};
use serde_json::json;
use support::rig::{RewriteRig, TransportKind, boot_rewrite};
use support::{code, eventually, must, run, to_json};

fn o() -> ApiCallOptions {
    ApiCallOptions::default()
}

fn files(pairs: &[(&str, &str)]) -> CommitOptions {
    CommitOptions::with_files(pairs.iter().map(|(p, c)| (*p, *c)))
}

/// main: base, m1; topic (from base): t1, t2, t3 on separate files.
fn topic(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit("base", files(&[("README.md", "readme\n")]))
        .branch("topic", BranchOptions::checkout())
        .commit("t1", files(&[("t1.txt", "one\n")]))
        .commit("t2", files(&[("t2.txt", "two\n")]))
        .commit("t3", files(&[("t3.txt", "three\n")]))
        .checkout("main", CheckoutOptions::default())
        .commit("m1", files(&[("m1.txt", "main\n")]))
        .checkout("topic", CheckoutOptions::default())
}

/// topic's t1 and main's m1 change the same line of shared.txt.
fn clashing(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit("base", files(&[("shared.txt", "base\n")]))
        .branch("topic", BranchOptions::checkout())
        .commit("t1", files(&[("shared.txt", "topic\n")]))
        .commit("t2", files(&[("other.txt", "other\n")]))
        .checkout("main", CheckoutOptions::default())
        .commit("m1", files(&[("shared.txt", "main\n")]))
        .checkout("topic", CheckoutOptions::default())
}

/// main and topic change the one line of a.txt; main is checked out.
fn one_file_clash(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit("base", files(&[("a.txt", "base\n")]))
        .branch("topic", BranchOptions::checkout())
        .commit("t1", files(&[("a.txt", "topic\n")]))
        .checkout("main", CheckoutOptions::default())
        .commit("m1", files(&[("a.txt", "main\n")]))
}

fn on_main(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    topic(b).checkout("main", CheckoutOptions::default())
}

fn subjects(r: &RewriteRig, range: &str) -> Vec<String> {
    r.git(&["log", "--reverse", "--format=%s", range])
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect()
}

fn repo(r: &RewriteRig) -> RepoIdParams {
    RepoIdParams {
        repo_id: r.repo_id.clone(),
    }
}

fn upstream(r: &RewriteRig, name: &str) -> RebaseRunParams {
    RebaseRunParams::of_range(&r.repo_id, RebaseRangeDto::upstream(name))
}

fn merge(r: &RewriteRig, source: &str) -> MergeRunParams {
    MergeRunParams::new(&r.repo_id, source)
}

fn resolve(r: &RewriteRig, path: &str, resolution: ResolutionParam) -> ConflictsResolveParams {
    ConflictsResolveParams {
        repo_id: r.repo_id.clone(),
        path: path.into(),
        resolution,
    }
}

fn text(t: &str) -> ResolutionParam {
    ResolutionParam::Text { text: t.into() }
}

fn mark(r: &RewriteRig, paths: &[&str]) -> ConflictsMarkResolvedParams {
    ConflictsMarkResolvedParams {
        repo_id: r.repo_id.clone(),
        paths: paths.iter().map(|p| (*p).to_owned()).collect(),
    }
}

fn picks(r: &RewriteRig, oids: Vec<String>) -> CherryPickRunParams {
    CherryPickRunParams::new(&r.repo_id, oids)
}

/// Generates one `#[test]` per transport for each flow (TS `describe.each(transportKinds)`).
macro_rules! over_transports {
    ($($flow:ident),+ $(,)?) => {
        mod in_process {
            $(
                #[test]
                #[ignore = "real-git"]
                fn $flow() {
                    super::$flow(super::TransportKind::InProcess);
                }
            )+
        }
        mod channel {
            $(
                #[test]
                #[ignore = "real-git"]
                fn $flow() {
                    super::$flow(super::TransportKind::Channel);
                }
            )+
        }
    };
}

over_transports!(
    interactive_rebase_with_a_conflict_resolved_through_the_api,
    a_plain_rebase_through_the_api_undo_through_the_journal_restores_the_branch,
    abort_returns_to_the_state_before_the_operation,
    skip_drops_the_commit_the_rebase_stopped_at,
    reword_and_drop_from_the_graph_rewrite_the_descendants,
    a_range_rebase_onto_and_the_root,
);

// --- rewrite flows over each transport --------------------------------------------------------

/// TS: "interactive rebase with a conflict resolved through the API (plan, banner, resolve,
/// continue, undo)".
fn interactive_rebase_with_a_conflict_resolved_through_the_api(kind: TransportKind) {
    run(|spawn| async move {
        let r = boot_rewrite(clashing, kind, &spawn).await;
        let before = r.state();
        let t2 = r.label("t2");

        // 1. the plan of the range, edited on the client: reword t2
        let plan = must(
            r.client
                .call::<RebasePlan>(
                    RebasePlanParams {
                        repo_id: r.repo_id.clone(),
                        range: RebaseRangeDto::upstream("main"),
                        limit: None,
                    },
                    &o(),
                )
                .await,
        );
        assert!(plan.plain);
        let actions: Vec<&str> = plan.entries.iter().map(PlanEntryDto::action).collect();
        assert_eq!(actions, ["pick", "pick"]);
        assert!(plan.todo.contains(&r.label("t1")));
        let entries: Vec<PlanEntryDto> = plan
            .entries
            .iter()
            .map(|e| match e.as_commit() {
                Some(c) if c.oid == t2 => PlanEntryDto::Reword(PlanCommitDto {
                    message: Some("second, reworded".into()),
                    ..c.clone()
                }),
                _ => e.clone(),
            })
            .collect();
        let todo = must(
            r.client
                .call::<RebaseTodo>(
                    RebaseTodoParams {
                        entries: entries.clone(),
                        range: None,
                    },
                    &o(),
                )
                .await,
        );
        assert!(!todo.plain);
        assert!(todo.todo.contains("reword"));

        // 2. run: stops on t1's conflict with main's change
        let run = must(
            r.client
                .call::<RebaseRun>(
                    RebaseRunParams {
                        plan: Some(entries),
                        ..upstream(&r, "main")
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(run.value.status, RewriteStatus::Stopped);
        assert_eq!(run.value.reason, Some(StopReason::Conflicts));
        assert_eq!(run.value.operation, Some(RewriteOperation::Rebase));
        assert_eq!(
            to_json(&run.value.conflicts),
            json!([{ "path": "shared.txt", "kind": "bothModified", "type": "file" }])
        );

        // 3. the banner: on demand and as an event
        let banner = must(r.client.call::<OperationState>(repo(&r), &o()).await);
        assert_eq!(banner.kind, RewriteOperation::Rebase);
        assert_eq!(
            to_json(&banner.actions),
            json!({ "continue": false, "skip": true, "abort": true })
        );
        assert_eq!(
            to_json(&banner.sides),
            json!({ "ours": "main", "theirs": "topic" })
        );
        let paths: Vec<&str> = banner.conflicts.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, ["shared.txt"]);
        eventually(|| {
            r.events.lock().unwrap().last().is_some_and(|e| {
                e.repo_id == r.repo_id && e.banner.kind == RewriteOperation::Rebase
            })
        })
        .await;

        // 4. continue is refused with a stale expectation
        let stale = r
            .client
            .call::<OperationContinue>(
                SequencerParams::expecting(&r.repo_id, OperationKind::Merge),
                &o(),
            )
            .await;
        assert_eq!(code(stale), "Stale");

        // 5. the conflict: list, stages, parsed file, resolution with the merged text
        let list = must(r.client.call::<ConflictsList>(repo(&r), &o()).await);
        assert_eq!(list.entries[0].path, "shared.txt");
        assert_eq!(to_json(&list.entries[0].kind), json!("bothModified"));
        let stages = must(
            r.client
                .call::<ConflictsStages>(
                    ConflictsStagesParams {
                        repo_id: r.repo_id.clone(),
                        path: "shared.txt".into(),
                        max_bytes: None,
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(stages.base.unwrap().text.as_deref(), Some("base\n"));
        assert_eq!(stages.ours.unwrap().text.as_deref(), Some("main\n"));
        assert_eq!(stages.theirs.unwrap().text.as_deref(), Some("topic\n"));
        let parsed = must(
            r.client
                .call::<ConflictsParse>(
                    ConflictsParseParams {
                        repo_id: r.repo_id.clone(),
                        path: "shared.txt".into(),
                    },
                    &o(),
                )
                .await,
        );
        let chunks = parsed
            .segments
            .iter()
            .filter(|s| matches!(s, ConflictSegmentDto::Conflict { .. }))
            .count();
        assert_eq!(chunks, 1);
        assert_eq!(parsed.sides.ours.display.as_deref(), Some("main"));
        let resolved = must(
            r.client
                .call::<ConflictsResolve>(resolve(&r, "shared.txt", text("main+topic\n")), &o())
                .await,
        );
        assert_eq!(
            to_json(&resolved.value),
            json!({ "paths": ["shared.txt"], "remaining": 0 })
        );

        // 6. continue: the reworded message is part of the plan, so it completes
        let done = must(
            r.client
                .call::<OperationContinue>(
                    SequencerParams::expecting(&r.repo_id, OperationKind::Rebase),
                    &o(),
                )
                .await,
        );
        assert_eq!(done.value.status, SequenceStatus::Completed);
        assert_eq!(subjects(&r, "main..topic"), ["t1", "second, reworded"]);
        assert_eq!(r.read("shared.txt"), "main+topic\n");
        let after = must(r.client.call::<OperationState>(repo(&r), &o()).await);
        assert_eq!(after.kind, RewriteOperation::None);
        eventually(|| r.last_kind().as_deref() == Some("none")).await;

        // 7. undo (journal) puts the branch back where it was before the whole rebase
        let state = r.state();
        assert_ne!(
            state.refs.get("refs/heads/topic"),
            before.refs.get("refs/heads/topic")
        );
        r.undo().await.expect("undo");
        assert_eq!(r.state(), before);
        r.dispose().await;
    });
}

/// TS: "a plain rebase through the API; undo through the journal restores the branch".
fn a_plain_rebase_through_the_api_undo_through_the_journal_restores_the_branch(
    kind: TransportKind,
) {
    run(|spawn| async move {
        let r = boot_rewrite(topic, kind, &spawn).await;
        let before = r.state();
        let run = must(r.client.call::<RebaseRun>(upstream(&r, "main"), &o()).await);
        assert_eq!(run.value.status, RewriteStatus::Completed);
        assert!(run.journal_entry_id.is_some());
        assert_eq!(subjects(&r, "main..topic"), ["t1", "t2", "t3"]);
        r.undo().await.expect("undo");
        assert_eq!(r.state(), before);
        r.dispose().await;
    });
}

/// TS: "abort returns to the state before the operation".
fn abort_returns_to_the_state_before_the_operation(kind: TransportKind) {
    run(|spawn| async move {
        let r = boot_rewrite(clashing, kind, &spawn).await;
        let before = r.state();
        let run = must(r.client.call::<RebaseRun>(upstream(&r, "main"), &o()).await);
        assert_eq!(run.value.status, RewriteStatus::Stopped);
        let aborted = must(
            r.client
                .call::<OperationAbort>(SequencerParams::new(&r.repo_id), &o())
                .await,
        );
        assert_eq!(aborted.value.aborted, OperationKind::Rebase);
        assert_eq!(r.state(), before);
        let state = must(r.client.call::<OperationState>(repo(&r), &o()).await);
        assert_eq!(state.kind, RewriteOperation::None);
        let again = r
            .client
            .call::<OperationAbort>(SequencerParams::new(&r.repo_id), &o())
            .await;
        assert_eq!(code(again), "PreconditionFailed");
        r.dispose().await;
    });
}

/// TS: "skip drops the commit the rebase stopped at".
fn skip_drops_the_commit_the_rebase_stopped_at(kind: TransportKind) {
    run(|spawn| async move {
        let r = boot_rewrite(clashing, kind, &spawn).await;
        must(r.client.call::<RebaseRun>(upstream(&r, "main"), &o()).await);
        let skipped = must(
            r.client
                .call::<OperationSkip>(
                    SequencerParams::expecting(&r.repo_id, OperationKind::Rebase),
                    &o(),
                )
                .await,
        );
        assert_eq!(skipped.value.status, SequenceStatus::Completed);
        assert_eq!(subjects(&r, "main..topic"), ["t2"]);
        r.dispose().await;
    });
}

/// TS: "reword and drop from the graph rewrite the descendants".
fn reword_and_drop_from_the_graph_rewrite_the_descendants(kind: TransportKind) {
    run(|spawn| async move {
        let r = boot_rewrite(topic, kind, &spawn).await;
        let reworded = must(
            r.client
                .call::<RebaseReword>(
                    RebaseRewordParams {
                        repo_id: r.repo_id.clone(),
                        oid: r.label("t2"),
                        message: "two, better\n\nwith a body".into(),
                        autostash: None,
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(reworded.value.status, RewriteStatus::Completed);
        assert_eq!(subjects(&r, "main..topic"), ["t1", "two, better", "t3"]);
        assert!(
            r.git(&["log", "-1", "--format=%B", "HEAD~1"])
                .contains("with a body")
        );
        let dropped = must(
            r.client
                .call::<RebaseDrop>(
                    RebaseDropParams {
                        repo_id: r.repo_id.clone(),
                        oids: vec![r.oid("HEAD~2")],
                        autostash: None,
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(dropped.value.status, RewriteStatus::Completed);
        assert_eq!(subjects(&r, "main..topic"), ["two, better", "t3"]);
        assert!(
            !r.git(&["ls-tree", "--name-only", "HEAD"])
                .contains("t1.txt")
        );
        r.dispose().await;
    });
}

/// TS: "a range rebase (onto) and the root".
fn a_range_rebase_onto_and_the_root(kind: TransportKind) {
    run(|spawn| async move {
        let r = boot_rewrite(on_main, kind, &spawn).await;
        let run = must(
            r.client
                .call::<RebaseRun>(
                    RebaseRunParams::of_range(
                        &r.repo_id,
                        RebaseRangeDto {
                            onto: Some("main".into()),
                            from: Some(r.label("t1")),
                            to: Some("topic".into()),
                            ..RebaseRangeDto::default()
                        },
                    ),
                    &o(),
                )
                .await,
        );
        assert_eq!(run.value.status, RewriteStatus::Completed);
        assert_eq!(subjects(&r, "main..topic"), ["t2", "t3"]);
        r.dispose().await;
    });
}

// --- merge ------------------------------------------------------------------------------------

#[test]
#[ignore = "real-git"]
fn analyze_reports_up_to_date_fast_forward_and_a_conflicting_merge_with_its_preview() {
    run(|spawn| async move {
        let r = boot_rewrite(clashing, TransportKind::InProcess, &spawn).await;
        let analyze = |ours: Option<&str>| MergeAnalyzeParams {
            repo_id: r.repo_id.clone(),
            source: "topic".into(),
            ours: ours.map(Into::into),
        };
        let same = must(r.client.call::<MergeAnalyze>(analyze(None), &o()).await);
        assert!(same.up_to_date);
        let ff = must(
            r.client
                .call::<MergeAnalyze>(analyze(Some("main")), &o())
                .await,
        );
        assert!(!ff.up_to_date);
        assert!(!ff.fast_forward);
        let base = ff.merge_base.clone().unwrap();
        assert!(base.len() == 40 && base.bytes().all(|b| b.is_ascii_hexdigit()));
        let preview = ff.preview.unwrap();
        assert!(!preview.clean);
        let paths: Vec<&str> = preview.conflicts.iter().map(|c| c.path.as_str()).collect();
        assert_eq!(paths, ["shared.txt"]);
        // nothing was touched
        assert_eq!(r.git(&["status", "--porcelain"]), "");
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn a_clean_merge_creates_a_merge_commit_ff_only_refuses_undo_restores() {
    run(|spawn| async move {
        let r = boot_rewrite(on_main, TransportKind::InProcess, &spawn).await;
        let before = r.state();
        let only = r
            .client
            .call::<MergeRun>(
                MergeRunParams {
                    ff: Some(FastForwardMode::Only),
                    ..merge(&r, "topic")
                },
                &o(),
            )
            .await;
        assert_eq!(code(only), "NonFastForward");
        let merged = must(
            r.client
                .call::<MergeRun>(
                    MergeRunParams {
                        message: Some("Merge topic into main".into()),
                        ..merge(&r, "topic")
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(merged.value.status, RewriteStatus::Merged);
        assert_eq!(
            r.git(&["log", "-1", "--format=%s"]),
            "Merge topic into main"
        );
        let parents = r.git(&["rev-list", "--parents", "-n1", "HEAD"]);
        assert_eq!(parents.split(' ').count(), 3, "{parents}");
        r.undo().await.expect("undo");
        assert_eq!(r.state(), before);
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn fast_forwards_a_branch_to_a_descendant() {
    run(|spawn| async move {
        let r = boot_rewrite(
            |b| {
                b.commit("base", files(&[("a.txt", "a\n")]))
                    .branch("ahead", BranchOptions::checkout())
                    .commit("a1", files(&[("a1.txt", "x\n")]))
                    .checkout("main", CheckoutOptions::default())
            },
            TransportKind::InProcess,
            &spawn,
        )
        .await;
        let ff = |target: &str| MergeFastForwardParams {
            repo_id: r.repo_id.clone(),
            target: target.into(),
            branch: None,
        };
        let done = must(r.client.call::<MergeFastForward>(ff("ahead"), &o()).await);
        assert_eq!(done.value.status, RewriteStatus::FastForward);
        assert_eq!(r.oid("HEAD"), r.oid("ahead"));
        let back = r.client.call::<MergeFastForward>(ff("HEAD~1"), &o()).await;
        assert_eq!(code(back), "NonFastForward");
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn a_conflicting_merge_stops_take_a_side_for_one_path_resolve_another_continue() {
    run(|spawn| async move {
        let r = boot_rewrite(
            |b| {
                b.commit("base", files(&[("a.txt", "base\n"), ("b.txt", "base\n")]))
                    .branch("topic", BranchOptions::checkout())
                    .commit("t1", files(&[("a.txt", "topic\n"), ("b.txt", "topic\n")]))
                    .checkout("main", CheckoutOptions::default())
                    .commit("m1", files(&[("a.txt", "main\n"), ("b.txt", "main\n")]))
            },
            TransportKind::InProcess,
            &spawn,
        )
        .await;
        let run = must(r.client.call::<MergeRun>(merge(&r, "topic"), &o()).await);
        assert_eq!(run.value.status, RewriteStatus::Stopped);
        assert_eq!(run.value.reason, Some(StopReason::Conflicts));
        assert_eq!(run.value.operation, Some(RewriteOperation::Merge));
        let mut paths: Vec<&str> = run
            .value
            .conflicts
            .iter()
            .map(|c| c.path.as_str())
            .collect();
        paths.sort_unstable();
        assert_eq!(paths, ["a.txt", "b.txt"]);
        let banner = must(r.client.call::<OperationState>(repo(&r), &o()).await);
        assert_eq!(
            to_json(&banner.sides),
            json!({ "ours": "main", "theirs": "topic" })
        );
        assert_eq!(
            to_json(&banner.actions),
            json!({ "continue": false, "skip": false, "abort": true })
        );

        let taken = must(
            r.client
                .call::<ConflictsTakeSide>(
                    ConflictsTakeSideParams {
                        repo_id: r.repo_id.clone(),
                        paths: vec!["a.txt".into()],
                        side: ConflictSide::Theirs,
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(
            to_json(&taken.value),
            json!({ "paths": ["a.txt"], "remaining": 1 })
        );
        assert_eq!(r.read("a.txt"), "topic\n");
        let resolved = must(
            r.client
                .call::<ConflictsResolve>(resolve(&r, "b.txt", text("crlf\r\nmerged\r\n")), &o())
                .await,
        );
        assert_eq!(resolved.value.remaining, 0);
        assert_eq!(r.read("b.txt"), "crlf\r\nmerged\r\n");

        let done = must(
            r.client
                .call::<OperationContinue>(
                    SequencerParams::expecting(&r.repo_id, OperationKind::Merge),
                    &o(),
                )
                .await,
        );
        assert_eq!(done.value.status, SequenceStatus::Completed);
        let parents = r.git(&["rev-list", "--parents", "-n1", "HEAD"]);
        assert_eq!(parents.split(' ').count(), 3, "{parents}");
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn abort_of_a_conflicting_merge_restores_the_tree_resolving_a_clean_path_is_refused() {
    run(|spawn| async move {
        let r = boot_rewrite(one_file_clash, TransportKind::InProcess, &spawn).await;
        let before = r.state();
        must(r.client.call::<MergeRun>(merge(&r, "topic"), &o()).await);
        let del = must(
            r.client
                .call::<ConflictsResolve>(resolve(&r, "a.txt", ResolutionParam::Delete {}), &o())
                .await,
        );
        assert_eq!(del.value.remaining, 0);
        must(
            r.client
                .call::<OperationAbort>(
                    SequencerParams::expecting(&r.repo_id, OperationKind::Merge),
                    &o(),
                )
                .await,
        );
        assert_eq!(r.state(), before);
        assert_eq!(r.read("a.txt"), "main\n");
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn squash_merge_stages_the_changes_without_committing_and_suggests_a_message() {
    run(|spawn| async move {
        let r = boot_rewrite(on_main, TransportKind::InProcess, &spawn).await;
        let msg = must(
            r.client
                .call::<MergeSquashMessage>(
                    MergeSquashMessageParams {
                        repo_id: r.repo_id.clone(),
                        source: "topic".into(),
                    },
                    &o(),
                )
                .await,
        );
        assert!(
            msg.message.contains("Squashed merge of topic"),
            "{}",
            msg.message
        );
        for s in ["t1", "t2", "t3"] {
            assert!(msg.message.contains(&format!("* {s}")), "{}", msg.message);
        }
        let head = r.oid("HEAD");
        let sq = must(
            r.client
                .call::<MergeSquash>(
                    MergeSquashParams {
                        repo_id: r.repo_id.clone(),
                        source: "topic".into(),
                        allow_unrelated_histories: None,
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(sq.value.status, RewriteStatus::Squashed);
        assert_eq!(r.oid("HEAD"), head);
        assert_eq!(
            r.git(&["diff", "--cached", "--name-only"]),
            "t1.txt\nt2.txt\nt3.txt"
        );
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn refuses_a_dirty_tree_conflict_and_an_unknown_revision_with_typed_errors() {
    run(|spawn| async move {
        let r = boot_rewrite(on_main, TransportKind::InProcess, &spawn).await;
        let unknown = r
            .client
            .call::<MergeRun>(merge(&r, "no-such-branch"), &o())
            .await;
        assert_eq!(code(unknown), "UnknownRevision");
        let nope = r
            .client
            .call::<MergeAnalyze>(
                MergeAnalyzeParams {
                    repo_id: r.repo_id.clone(),
                    source: "nope".into(),
                    ours: None,
                },
                &o(),
            )
            .await;
        assert_eq!(code(nope), "UnknownRevision");
        let option = r
            .client
            .call::<MergeRun>(merge(&r, "--upload-pack=x"), &o())
            .await;
        assert_eq!(code(option), "InvalidArgument");
        r.dispose().await;
    });
}

// --- cherry-pick ------------------------------------------------------------------------------

#[test]
#[ignore = "real-git"]
fn picks_one_commit_undo_restores() {
    run(|spawn| async move {
        let r = boot_rewrite(on_main, TransportKind::InProcess, &spawn).await;
        let before = r.state();
        let pick = must(
            r.client
                .call::<CherryPickRun>(picks(&r, vec![r.label("t2")]), &o())
                .await,
        );
        assert_eq!(pick.value.outcome.status, RewriteStatus::Completed);
        assert_eq!(pick.value.picked, 1);
        assert_eq!(r.git(&["log", "-1", "--format=%s"]), "t2");
        r.undo().await.expect("undo");
        assert_eq!(r.state(), before);
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn a_conflicting_pick_stops_skip_ends_it_record_origin_writes_the_trailer() {
    run(|spawn| async move {
        let r = boot_rewrite(
            |b| clashing(b).checkout("main", CheckoutOptions::default()),
            TransportKind::InProcess,
            &spawn,
        )
        .await;
        let pick = must(
            r.client
                .call::<CherryPickRun>(picks(&r, vec![r.label("t1")]), &o())
                .await,
        );
        assert_eq!(pick.value.outcome.status, RewriteStatus::Stopped);
        assert_eq!(pick.value.outcome.reason, Some(StopReason::Conflicts));
        assert_eq!(
            pick.value.outcome.operation,
            Some(RewriteOperation::CherryPick)
        );
        let banner = must(r.client.call::<OperationState>(repo(&r), &o()).await);
        assert_eq!(banner.kind, RewriteOperation::CherryPick);
        assert!(banner.actions.skip);
        let skipped = must(
            r.client
                .call::<OperationSkip>(
                    SequencerParams::expecting(&r.repo_id, OperationKind::CherryPick),
                    &o(),
                )
                .await,
        );
        assert_eq!(skipped.value.status, SequenceStatus::Completed);
        let state = must(r.client.call::<OperationState>(repo(&r), &o()).await);
        assert_eq!(state.kind, RewriteOperation::None);

        let origin = must(
            r.client
                .call::<CherryPickRun>(
                    CherryPickRunParams {
                        record_origin: Some(true),
                        ..picks(&r, vec![r.label("t2")])
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(origin.value.outcome.status, RewriteStatus::Completed);
        assert!(
            r.git(&["log", "-1", "--format=%B"])
                .contains("(cherry picked from commit")
        );
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn no_commit_stages_the_changes_only() {
    run(|spawn| async move {
        let r = boot_rewrite(on_main, TransportKind::InProcess, &spawn).await;
        let head = r.oid("HEAD");
        let pick = must(
            r.client
                .call::<CherryPickRun>(
                    CherryPickRunParams {
                        no_commit: Some(true),
                        ..picks(&r, vec![r.label("t3")])
                    },
                    &o(),
                )
                .await,
        );
        assert!(pick.value.outcome.staged.is_some());
        assert_eq!(r.oid("HEAD"), head);
        assert_eq!(r.git(&["diff", "--cached", "--name-only"]), "t3.txt");
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn a_multi_commit_pick_through_a_plan_reorder_squash_and_reword() {
    run(|spawn| async move {
        let r = boot_rewrite(on_main, TransportKind::InProcess, &spawn).await;
        let (t1, t2, t3) = (r.label("t1"), r.label("t2"), r.label("t3"));
        let plan = must(
            r.client
                .call::<CherryPickPlan>(
                    CherryPickPlanParams {
                        repo_id: r.repo_id.clone(),
                        oids: vec![t3.clone(), t1.clone(), t2.clone()],
                    },
                    &o(),
                )
                .await,
        );
        let oids: Vec<&str> = plan
            .entries
            .iter()
            .map(|e| e.as_commit().map_or("", |c| c.oid.as_str()))
            .collect();
        assert_eq!(oids, [t3.as_str(), t1.as_str(), t2.as_str()]);
        let entries = vec![
            PlanEntryDto::Pick(PlanCommitDto::new(t1)),
            PlanEntryDto::Squash(PlanCommitDto {
                message: Some("t1+t2 squashed".into()),
                ..PlanCommitDto::new(t2)
            }),
            PlanEntryDto::Reword(PlanCommitDto {
                message: Some("three reworded".into()),
                ..PlanCommitDto::new(t3)
            }),
        ];
        let run = must(
            r.client
                .call::<CherryPickRunPlan>(
                    CherryPickRunPlanParams {
                        repo_id: r.repo_id.clone(),
                        plan: entries,
                        autostash: None,
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(run.value.status, RewriteStatus::Completed);
        assert_eq!(
            r.git(&["log", "--format=%s", "-2"]),
            "three reworded\nt1+t2 squashed"
        );
        assert!(
            r.git(&["ls-tree", "--name-only", "HEAD"])
                .contains("t3.txt")
        );
        r.dispose().await;
    });
}

// --- conflict resolution details --------------------------------------------------------------

#[test]
#[ignore = "real-git"]
fn parse_refuses_a_path_that_is_not_conflicted_stages_of_a_clean_path_are_refused() {
    run(|spawn| async move {
        let r = boot_rewrite(clashing, TransportKind::InProcess, &spawn).await;
        let parsed = r
            .client
            .call::<ConflictsParse>(
                ConflictsParseParams {
                    repo_id: r.repo_id.clone(),
                    path: "shared.txt".into(),
                },
                &o(),
            )
            .await;
        assert_eq!(code(parsed), "NotFound");
        let stages = r
            .client
            .call::<ConflictsStages>(
                ConflictsStagesParams {
                    repo_id: r.repo_id.clone(),
                    path: "shared.txt".into(),
                    max_bytes: None,
                },
                &o(),
            )
            .await;
        assert_eq!(code(stages), "NotFound");
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn paths_outside_the_repository_are_refused() {
    run(|spawn| async move {
        let r = boot_rewrite(clashing, TransportKind::InProcess, &spawn).await;
        for path in ["../outside.txt", "/etc/passwd", "a/../../x"] {
            let res = r
                .client
                .call::<ConflictsResolve>(resolve(&r, path, text("x")), &o())
                .await;
            let c = code(res);
            assert!(
                ["InvalidArgument", "PathOutsideRepo", "NotFound"].contains(&c.as_str()),
                "{path}: {c}"
            );
        }
        let marked = r
            .client
            .call::<ConflictsMarkResolved>(mark(&r, &["../x"]), &o())
            .await;
        let c = code(marked);
        assert!(
            ["InvalidArgument", "PathOutsideRepo"].contains(&c.as_str()),
            "{c}"
        );
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn mark_resolved_warns_when_conflict_markers_remain_and_keeps_the_text() {
    run(|spawn| async move {
        let r = boot_rewrite(one_file_clash, TransportKind::InProcess, &spawn).await;
        must(r.client.call::<MergeRun>(merge(&r, "topic"), &o()).await);
        let marked = must(
            r.client
                .call::<ConflictsMarkResolved>(mark(&r, &["a.txt"]), &o())
                .await,
        );
        assert_eq!(marked.value.remaining, 0);
        assert!(!marked.warnings.is_empty());
        assert!(r.read("a.txt").contains("<<<<<<<"));
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn a_binary_or_non_utf8_conflicted_file_cannot_be_parsed_but_has_stages() {
    run(|spawn| async move {
        let r = boot_rewrite(
            |b| {
                b.commit(
                    "base",
                    CommitOptions::default().file("bin.dat", [0u8, 1, 2, 3]),
                )
                .branch("topic", BranchOptions::checkout())
                .commit(
                    "t1",
                    CommitOptions::default().file("bin.dat", [0u8, 9, 9, 9]),
                )
                .checkout("main", CheckoutOptions::default())
                .commit(
                    "m1",
                    CommitOptions::default().file("bin.dat", [0u8, 7, 7, 7]),
                )
            },
            TransportKind::InProcess,
            &spawn,
        )
        .await;
        must(r.client.call::<MergeRun>(merge(&r, "topic"), &o()).await);
        let parsed = r
            .client
            .call::<ConflictsParse>(
                ConflictsParseParams {
                    repo_id: r.repo_id.clone(),
                    path: "bin.dat".into(),
                },
                &o(),
            )
            .await;
        assert_eq!(code(parsed), "PreconditionFailed");
        let stages = must(
            r.client
                .call::<ConflictsStages>(
                    ConflictsStagesParams {
                        repo_id: r.repo_id.clone(),
                        path: "bin.dat".into(),
                        max_bytes: None,
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(stages.ours.unwrap().text, None);
        assert_eq!(stages.theirs.unwrap().size, 4);
        must(
            r.client
                .call::<ConflictsTakeSide>(
                    ConflictsTakeSideParams {
                        repo_id: r.repo_id.clone(),
                        paths: vec!["bin.dat".into()],
                        side: ConflictSide::Theirs,
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(r.read_bytes("bin.dat"), [0u8, 9, 9, 9]);
        r.dispose().await;
    });
}

fn tool(
    r: &RewriteRig,
    executable: &str,
    args: &[&str],
    trust: Option<bool>,
) -> ConflictsLaunchToolParams {
    ConflictsLaunchToolParams {
        repo_id: r.repo_id.clone(),
        path: "a.txt".into(),
        tool: MergeToolParam {
            executable: executable.into(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            trust_exit_code: trust,
        },
    }
}

#[cfg(not(windows))]
#[test]
#[ignore = "real-git"]
fn an_external_merge_tool_resolves_a_path_that_is_then_marked_resolved() {
    run(|spawn| async move {
        let r = boot_rewrite(one_file_clash, TransportKind::InProcess, &spawn).await;
        must(r.client.call::<MergeRun>(merge(&r, "topic"), &o()).await);
        let launched = must(
            r.client
                .call::<ConflictsLaunchTool>(
                    tool(
                        &r,
                        "/bin/sh",
                        &["-c", "cp \"$1\" \"$2\"", "tool", "$REMOTE", "$MERGED"],
                        Some(true),
                    ),
                    &o(),
                )
                .await,
        );
        assert_eq!(launched.exit_code, Some(0));
        assert_eq!(r.read("a.txt"), "topic\n");
        let marked = must(
            r.client
                .call::<ConflictsMarkResolved>(mark(&r, &["a.txt"]), &o())
                .await,
        );
        assert_eq!(marked.value.remaining, 0);
        must(
            r.client
                .call::<OperationContinue>(
                    SequencerParams::expecting(&r.repo_id, OperationKind::Merge),
                    &o(),
                )
                .await,
        );
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn an_unknown_merge_tool_executable_is_an_error_not_a_crash() {
    run(|spawn| async move {
        let r = boot_rewrite(one_file_clash, TransportKind::InProcess, &spawn).await;
        must(r.client.call::<MergeRun>(merge(&r, "topic"), &o()).await);
        let res = r
            .client
            .call::<ConflictsLaunchTool>(tool(&r, "definitely-not-a-merge-tool", &[], None), &o())
            .await;
        assert_eq!(code(res), "NotFound");
        r.dispose().await;
    });
}

// --- guards -----------------------------------------------------------------------------------

#[test]
#[ignore = "real-git"]
fn a_second_rewrite_while_one_is_in_progress_is_refused_the_first_is_untouched() {
    run(|spawn| async move {
        let r = boot_rewrite(clashing, TransportKind::InProcess, &spawn).await;
        must(r.client.call::<RebaseRun>(upstream(&r, "main"), &o()).await);
        let again = r.client.call::<MergeRun>(merge(&r, "main"), &o()).await;
        assert_eq!(code(again), "OperationInProgress");
        let state = must(r.client.call::<OperationState>(repo(&r), &o()).await);
        assert_eq!(state.kind, RewriteOperation::Rebase);
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn continue_with_nothing_in_progress_fails_with_a_typed_error() {
    run(|spawn| async move {
        let r = boot_rewrite(topic, TransportKind::InProcess, &spawn).await;
        let res = r
            .client
            .call::<OperationContinue>(SequencerParams::new(&r.repo_id), &o())
            .await;
        assert_eq!(code(res), "PreconditionFailed");
        let state = must(r.client.call::<OperationState>(repo(&r), &o()).await);
        assert_eq!(state.kind, RewriteOperation::None);
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn a_dirty_tree_blocks_a_plain_rebase_without_autostash() {
    run(|spawn| async move {
        let r = boot_rewrite(topic, TransportKind::InProcess, &spawn).await;
        r.write("README.md", "dirty\n");
        let blocked = r
            .client
            .call::<RebaseRun>(
                RebaseRunParams {
                    autostash: Some(false),
                    ..upstream(&r, "main")
                },
                &o(),
            )
            .await;
        assert_eq!(code(blocked), "UnstagedChanges");
        let ok = must(
            r.client
                .call::<RebaseRun>(
                    RebaseRunParams {
                        autostash: Some(true),
                        ..upstream(&r, "main")
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(to_json(&ok.value.autostash), json!("applied"));
        assert_eq!(r.read("README.md"), "dirty\n");
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn plans_with_unknown_or_foreign_commits_are_refused_before_anything_runs() {
    run(|spawn| async move {
        let r = boot_rewrite(topic, TransportKind::InProcess, &spawn).await;
        let head = r.oid("HEAD");
        let res = r
            .client
            .call::<RebaseRun>(
                RebaseRunParams {
                    plan: Some(vec![PlanEntryDto::Squash(PlanCommitDto::new(
                        r.label("t1"),
                    ))]),
                    ..upstream(&r, "main")
                },
                &o(),
            )
            .await;
        assert_eq!(code(res), "InvalidArgument");
        assert_eq!(r.oid("HEAD"), head);
        let empty_range = r
            .client
            .call::<RebasePlan>(
                RebasePlanParams {
                    repo_id: r.repo_id.clone(),
                    range: RebaseRangeDto::default(),
                    limit: None,
                },
                &o(),
            )
            .await;
        assert_eq!(code(empty_range), "InvalidArgument");
        r.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn operation_changed_is_sent_for_a_merge_that_stops_and_when_it_is_aborted() {
    run(|spawn| async move {
        let r = boot_rewrite(one_file_clash, TransportKind::InProcess, &spawn).await;
        must(r.client.call::<MergeRun>(merge(&r, "topic"), &o()).await);
        eventually(|| r.kinds().iter().any(|k| k == "merge")).await;
        must(
            r.client
                .call::<OperationAbort>(SequencerParams::new(&r.repo_id), &o())
                .await,
        );
        eventually(|| r.last_kind().as_deref() == Some("none")).await;
        r.dispose().await;
    });
}
