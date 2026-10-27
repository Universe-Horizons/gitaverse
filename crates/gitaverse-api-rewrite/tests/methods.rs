//! Port of `src/methods.test.ts`: unit tests of the rewrite method group over fake services
//! (argument mapping of every method, session resolution, operation ids, cancellation, DTO
//! shapes, plan handling and the banner events).
//!
//! The fakes record each call's options with every field (absent ones `null`, flags `false`),
//! so TS `not.toHaveProperty('x')` is `x` being `null` or `false` here.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::too_many_lines,
    reason = "test code"
)]

mod support;

use std::sync::{Arc, Mutex};

use gitaverse_api::{ApiCallOptions, Method, Payload, RepoIdParams};
use gitaverse_api_rewrite::events::OperationChanged;
use gitaverse_api_rewrite::methods::{
    CherryPickPlan, CherryPickRun, CherryPickRunPlan, ConflictsLaunchTool, ConflictsList,
    ConflictsMarkResolved, ConflictsParse, ConflictsResolve, ConflictsStages, ConflictsTakeSide,
    MergeAnalyze, MergeFastForward, MergeRun, MergeSquash, MergeSquashMessage, OperationAbort,
    OperationContinue, OperationSkip, OperationState, RebaseDrop, RebaseParseTodo, RebasePlan,
    RebaseReword, RebaseRun, RebaseTodo,
};
use gitaverse_api_rewrite::{
    CherryPickPlanParams, CherryPickRunParams, CherryPickRunPlanParams, ConflictsLaunchToolParams,
    ConflictsMarkResolvedParams, ConflictsParseParams, ConflictsResolveParams,
    ConflictsStagesParams, ConflictsTakeSideParams, MergeAnalyzeParams, MergeFastForwardParams,
    MergeRunParams, MergeSquashMessageParams, MergeSquashParams, MergeToolParam,
    OperationChangedPayload, PlanCommitDto, PlanEntryDto, RebaseDropParams, RebaseMergesParam,
    RebaseParseTodoParams, RebasePlanParams, RebaseRangeDto, RebaseRewordParams, RebaseRunParams,
    RebaseTodoParams, ResolutionParam, SequencerParams,
};
use gitaverse_application::OperationKind;
use gitaverse_domain::RepoId;
use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_ports::{ConflictSide, FastForwardMode};
use serde_json::{Value, json};
use support::fake_services::{Call, no_banner, rebase_banner};
use support::unit_rig::{UnitRig, boot_unit};
use support::{assert_matches, code, eventually, must, oid, run, to_json};

fn o() -> ApiCallOptions {
    ApiCallOptions::default()
}

/// Calls of the services, the banner watch (started with the server) aside.
fn service_calls(rig: &UnitRig) -> Vec<Call> {
    rig.fake
        .calls()
        .into_iter()
        .filter(|c| c.method != "operation.watch")
        .collect()
}

fn pick(c: char) -> PlanEntryDto {
    PlanEntryDto::Pick(PlanCommitDto::new(oid(c)))
}

fn squash(c: char) -> PlanEntryDto {
    PlanEntryDto::Squash(PlanCommitDto::new(oid(c)))
}

// --- merge ------------------------------------------------------------------------------------

#[test]
fn merge_run_passes_source_and_options_defaults_omitted_and_maps_the_outcome() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        let r = must(
            rig.client
                .call::<MergeRun>(MergeRunParams::new(&rig.repo_id, "topic"), &o())
                .await,
        );
        assert_matches(
            &to_json(&r),
            &json!({
                "opId": "op-1",
                "journalEntryId": "j-1",
                "value": { "status": "completed", "pre": { "ref": "refs/heads/main" } },
            }),
        );
        let c = &rig.fake.calls_to("merge.merge")[0];
        assert_eq!(c.session, rig.repo_id);
        assert_eq!(c.args[0], "topic");
        let opts = rig.fake.options_of("merge.merge", 0);
        assert_eq!(opts["ff"], Value::Null);
        assert_eq!(opts["message"], Value::Null);
        assert_eq!(opts["noVerify"], false);
        must(
            rig.client
                .call::<MergeRun>(
                    MergeRunParams {
                        ff: Some(FastForwardMode::No),
                        message: Some("msg\r\nbody".into()),
                        allow_unrelated_histories: Some(true),
                        no_verify: Some(true),
                        ..MergeRunParams::new(&rig.repo_id, "topic")
                    },
                    &o(),
                )
                .await,
        );
        assert_matches(
            &rig.fake.options_of("merge.merge", 1),
            &json!({
                "ff": "no",
                "message": "msg\r\nbody",
                "allowUnrelatedHistories": true,
                "noVerify": true,
            }),
        );
        rig.dispose().await;
    });
}

