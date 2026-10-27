//! Port of `commands/undo.prop.test.ts`: a model-based property test of undo/redo. Random
//! sequences of sample commands, undo, redo and external changes, checked against
//! `ObservableState` per `undo_guarantees` (refs and HEAD always, the index when captured;
//! worktree files are only guaranteed from backups and are covered by the unit and integration
//! tests).
//!
//! The model keeps, per journaled command, the observable keys before and after it. Undo must
//! either refuse with `UndoConflict` (when a key the command changed no longer has its
//! post-command value) and change nothing, or set exactly the changed keys back; redo is the
//! mirror image.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests: assertions"
)]

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};

use gitaverse_app_commands::{EntryStatus, UNDO_REF_NAME, undo_guarantee};
use gitaverse_application_testing::commands::{Harness, HarnessOptions, make_harness};
use gitaverse_git_fixtures::{HeadKind, ObservableState};
use gitaverse_kernel::ErrorCode;
use gitaverse_testing::arb::{ModelCommand, ModelResetMode, arb_model_command};
use proptest::prelude::*;
use proptest::test_runner::{Config, TestCaseError, TestRunner};
use serde_json::{Value, json};
use support::{code, run};

type Keys = BTreeMap<String, String>;

/// HEAD as `transition` compares it, the index, and every ref but our own.
fn keys_of(s: &ObservableState) -> Keys {
    let mut out = Keys::new();
    let head = match s.head.kind {
        HeadKind::Detached => format!("detached {}", s.head.oid.as_deref().unwrap_or("")),
        HeadKind::Branch => format!("branch {}", s.head.ref_name.as_deref().unwrap_or("")),
        HeadKind::Unborn => format!("unborn {}", s.head.ref_name.as_deref().unwrap_or("")),
    };
    out.insert("HEAD".to_owned(), head);
    out.insert("INDEX".to_owned(), s.index.join("\n"));
    for (name, oid) in &s.refs {
        if name != UNDO_REF_NAME {
            out.insert(format!("ref:{name}"), oid.clone());
        }
    }
    out
}

fn changed(a: &Keys, b: &Keys) -> Vec<String> {
    let all: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    all.into_iter()
        .filter(|k| a.get(*k) != b.get(*k))
        .cloned()
        .collect()
}

