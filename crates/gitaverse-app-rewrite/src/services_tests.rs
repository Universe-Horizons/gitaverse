//! The rewrite services on the in-memory model with a recording executor: parameter mapping of
//! every command, the read operations (merge analysis, plans, graph edits, conflict model,
//! banner, conflict prevention, gitflow) and their error paths (port of `services.test.ts`).
//!
//! TS records `executor.run` calls with a fake executor; here a real `CommandExecutor` runs
//! handlers that record their parameters (`test_support::recorder`). The watch loops
//! (`BannerWatch::run`, `PreventionWatch::run`) are polled by the test, which plays the host.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll, Waker};
use std::time::Duration;

use gitaverse_app_commands::{OperationKind, RunOptions};
use gitaverse_app_session::{RefreshCause, RepoChanged, RepoEvent, RepositorySession};
use gitaverse_domain::{ChangeArea, Oid, RefName, RepositoryOperationState};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode, TimerSource};
use gitaverse_patch::{ChunkSelector, ParseConflictsOptions, Resolve, SideLabel, parse_conflicts};
use gitaverse_ports::{
    ConflictEntry, ConflictEntryType, ConflictSide, ConflictStages, FileSystemPort, MergePreview,
    MergeToolCommand, MergeToolResult, RebaseCommitAction, RebaseMerges, SequencerState,
};
use gitaverse_testing::{FakeClock, FileSystemOp, InMemoryFileSystem};
use serde_json::{Value, json};

use crate::internal::sides::ConflictSides;
use crate::plan::RebasePlan;
use crate::ports::RewritePorts;
use crate::rewrite_services::{RewriteServicesDeps, create_rewrite_services};
use crate::services::conflict_prevention::{
    ConflictPreventionDeps, ConflictPreventionService, PreventionOptions, PreventionReport,
    PreventionStatus, PreventionWatchOptions, match_targets,
};
use crate::services::conflicts::{ConflictResolution, ConflictService};
use crate::services::facade::RewriteServiceDeps;
use crate::services::gitflow::{GitflowBranch, GitflowFinishOptions, GitflowService};
use crate::services::merge::{
    MergeAnalysis, MergeAnalyzeOptions, MergeRequest, MergeService, SquashMergeService,
};
use crate::services::operation_state::{
    BannerActions, BannerProgress, OperationBanner, OperationStateService, banner_of, same_banner,
};
use crate::services::rebase::{
    CherryPickRequest, CherryPickService, RebasePlanOptions, RebaseRunOptions, RebaseService,
};
use crate::test_support::{
    FakeRepo, PortsBuilder, Recorder, block, entry, expect_err, expect_ok, fake_error, fake_ports,
    recorder,
};
use crate::types::{GitflowKind, RebaseRange, RewriteOperation};

fn base_deps(rec: &Recorder, ports: Option<RewritePorts>) -> RewriteServiceDeps {
    RewriteServiceDeps {
        executor: Arc::clone(&rec.executor),
        ports: ports.map(Into::into),
        fs: None,
    }
}

fn run() -> RunOptions {
    RunOptions::default()
}

fn none() -> CallOptions {
    CallOptions::default()
}

/// main: a ← b ← c (HEAD); feature: a ← f.
fn linear() -> FakeRepo {
    let r = FakeRepo::new();
    r.commit_with("a", &[], "A");
    r.commit_with("b", &["a"], "B");
    r.commit_with("c", &["b"], "C");
    r.commit_with("f", &["a"], "F");
    r.move_head(&r.oid("c"));
    r.set_ref("refs/heads/feature", "f");
    r
}

fn file(path: &str) -> ConflictEntry {
    entry(path, ConflictEntryType::File)
}

fn types_and_params(rec: &Recorder) -> Vec<(String, Value)> {
    rec.runs()
}

fn oid(s: &str) -> Oid {
    Oid::parse(s).unwrap()
}

/// Polls `f` once (the fakes answer at once, so one poll runs every pending read).
fn pump<F: Future>(f: Pin<&mut F>) -> Poll<F::Output> {
    let mut cx = Context::from_waker(Waker::noop());
    f.poll(&mut cx)
}

fn fire(session: &RepositorySession, areas: &[ChangeArea], cause: RefreshCause) {
    session.events.emit(&RepoEvent::Changed(RepoChanged {
        areas: areas.to_vec(),
        generations: session.generations.current(),
        cause,
    }));
}

// --- MergeService ---

#[test]
fn maps_merge_fast_forward_continue_and_abort_to_commands() {
    let r = linear();
    let rec = recorder();
    let s = MergeService::new(&base_deps(&rec, None));
    let session = r.session();
    expect_ok(block(s.merge(
        &session,
        "feature",
        &MergeRequest::default(),
    )));
    expect_ok(block(s.merge(
        &session,
        "feature",
        &MergeRequest {
            ff: Some(gitaverse_ports::FastForwardMode::No),
            message: Some("M".to_owned()),
            allow_unrelated_histories: true,
            no_verify: true,
            run: run(),
        },
    )));
    expect_ok(block(s.fast_forward(&session, "main", None, &run())));
    expect_ok(block(s.fast_forward(&session, "main", Some("x"), &run())));
    expect_ok(block(s.continue_operation(&session, &run())));
    expect_ok(block(s.abort(&session, &run())));
    assert_eq!(
        types_and_params(&rec),
        [
            (
                "merge".to_owned(),
                json!({ "source": "feature", "ff": "auto", "allowUnrelatedHistories": false, "noVerify": false })
            ),
            (
                "merge".to_owned(),
                json!({ "source": "feature", "ff": "no", "message": "M", "allowUnrelatedHistories": true, "noVerify": true })
            ),
            ("merge.fastForward".to_owned(), json!({ "target": "main" })),
            (
                "merge.fastForward".to_owned(),
                json!({ "target": "main", "branch": "x" })
            ),
            ("rewrite.continue".to_owned(), json!({ "expect": "merge" })),
            ("rewrite.abort".to_owned(), json!({ "expect": "merge" })),
        ]
    );
}

/// The base, ours and theirs of a preview call.
type PreviewCall = (Option<String>, String, String);

fn analyze_opts(ours: Option<&str>) -> MergeAnalyzeOptions {
    MergeAnalyzeOptions {
        ours: ours.map(str::to_owned),
        call: none(),
    }
}

#[test]
fn analyzes_up_to_date_fast_forward_a_preview_unrelated_histories() {
    let r = linear();
    r.commit_with("other", &[], "O");
    r.set_ref("refs/heads/other", "other");
    let previews: Arc<Mutex<Vec<PreviewCall>>> = Arc::default();
    let seen = Arc::clone(&previews);
    let ports = PortsBuilder::default()
        .preview(move |base, ours, theirs| {
            seen.lock().unwrap().push((
                base.map(|b| b.as_str().to_owned()),
                ours.as_str().to_owned(),
                theirs.as_str().to_owned(),
            ));
            Ok(MergePreview {
                tree: oid(&"e".repeat(40)),
                clean: true,
                conflicts: vec![],
                messages: vec![],
            })
        })
        .build();
    let rec = recorder();
    let s = MergeService::new(&base_deps(&rec, Some(ports)));
    let session = r.session();
    let up = expect_ok(block(s.analyze(&session, &r.oid("b"), &analyze_opts(None))));
    assert_eq!(
        up,
        MergeAnalysis {
            ours: oid(&r.oid("c")),
            theirs: oid(&r.oid("b")),
            merge_base: Some(oid(&r.oid("b"))),
            up_to_date: true,
            fast_forward: false,
            preview: None,
        }
    );
    let ff = expect_ok(block(s.analyze(
        &session,
        "main",
        &analyze_opts(Some("feature")),
    )));
    assert!(!ff.fast_forward);
    let ff2 = expect_ok(block(s.analyze(
        &session,
        "main",
        &analyze_opts(Some(&r.oid("a"))),
    )));
    assert!(ff2.fast_forward);
    assert_eq!(ff2.preview.map(|p| p.clean), Some(true));
    let diverged = expect_ok(block(s.analyze(&session, "feature", &analyze_opts(None))));
    assert_eq!(
        diverged.preview.map(|p| p.tree.into_string()),
        Some("e".repeat(40))
    );
    assert_eq!(
        previews.lock().unwrap().last().cloned(),
        Some((None, r.oid("c"), r.oid("f")))
    );
    let unrelated = expect_ok(block(s.analyze(&session, "other", &analyze_opts(None))));
    assert_eq!(unrelated.merge_base, None);
    assert_eq!(unrelated.preview, None);
}