#[test]
fn the_operation_id_of_a_request_is_its_correlation_id() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        let opts = ApiCallOptions {
            correlation_id: Some("corr-7".into()),
            ..o()
        };
        must(
            rig.client
                .call::<MergeRun>(MergeRunParams::new(&rig.repo_id, "t"), &opts)
                .await,
        );
        let got = rig.fake.options_of("merge.merge", 0);
        assert_eq!(got["opId"], "corr-7");
        assert_eq!(got["correlationId"], "corr-7");
        rig.dispose().await;
    });
}

#[test]
fn merge_fast_forward_passes_target_and_branch() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        let ff = |target: &str, branch: Option<&str>| MergeFastForwardParams {
            repo_id: rig.repo_id.clone(),
            target: target.into(),
            branch: branch.map(Into::into),
        };
        must(
            rig.client
                .call::<MergeFastForward>(ff("origin/main", None), &o())
                .await,
        );
        assert_eq!(
            rig.fake.calls_to("merge.fastForward")[0].args[0],
            "origin/main"
        );
        assert_eq!(
            rig.fake.options_of("merge.fastForward", 0)["branch"],
            Value::Null
        );
        must(
            rig.client
                .call::<MergeFastForward>(ff("x", Some("dev")), &o())
                .await,
        );
        assert_eq!(rig.fake.options_of("merge.fastForward", 1)["branch"], "dev");
        rig.dispose().await;
    });
}

#[test]
fn merge_squash_and_merge_squash_message() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        let r = must(
            rig.client
                .call::<MergeSquash>(
                    MergeSquashParams {
                        repo_id: rig.repo_id.clone(),
                        source: "topic".into(),
                        allow_unrelated_histories: Some(true),
                    },
                    &o(),
                )
                .await,
        );
        assert_matches(&to_json(&r), &json!({ "value": { "status": "squashed" } }));
        assert_eq!(
            rig.fake.options_of("squash.squash", 0)["allowUnrelatedHistories"],
            true
        );
        let msg = must(
            rig.client
                .call::<MergeSquashMessage>(
                    MergeSquashMessageParams {
                        repo_id: rig.repo_id.clone(),
                        source: "topic".into(),
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(
            to_json(&msg),
            json!({ "message": "Squashed merge of topic\n" })
        );
        assert_eq!(
            rig.fake.calls_to("squash.suggestedMessage")[0].args[0],
            "topic"
        );
        rig.dispose().await;
    });
}

#[test]
fn merge_analyze_maps_the_preview_and_passes_ours() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        let r = must(
            rig.client
                .call::<MergeAnalyze>(
                    MergeAnalyzeParams {
                        repo_id: rig.repo_id.clone(),
                        source: "topic".into(),
                        ours: Some("dev".into()),
                    },
                    &o(),
                )
                .await,
        );
        assert_matches(
            &to_json(&r),
            &json!({
                "upToDate": false,
                "fastForward": false,
                "mergeBase": oid('c'),
                "preview": { "clean": false, "conflicts": [{ "path": "a.txt" }] },
            }),
        );
        assert_eq!(rig.fake.options_of("merge.analyze", 0)["ours"], "dev");
        rig.dispose().await;
    });
}

// --- rebase -----------------------------------------------------------------------------------

#[test]
fn rebase_plan_maps_the_plan_and_passes_range_and_limit() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        let r = must(
            rig.client
                .call::<RebasePlan>(
                    RebasePlanParams {
                        repo_id: rig.repo_id.clone(),
                        range: RebaseRangeDto::upstream("main"),
                        limit: Some(50),
                    },
                    &o(),
                )
                .await,
        );
        assert_matches(
            &to_json(&r),
            &json!({
                "plain": true,
                "range": { "upstream": "main" },
                "entries": [
                    { "action": "pick", "oid": oid('1'), "subject": "one" },
                    { "action": "pick", "oid": oid('2'), "subject": "two" },
                ],
            }),
        );
        assert_eq!(
            r.todo,
            format!("pick {} one\npick {} two\n", oid('1'), oid('2'))
        );
        assert_eq!(
            rig.fake.calls_to("rebase.plan")[0].args[0],
            json!({ "upstream": "main" })
        );
        assert_eq!(rig.fake.options_of("rebase.plan", 0)["limit"], 50);
        rig.dispose().await;
    });
}

