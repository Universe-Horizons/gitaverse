//! Port of `commands/executor.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "tests: assertions"
)]

mod support;

use std::pin::pin;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use futures_lite::future::poll_once;
use gitaverse_app_commands::{
    AllowDuringOperation, COMMANDS_FINISHED_METRIC, CancellationClass, CommandContext,
    CommandExecutor, OpEvent, OpOutcome, OutputChunk, OutputStream, Progress, RecordedMessage,
    RefsTouched, RunOptions, UNDO_REF_NAME, Warning,
};
use gitaverse_app_session::{RefreshCause, RepoEvent, RepoLockEvent};
use gitaverse_application_testing::commands::{
    FAKE_GIT_DIR, FakeHead, Harness, HarnessOptions, make_harness,
};
use gitaverse_domain::{ChangeArea, RepositoryOperationState};
use gitaverse_kernel::{
    AppError, CallOptions, CancellationToken, DetailValue, ErrorCode, Message, Priority, deferred,
};
use gitaverse_ports::{ExpectedOld, UpdatableRef};
use gitaverse_testing::InMemoryDocumentStore;
use serde_json::{Value, json};
use support::{HookedStore, Probe, code, error, probe, ready, ref_name, run};

async fn with(handlers: Vec<Probe>) -> Harness {
    make_harness(HarnessOptions {
        samples: false,
        handlers: handlers.into_iter().map(Probe::build).collect(),
        ..HarnessOptions::default()
    })
    .await
}

fn last_finished(h: &Harness) -> (OpOutcome, Option<ErrorCode>, Vec<Warning>) {
    match h.events().last() {
        Some(OpEvent::Finished {
            result,
            error,
            warnings,
            ..
        }) => (
            *result,
            error.as_ref().map(AppError::code),
            warnings.clone(),
        ),
        other => panic!("last event is not op.finished: {other:?}"),
    }
}

fn command_refreshes(h: &Harness) -> usize {
    h.repo_events()
        .iter()
        .filter(|e| matches!(e, RepoEvent::Changed(c) if c.cause == RefreshCause::Command))
        .count()
}

/// The refs recorded by the newest snapshot.
async fn newest_snapshot_refs(h: &Harness) -> Vec<String> {
    let ctx = h.context();
    let snaps = h
        .snapshots
        .list(&ctx, &CallOptions::default())
        .await
        .unwrap();
    let refs = h
        .snapshots
        .refs_of(&ctx, &snaps[0], &CallOptions::default())
        .await
        .unwrap();
    refs.refs.keys().cloned().collect()
}

// describe('CommandExecutor pipeline order')

#[test]
fn validates_locks_checks_snapshots_executes_journals_refreshes_emits_unlocks() {
    run(async {
        let order: Arc<Mutex<Vec<String>>> = Arc::default();
        let push = {
            let order = Arc::clone(&order);
            move |s: &str| {
                let mut o = order.lock().unwrap();
                if o.last().map(String::as_str) != Some(s) {
                    o.push(s.to_owned());
                }
            }
        };
        let store = HookedStore::new(Arc::new(InMemoryDocumentStore::new()));
        let p = {
            let (v, pr, ex) = (push.clone(), push.clone(), push.clone());
            probe()
                .refs_touched(RefsTouched::Names(vec![ref_name("refs/heads/x")]))
                .on_validate(move || v("validate"))
                .preconditions(move |_, _| {
                    pr("preconditions");
                    ready(Ok(vec![]))
                })
                .execute(move |ctx: CommandContext, _| {
                    ex("execute");
                    Box::pin(async move {
                        let o = ctx.call_options();
                        let oid = ctx
                            .engine
                            .ref_update
                            .hash_object(ctx.info(), &[1], &o)
                            .await?;
                        ctx.engine
                            .ref_update
                            .update(
                                ctx.info(),
                                &UpdatableRef::Ref(ref_name("refs/heads/x")),
                                &oid,
                                &ExpectedOld::MustNotExist,
                                "x",
                                &o,
                            )
                            .await?;
                        Ok(Value::Null)
                    })
                })
        };
        let h = make_harness(HarnessOptions {
            samples: false,
            handlers: vec![p.build()],
            journal_store: Some(Arc::clone(&store) as _),
            ..HarnessOptions::default()
        })
        .await;
        h.fake.commit_files(&[("a.txt", "a\n")], "c");
        let _lock = h.session.lock.events.on({
            let push = push.clone();
            move |e| match e {
                RepoLockEvent::WriteStart { .. } => push("writeStart"),
                RepoLockEvent::WriteEnd { .. } => push("writeEnd"),
            }
        });
        h.fake.on_call({
            let push = push.clone();
            move |m| {
                if m == "refUpdate.mktree" {
                    push("snapshot");
                }
            }
        });
        store.on_append({
            let push = push.clone();
            move |_| push("journal")
        });
        let _refresh = h.session.events.on({
            let push = push.clone();
            move |e| {
                if matches!(e, RepoEvent::Changed(c) if c.cause == RefreshCause::Command) {
                    push("refresh");
                }
            }
        });
        let _ops = h.executor.events.on({
            let push = push.clone();
            move |e| match e {
                OpEvent::Started { .. } => push("op.started"),
                OpEvent::Finished { .. } => push("op.finished"),
                OpEvent::JournalChanged { .. } => push("journal.changed"),
                _ => {}
            }
        });

        let r = h.run("branch.setUpstream", json!({})).await.unwrap();
        assert_eq!(
            *order.lock().unwrap(),
            [
                "validate",
                "op.started",
                "writeStart",
                "preconditions",
                "snapshot",
                "execute",
                "journal",
                "refresh",
                "op.finished",
                "journal.changed",
                "writeEnd",
            ]
        );
        assert_eq!(r.journal_entry_id.as_deref(), Some(r.op_id.as_str()));
        assert_eq!(r.value, Value::Null);
        assert_eq!(
            h.journal
                .entries(&h.session)
                .iter()
                .map(|e| e.id.clone())
                .collect::<Vec<_>>(),
            std::slice::from_ref(&r.op_id)
        );
        assert_eq!(
            h.metrics.counter_value(
                COMMANDS_FINISHED_METRIC,
                &[("type", "branch.setUpstream"), ("result", "ok")]
            ),
            1
        );
        h.dispose().await;
    });
}