#[test]
fn analyze_reports_bad_input_and_engine_failures() {
    let r = linear();
    let rec = recorder();
    let s = MergeService::new(&base_deps(&rec, Some(fake_ports())));
    let session = r.session();
    expect_err(
        block(s.analyze(&session, "-x", &analyze_opts(None))),
        ErrorCode::InvalidArgument,
    );
    expect_err(
        block(s.analyze(&session, "main", &analyze_opts(Some("")))),
        ErrorCode::InvalidArgument,
    );
    expect_err(
        block(s.analyze(&session, "nope", &analyze_opts(None))),
        ErrorCode::UnknownRevision,
    );
    expect_err(
        block(s.analyze(&session, "main", &analyze_opts(Some("nope")))),
        ErrorCode::UnknownRevision,
    );
    expect_err(
        block(s.analyze(&session, "feature", &analyze_opts(None))),
        ErrorCode::Unsupported,
    );
    r.fail_next("log.mergeBase", fake_error(ErrorCode::Io));
    expect_err(
        block(s.analyze(&session, "feature", &analyze_opts(None))),
        ErrorCode::Io,
    );
    expect_err(
        block(MergeService::new(&base_deps(&rec, None)).analyze(
            &session,
            "feature",
            &analyze_opts(None),
        )),
        ErrorCode::Unsupported,
    );
}

// --- SquashMergeService ---

#[test]
fn maps_squash_and_suggests_a_message() {
    let r = linear();
    let rec = recorder();
    let s = SquashMergeService::new(&base_deps(&rec, None));
    let session = r.session();
    expect_ok(block(s.squash(&session, "feature", false, &run())));
    expect_ok(block(s.squash(&session, "feature", true, &run())));
    assert_eq!(
        rec.params(),
        [
            json!({ "source": "feature", "allowUnrelatedHistories": false }),
            json!({ "source": "feature", "allowUnrelatedHistories": true }),
        ]
    );
    assert_eq!(
        expect_ok(block(s.suggested_message(&session, "feature", &none()))),
        "Squashed merge of feature\n\n* F\n"
    );
    assert_eq!(
        expect_ok(block(s.suggested_message(
            &session,
            "refs/heads/feature",
            &none()
        ))),
        "Squashed merge of feature\n\n* F\n"
    );
    assert_eq!(
        expect_ok(block(s.suggested_message(&session, &r.oid("b"), &none()))),
        format!("Squashed merge of {}\n", r.oid("b"))
    );
    expect_err(
        block(s.suggested_message(&session, "-x", &none())),
        ErrorCode::InvalidArgument,
    );
    r.fail_next("log.search", fake_error(ErrorCode::Io));
    expect_err(
        block(s.suggested_message(&session, "feature", &none())),
        ErrorCode::Io,
    );
}

#[test]
fn marks_a_cut_list() {
    let r = FakeRepo::new();
    r.commit("base", &[]);
    let mut prev = "base".to_owned();
    for i in 0..1002 {
        let label = format!("x{i}");
        r.commit_with(&label, &[&prev], &format!("s{i}"));
        prev = label;
    }
    r.set_ref("refs/heads/long", &prev);
    let rec = recorder();
    let m = expect_ok(block(
        SquashMergeService::new(&base_deps(&rec, None)).suggested_message(
            &r.session(),
            "long",
            &none(),
        ),
    ));
    let lines: Vec<&str> = m.trim_end().split('\n').collect();
    assert_eq!(lines.last().copied(), Some("* ..."));
    assert_eq!(lines.len(), 2 + 1000 + 1);
}

// --- RebaseService ---

fn subjects(plan: &RebasePlan) -> Vec<String> {
    plan.entries()
        .iter()
        .map(|e| e.subject().unwrap_or("").to_owned())
        .collect()
}

fn plan_opts() -> RebasePlanOptions {
    RebasePlanOptions::default()
}

fn with_merge(r: &FakeRepo) {
    r.commit_with("m", &["c", "f"], "Merge");
    r.commit_with("d", &["m"], "D");
    r.move_head(&r.oid("d"));
}

#[test]
fn plans_a_range_oldest_first_without_merges() {
    let r = linear();
    with_merge(&r);
    let rec = recorder();
    let s = RebaseService::new(&base_deps(&rec, None));
    let session = r.session();
    let plan = expect_ok(block(s.plan(
        &session,
        &RebaseRange::upstream(r.oid("a")),
        &plan_opts(),
    )));
    let order = subjects(&plan);
    let mut sorted = order.clone();
    sorted.sort();
    assert_eq!(sorted, ["B", "C", "D", "F"]);
    // Parents come first; the merge itself is left out.
    let at = |s: &str| order.iter().position(|x| x == s).unwrap();
    assert!(at("B") < at("C"));
    assert_eq!(order.last().map(String::as_str), Some("D"));
    assert_eq!(plan.range(), Some(&RebaseRange::upstream(r.oid("a"))));
    let root = expect_ok(block(s.plan(&session, &RebaseRange::root(), &plan_opts())));
    assert_eq!(root.commits()[0], r.oid("a"));
    let ranged = expect_ok(block(s.plan(
        &session,
        &RebaseRange {
            from: Some(r.oid("b")),
            to: Some("feature".to_owned()),
            ..RebaseRange::default()
        },
        &plan_opts(),
    )));
    assert_eq!(subjects(&ranged), ["F"]);
    expect_err(
        block(s.plan(&session, &RebaseRange::default(), &plan_opts())),
        ErrorCode::InvalidArgument,
    );
    expect_err(
        block(s.plan(&session, &RebaseRange::upstream("-x"), &plan_opts())),
        ErrorCode::InvalidArgument,
    );
    expect_err(
        block(s.plan(
            &session,
            &RebaseRange::upstream(r.oid("a")),
            &RebasePlanOptions {
                limit: Some(2),
                call: none(),
            },
        )),
        ErrorCode::InvalidArgument,
    );
    r.fail_next("log.search", fake_error(ErrorCode::Io));
    expect_err(
        block(s.plan(&session, &RebaseRange::upstream(r.oid("a")), &plan_opts())),
        ErrorCode::Io,
    );
}

#[test]
fn runs_a_plain_plan_without_a_todo_and_an_edited_one_with_it() {
    let r = linear();
    let rec = recorder();
    let s = RebaseService::new(&base_deps(&rec, None));
    let session = r.session();
    let plan = expect_ok(block(s.plan(
        &session,
        &RebaseRange::upstream(r.oid("a")),
        &plan_opts(),
    )));
    expect_ok(block(s.run(&session, &plan, &RebaseRunOptions::default())));
    expect_ok(block(s.run(
        &session,
        &expect_ok(plan.drop(0)),
        &RebaseRunOptions {
            autostash: Some(false),
            update_refs: true,
            ..RebaseRunOptions::default()
        },
    )));
    expect_ok(block(s.run(
        &session,
        &plan,
        &RebaseRunOptions {
            range: Some(RebaseRange {
                onto: Some("x".to_owned()),
                from: Some("y".to_owned()),
                to: Some("z".to_owned()),
                ..RebaseRange::default()
            }),
            rebase_merges: RebaseMerges::On,
            ..RebaseRunOptions::default()
        },
    )));
    let params = rec.params();
    assert_eq!(
        params[0],
        json!({ "upstream": r.oid("a"), "root": false, "rebaseMerges": false, "updateRefs": false })
    );
    assert_eq!(params[1]["autostash"], json!(false));
    assert_eq!(params[1]["updateRefs"], json!(true));
    assert!(params[1]["plan"].is_array());
    assert_eq!(
        params[2],
        json!({ "onto": "x", "from": "y", "to": "z", "root": false, "rebaseMerges": true, "updateRefs": false })
    );
    expect_err(
        block(s.run(
            &session,
            &RebasePlan::of(plan.entries(), None),
            &RebaseRunOptions::default(),
        )),
        ErrorCode::InvalidArgument,
    );
    expect_err(
        block(s.run(
            &session,
            &RebasePlan::of(&[], None),
            &RebaseRunOptions::default(),
        )),
        ErrorCode::InvalidArgument,
    );
    assert_eq!(rec.runs().len(), 3);
}