#[test]
fn rebase_todo_validates_and_renders_an_invalid_plan_is_invalid_argument() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        let todo = |entries: Vec<PlanEntryDto>| RebaseTodoParams {
            entries,
            range: None,
        };
        let good = must(
            rig.client
                .call::<RebaseTodo>(todo(vec![pick('1'), squash('2')]), &o())
                .await,
        );
        assert_eq!(
            good.todo,
            format!("pick {}\nsquash {}\n", oid('1'), oid('2'))
        );
        assert!(!good.plain);
        let bad = rig
            .client
            .call::<RebaseTodo>(todo(vec![squash('2')]), &o())
            .await;
        assert_eq!(code(bad), "InvalidArgument");
        let empty = rig.client.call::<RebaseTodo>(todo(Vec::new()), &o()).await;
        assert_eq!(code(empty), "InvalidArgument");
        rig.dispose().await;
    });
}

#[test]
fn rebase_parse_todo_reads_git_syntax_crlf_and_message_comments_errors_name_a_line() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        let text = format!(
            "p {} one\r\nr {} two\r\n# gitaverse message: \"new\\nmsg\"\r\nx make\r\n",
            oid('1'),
            oid('2')
        );
        let r = must(
            rig.client
                .call::<RebaseParseTodo>(
                    RebaseParseTodoParams {
                        text,
                        range: Some(RebaseRangeDto::upstream("m")),
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(
            to_json(&r.entries),
            json!([
                { "action": "pick", "oid": oid('1'), "subject": "one" },
                { "action": "reword", "oid": oid('2'), "subject": "two", "message": "new\nmsg" },
                { "action": "exec", "command": "make" },
            ])
        );
        assert_eq!(to_json(&r.range), json!({ "upstream": "m" }));
        let parse = |text: &str| RebaseParseTodoParams {
            text: text.into(),
            range: None,
        };
        let bad = rig
            .client
            .call::<RebaseParseTodo>(parse("bogus"), &o())
            .await;
        assert_eq!(code(bad), "InvalidArgument");
        let abbrev = rig
            .client
            .call::<RebaseParseTodo>(parse("pick abc1234 x"), &o())
            .await;
        assert_eq!(code(abbrev), "InvalidArgument");
        rig.dispose().await;
    });
}

#[test]
fn rebase_run_without_a_plan_is_a_plain_rebase_of_the_range_with_options() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        must(
            rig.client
                .call::<RebaseRun>(
                    RebaseRunParams {
                        rebase_merges: Some(RebaseMergesParam::RebaseCousins),
                        autostash: Some(false),
                        update_refs: Some(true),
                        ..RebaseRunParams::of_range(
                            &rig.repo_id,
                            RebaseRangeDto {
                                onto: Some("dev".into()),
                                ..RebaseRangeDto::upstream("main")
                            },
                        )
                    },
                    &o(),
                )
                .await,
        );
        assert!(rig.fake.calls_to("rebase.run").is_empty());
        assert_eq!(
            rig.fake.calls_to("rebase.rebase")[0].args[0],
            json!({ "upstream": "main", "onto": "dev" })
        );
        assert_matches(
            &rig.fake.options_of("rebase.rebase", 0),
            &json!({ "rebaseMerges": "rebase-cousins", "autostash": false, "updateRefs": true }),
        );
        rig.dispose().await;
    });
}

#[test]
fn rebase_run_without_plan_or_range_is_invalid_argument_and_runs_nothing() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        let r = rig
            .client
            .call::<RebaseRun>(
                RebaseRunParams {
                    range: None,
                    ..RebaseRunParams::of_range(&rig.repo_id, RebaseRangeDto::default())
                },
                &o(),
            )
            .await;
        assert_eq!(code(r), "InvalidArgument");
        assert!(
            rig.fake
                .calls()
                .iter()
                .all(|c| !c.method.starts_with("rebase."))
        );
        rig.dispose().await;
    });
}