// describe('CommandExecutor validation')

#[test]
fn rejects_an_unknown_kind_with_invalid_argument_and_no_events() {
    run(async {
        let h = with(vec![]).await;
        let r = h.run("branch.setUpstream", json!({})).await;
        assert_eq!(code(&r), Some(ErrorCode::InvalidArgument));
        assert!(h.events().is_empty());
        h.dispose().await;
    });
}

#[test]
fn rejects_invalid_params_with_field_paths_before_locking() {
    run(async {
        let executed = Arc::new(AtomicBool::new(false));
        let ex = Arc::clone(&executed);
        let h = with(vec![
            probe()
                .schema(|raw| {
                    // z.object({ name: z.string(), nested: z.object({ n: z.number() }) })
                    let mut issues = Vec::new();
                    if !raw["name"].is_string() {
                        issues.push(gitaverse_app_commands::ParamIssue::new(
                            "name",
                            "Expected string",
                        ));
                    }
                    if !raw["nested"]["n"].is_number() {
                        issues.push(gitaverse_app_commands::ParamIssue::new(
                            "nested.n",
                            "Expected number",
                        ));
                    }
                    if issues.is_empty() {
                        Ok(raw.clone())
                    } else {
                        Err(issues)
                    }
                })
                .execute(move |_, _| {
                    ex.store(true, Ordering::SeqCst);
                    ready(Ok(json!(1)))
                }),
        ])
        .await;
        let locked = Arc::new(AtomicBool::new(false));
        let l = Arc::clone(&locked);
        let _sub = h.session.lock.events.on(move |e| {
            if matches!(e, RepoLockEvent::WriteStart { .. }) {
                l.store(true, Ordering::SeqCst);
            }
        });
        let e = h
            .run(
                "branch.setUpstream",
                json!({"name": 1, "nested": {"n": "x"}}),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        let Some(DetailValue::List(issues)) = e.details().get("issues") else {
            panic!("no issues: {e:?}");
        };
        let paths: Vec<&str> = issues
            .iter()
            .map(|i| match i {
                DetailValue::Map(m) => {
                    assert!(m.get("message").and_then(DetailValue::as_str).is_some());
                    m.get("path").and_then(DetailValue::as_str).unwrap()
                }
                other => panic!("{other:?}"),
            })
            .collect();
        assert_eq!(paths, ["name", "nested.n"]);
        assert!(!locked.load(Ordering::SeqCst));
        assert!(!executed.load(Ordering::SeqCst));
        assert!(h.events().is_empty());
        h.dispose().await;
    });
}

// describe('CommandExecutor defects and ids')

#[test]
fn converts_a_throwing_schema_into_internal_before_anything_runs() {
    run(async {
        let h = with(vec![probe().on_validate(|| panic!("schema bug"))]).await;
        let r = h.run("branch.setUpstream", json!({})).await;
        assert_eq!(code(&r), Some(ErrorCode::Internal));
        // The panic text is kept as the cause.
        assert_eq!(
            r.unwrap_err().cause().map(|c| c.message.as_str()),
            Some("schema bug")
        );
        assert!(h.events().is_empty());
        h.dispose().await;
    });
}

#[test]
fn refuses_an_operation_id_that_is_already_in_use() {
    run(async {
        let (resolve, gate) = deferred::<()>();
        let gate = Arc::new(Mutex::new(Some(gate)));
        let g = Arc::clone(&gate);
        let h = with(vec![probe().undoable(false).execute(move |_, _| {
            let wait = g.lock().unwrap().take();
            Box::pin(async move {
                if let Some(wait) = wait {
                    let _ = wait.await;
                }
                Ok(Value::Null)
            })
        })])
        .await;
        let same = RunOptions {
            op_id: Some("same".to_owned()),
            ..RunOptions::default()
        };
        let mut first = pin!(h.run_with("branch.setUpstream", json!({}), &same));
        assert!(poll_once(&mut first).await.is_none());
        let second = h.run_with("branch.setUpstream", json!({}), &same).await;
        assert_eq!(code(&second), Some(ErrorCode::InvalidArgument));
        resolve.resolve(());
        assert!(first.await.is_ok());
        // Free again once finished.
        assert!(
            h.run_with("branch.setUpstream", json!({}), &same)
                .await
                .is_ok()
        );
        h.dispose().await;
    });
}

// describe('CommandExecutor preconditions')

#[test]
fn a_failing_precondition_leaves_no_snapshot_and_no_journal_entry() {
    run(async {
        let executed = Arc::new(AtomicBool::new(false));
        let ex = Arc::clone(&executed);
        let h = with(vec![
            probe()
                .preconditions(|_, _| ready(Err(error(ErrorCode::PreconditionFailed))))
                .execute(move |_, _| {
                    ex.store(true, Ordering::SeqCst);
                    ready(Ok(json!(1)))
                }),
        ])
        .await;
        h.fake.commit_files(&[("a.txt", "a\n")], "c");
        let r = h.run("branch.setUpstream", json!({})).await;
        assert_eq!(code(&r), Some(ErrorCode::PreconditionFailed));
        assert!(!executed.load(Ordering::SeqCst));
        assert!(!h.fake.has_ref(UNDO_REF_NAME));
        assert!(
            h.journal
                .load(&h.session, &CallOptions::default())
                .await
                .is_ok()
        );
        assert!(h.journal.entries(&h.session).is_empty());
        let (outcome, _, warnings) = last_finished(&h);
        assert_eq!(outcome, OpOutcome::Error);
        assert!(warnings.is_empty());
        h.dispose().await;
    });
}

#[test]
fn returns_operation_in_progress_while_a_merge_runs_unless_the_handler_allows_it() {
    run(async {
        let h = with(vec![
            probe().of_type("branch.setUpstream"),
            probe()
                .of_type("branch.rename")
                .allow(AllowDuringOperation::Only(vec![
                    gitaverse_app_commands::OperationKind::Merge,
                ])),
            probe()
                .of_type("branch.delete")
                .allow(AllowDuringOperation::Any),
            probe()
                .of_type("tag.create")
                .allow(AllowDuringOperation::Never),
        ])
        .await;
        h.fake
            .set_op_state(RepositoryOperationState::Merge { heads: vec![] });
        let blocked = h.run("branch.setUpstream", json!({})).await.unwrap_err();
        assert_eq!(blocked.code(), ErrorCode::OperationInProgress);
        assert_eq!(
            blocked
                .details()
                .get("operation")
                .and_then(DetailValue::as_str),
            Some("merge")
        );
        assert!(h.run("branch.rename", json!({})).await.is_ok());
        assert!(h.run("branch.delete", json!({})).await.is_ok());
        assert_eq!(
            code(&h.run("tag.create", json!({})).await),
            Some(ErrorCode::OperationInProgress)
        );
        h.fake.set_op_state(RepositoryOperationState::Rebase {
            interactive: false,
            onto: None,
            head_name: None,
            current: None,
            total: None,
        });
        assert_eq!(
            code(&h.run("branch.rename", json!({})).await),
            Some(ErrorCode::OperationInProgress)
        );
        h.dispose().await;
    });
}

#[test]
fn propagates_an_operation_state_read_failure() {
    run(async {
        let h = with(vec![probe()]).await;
        h.fake.fail_next("discovery.operationState", ErrorCode::Io);
        let r = h.run("branch.setUpstream", json!({})).await;
        assert_eq!(code(&r), Some(ErrorCode::Io));
        h.dispose().await;
    });
}

#[test]
fn returns_index_locked_for_a_stale_index_lock_when_the_index_may_change() {
    run(async {
        let h = with(vec![
            probe().of_type("stage").touches(&[ChangeArea::Index]),
            probe().of_type("tag.create").touches(&[ChangeArea::Refs]),
        ])
        .await;
        h.fake
            .fs()
            .seed_file(&format!("{FAKE_GIT_DIR}/index.lock"), "");
        let e = h.run("stage", json!({})).await.unwrap_err();
        assert_eq!(e.code(), ErrorCode::IndexLocked);
        assert!(e.is_retryable());
        assert!(h.run("tag.create", json!({})).await.is_ok());
        h.dispose().await;
    });
}

#[test]
fn forwards_precondition_warnings_in_the_result_and_op_finished() {
    run(async {
        let warning = Warning::new("commit.published", RecordedMessage::new("w", "published"));
        let w = warning.clone();
        let h = with(vec![
            probe()
                .undoable(false)
                .preconditions(move |_, _| ready(Ok(vec![w.clone()]))),
        ])
        .await;
        let r = h.run("branch.setUpstream", json!({})).await.unwrap();
        assert_eq!(r.warnings, std::slice::from_ref(&warning));
        let (outcome, _, warnings) = last_finished(&h);
        assert_eq!(outcome, OpOutcome::Ok);
        assert_eq!(warnings, [warning]);
        h.dispose().await;
    });
}

// describe('CommandExecutor journal and refresh')
//
// TS spies on `forceRefresh`/`recordFingerprint` and makes them reject. The Rust scheduler's
// `force_refresh`/`record_fingerprint` cannot fail: it reports its own read failures as
// `refresh.failed`. The two tests below make the refresh's status reload fail instead (the
// command touches the index, so the forced refresh reloads the status) and check the same
// outcome: the command succeeds, the entry is journaled, and `refresh.failed` carries the code.

/// The `refresh.failed` errors the session emitted so far.
fn refresh_failures(h: &Harness) -> Vec<ErrorCode> {
    h.repo_events()
        .iter()
        .filter_map(|e| match e {
            RepoEvent::RefreshFailed { error } => Some(error.code()),
            _ => None,
        })
        .collect()
}

#[test]
fn journals_before_refreshing_a_refresh_failure_still_journals_and_emits_refresh_failed() {
    run(async {
        let h = make_harness(HarnessOptions {
            prefetch_status: true,
            ..HarnessOptions::default()
        })
        .await;
        h.fake.commit_files(&[("a.txt", "a\n")], "c");
        h.fake.fail_next("status.status", ErrorCode::Io);
        let r = h
            .run("stage", json!({"files": {"b.txt": "b\n"}}))
            .await
            .unwrap();
        assert!(r.journal_entry_id.is_some());
        // The status reload of the forced refresh runs on the session's background tasks.
        h.sessions.tasks().run_until_idle().await;
        let loaded = h
            .journal
            .load(&h.session, &CallOptions::default())
            .await
            .unwrap();
        assert_eq!(
            loaded
                .iter()
                .map(|e| e.entry_type.as_str())
                .collect::<Vec<_>>(),
            ["stage"]
        );
        assert_eq!(refresh_failures(&h), [ErrorCode::Io]);
        h.dispose().await;
    });
}

#[test]
fn passes_an_app_error_of_the_refresh_through_as_refresh_failed() {
    run(async {
        let h = make_harness(HarnessOptions {
            prefetch_status: true,
            ..HarnessOptions::default()
        })
        .await;
        h.fake.commit_files(&[("a.txt", "a\n")], "c");
        h.fake.fail_next("status.status", ErrorCode::NotARepository);
        // TS also installs a throwing `refresh.failed` listener: there the executor emits
        // `refresh.failed` and must survive its listeners. In Rust the session emits it from the
        // scheduler, so that half belongs to the session's tests.
        let r = h.run("stage", json!({"files": {"b.txt": "b\n"}})).await;
        assert!(r.is_ok());
        h.sessions.tasks().run_until_idle().await;
        assert_eq!(refresh_failures(&h), [ErrorCode::NotARepository]);
        h.dispose().await;
    });
}

#[test]
fn warns_when_the_journal_cannot_be_written_and_the_command_still_succeeds() {
    run(async {
        let h = make_harness(HarnessOptions::default()).await;
        h.fake.commit_files(&[("a.txt", "a\n")], "c");
        h.store.fail_next(
            gitaverse_testing::DocumentStoreOp::AppendLine,
            ErrorCode::Io,
        );
        let r = h
            .run("branch.create", json!({"name": "feature"}))
            .await
            .unwrap();
        assert_eq!(
            r.warnings
                .iter()
                .map(|w| w.code.as_str())
                .collect::<Vec<_>>(),
            ["undo.unavailable"]
        );
        assert_eq!(r.journal_entry_id, None);
        assert!(h.fake.has_ref("refs/heads/feature"));
        assert!(!h.event_names().contains(&"journal.changed"));
        h.dispose().await;
    });
}

#[test]
fn warns_when_the_post_command_state_cannot_be_read() {
    run(async {
        let h = with(vec![probe().execute(|_, _| ready(Ok(json!("x"))))]).await;
        h.fake.commit_files(&[("a.txt", "a\n")], "c");
        // 1: snapshot, 2: post-command state.
        h.fake.fail_nth("discovery.head", 2, ErrorCode::Io);
        let r = h.run("branch.setUpstream", json!({})).await.unwrap();
        assert_eq!(
            r.warnings
                .iter()
                .map(|w| w.code.as_str())
                .collect::<Vec<_>>(),
            ["undo.unavailable"]
        );
        h.dispose().await;
    });
}

#[test]
fn does_not_snapshot_or_journal_a_non_undoable_command() {
    run(async {
        let h = with(vec![probe().undoable(false)]).await;
        let r = h.run("branch.setUpstream", json!({})).await.unwrap();
        assert_eq!(r.journal_entry_id, None);
        assert_eq!(h.fake.count_calls("refUpdate.mktree"), 0);
        assert_eq!(h.event_names(), ["op.started", "op.finished"]);
        h.dispose().await;
    });
}

#[test]
fn resolves_refs_touched_head_to_the_checked_out_branch_and_nothing_when_detached() {
    run(async {
        // TS spies on `snapshots.take`; Rust reads the refs the snapshot recorded.
        let h = with(vec![probe().refs_touched(RefsTouched::Head)]).await;
        h.fake.commit_files(&[("a.txt", "a\n")], "c");
        h.run("branch.setUpstream", json!({})).await.unwrap();
        assert_eq!(newest_snapshot_refs(&h).await, ["refs/heads/main"]);
        let head = h.fake.head_oid().unwrap();
        h.fake.set_head(FakeHead::Detached(head));
        h.run("branch.setUpstream", json!({})).await.unwrap();
        assert!(newest_snapshot_refs(&h).await.is_empty());
        h.fake.fail_next("discovery.head", ErrorCode::Io);
        let r = h.run("branch.setUpstream", json!({})).await;
        assert_eq!(code(&r), Some(ErrorCode::Io));
        h.dispose().await;
    });
}

#[test]
fn deduplicates_explicit_refs_and_stops_when_the_snapshot_fails() {
    run(async {
        let executed = Arc::new(AtomicUsize::new(0));
        let ex = Arc::clone(&executed);
        let x = ref_name("refs/heads/x");
        let h = with(vec![
            probe()
                .refs_touched(RefsTouched::Names(vec![x.clone(), x]))
                .execute(move |_, _| {
                    ex.fetch_add(1, Ordering::SeqCst);
                    ready(Ok(json!(1)))
                }),
        ])
        .await;
        // TS spies on `snapshots.take`; Rust reads the refs a first snapshot recorded.
        h.run("branch.setUpstream", json!({})).await.unwrap();
        assert_eq!(newest_snapshot_refs(&h).await, ["refs/heads/x"]);
        h.fake.fail_next("refUpdate.mktree", ErrorCode::Io);
        let r = h.run("branch.setUpstream", json!({})).await;
        assert_eq!(code(&r), Some(ErrorCode::Io));
        assert_eq!(executed.load(Ordering::SeqCst), 1);
        h.dispose().await;
    });
}

#[test]
fn returns_the_execute_error_without_journaling() {
    run(async {
        let h = with(vec![
            probe().execute(|_, _| ready(Err(error(ErrorCode::HookRejected)))),
        ])
        .await;
        let before = command_refreshes(&h);
        let r = h.run("branch.setUpstream", json!({})).await;
        assert_eq!(code(&r), Some(ErrorCode::HookRejected));
        assert!(
            h.journal
                .load(&h.session, &CallOptions::default())
                .await
                .unwrap()
                .is_empty()
        );
        // A failed write may have changed the repository part-way: the touched areas are
        // refreshed.
        assert_eq!(command_refreshes(&h) - before, 1);
        let (outcome, error_code, _) = last_finished(&h);
        assert_eq!(outcome, OpOutcome::Error);
        assert_eq!(error_code, Some(ErrorCode::HookRejected));
        h.dispose().await;
    });
}

// describe('CommandExecutor events')

#[test]
fn forwards_output_and_progress_in_call_order_and_drops_output_after_the_end() {
    run(async {
        let late: Arc<Mutex<Option<CommandContext>>> = Arc::default();
        let l = Arc::clone(&late);
        let h = with(vec![probe().undoable(false).execute(move |ctx, _| {
            let out = |stream, text: &str| OutputChunk {
                stream,
                text: text.to_owned(),
            };
            ctx.output(&out(OutputStream::Stdout, "one\n"));
            ctx.output(&out(OutputStream::Stderr, "two\n"));
            ctx.progress(&Progress {
                done: Some(1),
                total: Some(2),
                ..Progress::phase("hooks")
            });
            ctx.output(&out(OutputStream::Stdout, "three ✓ \u{1F600}\r\n"));
            *l.lock().unwrap() = Some(ctx);
            ready(Ok(Value::Null))
        })])
        .await;
        let r = h
            .run_with(
                "branch.setUpstream",
                json!({}),
                &RunOptions {
                    op_id: Some("op-fixed".to_owned()),
                    ..RunOptions::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(r.op_id, "op-fixed");
        let ctx = late.lock().unwrap().take().unwrap();
        ctx.output(&OutputChunk {
            stream: OutputStream::Stdout,
            text: "late".to_owned(),
        });
        ctx.progress(&Progress::phase("late"));
        let id = || "op-fixed".to_owned();
        let output = |stream, text: &str| OpEvent::Output {
            op_id: id(),
            stream,
            text: text.to_owned(),
        };
        assert_eq!(
            h.events(),
            [
                OpEvent::Started {
                    op_id: id(),
                    repo_id: h.session.id.as_str().to_owned(),
                    op_type: "branch.setUpstream".to_owned(),
                    description: Message::new("probe", "Probe command"),
                },
                output(OutputStream::Stdout, "one\n"),
                output(OutputStream::Stderr, "two\n"),
                OpEvent::Progress {
                    op_id: id(),
                    progress: Progress {
                        done: Some(1),
                        total: Some(2),
                        ..Progress::phase("hooks")
                    },
                },
                output(OutputStream::Stdout, "three ✓ \u{1F600}\r\n"),
                OpEvent::Finished {
                    op_id: id(),
                    result: OpOutcome::Ok,
                    error: None,
                    warnings: vec![],
                },
            ]
        );
        h.dispose().await;
    });
}

#[test]
fn keeps_going_when_an_event_listener_throws() {
    run(async {
        let h = with(vec![probe().undoable(false)]).await;
        let _bad = h.executor.events.on(|e| {
            if matches!(e, OpEvent::Started { .. }) {
                panic!("listener bug");
            }
        });
        assert!(h.run("branch.setUpstream", json!({})).await.is_ok());
        assert_eq!(h.logs.find("op event listener threw").len(), 1);
        h.dispose().await;
    });
}

#[test]
fn converts_a_thrown_defect_into_internal_and_releases_the_lock() {
    run(async {
        let throw_it = Arc::new(AtomicBool::new(true));
        let t = Arc::clone(&throw_it);
        let h = with(vec![probe().undoable(false).execute(move |_, _| {
            assert!(!t.load(Ordering::SeqCst), "boom");
            ready(Ok(json!(2)))
        })])
        .await;
        let r = h.run("branch.setUpstream", json!({})).await;
        assert_eq!(code(&r), Some(ErrorCode::Internal));
        assert_eq!(
            r.unwrap_err().cause().map(|c| c.message.as_str()),
            Some("boom")
        );
        assert_eq!(last_finished(&h).0, OpOutcome::Error);
        throw_it.store(false, Ordering::SeqCst);
        let again = h.run("branch.setUpstream", json!({})).await.unwrap();
        assert_eq!(again.value, json!(2));
        assert!(h.executor.active().is_empty());
        h.dispose().await;
    });
}

// describe('CommandExecutor cancellation')

fn gated_probe(executed: &Arc<Mutex<Vec<String>>>, gate: gitaverse_kernel::Deferred<()>) -> Probe {
    let gate = Arc::new(Mutex::new(Some(gate)));
    let executed = Arc::clone(executed);
    probe().undoable(false).execute(move |_, p| {
        let n = p["n"].as_i64().unwrap_or(0);
        executed.lock().unwrap().push(n.to_string());
        let wait = if n == 1 {
            gate.lock().unwrap().take()
        } else {
            None
        };
        Box::pin(async move {
            if let Some(wait) = wait {
                let _ = wait.await;
            }
            Ok(json!(n))
        })
    })
}

fn with_id(id: &str) -> RunOptions {
    RunOptions {
        op_id: Some(id.to_owned()),
        ..RunOptions::default()
    }
}

#[test]
fn a_queued_only_command_cancelled_while_queued_never_executes() {
    run(async {
        let (resolve, gate) = deferred::<()>();
        let executed: Arc<Mutex<Vec<String>>> = Arc::default();
        let h = with(vec![gated_probe(&executed, gate)]).await;
        let (first_id, second_id) = (with_id("first"), with_id("second"));
        let mut first = pin!(h.run_with("branch.setUpstream", json!({"n": 1}), &first_id));
        let mut second = pin!(h.run_with("branch.setUpstream", json!({"n": 2}), &second_id));
        assert!(poll_once(&mut first).await.is_none());
        assert!(poll_once(&mut second).await.is_none());
        assert_eq!(*executed.lock().unwrap(), ["1"]);
        let mut active = h.executor.active();
        active.sort();
        assert_eq!(active, ["first", "second"]);
        h.executor.cancel("second");
        // A running queued-only command ignores cancellation.
        h.executor.cancel("first");
        h.executor.cancel("unknown");
        // The cancelled command finishes at once, while the first one is still running.
        let b = second.await;
        resolve.resolve(());
        let a = first.await;
        assert_eq!(a.unwrap().value, json!(1));
        assert_eq!(code(&b), Some(ErrorCode::Cancelled));
        assert_eq!(*executed.lock().unwrap(), ["1"]);
        let finished: Vec<(String, OpOutcome)> = h
            .events()
            .into_iter()
            .filter_map(|e| match e {
                OpEvent::Finished { op_id, result, .. } => Some((op_id, result)),
                _ => None,
            })
            .collect();
        assert_eq!(
            finished,
            [
                ("second".to_owned(), OpOutcome::Cancelled),
                ("first".to_owned(), OpOutcome::Ok)
            ]
        );
        h.dispose().await;
    });
}

#[test]
fn the_caller_signal_also_cancels_a_queued_command_a_timeout_while_queued_is_timeout() {
    run(async {
        let (resolve, gate) = deferred::<()>();
        let executed: Arc<Mutex<Vec<String>>> = Arc::default();
        let h = with(vec![gated_probe(&executed, gate)]).await;
        let ac = CancellationToken::new();
        let cancelled = RunOptions {
            op_id: None,
            call: CallOptions::with_cancel(ac.clone()),
        };
        let timed = RunOptions {
            op_id: None,
            call: CallOptions {
                timeout: Some(std::time::Duration::from_millis(50)),
                ..CallOptions::default()
            },
        };
        let none = RunOptions::default();
        let mut first = pin!(h.run_with("branch.setUpstream", json!({"n": 1}), &none));
        let mut second = pin!(h.run_with("branch.setUpstream", json!({"n": 2}), &cancelled));
        let mut third = pin!(h.run_with("branch.setUpstream", json!({"n": 3}), &timed));
        assert!(poll_once(&mut first).await.is_none());
        assert!(poll_once(&mut second).await.is_none());
        assert!(poll_once(&mut third).await.is_none());
        ac.cancel();
        h.clock.advance(std::time::Duration::from_millis(60));
        resolve.resolve(());
        let b = second.await;
        let c = third.await;
        assert!(first.await.is_ok());
        assert_eq!(code(&b), Some(ErrorCode::Cancelled));
        assert_eq!(code(&c), Some(ErrorCode::Timeout));
        h.dispose().await;
    });
}

#[test]
fn a_cooperative_command_receives_an_aborting_signal() {
    run(async {
        let seen: Arc<Mutex<Option<CancellationToken>>> = Arc::default();
        let s = Arc::clone(&seen);
        let h = with(vec![
            probe()
                .cancellable(CancellationClass::Cooperative)
                .execute(move |ctx, _| {
                    *s.lock().unwrap() = Some(ctx.cancel.clone());
                    Box::pin(async move {
                        ctx.cancel.cancelled().await;
                        Err(AppError::cancelled())
                    })
                }),
        ])
        .await;
        let coop = with_id("coop");
        let mut running = pin!(h.run_with("branch.setUpstream", json!({}), &coop));
        assert!(poll_once(&mut running).await.is_none());
        let token = seen.lock().unwrap().clone().unwrap();
        assert!(!token.is_cancelled());
        h.executor.cancel("coop");
        let r = running.await;
        assert!(token.is_cancelled());
        assert_eq!(code(&r), Some(ErrorCode::Cancelled));
        assert_eq!(last_finished(&h).0, OpOutcome::Cancelled);
        assert!(h.fake.has_ref(UNDO_REF_NAME));
        assert!(
            h.journal
                .load(&h.session, &CallOptions::default())
                .await
                .unwrap()
                .is_empty()
        );
        h.dispose().await;
    });
}

#[test]
fn a_cooperative_command_cancelled_after_its_snapshot_does_not_execute() {
    run(async {
        let executed = Arc::new(AtomicBool::new(false));
        let ex = Arc::clone(&executed);
        let executor: Arc<Mutex<Option<Arc<CommandExecutor>>>> = Arc::default();
        let e = Arc::clone(&executor);
        let h = with(vec![
            probe()
                .cancellable(CancellationClass::Kill)
                .preconditions(move |_, _| {
                    if let Some(x) = e.lock().unwrap().as_ref() {
                        x.cancel("kill-op");
                    }
                    ready(Ok(vec![]))
                })
                .execute(move |_, _| {
                    ex.store(true, Ordering::SeqCst);
                    ready(Ok(json!(1)))
                }),
        ])
        .await;
        *executor.lock().unwrap() = Some(Arc::clone(&h.executor));
        let r = h
            .run_with("branch.setUpstream", json!({}), &with_id("kill-op"))
            .await;
        assert_eq!(code(&r), Some(ErrorCode::Cancelled));
        assert!(!executed.load(Ordering::SeqCst));
        h.dispose().await;
    });
}

#[test]
fn passes_the_caller_priority_to_the_lock() {
    run(async {
        // TS spies on `lock.write` to see `{ priority, touches }`. The Rust lock takes the
        // priority in its `CallOptions` and does not expose it; the touches are visible in
        // `WriteStart`.
        let h = with(vec![probe().undoable(false)]).await;
        let touches: Arc<Mutex<Vec<Vec<ChangeArea>>>> = Arc::default();
        let t = Arc::clone(&touches);
        let _sub = h.session.lock.events.on(move |e| {
            if let RepoLockEvent::WriteStart { touches } = e {
                t.lock().unwrap().push(touches.clone());
            }
        });
        let r = h
            .run_with(
                "branch.setUpstream",
                json!({}),
                &RunOptions {
                    op_id: None,
                    call: CallOptions {
                        priority: Some(Priority::Interactive),
                        ..CallOptions::default()
                    },
                },
            )
            .await;
        assert!(r.is_ok());
        assert_eq!(*touches.lock().unwrap(), [vec![ChangeArea::Refs]]);
        h.dispose().await;
    });
}

#[test]
fn a_queued_only_command_sees_a_signal_that_never_aborts() {
    run(async {
        let ac = CancellationToken::new();
        let seen = Arc::new(AtomicBool::new(true));
        let (a, s) = (ac.clone(), Arc::clone(&seen));
        let h = with(vec![probe().undoable(false).execute(move |ctx, _| {
            a.cancel();
            s.store(ctx.cancel.is_cancelled(), Ordering::SeqCst);
            ready(Ok(json!(1)))
        })])
        .await;
        let r = h
            .run_with(
                "branch.setUpstream",
                json!({}),
                &RunOptions {
                    op_id: None,
                    call: CallOptions::with_cancel(ac),
                },
            )
            .await;
        assert!(r.is_ok());
        assert!(!seen.load(Ordering::SeqCst));
        h.dispose().await;
    });
}

// describe('CommandExecutor engine')

#[test]
fn answers_unsupported_for_write_ports_the_engine_lacks() {
    run(async {
        let h = with(vec![probe().undoable(false).execute(|ctx, _| {
            Box::pin(async move {
                ctx.engine
                    .tag
                    .delete(ctx.info(), &ref_name("refs/tags/v1"), &ctx.call_options())
                    .await?;
                Ok(Value::Null)
            })
        })])
        .await;
        let e = h.run("branch.setUpstream", json!({})).await.unwrap_err();
        assert_eq!(e.code(), ErrorCode::Unsupported);
        assert_eq!(
            e.details().get("port").and_then(DetailValue::as_str),
            Some("tag")
        );
        assert_eq!(
            e.details().get("method").and_then(DetailValue::as_str),
            Some("delete")
        );
        h.dispose().await;
    });
}

// Rust-only: what the TS cases leave implicit (ids, the duration metric, logs, accessors).

#[test]
fn numbers_generated_operation_ids_from_one_and_reports_the_duration_in_milliseconds() {
    run(async {
        let (resolve, gate) = deferred::<()>();
        let executed: Arc<Mutex<Vec<String>>> = Arc::default();
        let h = with(vec![gated_probe(&executed, gate)]).await;
        let mut first = pin!(h.run("branch.setUpstream", json!({"n": 1})));
        assert!(poll_once(&mut first).await.is_none());
        h.clock.advance_ms(7);
        resolve.resolve(());
        let first = first.await.unwrap();
        let second = h.run("branch.setUpstream", json!({"n": 2})).await.unwrap();
        // `op-<now in base 36>-<sequence in base 36>`, the sequence starting at 1.
        assert!(
            first.op_id.starts_with("op-") && first.op_id.ends_with("-1"),
            "{}",
            first.op_id
        );
        assert!(second.op_id.ends_with("-2"), "{}", second.op_id);
        assert_eq!(
            h.metrics.histogram_values(
                gitaverse_app_commands::COMMANDS_DURATION_METRIC,
                &[("type", "branch.setUpstream")]
            ),
            [7.0, 0.0]
        );
        h.dispose().await;
    });
}

#[test]
fn logs_a_failed_command_but_not_a_cancelled_one() {
    run(async {
        let h = with(vec![
            probe().execute(|_, _| ready(Err(error(ErrorCode::HookRejected)))),
        ])
        .await;
        assert!(h.run("branch.setUpstream", json!({})).await.is_err());
        assert_eq!(h.logs.find("command failed").len(), 1);
        h.logs.clear();
        let ac = CancellationToken::new();
        ac.cancel();
        let r = h
            .run_with(
                "branch.setUpstream",
                json!({}),
                &RunOptions {
                    op_id: None,
                    call: CallOptions::with_cancel(ac),
                },
            )
            .await;
        assert_eq!(code(&r), Some(ErrorCode::Cancelled));
        assert!(h.logs.find("command failed").is_empty());
        h.dispose().await;
    });
}

#[test]
fn backs_up_ignored_files_only_for_handlers_that_discard_them() {
    run(async {
        let h = with(vec![
            probe()
                .of_type("clean")
                .touches(&[ChangeArea::Worktree])
                .discards(&["."]),
        ])
        .await;
        h.fake.commit_files(&[("a.txt", "a\n")], "c");
        h.fake.add_ignored("build");
        let root = gitaverse_application_testing::commands::FAKE_ROOT;
        h.fake.fs().seed_file(&format!("{root}/a.txt"), "edit\n");
        h.fake.fs().seed_file(&format!("{root}/build/out.bin"), "x");
        assert!(h.run("clean", json!({})).await.is_ok());
        let snaps = h
            .snapshots
            .list(&h.context(), &CallOptions::default())
            .await
            .unwrap();
        // The handler keeps the default `discards_ignored` (false): the ignored file stays out.
        assert_eq!(snaps[0].backup_paths, ["a.txt"]);
        h.dispose().await;
    });
}

#[test]
fn exposes_its_registry_and_debug_output_without_the_ports() {
    run(async {
        let h = with(vec![probe()]).await;
        let kinds: Vec<String> = h
            .executor
            .registry()
            .list()
            .into_iter()
            .map(|d| d.command_type)
            .collect();
        assert_eq!(kinds, ["branch.setUpstream"]);
        assert_eq!(
            format!("{:?}", h.executor),
            "CommandExecutor { active: [], .. }"
        );
        let deps = gitaverse_app_commands::CommandExecutorDeps {
            registry: Arc::clone(h.executor.registry()),
            journal: Arc::clone(&h.journal),
            snapshots: Arc::clone(&h.snapshots),
            clock: Arc::new(h.clock.clone()),
            metrics: Arc::clone(&h.metrics) as Arc<dyn gitaverse_kernel::Metrics>,
            fs: Arc::clone(h.fake.fs()) as Arc<dyn gitaverse_ports::FileSystemPort>,
        };
        assert_eq!(
            format!("{deps:?}"),
            "CommandExecutorDeps { registry: CommandRegistry { types: [\"branch.setUpstream\"] }, .. }"
        );
        let token = CancellationToken::new();
        let ctx = h.context_with(token.clone());
        assert!(!ctx.call_options().cancel.is_cancelled());
        token.cancel();
        // The call options carry the context's token.
        assert!(ctx.call_options().cancel.is_cancelled());
        let engine = format!("{:?}", ctx.engine);
        assert!(
            engine.starts_with("CommandEngine { capabilities: "),
            "{engine}"
        );
        let shown = format!("{ctx:?}");
        assert!(shown.starts_with("CommandContext { session: "), "{shown}");
        assert!(shown.ends_with("cancelled: true, .. }"), "{shown}");
        h.dispose().await;
    });
}