#[test]
fn maps_plain_rebases_and_continue_skip_abort() {
    let r = linear();
    let rec = recorder();
    let s = RebaseService::new(&base_deps(&rec, None));
    let session = r.session();
    expect_ok(block(s.rebase(
        &session,
        &RebaseRange::upstream("main"),
        &RebaseRunOptions::default(),
    )));
    expect_ok(block(s.rebase(
        &session,
        &RebaseRange {
            onto: Some("main".to_owned()),
            from: Some("x".to_owned()),
            to: Some("y".to_owned()),
            ..RebaseRange::default()
        },
        &RebaseRunOptions {
            autostash: Some(true),
            rebase_merges: RebaseMerges::RebaseCousins,
            update_refs: true,
            ..RebaseRunOptions::default()
        },
    )));
    expect_ok(block(s.rebase(
        &session,
        &RebaseRange::root(),
        &RebaseRunOptions::default(),
    )));
    expect_err(
        block(s.rebase(
            &session,
            &RebaseRange::default(),
            &RebaseRunOptions::default(),
        )),
        ErrorCode::InvalidArgument,
    );
    expect_ok(block(s.continue_operation(&session, &run())));
    expect_ok(block(s.skip(&session, &run())));
    expect_ok(block(s.abort(&session, &run())));
    assert_eq!(
        types_and_params(&rec),
        [
            (
                "rebase".to_owned(),
                json!({ "upstream": "main", "root": false, "rebaseMerges": false, "updateRefs": false })
            ),
            (
                "rebase".to_owned(),
                json!({ "onto": "main", "from": "x", "to": "y", "root": false, "rebaseMerges": "rebase-cousins", "autostash": true, "updateRefs": true })
            ),
            (
                "rebase".to_owned(),
                json!({ "root": true, "rebaseMerges": false, "updateRefs": false })
            ),
            ("rewrite.continue".to_owned(), json!({ "expect": "rebase" })),
            ("rewrite.skip".to_owned(), json!({ "expect": "rebase" })),
            ("rewrite.abort".to_owned(), json!({ "expect": "rebase" })),
        ]
    );
}