#[test]
fn rebase_run_with_a_plan_runs_exactly_that_plan() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        let entries = vec![
            pick('1'),
            PlanEntryDto::Reword(PlanCommitDto {
                message: Some("better".into()),
                ..PlanCommitDto::new(oid('2'))
            }),
        ];
        must(
            rig.client
                .call::<RebaseRun>(
                    RebaseRunParams {
                        plan: Some(entries.clone()),
                        ..RebaseRunParams::of_range(&rig.repo_id, RebaseRangeDto::upstream("main"))
                    },
                    &o(),
                )
                .await,
        );
        let plan = &rig.fake.calls_to("rebase.run")[0].args[0];
        assert_eq!(plan["entries"], to_json(&entries));
        assert_eq!(plan["range"], json!({ "upstream": "main" }));
        assert_eq!(plan["plain"], false);
        assert!(rig.fake.calls_to("rebase.rebase").is_empty());
        rig.dispose().await;
    });
}

#[test]
fn an_invalid_plan_is_refused_by_the_service_error_which_passes_through() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        rig.fake.fail_next("rebase.run", ErrorCode::InvalidArgument);
        let r = rig
            .client
            .call::<RebaseRun>(
                RebaseRunParams {
                    plan: Some(vec![PlanEntryDto::Break {}]),
                    ..RebaseRunParams::of_range(&rig.repo_id, RebaseRangeDto::upstream("m"))
                },
                &o(),
            )
            .await;
        assert_eq!(code(r), "InvalidArgument");
        rig.dispose().await;
    });
}

#[test]
fn rebase_reword_and_rebase_drop() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        must(
            rig.client
                .call::<RebaseReword>(
                    RebaseRewordParams {
                        repo_id: rig.repo_id.clone(),
                        oid: oid('1'),
                        message: "new".into(),
                        autostash: Some(true),
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(
            rig.fake.calls_to("rebase.reword")[0].args,
            vec![json!(oid('1')), json!("new")]
        );
        assert_eq!(rig.fake.options_of("rebase.reword", 0)["autostash"], true);
        must(
            rig.client
                .call::<RebaseDrop>(
                    RebaseDropParams {
                        repo_id: rig.repo_id.clone(),
                        oids: vec![oid('1'), oid('2')],
                        autostash: None,
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(
            rig.fake.calls_to("rebase.drop")[0].args[0],
            json!([oid('1'), oid('2')])
        );
        assert_eq!(
            rig.fake.options_of("rebase.drop", 0)["autostash"],
            Value::Null
        );
        rig.dispose().await;
    });
}

// --- cherry-pick ------------------------------------------------------------------------------

#[test]
fn cherry_pick_run_passes_oids_and_flags_and_maps_picked() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        let r = must(
            rig.client
                .call::<CherryPickRun>(
                    CherryPickRunParams {
                        mainline: Some(1),
                        no_commit: Some(true),
                        record_origin: Some(true),
                        allow_empty: Some(false),
                        keep_redundant: Some(true),
                        ..CherryPickRunParams::new(&rig.repo_id, vec![oid('1'), "topic~2".into()])
                    },
                    &o(),
                )
                .await,
        );
        assert_matches(
            &to_json(&r),
            &json!({ "value": { "picked": 1, "status": "completed" } }),
        );
        assert_eq!(
            rig.fake.calls_to("cherryPick.pick")[0].args[0],
            json!([oid('1'), "topic~2"])
        );
        assert_matches(
            &rig.fake.options_of("cherryPick.pick", 0),
            &json!({
                "mainline": 1,
                "noCommit": true,
                "recordOrigin": true,
                "allowEmpty": false,
                "keepRedundant": true,
            }),
        );
        rig.dispose().await;
    });
}

