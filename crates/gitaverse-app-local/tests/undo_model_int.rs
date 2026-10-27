//! Port of `local/undo-model.int.test.ts`: a model-based property test over the local handler
//! set on real repositories: random sequences of commands (with worktree edits before some of
//! them), undo and redo. Invariants:
//!
//! - a failed command changes nothing;
//! - undo of the newest command restores exactly the observable state before it, redo exactly
//!   the state after it (commands that rewrite worktree files restore them from the backup);
//!   worktree edits made later (before another command) are external changes no undo reverts,
//!   so once one happened only HEAD, refs and index are compared for older entries;
//! - undo/redo with nothing to undo/redo answer `NotFound`.
//!
//! `FC_NUM_RUNS` raises the number of runs (nightly; default 12); each run builds a fresh
//! repository. fast-check's `asyncProperty` becomes a proptest property whose body runs the
//! sequence with `smol::block_on`.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git tests: assertions, and the tests read and write the fixture repositories \
              with std::fs (the crate under test still does no I/O)"
)]

mod support;

use std::collections::BTreeSet;
use std::sync::Mutex;

use gitaverse_application_testing::local::{LocalStack, open_local_stack};
use gitaverse_git_fixtures::{
    BranchOptions, CommitOptions, IsolatedGitEnv, ObservableState, RepoFixture, TagOptions,
};
use gitaverse_kernel::ErrorCode;
use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};
use serde_json::{Value, json};
use support::block;

const FILES: [&str; 3] = ["a.txt", "b.txt", "dir/c.txt"];
const BRANCHES: [&str; 3] = ["main", "feature", "topic"];
const TAGS: [&str; 2] = ["v1", "v2"];
const REVS: [&str; 4] = ["HEAD", "HEAD~1", "main", "feature"];
const CONTENTS: [&str; 4] = ["x\n", "y\n", "z z\n", "line 1\nline 2\n"];

#[derive(Debug, Clone)]
struct Edit {
    file: &'static str,
    content: &'static str,
}

/// A command with its parameters (and an optional worktree edit made just before it).
#[derive(Debug, Clone)]
enum Action {
    Command {
        command_type: &'static str,
        params: Value,
        edit: Option<Edit>,
    },
    Undo,
    Redo,
}

fn pick<T: Clone + std::fmt::Debug + 'static>(items: &'static [T]) -> impl Strategy<Value = T> {
    proptest::sample::select(items)
}

fn arb_edit() -> impl Strategy<Value = Edit> {
    (pick(&FILES), pick(&CONTENTS)).prop_map(|(file, content)| Edit { file, content })
}

fn step(
    command_type: &'static str,
    params: impl Strategy<Value = Value> + 'static,
    edit: bool,
) -> BoxedStrategy<Action> {
    if edit {
        (params, proptest::option::of(arb_edit()))
            .prop_map(move |(params, edit)| Action::Command {
                command_type,
                params,
                edit,
            })
            .boxed()
    } else {
        params
            .prop_map(move |params| Action::Command {
                command_type,
                params,
                edit: None,
            })
            .boxed()
    }
}

fn some_files() -> impl Strategy<Value = Vec<&'static str>> {
    proptest::sample::subsequence(FILES.to_vec(), 1..=FILES.len())
}