fn apply(current: &Keys, from: &Keys, keys: &[String]) -> Keys {
    let mut out = current.clone();
    for k in keys {
        match from.get(k) {
            Some(v) => out.insert(k.clone(), v.clone()),
            None => out.remove(k),
        };
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExternalTo {
    Head,
    First,
    Delete,
}

#[derive(Debug, Clone)]
enum Step {
    Command(ModelCommand),
    External { r#ref: &'static str, to: ExternalTo },
}

struct ModelEntry {
    command_type: String,
    before: Keys,
    after: Keys,
    status: EntryStatus,
}

fn arb_step() -> BoxedStrategy<Step> {
    prop_oneof![
        6 => arb_model_command().prop_map(Step::Command),
        3 => Just(Step::Command(ModelCommand::Undo)),
        2 => Just(Step::Command(ModelCommand::Redo)),
        2 => (
            prop::sample::select(vec!["refs/heads/main", "refs/heads/feature", "refs/tags/v1"]),
            prop::sample::select(vec![ExternalTo::Head, ExternalTo::First, ExternalTo::Delete]),
        )
            .prop_map(|(r, to)| Step::External { r#ref: r, to }),
    ]
    .boxed()
}

fn mode(m: ModelResetMode) -> &'static str {
    match m {
        ModelResetMode::Soft => "soft",
        ModelResetMode::Mixed => "mixed",
        ModelResetMode::Hard => "hard",
    }
}

/// Maps a model command onto a sample handler's spec; `None` for kinds not sampled here.
fn spec_of(c: &ModelCommand) -> Option<(&'static str, Value)> {
    match c {
        ModelCommand::Commit { message, files } => {
            let message = if message.is_empty() { "m" } else { message };
            Some(("commit", json!({"message": message, "files": files})))
        }
        ModelCommand::Stage { files } => Some(("stage", json!({"files": files}))),
        ModelCommand::BranchCreate { name }
        | ModelCommand::BranchDelete { name }
        | ModelCommand::TagCreate { name, .. }
        | ModelCommand::TagDelete { name } => Some((c.type_name(), json!({"name": name}))),
        ModelCommand::Reset { mode: m, steps } => {
            Some(("reset", json!({"mode": mode(*m), "steps": steps})))
        }
        ModelCommand::Checkout { .. }
        | ModelCommand::StashPush { .. }
        | ModelCommand::StashPop
        | ModelCommand::Undo
        | ModelCommand::Redo => None,
    }
}

/// What the generated sequences exercised (asserted below, so the property cannot pass
/// vacuously).
#[derive(Default)]
struct Seen {
    runs: AtomicUsize,
    undos: AtomicUsize,
    redos: AtomicUsize,
    conflicts: AtomicUsize,
    refused: AtomicUsize,
}

fn bump(c: &AtomicUsize) {
    c.fetch_add(1, Ordering::Relaxed);
}

async fn check(steps: &[Step], seen: &Seen) -> Result<(), TestCaseError> {
    let h = make_harness(HarnessOptions::default()).await;
    let outcome = check_on(&h, steps, seen).await;
    h.dispose().await;
    outcome
}

async fn check_on(h: &Harness, steps: &[Step], seen: &Seen) -> Result<(), TestCaseError> {
    let first = h
        .fake
        .commit_files(&[("README.md", "hello\n"), ("src/a.ts", "a\n")], "c");
    let mut model: Vec<ModelEntry> = Vec::new();
    let now = || keys_of(&h.fake.observable());
    for step in steps {
        let command = match step {
            Step::External { r#ref, to } => {
                let target = match to {
                    ExternalTo::First => Some(first.clone()),
                    ExternalTo::Head | ExternalTo::Delete => h.fake.head_oid(),
                };
                match target {
                    Some(oid) if *to != ExternalTo::Delete => h.fake.set_ref(r#ref, &oid),
                    _ => h.fake.delete_ref(r#ref),
                }
                continue;
            }
            Step::Command(c) => c,
        };
        match command {
            ModelCommand::Undo => {
                let before = now();
                let top = model.iter().rposition(|e| e.status == EntryStatus::Done);
                let r = h.undo().await;
                let Some(top) = top else {
                    prop_assert_eq!(code(&r), Some(ErrorCode::NotFound));
                    prop_assert_eq!(now(), before);
                    continue;
                };
                let entry = &model[top];
                let keys = changed(&entry.before, &entry.after);
                let conflict = keys.iter().any(|k| before.get(k) != entry.after.get(k));
                if conflict {
                    prop_assert_eq!(code(&r), Some(ErrorCode::UndoConflict));
                    prop_assert_eq!(now(), before);
                    bump(&seen.conflicts);
                    continue;
                }
                prop_assert!(r.is_ok(), "{:?}", r);
                prop_assert_eq!(now(), apply(&before, &entry.before, &keys));
                bump(&seen.undos);
                let g = undo_guarantee(&entry.command_type).expect("a guarantee row");
                prop_assert!(g.refs && g.head);
                model[top].status = EntryStatus::Undone;
            }
            ModelCommand::Redo => {
                let before = now();
                let next = model.iter().position(|e| e.status == EntryStatus::Undone);
                let r = h.redo().await;
                let Some(next) = next else {
                    prop_assert_eq!(code(&r), Some(ErrorCode::NotFound));
                    continue;
                };
                let entry = &model[next];
                let keys = changed(&entry.before, &entry.after);
                let conflict = keys.iter().any(|k| before.get(k) != entry.before.get(k));
                if conflict {
                    prop_assert_eq!(code(&r), Some(ErrorCode::UndoConflict));
                    prop_assert_eq!(now(), before);
                    bump(&seen.conflicts);
                    continue;
                }
                prop_assert!(r.is_ok(), "{:?}", r);
                prop_assert_eq!(now(), apply(&before, &entry.after, &keys));
                bump(&seen.redos);
                model[next].status = EntryStatus::Done;
            }
            other => {
                let Some((command_type, params)) = spec_of(other) else {
                    continue;
                };
                let before = now();
                let r = h.run(command_type, params).await;
                let after = now();
                let result = match r {
                    Err(e) => {
                        prop_assert!(
                            matches!(
                                e.code(),
                                ErrorCode::PreconditionFailed | ErrorCode::NotFound
                            ),
                            "{:?}",
                            e
                        );
                        prop_assert_eq!(after, before);
                        bump(&seen.refused);
                        continue;
                    }
                    Ok(result) => result,
                };
                bump(&seen.runs);
                prop_assert!(result.journal_entry_id.is_some());
                model.retain(|e| e.status != EntryStatus::Undone);
                model.push(ModelEntry {
                    command_type: command_type.to_owned(),
                    before,
                    after,
                    status: EntryStatus::Done,
                });
            }
        }
    }
    // The journal agrees with the model.
    let journal: Vec<(String, EntryStatus)> = h
        .journal
        .entries(&h.session)
        .into_iter()
        .map(|e| (e.entry_type, e.status))
        .collect();
    let expected: Vec<(String, EntryStatus)> = model
        .iter()
        .map(|e| (e.command_type.clone(), e.status))
        .collect();
    prop_assert_eq!(journal, expected);
    Ok(())
}

/// TS `FC_NUM_RUNS ?? 100`; `PROPTEST_CASES` raises it in nightly runs.
#[allow(
    clippy::disallowed_methods,
    reason = "test configuration: the proptest case count comes from the environment"
)]
fn cases() -> u32 {
    std::env::var("PROPTEST_CASES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(100)
}

#[test]
fn random_command_undo_redo_sequences_restore_observable_state_per_undo_guarantees() {
    let seen = Seen::default();
    let mut runner = TestRunner::new(Config {
        cases: cases(),
        failure_persistence: None,
        ..Config::default()
    });
    let outcome = runner.run(&prop::collection::vec(arb_step(), 8..=30), |steps| {
        run(check(&steps, &seen))
    });
    if let Err(e) = outcome {
        panic!("{e}");
    }
    let get = |c: &AtomicUsize| c.load(Ordering::Relaxed);
    assert!(get(&seen.runs) > 100, "runs {}", get(&seen.runs));
    assert!(get(&seen.undos) > 20, "undos {}", get(&seen.undos));
    assert!(get(&seen.redos) > 5, "redos {}", get(&seen.redos));
    assert!(get(&seen.conflicts) > 0, "conflicts");
    assert!(get(&seen.refused) > 0, "refused");
}

#[test]
fn a_fixed_scenario_with_conflicts_and_redo() {
    let files = |pairs: &[(&str, &str)]| -> BTreeMap<String, Option<String>> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), Some((*v).to_owned())))
            .collect()
    };
    let c = |m: ModelCommand| Step::Command(m);
    let steps = [
        c(ModelCommand::Commit {
            message: "one".to_owned(),
            files: files(&[("README.md", "x\n")]),
        }),
        c(ModelCommand::BranchCreate {
            name: "feature".to_owned(),
        }),
        c(ModelCommand::TagCreate {
            name: "v1".to_owned(),
            annotated: false,
        }),
        c(ModelCommand::Undo),
        Step::External {
            r#ref: "refs/tags/v1",
            to: ExternalTo::First,
        },
        c(ModelCommand::Redo),
        c(ModelCommand::Undo),
        Step::External {
            r#ref: "refs/heads/main",
            to: ExternalTo::First,
        },
        c(ModelCommand::Undo),
        c(ModelCommand::Reset {
            mode: ModelResetMode::Hard,
            steps: 0,
        }),
        c(ModelCommand::Undo),
        c(ModelCommand::Redo),
        c(ModelCommand::Stage {
            files: files(&[("with space.txt", "ü\n")]),
        }),
        c(ModelCommand::Undo),
        c(ModelCommand::Redo),
        c(ModelCommand::Redo),
    ];
    let seen = Seen::default();
    run(check(&steps, &seen)).unwrap();
}