#[test]
fn cherry_pick_plan_and_run_plan() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        let p = must(
            rig.client
                .call::<CherryPickPlan>(
                    CherryPickPlanParams {
                        repo_id: rig.repo_id.clone(),
                        oids: vec![oid('1'), oid('2')],
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(p.entries.len(), 2);
        assert_eq!(
            rig.fake.calls_to("cherryPick.plan")[0].args[0],
            json!([oid('1'), oid('2')])
        );
        must(
            rig.client
                .call::<CherryPickRunPlan>(
                    CherryPickRunPlanParams {
                        repo_id: rig.repo_id.clone(),
                        plan: vec![pick('1'), squash('2')],
                        autostash: Some(true),
                    },
                    &o(),
                )
                .await,
        );
        let plan = &rig.fake.calls_to("cherryPick.runPlan")[0].args[0];
        let actions: Vec<&Value> = plan["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|e| &e["action"])
            .collect();
        assert_eq!(actions, [&json!("pick"), &json!("squash")]);
        assert_eq!(
            rig.fake.options_of("cherryPick.runPlan", 0)["autostash"],
            true
        );
        rig.dispose().await;
    });
}

// --- operation --------------------------------------------------------------------------------

#[test]
fn operation_state_maps_the_banner() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        let r = must(
            rig.client
                .call::<OperationState>(
                    RepoIdParams {
                        repo_id: rig.repo_id.clone(),
                    },
                    &o(),
                )
                .await,
        );
        assert_matches(
            &to_json(&r),
            &json!({
                "kind": "rebase",
                "progress": { "current": 1, "total": 3 },
                "sides": { "ours": "main", "theirs": "topic" },
                "actions": { "continue": false, "skip": true, "abort": true },
            }),
        );
        rig.dispose().await;
    });
}

async fn passes_the_expected_kind<M>(spawn: &gitaverse_api::Spawner, fake: &str, value: Value)
where
    M: Method<Params = SequencerParams>,
{
    let rig = boot_unit(spawn).await;
    let r = must(
        rig.client
            .call::<M>(
                SequencerParams::expecting(&rig.repo_id, OperationKind::Rebase),
                &o(),
            )
            .await,
    );
    assert_matches(&to_json(&r)["value"], &value);
    assert_eq!(rig.fake.options_of(fake, 0)["expect"], "rebase");
    must(
        rig.client
            .call::<M>(SequencerParams::new(&rig.repo_id), &o())
            .await,
    );
    assert_eq!(rig.fake.options_of(fake, 1)["expect"], Value::Null);
    rig.dispose().await;
}

#[test]
fn operation_methods_pass_the_expected_kind() {
    // TS it.each: 3 rows.
    run(|spawn| async move {
        passes_the_expected_kind::<OperationContinue>(
            &spawn,
            "operation.continue",
            json!({ "status": "completed" }),
        )
        .await;
        passes_the_expected_kind::<OperationSkip>(
            &spawn,
            "operation.skip",
            json!({ "status": "upToDate", "head": null }),
        )
        .await;
        passes_the_expected_kind::<OperationAbort>(
            &spawn,
            "operation.abort",
            json!({ "aborted": "rebase" }),
        )
        .await;
    });
}

#[test]
fn a_stale_like_service_refusal_reaches_the_client_with_its_code() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        rig.fake
            .fail_next("operation.continue", ErrorCode::Conflict);
        let r = rig
            .client
            .call::<OperationContinue>(
                SequencerParams::expecting(&rig.repo_id, OperationKind::Merge),
                &o(),
            )
            .await;
        assert_eq!(code(r), "Conflict");
        rig.dispose().await;
    });
}

// --- conflicts --------------------------------------------------------------------------------

#[test]
fn conflicts_list_maps_entries_and_sides() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        let r = must(
            rig.client
                .call::<ConflictsList>(
                    RepoIdParams {
                        repo_id: rig.repo_id.clone(),
                    },
                    &o(),
                )
                .await,
        );
        assert_matches(
            &to_json(&r),
            &json!({
                "operation": { "kind": "merge" },
                "sides": { "ours": "main", "theirs": "topic" },
                "entries": [{ "path": "a.txt", "kind": "bothModified", "ours": { "mode": "100644" } }],
            }),
        );
        rig.dispose().await;
    });
}

#[test]
fn conflicts_stages_passes_path_and_max_bytes_and_maps_the_stage_texts() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        let r = must(
            rig.client
                .call::<ConflictsStages>(
                    ConflictsStagesParams {
                        repo_id: rig.repo_id.clone(),
                        path: "a.txt".into(),
                        max_bytes: Some(1024),
                    },
                    &o(),
                )
                .await,
        );
        assert_matches(
            &to_json(&r),
            &json!({
                "base": { "text": "base\n" },
                "ours": { "text": "ours\n" },
                "theirs": { "text": "theirs\n" },
            }),
        );
        assert_eq!(rig.fake.calls_to("conflicts.stages")[0].args[0], "a.txt");
        assert_eq!(rig.fake.options_of("conflicts.stages", 0)["maxBytes"], 1024);
        rig.dispose().await;
    });
}