fn arb_action() -> impl Strategy<Value = Action> {
    prop_oneof![
        6 => Just(Action::Undo),
        4 => Just(Action::Redo),
        1 => step(
            "stage",
            prop_oneof![
                Just(json!({ "paths": "all" })),
                some_files().prop_map(|paths| json!({ "paths": paths })),
            ],
            true,
        ),
        1 => step("unstage", Just(json!({ "paths": "all" })), true),
        1 => step(
            "discard",
            some_files().prop_map(|paths| json!({
                "target": { "kind": "paths", "paths": paths },
                "staged": false, "untracked": false, "ignored": false
            })),
            true,
        ),
        1 => step(
            "commit",
            pick(&["c1", "c2"]).prop_map(|message| json!({
                "message": message, "amend": false, "noVerify": false, "coAuthors": [], "allowEmpty": true
            })),
            true,
        ),
        1 => step(
            "commit",
            Just(json!({ "message": "amended", "amend": true, "noVerify": false, "coAuthors": [], "allowEmpty": true })),
            false,
        ),
        1 => step(
            "branch.create",
            (pick(&BRANCHES), pick(&REVS), any::<bool>()).prop_map(|(name, start, force)| json!({
                "name": name, "startPoint": start, "force": force, "track": false
            })),
            false,
        ),
        1 => step(
            "branch.delete",
            pick(&BRANCHES).prop_map(|b| json!({ "names": [b], "force": true, "remote": false })),
            false,
        ),
        1 => step(
            "branch.rename",
            (pick(&BRANCHES), pick(&BRANCHES), any::<bool>()).prop_map(|(from, to, force)| json!({
                "from": from, "to": to, "force": force
            })),
            false,
        ),
        1 => step(
            "branch.checkout",
            (pick(&["main", "feature", "topic", "HEAD~1"]), pick(&["refuse", "force"]), any::<bool>())
                .prop_map(|(target, policy, detach)| json!({
                    "target": target, "policy": policy, "detach": detach
                })),
            true,
        ),
        1 => step(
            "tag.create",
            (pick(&TAGS), pick(&REVS), any::<bool>(), proptest::option::of(Just("notes")))
                .prop_map(|(name, target, force, message)| {
                    let mut p = json!({ "name": name, "target": target, "force": force });
                    if let Some(m) = message {
                        p["message"] = json!(m);
                    }
                    p
                }),
            false,
        ),
        1 => step("tag.delete", pick(&TAGS).prop_map(|t| json!({ "names": [t] })), false),
        1 => step(
            "tag.move",
            (pick(&TAGS), pick(&REVS)).prop_map(|(name, target)| json!({ "name": name, "target": target })),
            false,
        ),
        1 => step(
            "tag.rename",
            (pick(&TAGS), pick(&TAGS)).prop_map(|(from, to)| json!({ "from": from, "to": to })),
            false,
        ),
        1 => step(
            "stash.push",
            any::<bool>().prop_map(|keep| json!({
                "includeUntracked": false, "keepIndex": keep, "staged": false
            })),
            true,
        ),
        1 => step("stash.drop", Just(json!({ "indices": [0] })), false),
        1 => step("stash.rename", Just(json!({ "index": 0, "message": "renamed stash" })), false),
        1 => step(
            "reset",
            (pick(&REVS), pick(&["soft", "mixed", "hard", "keep"]))
                .prop_map(|(target, mode)| json!({ "target": target, "mode": mode })),
            true,
        ),
        1 => step("revert", Just(json!({ "oids": ["HEAD"], "noCommit": false })), true),
        1 => step(
            "ignore.add",
            (pick(&["*.log", "tmp/"]), pick(&["root", "exclude"]))
                .prop_map(|(pattern, file)| json!({ "pattern": pattern, "file": file })),
            false,
        ),
    ]
}

/// Sanity counters: the property must exercise journaled commands, undos and redos.
#[derive(Debug, Default)]
struct Exercised {
    journaled: usize,
    undone: usize,
    redone: usize,
    refused: usize,
    types: BTreeSet<String>,
}

#[derive(Debug, Clone)]
struct ModelEntry {
    before: ObservableState,
    after: ObservableState,
    /// The edit count when the command ran (its own edit included).
    epoch: usize,
}

/// The state to compare: everything, or HEAD/refs/index once later edits happened.
fn comparable(st: &ObservableState, exact: bool) -> ObservableState {
    if exact {
        st.clone()
    } else {
        ObservableState {
            tracked_hashes: std::collections::BTreeMap::default(),
            ..st.clone()
        }
    }
}

async fn run_action(
    s: &LocalStack,
    command_type: &str,
    params: &Value,
) -> gitaverse_kernel::Result<gitaverse_app_commands::CommandResult> {
    if command_type == "revert" {
        let head = s.git(&["rev-parse", "HEAD"]).trim().to_owned();
        return s
            .run("revert", json!({ "oids": [head], "noCommit": false }))
            .await;
    }
    s.run(command_type, params.clone()).await
}