#[test]
fn rewords_and_drops_from_the_graph_plans_from_the_oldest_selected_commit() {
    let r = linear();
    let rec = recorder();
    let s = RebaseService::new(&base_deps(&rec, None));
    let session = r.session();
    expect_ok(block(s.reword(
        &session,
        &r.oid("b"),
        "New B\n",
        &RebaseRunOptions::default(),
    )));
    assert_eq!(
        rec.params()[0],
        json!({
            "upstream": r.oid("a"),
            "root": false,
            "plan": [
                { "action": "reword", "oid": r.oid("b"), "subject": "B", "message": "New B\n" },
                { "action": "pick", "oid": r.oid("c"), "subject": "C" },
            ],
            "rebaseMerges": false,
            "updateRefs": false,
        })
    );
    expect_ok(block(s.drop(
        &session,
        &[r.oid("c"), r.oid("b")],
        &RebaseRunOptions::default(),
    )));
    let dropped = &rec.params()[1];
    assert_eq!(dropped["upstream"], json!(r.oid("a")));
    let plan: Vec<(String, String)> = dropped["plan"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["action"].as_str().unwrap().to_owned(),
                e["oid"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    assert_eq!(
        plan,
        [
            ("drop".to_owned(), r.oid("b")),
            ("drop".to_owned(), r.oid("c"))
        ]
    );
    expect_ok(block(s.reword(
        &session,
        &r.oid("a"),
        "Root\n",
        &RebaseRunOptions::default(),
    )));
    assert_eq!(rec.params()[2]["root"], json!(true));
}

#[test]
fn refuses_graph_edits_it_cannot_express() {
    let r = linear();
    with_merge(&r);
    let rec = recorder();
    let s = RebaseService::new(&base_deps(&rec, None));
    let session = r.session();
    let o = RebaseRunOptions::default();
    expect_err(block(s.drop(&session, &[], &o)), ErrorCode::InvalidArgument);
    expect_err(
        block(s.drop(&session, &["xyz".to_owned()], &o)),
        ErrorCode::InvalidArgument,
    );
    expect_err(
        block(s.reword(&session, &r.oid("m"), "x", &o)),
        ErrorCode::PreconditionFailed,
    );
    expect_err(
        block(s.reword(&session, &r.oid("b"), "x", &o)),
        ErrorCode::PreconditionFailed,
    );
    expect_err(
        block(s.reword(&session, &r.oid("d"), "  ", &o)),
        ErrorCode::InvalidArgument,
    );
    r.commit("loose", &["a"]);
    expect_err(
        block(s.reword(&session, &r.oid("loose"), "x", &o)),
        ErrorCode::PreconditionFailed,
    );
    expect_err(
        block(s.reword(&session, &"0".repeat(40), "x", &o)),
        ErrorCode::NotFound,
    );
    r.fail_next("log.isAncestor", fake_error(ErrorCode::Io));
    expect_err(
        block(s.reword(&session, &r.oid("d"), "x", &o)),
        ErrorCode::Io,
    );
    r.fail_next("log.search", fake_error(ErrorCode::Io));
    expect_err(
        block(s.reword(&session, &r.oid("d"), "x", &o)),
        ErrorCode::Io,
    );
    assert!(rec.runs().is_empty());
}

#[test]
fn finds_the_oldest_of_several_selected_commits() {
    let r = linear();
    let rec = recorder();
    let s = RebaseService::new(&base_deps(&rec, None));
    r.fail_next("log.isAncestor", fake_error(ErrorCode::Io));
    expect_err(
        block(s.drop(
            &r.session(),
            &[r.oid("c"), r.oid("b")],
            &RebaseRunOptions::default(),
        )),
        ErrorCode::Io,
    );
    expect_ok(block(s.drop(
        &r.session(),
        &[r.oid("b"), r.oid("c")],
        &RebaseRunOptions::default(),
    )));
    assert_eq!(rec.params()[0]["upstream"], json!(r.oid("a")));
}

// --- CherryPickService ---

#[test]
fn maps_picks_plans_and_runs_plans_onto_head() {
    let r = linear();
    let rec = recorder();
    let s = CherryPickService::new(&base_deps(&rec, None));
    let session = r.session();
    expect_ok(block(s.pick(
        &session,
        &[r.oid("f")],
        &CherryPickRequest::default(),
    )));
    expect_ok(block(s.pick(
        &session,
        &[r.oid("f"), r.oid("b")],
        &CherryPickRequest {
            mainline: Some(1),
            no_commit: true,
            record_origin: true,
            allow_empty: true,
            keep_redundant: true,
            run: run(),
        },
    )));
    let plan = expect_ok(block(s.plan(&session, &[r.oid("f"), r.oid("b")], &none())));
    assert_eq!(
        serde_json::to_value(plan.entries()).unwrap(),
        json!([
            { "action": "pick", "oid": r.oid("f"), "subject": "F" },
            { "action": "pick", "oid": r.oid("b"), "subject": "B" },
        ])
    );
    expect_ok(block(s.run_plan(
        &session,
        &expect_ok(plan.squash(1, Some("Both\n"))),
        &RebaseRunOptions {
            autostash: Some(true),
            ..RebaseRunOptions::default()
        },
    )));
    expect_err(
        block(s.run_plan(
            &session,
            &expect_ok(plan.set_action(0, RebaseCommitAction::Squash)),
            &RebaseRunOptions::default(),
        )),
        ErrorCode::InvalidArgument,
    );
    expect_ok(block(s.continue_operation(&session, &run())));
    expect_ok(block(s.skip(&session, &run())));
    expect_ok(block(s.abort(&session, &run())));
    assert_eq!(
        types_and_params(&rec),
        [
            (
                "cherryPick".to_owned(),
                json!({ "oids": [r.oid("f")], "noCommit": false, "recordOrigin": false, "allowEmpty": false, "keepRedundant": false })
            ),
            (
                "cherryPick".to_owned(),
                json!({ "oids": [r.oid("f"), r.oid("b")], "mainline": 1, "noCommit": true, "recordOrigin": true, "allowEmpty": true, "keepRedundant": true })
            ),
            (
                "rebase".to_owned(),
                json!({
                    "upstream": "HEAD",
                    "root": false,
                    "plan": [
                        { "action": "pick", "oid": r.oid("f"), "subject": "F" },
                        { "action": "squash", "oid": r.oid("b"), "subject": "B", "message": "Both\n" },
                    ],
                    "rebaseMerges": false,
                    "autostash": true,
                    "updateRefs": false,
                })
            ),
            (
                "rewrite.continue".to_owned(),
                json!({ "expect": "cherryPick" })
            ),
            ("rewrite.skip".to_owned(), json!({ "expect": "cherryPick" })),
            (
                "rewrite.abort".to_owned(),
                json!({ "expect": "cherryPick" })
            ),
        ]
    );
    expect_err(
        block(s.plan(&session, &[], &none())),
        ErrorCode::InvalidArgument,
    );
    expect_err(
        block(s.plan(&session, &["nope".to_owned()], &none())),
        ErrorCode::InvalidArgument,
    );
    expect_err(
        block(s.plan(&session, &["0".repeat(40)], &none())),
        ErrorCode::NotFound,
    );
}

// --- ConflictService ---

const CONFLICT_TEXT: &str = "top\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> feature\nend\n";

struct ConflictSetup {
    r: FakeRepo,
    fs: Arc<InMemoryFileSystem>,
    ports: RewritePorts,
    rec: Recorder,
    s: ConflictService,
}

fn conflict_setup(entries: Vec<ConflictEntry>) -> ConflictSetup {
    let r = linear();
    r.m().op = RepositoryOperationState::Merge {
        heads: vec![oid(&r.oid("f"))],
    };
    let fs = Arc::new(InMemoryFileSystem::new());
    fs.seed([("/repo/f.txt", CONFLICT_TEXT)]);
    let shared = Arc::clone(&r.shared);
    let ports = PortsBuilder::default()
        .state(move || {
            Ok(SequencerState {
                operation: shared.model().op.clone(),
                conflicts: entries.clone(),
                stopped_at: None,
                remaining: None,
            })
        })
        .stages(|path| {
            Ok(ConflictStages {
                path: path.clone(),
                kind: gitaverse_domain::ConflictKind::BothModified,
                entry_type: ConflictEntryType::File,
                base: None,
                ours: None,
                theirs: None,
            })
        })
        .build();
    let rec = recorder();
    let s = ConflictService::new(&RewriteServiceDeps {
        fs: Some(Arc::clone(&fs) as Arc<dyn FileSystemPort>),
        ..base_deps(&rec, Some(ports.clone()))
    });
    ConflictSetup {
        r,
        fs,
        ports,
        rec,
        s,
    }
}

fn two_entries() -> Vec<ConflictEntry> {
    vec![file("f.txt"), entry("link", ConflictEntryType::Symlink)]
}

#[test]
fn lists_conflicts_with_branch_named_sides() {
    let c = conflict_setup(two_entries());
    let list = expect_ok(block(c.s.list(&c.r.session(), &none())));
    assert_eq!(
        list.sides,
        ConflictSides {
            ours: "main".to_owned(),
            theirs: "feature".to_owned(),
        }
    );
    assert_eq!(
        list.entries
            .iter()
            .map(|e| e.path.as_str())
            .collect::<Vec<_>>(),
        ["f.txt", "link"]
    );
    assert!(matches!(
        list.operation,
        RepositoryOperationState::Merge { .. }
    ));
}

fn display(l: &SideLabel) -> Option<&str> {
    l.display.as_deref()
}

#[test]
fn parses_a_conflicted_file_with_labels_named_after_the_branches() {
    let c = conflict_setup(two_entries());
    let session = c.r.session();
    let view = expect_ok(block(c.s.parse(&session, "/repo/f.txt", &none())));
    assert_eq!(view.path, "f.txt");
    assert_eq!(view.file.chunks().next().unwrap().ours, "ours\n");
    assert_eq!(display(&view.labels.ours), Some("main"));
    assert_eq!(display(&view.labels.theirs), Some("feature"));
    assert_eq!(
        expect_ok(block(c.s.stages(&session, "f.txt", None, &none())))
            .path
            .as_str(),
        "f.txt"
    );
    expect_err(
        block(c.s.stages(&session, "../x", None, &none())),
        ErrorCode::InvalidArgument,
    );
}

#[test]
fn refuses_what_it_cannot_parse() {
    let c = conflict_setup(vec![
        file("f.txt"),
        entry("link", ConflictEntryType::Symlink),
        file("bin"),
        file("big"),
        file("gone"),
        file("latin"),
    ]);
    c.fs.seed([
        ("/repo/bin", &[97u8, 0, 98][..]),
        ("/repo/latin", &[0x63, 0xe9][..]),
        ("/repo/big", b"x"),
    ]);
    let session = c.r.session();
    let parse = |s: &ConflictService, p: &str| block(s.parse(&session, p, &none()));
    expect_err(parse(&c.s, "nope.txt"), ErrorCode::NotFound);
    expect_err(parse(&c.s, "link"), ErrorCode::PreconditionFailed);
    expect_err(parse(&c.s, "bin"), ErrorCode::PreconditionFailed);
    expect_err(parse(&c.s, "latin"), ErrorCode::PreconditionFailed);
    expect_err(parse(&c.s, "gone"), ErrorCode::NotFound);
    expect_err(parse(&c.s, "/elsewhere/f.txt"), ErrorCode::InvalidArgument);
    let huge = Arc::new(InMemoryFileSystem::new());
    huge.seed([("/repo/big", vec![0u8; 33 * 1024 * 1024])]);
    let big = ConflictService::new(&RewriteServiceDeps {
        fs: Some(huge as Arc<dyn FileSystemPort>),
        ..base_deps(&c.rec, Some(c.ports.clone()))
    });
    expect_err(parse(&big, "big"), ErrorCode::PreconditionFailed);
    let no_fs = ConflictService::new(&base_deps(&c.rec, Some(c.ports.clone())));
    expect_err(parse(&no_fs, "f.txt"), ErrorCode::Unsupported);
    let bare = FakeRepo::bare();
    bare.commit("a", &[]);
    expect_err(
        block(c.s.parse(&bare.session(), "f.txt", &none())),
        ErrorCode::PreconditionFailed,
    );
    c.fs.fail_next(FileSystemOp::ReadFile, fake_error(ErrorCode::Io));
    expect_err(parse(&c.s, "f.txt"), ErrorCode::Io);
    c.fs.fail_next(FileSystemOp::Stat, fake_error(ErrorCode::Io));
    expect_err(parse(&c.s, "f.txt"), ErrorCode::Io);
}

#[test]
fn maps_every_resolution_to_its_command_an_unresolved_model_runs_nothing() {
    let c = conflict_setup(two_entries());
    let session = c.r.session();
    let resolve = |p: &str, res: ConflictResolution| block(c.s.resolve(&session, p, &res, &run()));
    expect_ok(resolve("f.txt", ConflictResolution::Ours));
    expect_ok(resolve("/repo/f.txt", ConflictResolution::Theirs));
    expect_ok(resolve("f.txt", ConflictResolution::Delete));
    expect_ok(resolve(
        "f.txt",
        ConflictResolution::Text("x\r\n".to_owned()),
    ));
    let file = expect_ok(parse_conflicts(
        CONFLICT_TEXT,
        None,
        ParseConflictsOptions::default(),
    ));
    expect_err(
        resolve("f.txt", ConflictResolution::File(file.clone())),
        ErrorCode::Conflict,
    );
    expect_ok(resolve(
        "f.txt",
        ConflictResolution::File(expect_ok(Resolve::take_theirs(&file, ChunkSelector::All))),
    ));
    expect_err(
        resolve("../x", ConflictResolution::Text("x".to_owned())),
        ErrorCode::InvalidArgument,
    );
    expect_ok(block(c.s.take_side(
        &session,
        &["a".to_owned(), "/repo/b".to_owned()],
        ConflictSide::Ours,
        &run(),
    )));
    expect_err(
        block(c.s.take_side(&session, &["/x".to_owned()], ConflictSide::Ours, &run())),
        ErrorCode::InvalidArgument,
    );
    expect_ok(block(c.s.mark_resolved(
        &session,
        &["a".to_owned()],
        &run(),
    )));
    assert_eq!(
        types_and_params(&c.rec),
        [
            (
                "conflict.takeSide".to_owned(),
                json!({ "paths": ["f.txt"], "side": "ours" })
            ),
            (
                "conflict.takeSide".to_owned(),
                json!({ "paths": ["f.txt"], "side": "theirs" })
            ),
            (
                "conflict.resolve".to_owned(),
                json!({ "path": "f.txt", "content": { "kind": "delete" } })
            ),
            (
                "conflict.resolve".to_owned(),
                json!({ "path": "f.txt", "content": { "kind": "text", "text": "x\r\n" } })
            ),
            (
                "conflict.resolve".to_owned(),
                json!({ "path": "f.txt", "content": { "kind": "text", "text": "top\ntheirs\nend\n" } })
            ),
            (
                "conflict.takeSide".to_owned(),
                json!({ "paths": ["a", "b"], "side": "ours" })
            ),
            (
                "conflict.markResolved".to_owned(),
                json!({ "paths": ["a"] })
            ),
        ]
    );
}

fn tool(executable: &str, args: &[&str]) -> MergeToolCommand {
    MergeToolCommand {
        executable: PathBuf::from(executable),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        trust_exit_code: false,
    }
}

#[test]
fn launches_an_external_merge_tool_when_the_engine_has_one() {
    let c = conflict_setup(two_entries());
    let session = c.r.session();
    expect_err(
        block(c.s.launch_tool(&session, "f.txt", &tool("meld", &[]), &none())),
        ErrorCode::Unsupported,
    );
    let launched: Arc<Mutex<Vec<(String, PathBuf)>>> = Arc::default();
    let seen = Arc::clone(&launched);
    let ports = PortsBuilder::default()
        .launch(move |path, t| {
            seen.lock()
                .unwrap()
                .push((path.as_str().to_owned(), t.executable.clone()));
            Ok(MergeToolResult {
                exit_code: Some(0),
                resolved: true,
            })
        })
        .build();
    let with_tool = ConflictService::new(&base_deps(&c.rec, Some(ports)));
    assert_eq!(
        expect_ok(block(with_tool.launch_tool(
            &session,
            "f.txt",
            &tool("meld", &["$MERGED"]),
            &none()
        ))),
        MergeToolResult {
            exit_code: Some(0),
            resolved: true,
        }
    );
    assert_eq!(
        *launched.lock().unwrap(),
        [("f.txt".to_owned(), PathBuf::from("meld"))]
    );
    expect_err(
        block(with_tool.launch_tool(&session, "../f", &tool("m", &[]), &none())),
        ErrorCode::InvalidArgument,
    );
    expect_err(
        block(ConflictService::new(&base_deps(&c.rec, None)).launch_tool(
            &session,
            "f",
            &tool("m", &[]),
            &none(),
        )),
        ErrorCode::Unsupported,
    );
}

// --- OperationStateService ---

fn state(operation: RepositoryOperationState, conflicts: Vec<ConflictEntry>) -> SequencerState {
    SequencerState {
        operation,
        conflicts,
        stopped_at: None,
        remaining: None,
    }
}

fn sides() -> ConflictSides {
    ConflictSides {
        ours: "main".to_owned(),
        theirs: String::new(),
    }
}

fn actions(c: bool, s: bool, a: bool) -> BannerActions {
    BannerActions {
        continue_operation: c,
        skip: s,
        abort: a,
    }
}

#[test]
fn derives_the_banner_actions_from_the_state() {
    let none_state = state(RepositoryOperationState::None, vec![]);
    assert_eq!(
        banner_of(&none_state, &sides()).actions,
        actions(false, false, false)
    );
    assert_eq!(
        banner_of(
            &state(
                RepositoryOperationState::Merge { heads: vec![] },
                vec![file("x")]
            ),
            &sides()
        )
        .actions,
        actions(false, false, true)
    );
    let rebase = banner_of(
        &SequencerState {
            operation: RepositoryOperationState::Rebase {
                interactive: true,
                onto: None,
                head_name: None,
                current: Some(2),
                total: Some(5),
            },
            conflicts: vec![],
            stopped_at: Some(oid(&"a".repeat(40))),
            remaining: Some(3),
        },
        &sides(),
    );
    assert_eq!(rebase.actions, actions(true, true, true));
    assert_eq!(
        rebase.progress,
        Some(BannerProgress {
            current: 2,
            total: 5
        })
    );
    assert_eq!(rebase.remaining, Some(3));
    assert_eq!(rebase.stopped_at, Some(oid(&"a".repeat(40))));
    let plain_rebase = state(
        RepositoryOperationState::Rebase {
            interactive: false,
            onto: None,
            head_name: None,
            current: None,
            total: None,
        },
        vec![],
    );
    assert_eq!(banner_of(&plain_rebase, &sides()).progress, None);
    assert_eq!(
        banner_of(&state(RepositoryOperationState::Bisect, vec![]), &sides()).actions,
        actions(false, false, false)
    );
    assert!(
        banner_of(
            &state(
                RepositoryOperationState::Revert {
                    head: oid(&"a".repeat(40))
                },
                vec![]
            ),
            &sides()
        )
        .actions
        .skip
    );
    assert!(same_banner(
        &banner_of(&none_state, &sides()),
        &banner_of(&none_state, &sides())
    ));
}

#[test]
fn gets_the_banner_and_maps_the_actions_with_the_expected_operation() {
    let r = linear();
    r.m().op = RepositoryOperationState::CherryPick {
        head: oid(&r.oid("f")),
    };
    let shared = Arc::clone(&r.shared);
    let ports = PortsBuilder::default()
        .state(move || Ok(state(shared.model().op.clone(), vec![])))
        .build();
    let rec = recorder();
    let s = OperationStateService::new(&base_deps(&rec, Some(ports)));
    let session = r.session();
    let b = expect_ok(block(s.get(&session, &none())));
    assert_eq!(b.kind, RewriteOperation::CherryPick);
    assert_eq!(
        b.sides,
        ConflictSides {
            ours: "main".to_owned(),
            theirs: "feature".to_owned(),
        }
    );
    expect_ok(block(s.continue_operation(&session, None, &run())));
    expect_ok(block(s.skip(
        &session,
        Some(OperationKind::CherryPick),
        &run(),
    )));
    expect_ok(block(s.abort(
        &session,
        Some(OperationKind::CherryPick),
        &run(),
    )));
    assert_eq!(
        types_and_params(&rec),
        [
            ("rewrite.continue".to_owned(), json!({})),
            ("rewrite.skip".to_owned(), json!({ "expect": "cherryPick" })),
            (
                "rewrite.abort".to_owned(),
                json!({ "expect": "cherryPick" })
            ),
        ]
    );
    expect_err(
        block(OperationStateService::new(&base_deps(&rec, None)).get(&session, &none())),
        ErrorCode::Unsupported,
    );
    r.fail_next("refs.list", fake_error(ErrorCode::Io));
    expect_err(block(s.get(&session, &none())), ErrorCode::Io);
}

#[test]
fn watch_reports_the_banner_now_and_after_relevant_changes_once_per_distinct_banner() {
    let r = linear();
    let n = Arc::new(Mutex::new(0));
    let (calls, shared) = (Arc::clone(&n), Arc::clone(&r.shared));
    let ports = PortsBuilder::default()
        .state(move || {
            let mut count = calls.lock().unwrap();
            *count += 1;
            if *count == 3 {
                return Err(fake_error(ErrorCode::Io));
            }
            Ok(state(shared.model().op.clone(), vec![]))
        })
        .build();
    let rec = recorder();
    let s = OperationStateService::new(&base_deps(&rec, Some(ports)));
    let session = r.session();
    let seen: Arc<Mutex<Vec<OperationBanner>>> = Arc::default();
    let sink = Arc::clone(&seen);
    let _logs = r.logger.install();
    let w = s.watch(&session, move |b| {
        sink.lock().unwrap().push(b.clone());
        assert!(b.kind != RewriteOperation::Rebase, "listener defect");
    });
    let watch_run = w.run(CancellationToken::new());
    let mut watch_run = std::pin::pin!(watch_run);
    assert!(pump(watch_run.as_mut()).is_pending());
    assert_eq!(seen.lock().unwrap().len(), 1);
    fire(&session, &[ChangeArea::Index], RefreshCause::Command);
    assert!(pump(watch_run.as_mut()).is_pending());
    assert_eq!(*n.lock().unwrap(), 2);
    assert_eq!(seen.lock().unwrap().len(), 1);
    fire(&session, &[ChangeArea::OpState], RefreshCause::Command);
    assert!(pump(watch_run.as_mut()).is_pending());
    assert_eq!(*n.lock().unwrap(), 3);
    r.m().op = RepositoryOperationState::Rebase {
        interactive: false,
        onto: None,
        head_name: None,
        current: None,
        total: None,
    };
    fire(&session, &[ChangeArea::Config], RefreshCause::Command);
    fire(&session, &[ChangeArea::OpState], RefreshCause::Command);
    fire(&session, &[ChangeArea::OpState], RefreshCause::Command);
    assert!(pump(watch_run.as_mut()).is_pending());
    assert_eq!(seen.lock().unwrap().len(), 2);
    assert!(!r.logger.find("banner listener threw").is_empty());
    // Two events during no read are one more read (coalesced).
    assert_eq!(*n.lock().unwrap(), 4);
    w.release();
    w.release();
    assert!(pump(watch_run.as_mut()).is_ready());
    r.m().op = RepositoryOperationState::None;
    fire(&session, &[ChangeArea::OpState], RefreshCause::Command);
    assert_eq!(seen.lock().unwrap().len(), 2);
}

#[test]
fn watch_reads_head_and_refs_again_only_after_they_or_the_operation_changed() {
    // Rust addition: a file saved in an editor costs no ref read.
    let r = linear();
    let shared = Arc::clone(&r.shared);
    let ports = PortsBuilder::default()
        .state(move || Ok(state(shared.model().op.clone(), vec![])))
        .build();
    let rec = recorder();
    let s = OperationStateService::new(&base_deps(&rec, Some(ports)));
    let session = r.session();
    let seen: Arc<Mutex<Vec<OperationBanner>>> = Arc::default();
    let sink = Arc::clone(&seen);
    let w = s.watch(&session, move |b| sink.lock().unwrap().push(b.clone()));
    let lists = || r.count("refs.list");
    let mut watch_run = std::pin::pin!(w.run(CancellationToken::new()));
    assert!(pump(watch_run.as_mut()).is_pending());
    assert_eq!(lists(), 1);
    for areas in [&[ChangeArea::Worktree][..], &[ChangeArea::Index]] {
        session.generations.bump(areas);
        fire(&session, areas, RefreshCause::Watcher);
        assert!(pump(watch_run.as_mut()).is_pending());
    }
    assert_eq!(lists(), 1);
    session.generations.bump(&[ChangeArea::Refs]);
    fire(&session, &[ChangeArea::Refs], RefreshCause::Watcher);
    assert!(pump(watch_run.as_mut()).is_pending());
    assert_eq!(lists(), 2);
    // A new operation names its sides again, even before its counters moved.
    r.m().op = RepositoryOperationState::Merge {
        heads: vec![oid(&r.oid("b"))],
    };
    fire(&session, &[ChangeArea::Index], RefreshCause::Watcher);
    assert!(pump(watch_run.as_mut()).is_pending());
    assert_eq!(lists(), 3);
    assert_eq!(seen.lock().unwrap().len(), 2);
    w.release();
    assert!(pump(watch_run.as_mut()).is_ready());
}

#[test]
fn watch_runs_stop_when_their_token_is_cancelled_and_can_run_again() {
    // Rust addition: `run(cancel)` (rust-coding-standards.md §13.2).
    let r = linear();
    let shared = Arc::clone(&r.shared);
    let ports = PortsBuilder::default()
        .state(move || Ok(state(shared.model().op.clone(), vec![])))
        .build();
    let rec = recorder();
    let s = OperationStateService::new(&base_deps(&rec, Some(ports)));
    let session = r.session();
    let seen: Arc<Mutex<Vec<OperationBanner>>> = Arc::default();
    let sink = Arc::clone(&seen);
    let w = s.watch(&session, move |b| sink.lock().unwrap().push(b.clone()));
    let cancelled = CancellationToken::new();
    cancelled.cancel();
    assert!(pump(std::pin::pin!(w.run(cancelled))).is_ready());
    assert!(seen.lock().unwrap().is_empty());
    let cancel = CancellationToken::new();
    let mut first = std::pin::pin!(w.run(cancel.clone()));
    assert!(pump(first.as_mut()).is_pending());
    assert_eq!(seen.lock().unwrap().len(), 1);
    cancel.cancel();
    assert!(pump(first.as_mut()).is_ready());
    let mut again = std::pin::pin!(w.run(CancellationToken::new()));
    assert!(pump(again.as_mut()).is_pending());
    w.release();
    assert!(pump(again.as_mut()).is_ready());

    let (r, ports) = prevention();
    let s = prevention_service(&rec, Some(ports), None);
    let session = r.session();
    let n = Arc::new(Mutex::new(0));
    let count = Arc::clone(&n);
    let w = s.attach(
        &session,
        PreventionWatchOptions {
            targets: Some(pats(&["clash"])),
            debounce: None,
            on_report: Arc::new(move |_| *count.lock().unwrap() += 1),
            on_error: None,
        },
    );
    let cancel = CancellationToken::new();
    let mut run = std::pin::pin!(w.run(cancel.clone()));
    assert!(pump(run.as_mut()).is_pending());
    assert_eq!(*n.lock().unwrap(), 1);
    cancel.cancel();
    assert!(pump(run.as_mut()).is_ready());
    w.release();
}

// --- ConflictPreventionService ---

fn names(list: &[&str]) -> Vec<RefName> {
    list.iter().map(|n| RefName::parse(n).unwrap()).collect()
}

fn pats(list: &[&str]) -> Vec<String> {
    list.iter().map(|p| (*p).to_owned()).collect()
}

#[test]
fn matches_target_patterns_over_full_and_short_names_with_exclusions() {
    let refs = names(&[
        "refs/heads/main",
        "refs/heads/release/1",
        "refs/heads/release/2",
        "refs/heads/release/x/y",
        "refs/remotes/origin/main",
        "refs/remotes/origin/HEAD",
        "refs/remotes/origin/wip-1",
    ]);
    assert_eq!(match_targets(&pats(&["main"]), &refs), ["refs/heads/main"]);
    assert_eq!(
        match_targets(&pats(&["origin/*"]), &refs),
        ["refs/remotes/origin/main", "refs/remotes/origin/wip-1"]
    );
    assert_eq!(
        match_targets(&pats(&["origin/*", "!origin/wip-*"]), &refs),
        ["refs/remotes/origin/main"]
    );
    assert_eq!(
        match_targets(&pats(&["release/*"]), &refs),
        ["refs/heads/release/1", "refs/heads/release/2"]
    );
    assert_eq!(match_targets(&pats(&["release/**"]), &refs).len(), 3);
    // A re-included ref moves to the end; matching stays linear over many refs.
    assert_eq!(
        match_targets(&pats(&["origin/*", "!origin/main", "origin/main"]), &refs)
            .last()
            .map(String::as_str),
        Some("refs/remotes/origin/main")
    );
    let many: Vec<RefName> = (0..50_000)
        .map(|i| RefName::parse(&format!("refs/remotes/origin/b{i}")).unwrap())
        .collect();
    // TS also asserts it takes under 2 s; gating tests make no timing assertions (§10).
    assert_eq!(
        match_targets(&pats(&["origin/**", "!origin/b1"]), &many).len(),
        49_999
    );
    assert_eq!(
        match_targets(&pats(&["refs/heads/release/?"]), &refs).len(),
        2
    );
    assert_eq!(
        match_targets(&pats(&["main", "refs/heads/main"]), &refs),
        ["refs/heads/main"]
    );
    assert!(match_targets(&pats(&["m.in"]), &refs).is_empty());
}

fn prevention() -> (FakeRepo, RewritePorts) {
    let r = linear();
    r.commit_with("k", &["c"], "K");
    r.set_ref("refs/heads/ahead", "k");
    r.commit_with("x", &["b"], "X");
    r.set_ref("refs/heads/clash", "x");
    r.commit_with("o", &[], "O");
    r.set_ref("refs/heads/orphan", "o");
    r.set_ref("refs/remotes/origin/main", "f");
    r.m().upstreams.insert(
        "refs/heads/main".to_owned(),
        "refs/remotes/origin/main".to_owned(),
    );
    let (o, f) = (r.oid("o"), r.oid("f"));
    let ports = PortsBuilder::default()
        .preview(move |_, _, theirs| {
            if theirs.as_str() == o {
                return Err(fake_error(ErrorCode::UnrelatedHistories));
            }
            if theirs.as_str() == f {
                return Err(fake_error(ErrorCode::GitFailed));
            }
            Ok(MergePreview {
                tree: oid(&"e".repeat(40)),
                clean: false,
                conflicts: vec![file("c.txt")],
                messages: vec![],
            })
        })
        .build();
    (r, ports)
}

fn prevention_service(
    rec: &Recorder,
    ports: Option<RewritePorts>,
    clock: Option<FakeClock>,
) -> ConflictPreventionService {
    ConflictPreventionService::new(&ConflictPreventionDeps {
        base: base_deps(rec, ports),
        clock: clock.map(|c| Arc::new(c) as Arc<dyn TimerSource>),
    })
}

fn targets(list: &[&str]) -> PreventionOptions {
    PreventionOptions {
        targets: Some(pats(list)),
        ..PreventionOptions::default()
    }
}

#[test]
fn classifies_targets() {
    let (r, ports) = prevention();
    let rec = recorder();
    let s = prevention_service(&rec, Some(ports), None);
    let session = r.session();
    let rep = expect_ok(block(s.check(
        &session,
        &targets(&["ahead", "clash", "orphan", "feature", "main", "gone"]),
    )));
    assert_eq!(rep.source, oid(&r.oid("c")));
    assert!(rep.conflicted);
    let rows: Vec<(String, PreventionStatus, Vec<String>, Option<ErrorCode>)> = rep
        .targets
        .iter()
        .map(|t| (t.name.clone(), t.status, t.conflicts.clone(), t.error))
        .collect();
    assert_eq!(
        rows,
        [
            (
                "ahead".to_owned(),
                PreventionStatus::FastForward,
                vec![],
                None
            ),
            (
                "clash".to_owned(),
                PreventionStatus::Conflicts,
                vec!["c.txt".to_owned()],
                None
            ),
            (
                "orphan".to_owned(),
                PreventionStatus::Unrelated,
                vec![],
                None
            ),
            (
                "feature".to_owned(),
                PreventionStatus::Error,
                vec![],
                Some(ErrorCode::GitFailed)
            ),
        ]
    );
    let def = expect_ok(block(s.check(&session, &PreventionOptions::default())));
    assert_eq!(
        def.targets
            .iter()
            .map(|t| (t.ref_name.as_str(), t.status, t.error))
            .collect::<Vec<_>>(),
        [(
            "refs/remotes/origin/main",
            PreventionStatus::Error,
            Some(ErrorCode::GitFailed)
        )]
    );
    let few = expect_ok(block(s.check(
        &session,
        &PreventionOptions {
            max_targets: Some(1),
            ..targets(&["ahead", "clash"])
        },
    )));
    assert_eq!(few.targets.len(), 1);
    r.on_branch("feature", None);
    assert!(
        expect_ok(block(s.check(&session, &PreventionOptions::default())))
            .targets
            .is_empty()
    );
}

#[test]
fn returns_cancellation_unborn_head_and_missing_ports_as_errors() {
    let (r, ports) = prevention();
    let rec = recorder();
    let s = prevention_service(&rec, Some(ports.clone()), None);
    let session = r.session();
    let cancel = CancellationToken::new();
    cancel.cancel();
    expect_err(
        block(s.check(
            &session,
            &PreventionOptions {
                call: CallOptions::with_cancel(cancel),
                ..targets(&["clash"])
            },
        )),
        ErrorCode::Cancelled,
    );
    r.fail_next("log.isAncestor", fake_error(ErrorCode::Cancelled));
    expect_err(
        block(s.check(&session, &targets(&["clash"]))),
        ErrorCode::Cancelled,
    );
    r.fail_next("log.isAncestor", fake_error(ErrorCode::Io));
    let one = expect_ok(block(s.check(&session, &targets(&["clash"]))));
    assert_eq!(one.targets[0].status, PreventionStatus::Error);
    expect_err(
        block(s.check(&FakeRepo::new().session(), &PreventionOptions::default())),
        ErrorCode::PreconditionFailed,
    );
    expect_err(
        block(prevention_service(&rec, None, None).check(&session, &PreventionOptions::default())),
        ErrorCode::Unsupported,
    );
    r.fail_next("refs.list", fake_error(ErrorCode::Io));
    expect_err(
        block(s.check(&session, &PreventionOptions::default())),
        ErrorCode::Io,
    );
    r.fail_next("discovery.head", fake_error(ErrorCode::Io));
    expect_err(
        block(s.check(&session, &PreventionOptions::default())),
        ErrorCode::Io,
    );
}

#[test]
fn attach_checks_now_and_after_ref_changes_debounced_reporting_errors() {
    let (r, ports) = prevention();
    let clock = FakeClock::new();
    let rec = recorder();
    let s = prevention_service(&rec, Some(ports), Some(clock.clone()));
    let session = r.session();
    let reports: Arc<Mutex<Vec<PreventionReport>>> = Arc::default();
    let errors: Arc<Mutex<Vec<ErrorCode>>> = Arc::default();
    let (rs, es) = (Arc::clone(&reports), Arc::clone(&errors));
    let w = s.attach(
        &session,
        PreventionWatchOptions {
            targets: Some(pats(&["clash"])),
            debounce: Some(Duration::from_millis(100)),
            on_report: Arc::new(move |x| rs.lock().unwrap().push(x.clone())),
            on_error: Some(Arc::new(move |e| es.lock().unwrap().push(e.code()))),
        },
    );
    let watch_run = w.run(CancellationToken::new());
    let mut watch_run = std::pin::pin!(watch_run);
    assert!(pump(watch_run.as_mut()).is_pending());
    assert_eq!(reports.lock().unwrap().len(), 1);
    fire(&session, &[ChangeArea::Refs], RefreshCause::Watcher);
    fire(&session, &[ChangeArea::Refs], RefreshCause::Watcher);
    fire(&session, &[ChangeArea::Index], RefreshCause::Watcher);
    clock.advance(Duration::from_millis(99));
    assert!(pump(watch_run.as_mut()).is_pending());
    assert_eq!(reports.lock().unwrap().len(), 1);
    clock.advance(Duration::from_millis(1));
    assert!(pump(watch_run.as_mut()).is_pending());
    assert_eq!(reports.lock().unwrap().len(), 2);
    r.fail_next("refs.list", fake_error(ErrorCode::Io));
    fire(&session, &[ChangeArea::Head], RefreshCause::Watcher);
    clock.advance(Duration::from_millis(100));
    assert!(pump(watch_run.as_mut()).is_pending());
    assert_eq!(*errors.lock().unwrap(), [ErrorCode::Io]);
    w.release();
    w.release();
    assert!(pump(watch_run.as_mut()).is_ready());
    fire(&session, &[ChangeArea::Refs], RefreshCause::Watcher);
    clock.advance(Duration::from_millis(100));
    assert_eq!(reports.lock().unwrap().len(), 2);
}

#[test]
fn attach_without_a_clock_checks_immediately_a_listener_defect_is_logged() {
    let (r, ports) = prevention();
    let rec = recorder();
    let s = prevention_service(&rec, Some(ports), None);
    let session = r.session();
    let n = Arc::new(Mutex::new(0));
    let count = Arc::clone(&n);
    let _logs = r.logger.install();
    let w = s.attach(
        &session,
        PreventionWatchOptions {
            targets: Some(pats(&["clash"])),
            debounce: None,
            on_report: Arc::new(move |_| {
                *count.lock().unwrap() += 1;
                panic!("defect");
            }),
            on_error: None,
        },
    );
    let watch_run = w.run(CancellationToken::new());
    let mut watch_run = std::pin::pin!(watch_run);
    assert!(pump(watch_run.as_mut()).is_pending());
    assert_eq!(*n.lock().unwrap(), 1);
    fire(&session, &[ChangeArea::Refs], RefreshCause::Watcher);
    assert!(pump(watch_run.as_mut()).is_pending());
    assert_eq!(*n.lock().unwrap(), 2);
    assert!(
        !r.logger
            .find("conflict prevention listener threw")
            .is_empty()
    );
    w.release();
}

// --- GitflowService ---

#[test]
fn reads_config_defaults_and_the_prefixed_branches() {
    let r = linear();
    let rec = recorder();
    let s = GitflowService::new(&base_deps(&rec, None));
    let session = r.session();
    assert_eq!(expect_ok(block(s.config(&session, &none()))), None);
    assert!(expect_ok(block(s.branches(&session, &none()))).is_empty());
    let d = expect_ok(block(s.defaults(&session, &none())));
    assert_eq!((d.main.as_str(), d.develop.as_str()), ("main", "develop"));
    for (k, v) in [
        ("gitflow.branch.master", "main"),
        ("gitflow.branch.develop", "develop"),
        ("gitflow.prefix.feature", "f"),
        ("gitflow.prefix.bugfix", "fix/"),
        ("gitflow.prefix.support", ""),
    ] {
        r.config_local(k, v);
    }
    r.set_ref("refs/heads/fix/one", "a");
    r.set_ref("refs/heads/foo", "a");
    r.set_ref("refs/heads/release/1.0", "a");
    let branch = |kind, name: &str, r: &str| GitflowBranch {
        kind,
        name: name.to_owned(),
        ref_name: r.to_owned(),
    };
    assert_eq!(
        expect_ok(block(s.branches(&session, &none()))),
        [
            branch(GitflowKind::Feature, "eature", "refs/heads/feature"),
            branch(GitflowKind::Bugfix, "one", "refs/heads/fix/one"),
            branch(GitflowKind::Feature, "oo", "refs/heads/foo"),
            branch(GitflowKind::Release, "1.0", "refs/heads/release/1.0"),
        ]
    );
    let defaults = expect_ok(block(s.defaults(&session, &none())));
    expect_ok(block(s.init(&session, &defaults, &run())));
    expect_ok(block(s.start(
        &session,
        GitflowKind::Feature,
        "x",
        None,
        &run(),
    )));
    expect_ok(block(s.start(
        &session,
        GitflowKind::Hotfix,
        "y",
        Some("main"),
        &run(),
    )));
    expect_ok(block(s.finish(
        &session,
        GitflowKind::Release,
        "1.0",
        &GitflowFinishOptions::default(),
    )));
    expect_ok(block(s.finish(
        &session,
        GitflowKind::Feature,
        "x",
        &GitflowFinishOptions {
            tag_message: Some("t".to_owned()),
            keep_branch: true,
            rebase: true,
            run: run(),
        },
    )));
    let runs = rec.runs();
    assert_eq!(
        runs.iter().map(|(t, _)| t.as_str()).collect::<Vec<_>>(),
        [
            "gitflow.init",
            "gitflow.start",
            "gitflow.start",
            "gitflow.finish",
            "gitflow.finish"
        ]
    );
    assert_eq!(
        runs[2].1,
        json!({ "kind": "hotfix", "name": "y", "base": "main" })
    );
    assert_eq!(
        runs[3].1,
        json!({ "kind": "release", "name": "1.0", "keepBranch": false, "rebase": false })
    );
    assert_eq!(
        runs[4].1,
        json!({ "kind": "feature", "name": "x", "tagMessage": "t", "keepBranch": true, "rebase": true })
    );
}

#[test]
fn defaults_to_master_or_the_checked_out_branch_when_main_does_not_exist() {
    let rec = recorder();
    let s = GitflowService::new(&base_deps(&rec, None));
    let r = FakeRepo::new();
    r.commit("a", &[]);
    r.set_ref("refs/heads/master", "a");
    r.m().refs.remove("refs/heads/main");
    r.on_branch("master", None);
    let session = r.session();
    assert_eq!(
        expect_ok(block(s.defaults(&session, &none()))).main,
        "master"
    );
    r.set_ref("refs/heads/develop", "a");
    r.m().refs.remove("refs/heads/master");
    r.on_branch("develop", None);
    let d = expect_ok(block(s.defaults(&session, &none())));
    assert_eq!((d.main.as_str(), d.develop.as_str()), ("develop", "dev"));
    r.detach("a");
    assert_eq!(expect_ok(block(s.defaults(&session, &none()))).main, "main");
    r.fail_next("refs.list", fake_error(ErrorCode::Io));
    expect_err(block(s.defaults(&session, &none())), ErrorCode::Io);
    r.fail_next("discovery.head", fake_error(ErrorCode::Io));
    expect_err(block(s.defaults(&session, &none())), ErrorCode::Io);
    r.fail_next("config.list", fake_error(ErrorCode::Io));
    expect_err(block(s.branches(&session, &none())), ErrorCode::Io);
}

// --- createRewriteServices ---

#[test]
fn wires_every_service() {
    let rec = recorder();
    let all = create_rewrite_services(&RewriteServicesDeps {
        executor: Arc::clone(&rec.executor),
        journal: Arc::clone(&rec.journal),
        ports: Some(fake_ports().into()),
        fs: Some(Arc::new(InMemoryFileSystem::new())),
        clock: Some(Arc::new(FakeClock::new())),
    });
    // TS lists the nine keys of the record; the struct has exactly these fields.
    let crate::rewrite_services::RewriteServices {
        merge: _,
        squash_merge: _,
        rebase: _,
        cherry_pick: _,
        conflicts: _,
        operation_state: _,
        conflict_prevention: _,
        gitflow: _,
        undo: _,
    } = all;
    let bare = create_rewrite_services(&RewriteServicesDeps {
        executor: Arc::clone(&rec.executor),
        journal: Arc::clone(&rec.journal),
        ports: None,
        fs: None,
        clock: None,
    });
    assert!(format!("{bare:?}").contains("RewriteServices"));
}