#[test]
fn conflicts_parse_maps_segments_markers_style_and_labels() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        let r = to_json(&must(
            rig.client
                .call::<ConflictsParse>(
                    ConflictsParseParams {
                        repo_id: rig.repo_id.clone(),
                        path: "a.txt".into(),
                    },
                    &o(),
                )
                .await,
        ));
        assert_matches(
            &r,
            &json!({ "path": "a.txt", "style": "diff3", "eol": "lf", "markerSize": 7 }),
        );
        let kinds: Vec<&Value> = r["segments"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| &s["kind"])
            .collect();
        assert_eq!(kinds, [&json!("context"), &json!("conflict")]);
        assert_matches(
            &r["sides"],
            &json!({ "ours": { "display": "main" }, "theirs": { "display": "topic" } }),
        );
        rig.dispose().await;
    });
}

#[test]
fn take_side_resolve_and_mark_resolved_map_their_arguments() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        must(
            rig.client
                .call::<ConflictsTakeSide>(
                    ConflictsTakeSideParams {
                        repo_id: rig.repo_id.clone(),
                        paths: vec!["a.txt".into(), "b.txt".into()],
                        side: ConflictSide::Theirs,
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(
            rig.fake.calls_to("conflicts.takeSide")[0].args,
            vec![json!(["a.txt", "b.txt"]), json!("theirs")]
        );
        let resolve = |resolution| ConflictsResolveParams {
            repo_id: rig.repo_id.clone(),
            path: "a.txt".into(),
            resolution,
        };
        must(
            rig.client
                .call::<ConflictsResolve>(
                    resolve(ResolutionParam::Text {
                        text: "x\r\n".into(),
                    }),
                    &o(),
                )
                .await,
        );
        assert_eq!(
            rig.fake.calls_to("conflicts.resolve")[0].args,
            vec![json!("a.txt"), json!({ "kind": "text", "text": "x\r\n" })]
        );
        must(
            rig.client
                .call::<ConflictsResolve>(resolve(ResolutionParam::Delete {}), &o())
                .await,
        );
        must(
            rig.client
                .call::<ConflictsMarkResolved>(
                    ConflictsMarkResolvedParams {
                        repo_id: rig.repo_id.clone(),
                        paths: vec!["a.txt".into()],
                    },
                    &o(),
                )
                .await,
        );
        assert_eq!(
            rig.fake.calls_to("conflicts.markResolved")[0].args[0],
            json!(["a.txt"])
        );
        assert!(rig.fake.options_of("conflicts.markResolved", 0)["opId"].is_string());
        rig.dispose().await;
    });
}

fn launch(
    repo_id: &str,
    path: &str,
    args: &[&str],
    trust: Option<bool>,
) -> ConflictsLaunchToolParams {
    ConflictsLaunchToolParams {
        repo_id: repo_id.into(),
        path: path.into(),
        tool: MergeToolParam {
            executable: "meld".into(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            trust_exit_code: trust,
        },
    }
}

#[test]
fn launch_tool_passes_the_tool_and_maps_the_result() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        let r = must(
            rig.client
                .call::<ConflictsLaunchTool>(
                    launch(&rig.repo_id, "a.txt", &["$LOCAL", "$MERGED"], Some(true)),
                    &o(),
                )
                .await,
        );
        assert_eq!(to_json(&r), json!({ "exitCode": 0, "resolved": true }));
        assert_eq!(
            rig.fake.calls_to("conflicts.launchTool")[0].args,
            vec![
                json!("a.txt"),
                json!({ "executable": "meld", "args": ["$LOCAL", "$MERGED"], "trustExitCode": true }),
            ]
        );
        rig.dispose().await;
    });
}

#[test]
fn launch_tool_omits_trust_exit_code_when_absent() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        must(
            rig.client
                .call::<ConflictsLaunchTool>(launch(&rig.repo_id, "a", &[], None), &o())
                .await,
        );
        // The service's command has a plain flag: absent is `false`.
        assert_eq!(
            rig.fake.calls_to("conflicts.launchTool")[0].args[1],
            json!({ "executable": "meld", "args": [], "trustExitCode": false })
        );
        rig.dispose().await;
    });
}