async fn play(env: &IsolatedGitEnv, actions: &[Action], exercised: &Mutex<Exercised>) {
    let s = open_local_stack(
        RepoFixture::in_env(env)
            .commit(
                "a",
                CommitOptions::with_files([
                    ("a.txt", "a\n"),
                    ("b.txt", "b\n"),
                    ("dir/c.txt", "c\n"),
                ]),
            )
            .commit("b", CommitOptions::with_files([("a.txt", "a2\n")]))
            .branch("feature", BranchOptions::default())
            .tag("v1", TagOptions::at("a"))
            .commit("c", CommitOptions::with_files([("b.txt", "b3\n")]))
            .files([("dir/c.txt", "stashed\n")])
            .exec(["stash", "push", "-q", "-m", "seed"]),
    )
    .await;
    let mut ex = Exercised::default();
    let mut done: Vec<ModelEntry> = Vec::new();
    let mut undone: Vec<ModelEntry> = Vec::new();
    let mut epoch = 0usize;
    for a in actions {
        match a {
            Action::Undo => {
                let top = done.pop();
                let current = s.state();
                let r = s.undo().await;
                let Some(top) = top else {
                    assert_eq!(r.err().map(|e| e.code()), Some(ErrorCode::NotFound));
                    continue;
                };
                if let Err(e) = &r
                    && e.code() == ErrorCode::UndoConflict
                    && top.epoch != epoch
                {
                    // A later edit is in the way (e.g. re-applying a stash over it): refused,
                    // unchanged.
                    assert_eq!(s.state(), current);
                    ex.refused += 1;
                    done.push(top);
                    continue;
                }
                if let Err(e) = &r {
                    panic!("undo: {:?} {}", e.code(), e.message().fallback);
                }
                let exact = top.epoch == epoch;
                assert_eq!(
                    comparable(&s.state(), exact),
                    comparable(&top.before, exact)
                );
                ex.undone += 1;
                undone.push(top);
            }
            Action::Redo => {
                let top = undone.pop();
                let r = s.redo().await;
                let Some(top) = top else {
                    assert_eq!(r.err().map(|e| e.code()), Some(ErrorCode::NotFound));
                    continue;
                };
                if let Err(e) = &r {
                    panic!("redo: {:?} {}", e.code(), e.message().fallback);
                }
                let exact = top.epoch == epoch;
                assert_eq!(comparable(&s.state(), exact), comparable(&top.after, exact));
                ex.redone += 1;
                done.push(top);
            }
            Action::Command {
                command_type,
                params,
                edit,
            } => {
                let mut restore: Option<(std::path::PathBuf, Option<Vec<u8>>)> = None;
                if let Some(edit) = edit {
                    let path = s.abs(edit.file);
                    let previous = std::fs::read(&path).ok();
                    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                    std::fs::write(&path, edit.content).unwrap();
                    epoch += 1;
                    restore = Some((path, previous));
                }
                let before = s.state();
                let r = run_action(&s, command_type, params).await;
                let after = s.state();
                let r = match r {
                    Err(e) => {
                        assert_eq!(
                            after,
                            before,
                            "{command_type} failed with {:?} but changed the repository",
                            e.code()
                        );
                        // Only reached when the command failed and changed nothing: put the
                        // file back.
                        if let Some((path, previous)) = restore {
                            epoch -= 1;
                            match previous {
                                None => {
                                    let _gone = std::fs::remove_file(&path);
                                }
                                Some(bytes) => std::fs::write(&path, bytes).unwrap(),
                            }
                        }
                        continue;
                    }
                    Ok(r) => r,
                };
                if r.journal_entry_id.is_none() {
                    // Not journaled (nothing to stash): the history continues unchanged when
                    // nothing moved.
                    assert_eq!(after, before);
                    continue;
                }
                ex.journaled += 1;
                ex.types.insert((*command_type).to_owned());
                done.push(ModelEntry {
                    before,
                    after,
                    epoch,
                });
                undone.clear();
            }
        }
    }
    s.dispose().await;
    let mut total = exercised.lock().unwrap();
    total.journaled += ex.journaled;
    total.undone += ex.undone;
    total.redone += ex.redone;
    total.refused += ex.refused;
    total.types.extend(ex.types);
}

// undo model over the local handlers

#[test]
#[ignore = "real-git"]
fn random_command_undo_redo_sequences_restore_observable_state_exactly() {
    let runs: u32 = std::env::var("FC_NUM_RUNS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(12);
    let env = IsolatedGitEnv::new();
    let exercised = Mutex::new(Exercised::default());
    let mut runner = TestRunner::new(Config {
        cases: runs,
        failure_persistence: None,
        // Each case builds a real repository: shrink a little, not forever (fast-check's
        // `endOnFailure` stops at the first failure).
        max_shrink_iters: 16,
        ..Config::default()
    });
    runner
        .run(
            &proptest::collection::vec(arb_action(), 1..=10),
            |actions| {
                block(play(&env, &actions, &exercised));
                Ok(())
            },
        )
        .unwrap();
    let total = exercised.lock().unwrap();
    assert!(total.journaled > 0, "{total:?}");
    assert!(total.undone > 0, "{total:?}");
}