// --- sessions and errors ----------------------------------------------------------------------

fn repo_methods() -> Vec<(&'static str, Value)> {
    let oid1 = oid('1');
    vec![
        ("merge.run", json!({ "source": "t" })),
        ("merge.fastForward", json!({ "target": "t" })),
        ("merge.squash", json!({ "source": "t" })),
        ("merge.squashMessage", json!({ "source": "t" })),
        ("merge.analyze", json!({ "source": "t" })),
        ("rebase.plan", json!({ "range": { "upstream": "m" } })),
        ("rebase.run", json!({ "range": { "upstream": "m" } })),
        ("rebase.reword", json!({ "oid": oid1, "message": "m" })),
        ("rebase.drop", json!({ "oids": [oid1] })),
        ("cherryPick.run", json!({ "oids": [oid1] })),
        ("cherryPick.plan", json!({ "oids": [oid1] })),
        (
            "cherryPick.runPlan",
            json!({ "plan": [{ "action": "pick", "oid": oid1 }] }),
        ),
        ("operation.state", json!({})),
        ("operation.continue", json!({})),
        ("operation.skip", json!({})),
        ("operation.abort", json!({})),
        ("conflicts.list", json!({})),
        ("conflicts.stages", json!({ "path": "a" })),
        ("conflicts.parse", json!({ "path": "a" })),
        (
            "conflicts.takeSide",
            json!({ "paths": ["a"], "side": "ours" }),
        ),
        (
            "conflicts.resolve",
            json!({ "path": "a", "resolution": { "kind": "ours" } }),
        ),
        ("conflicts.markResolved", json!({ "paths": ["a"] })),
        (
            "conflicts.launchTool",
            json!({ "path": "a", "tool": { "executable": "meld", "args": [] } }),
        ),
    ]
}

#[test]
fn methods_on_a_repository_that_is_not_open_are_not_found_and_call_no_service() {
    // TS it.each: 23 rows, each on a fresh rig.
    run(|spawn| async move {
        let rows = repo_methods();
        assert_eq!(rows.len(), 23);
        for (method, params) in rows {
            let rig = boot_unit(&spawn).await;
            let mut params = params;
            params["repoId"] = json!("r-999");
            let r = rig
                .client
                .call_payload(method, Payload::Json(params), &o())
                .await;
            assert_eq!(code(r), "NotFound", "{method}");
            assert!(service_calls(&rig).is_empty(), "{method}");
            rig.dispose().await;
        }
    });
}

#[test]
fn service_errors_pass_through_with_their_code() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        rig.fake.fail_next("merge.merge", ErrorCode::Conflict);
        let r = rig
            .client
            .call::<MergeRun>(MergeRunParams::new(&rig.repo_id, "t"), &o())
            .await;
        assert_eq!(code(r), "Conflict");
        rig.fake.fail_next("conflicts.list", ErrorCode::NotFound);
        let r = rig
            .client
            .call::<ConflictsList>(
                RepoIdParams {
                    repo_id: rig.repo_id.clone(),
                },
                &o(),
            )
            .await;
        assert_eq!(code(r), "NotFound");
        rig.fake
            .fail_next("rebase.plan", ErrorCode::InvalidArgument);
        let r = rig
            .client
            .call::<RebasePlan>(
                RebasePlanParams {
                    repo_id: rig.repo_id.clone(),
                    range: RebaseRangeDto::upstream("x"),
                    limit: None,
                },
                &o(),
            )
            .await;
        assert_eq!(code(r), "InvalidArgument");
        rig.dispose().await;
    });
}

#[test]
fn invalid_params_never_reach_a_service() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        let r = rig
            .client
            .call::<MergeRun>(
                MergeRunParams::new(&rig.repo_id, "--upload-pack=evil"),
                &o(),
            )
            .await;
        assert_eq!(code(r), "InvalidArgument");
        let r = rig
            .client
            .call::<ConflictsMarkResolved>(
                ConflictsMarkResolvedParams {
                    repo_id: rig.repo_id.clone(),
                    paths: Vec::new(),
                },
                &o(),
            )
            .await;
        assert_eq!(code(r), "InvalidArgument");
        assert!(service_calls(&rig).is_empty());
        rig.dispose().await;
    });
}

#[test]
fn cancelling_the_request_aborts_the_signal_the_service_got() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        let release = rig.fake.hold("merge.merge");
        let pending = rig.client.call::<MergeRun>(
            MergeRunParams::new(&rig.repo_id, "t"),
            &ApiCallOptions {
                request_id: Some("req-1".into()),
                ..o()
            },
        );
        eventually(|| rig.fake.calls_to("merge.merge").len() == 1).await;
        let signal = rig.fake.calls_to("merge.merge")[0].cancel.clone().unwrap();
        assert!(!signal.is_cancelled());
        rig.client.cancel("req-1");
        eventually(|| signal.is_cancelled()).await;
        release.resolve(());
        assert_eq!(code(pending.await), "Cancelled");
        rig.dispose().await;
    });
}

// --- operation.changed events -----------------------------------------------------------------

#[test]
fn the_first_banner_is_not_sent_when_nothing_is_in_progress() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        eventually(|| rig.fake.watching() == 1).await;
        assert_eq!(rig.events(), Vec::new());
        rig.dispose().await;
    });
}

#[test]
fn banner_changes_reach_the_client_scoped_to_the_repository_the_end_included() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        eventually(|| rig.fake.watching() == 1).await;
        rig.fake.push_banner(None, &rebase_banner());
        eventually(|| rig.events().len() == 1).await;
        let first = to_json(&rig.events()[0]);
        assert_matches(
            &first,
            &json!({
                "repoId": rig.repo_id,
                "banner": { "kind": "rebase", "actions": { "skip": true } },
            }),
        );
        rig.fake.push_banner(None, &no_banner());
        eventually(|| rig.events().len() == 2).await;
        assert_matches(
            &to_json(&rig.events()[1]),
            &json!({ "banner": { "kind": "none" } }),
        );
        rig.dispose().await;
    });
}

#[test]
fn a_connection_that_did_not_open_the_repository_gets_nothing() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        let other = rig.connect();
        let seen: Arc<Mutex<Vec<OperationChangedPayload>>> = Arc::default();
        let into = Arc::clone(&seen);
        let _sub = other.on::<OperationChanged>(move |p| into.lock().unwrap().push(p.clone()));
        eventually(|| rig.fake.watching() == 1).await;
        rig.fake.push_banner(None, &rebase_banner());
        eventually(|| rig.events().len() == 1).await;
        support::flush().await;
        assert!(seen.lock().unwrap().is_empty());
        rig.dispose().await;
    });
}

#[test]
fn closing_the_repository_stops_its_watch_disposing_the_server_stops_every_watch() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        eventually(|| rig.fake.watching() == 1).await;
        let id = RepoId::parse(&rig.repo_id).unwrap();
        rig.session
            .registry
            .close(&id, &CallOptions::default())
            .await;
        eventually(|| rig.fake.watching() == 0).await;
        rig.dispose().await;
    });
}

#[test]
fn the_watch_is_released_when_the_server_is_disposed() {
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        eventually(|| rig.fake.watching() == 1).await;
        rig.server.dispose().await;
        assert_eq!(rig.fake.watching(), 0);
        rig.dispose().await;
    });
}

#[test]
fn every_method_refuses_non_objects() {
    // zod `z.object` refuses every non-object; serde alone would read `["r-1", "main"]` as
    // `{ repoId, ... }` positionally (the strict decoding of the server refuses it).
    run(|spawn| async move {
        let rig = boot_unit(&spawn).await;
        for name in gitaverse_api_rewrite::REWRITE_METHOD_NAMES {
            for bad in [
                json!(null),
                json!("x"),
                json!(3),
                json!(true),
                json!([]),
                json!([rig.repo_id.clone()]),
                json!([rig.repo_id.clone(), "main", 1]),
            ] {
                let e = rig
                    .client
                    .call_payload(name, Payload::Json(bad.clone()), &o())
                    .await
                    .expect_err(&format!("{name} accepted {bad}"));
                assert_eq!(e.code, ErrorCode::InvalidArgument, "{name} {bad}");
                assert_eq!(e.message.key, "error.api.invalidParams", "{name} {bad}");
                assert_eq!(e.details["fields"], json!(["(root)"]), "{name} {bad}");
            }
        }
        rig.dispose().await;
    });
}
