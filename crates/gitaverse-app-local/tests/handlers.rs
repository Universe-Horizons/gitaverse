//! Port of `local/handlers.test.ts`: every local handler's static contract (one handler per
//! command kind, its category, cancellation class, `describe`, `touches`, `refs_touched`,
//! `discards_worktree`, its undo guarantees row, and its parameter validation: valid samples
//! pass with defaults, invalid ones fail).
//!
//! TS runs `describe.each(localCommandKinds)` with three cases per kind; here each of the three
//! checks is one test that loops over every kind (the failure message names the kind).

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "tests: assertions"
)]

mod support;

use std::sync::Arc;

use gitaverse_app_commands::{
    AllowDuringOperation, AnyCommandHandler, COMMAND_KINDS, CancellationClass, CommandCategory,
    CommandRegistry, OperationKind, PreparedCommand, RefsTouched, WorktreeGuarantee,
    undo_guarantee,
};
use gitaverse_app_local::LOCAL_COMMAND_KINDS;
use gitaverse_domain::{CHANGE_AREAS, ChangeArea};
use gitaverse_ports::Pathspec;
use serde_json::{Value, json};
use support::handlers;

fn oid() -> String {
    "a".repeat(40)
}

fn sel() -> Value {
    json!({ "path": "src/a.ts", "hunks": [{ "index": 0, "lines": [1, 2] }] })
}

/// A valid sample and invalid variants per kind.
fn samples(kind: &str) -> (Value, Vec<Value>) {
    let oid = oid();
    let sel = sel();
    match kind {
        "stage" => (
            json!({ "paths": ["a.txt", "dir/"] }),
            vec![
                json!({ "paths": [] }),
                json!({ "paths": ["../x"] }),
                json!({ "paths": ["/abs"] }),
                json!({}),
            ],
        ),
        "unstage" => (
            json!({ "paths": "all" }),
            vec![json!({ "paths": "some" }), json!({ "paths": ["a\u{0}b"] })],
        ),
        "stageHunks" => (
            json!({ "selection": sel }),
            vec![
                json!({ "selection": { "path": "a", "hunks": [] } }),
                json!({ "selection": { "path": "a", "hunks": [{ "index": -1 }] } }),
            ],
        ),
        "unstageHunks" => (
            json!({ "selection": sel, "context": 0 }),
            vec![json!({ "selection": sel, "context": -1 })],
        ),
        "applyPatch" => (
            json!({ "patch": "diff --git a/x b/x\n" }),
            vec![
                json!({ "patch": "" }),
                json!({ "patch": "p", "index": false, "worktree": false }),
            ],
        ),
        "discard" => (
            json!({ "target": { "kind": "paths", "paths": ["a.txt"] }, "untracked": true, "ignored": true }),
            vec![
                json!({ "target": { "kind": "nope" } }),
                json!({ "target": { "kind": "paths", "paths": [] } }),
            ],
        ),
        "clean" | "submodule.init" => (json!({}), vec![json!({ "paths": [] })]),
        "revertHunkFromCommit" => (
            json!({ "oid": oid, "selection": sel }),
            vec![json!({ "oid": "zz", "selection": sel })],
        ),
        "restoreFromCommit" => (
            json!({ "oid": oid.to_uppercase(), "paths": ["a.txt"] }),
            vec![json!({ "oid": oid, "paths": [] })],
        ),
        "commit" => (
            json!({ "message": "Subject\n\nBody", "coAuthors": [{ "name": "A", "email": "a@x" }] }),
            vec![
                json!({ "message": "   " }),
                json!({ "message": "nul\u{0}" }),
                json!({ "message": "x", "coAuthors": [{ "name": "A", "email": "" }] }),
            ],
        ),
        "commit.amendMessage" => (
            json!({ "message": "Reword" }),
            vec![json!({ "message": "" })],
        ),
        "branch.create" => (
            json!({ "name": "feature/x", "startPoint": "HEAD~1" }),
            vec![
                json!({ "name": "a..b" }),
                json!({ "name": "refs/tags/x" }),
                json!({ "name": "-x" }),
            ],
        ),
        "branch.delete" => (
            json!({ "names": ["a", "refs/heads/b"] }),
            vec![
                json!({ "names": [] }),
                json!({ "names": ["bad..name"], "remote": false, "force": false }),
                json!({ "names": ["-x"], "remote": true }),
                json!({ "names": ["x y"] }),
            ],
        ),
        "branch.rename" => (
            json!({ "from": "a", "to": "b" }),
            vec![json!({ "from": "a" }), json!({ "from": "a", "to": "b..c" })],
        ),
        "branch.checkout" => (
            json!({ "target": "main", "policy": "autostash" }),
            vec![
                json!({ "target": "main", "policy": "yolo" }),
                json!({ "target": "" }),
            ],
        ),
        "branch.setUpstream" => (
            json!({ "branch": "main", "upstream": "origin/main" }),
            vec![
                json!({ "branch": "main" }),
                json!({ "branch": "main", "upstream": "" }),
            ],
        ),
        "tag.create" => (
            json!({ "name": "v1.0", "message": "Release" }),
            vec![
                json!({ "name": "v1^" }),
                json!({ "name": "refs/heads/x" }),
                json!({ "name": "-v" }),
            ],
        ),
        "tag.delete" => (json!({ "names": ["v1"] }), vec![json!({ "names": [] })]),
        "tag.rename" => (
            json!({ "from": "v1", "to": "v2" }),
            vec![json!({ "from": "v1", "to": "bad name" })],
        ),
        "tag.move" => (
            json!({ "name": "v1", "target": "HEAD" }),
            vec![json!({ "name": "v1" })],
        ),
        "stash.push" => (
            json!({ "message": "wip", "paths": ["a.txt"] }),
            vec![
                json!({ "staged": true, "keepIndex": true }),
                json!({ "message": "bad\u{1}" }),
            ],
        ),
        "stash.apply" => (
            json!({ "index": 0 }),
            vec![json!({ "index": -1 }), json!({ "index": 1.5 })],
        ),
        "stash.pop" => (
            json!({ "index": 3, "reinstateIndex": true }),
            vec![json!({})],
        ),
        "stash.drop" => (json!({ "indices": [0, 2] }), vec![json!({ "indices": [] })]),
        "stash.applyPaths" => (
            json!({ "index": 0, "paths": ["a.txt"] }),
            vec![json!({ "index": 0, "paths": [] })],
        ),
        "stash.rename" => (
            json!({ "index": 0, "message": "better" }),
            vec![json!({ "index": 0, "message": " " })],
        ),
        "reset" => (
            json!({ "target": "HEAD~2", "mode": "hard" }),
            vec![json!({ "target": "HEAD", "mode": "merge" })],
        ),
        "revert" => (
            json!({ "oids": [oid], "mainline": 1 }),
            vec![
                json!({ "oids": [] }),
                json!({ "oids": [oid], "mainline": 0 }),
            ],
        ),
        "worktree.add" => (
            json!({ "path": "/tmp/wt", "newBranch": "x" }),
            vec![
                json!({ "path": "relative" }),
                json!({ "path": "/tmp/wt", "branch": "a", "detach": true }),
            ],
        ),
        "worktree.remove" => (json!({ "path": "/tmp/wt" }), vec![json!({ "path": "" })]),
        "worktree.lock" => (
            json!({ "path": "/tmp/wt", "reason": "usb" }),
            vec![json!({ "path": "/tmp/wt", "reason": "a\u{0}" })],
        ),
        "worktree.unlock" => (json!({ "path": "C:\\wt" }), vec![json!({})]),
        "worktree.prune" => (
            json!({ "paths": ["/tmp/wt"] }),
            vec![
                json!({}),
                json!({ "paths": [] }),
                json!({ "paths": ["wt"] }),
                json!({ "paths": ["/tmp/wt"], "extra": true }),
            ],
        ),
        "submodule.add" => (
            json!({ "url": "https://example.com/r.git", "path": "vendor/r" }),
            vec![
                json!({ "url": "-oops", "path": "x" }),
                json!({ "url": "u", "path": "../x" }),
            ],
        ),
        "submodule.update" => (
            json!({ "paths": ["vendor/r"] }),
            vec![json!({ "paths": ["/abs"] })],
        ),
        "submodule.remove" => (json!({ "path": "vendor/r" }), vec![json!({})]),
        "ignore.add" => (
            json!({ "pattern": "*.log" }),
            vec![
                json!({ "pattern": "" }),
                json!({ "pattern": "a\nb" }),
                json!({ "pattern": "# comment" }),
                json!({ "pattern": "x", "file": "other" }),
            ],
        ),
        "ignore.stopTracking" => (json!({ "paths": ["a.txt"] }), vec![json!({ "paths": [] })]),
        "hooks.setHooksPath" => (
            json!({ "path": null }),
            vec![json!({ "path": "" }), json!({ "path": " x" })],
        ),
        "hooks.setEnabled" => (
            json!({ "name": "pre-commit", "enabled": false }),
            vec![
                json!({ "name": "../x", "enabled": true }),
                json!({ "name": "pre-commit.sample", "enabled": true }),
            ],
        ),
        other => panic!("missing sample for {other}"),
    }
}

fn handler(kind: &str) -> Arc<dyn AnyCommandHandler> {
    handlers()
        .remove(kind)
        .unwrap_or_else(|| panic!("no handler for {kind}"))
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "callers pass `json!` literals, as the TS tests pass object literals"
)]
fn parse(kind: &str, params: Value) -> Arc<dyn PreparedCommand> {
    handler(kind)
        .prepare(&params)
        .unwrap_or_else(|issues| panic!("{kind} {params}: {issues:?}"))
}

fn names(refs: RefsTouched) -> Vec<String> {
    match refs {
        RefsTouched::Names(n) => n.iter().map(|r| r.as_str().to_owned()).collect(),
        other => panic!("expected names, got {other:?}"),
    }
}

#[expect(
    clippy::unnecessary_wraps,
    reason = "compared with `discards_worktree()`, which is an Option"
)]
fn dot() -> Option<Vec<Pathspec>> {
    Some(vec![Pathspec::new(".")])
}

// localHandlers

#[test]
fn has_exactly_one_handler_per_local_command_kind_every_round_1_kind_but_signing() {
    let all = handlers();
    let mut types: Vec<&str> = all.keys().map(String::as_str).collect();
    types.sort_unstable();
    let mut kinds = LOCAL_COMMAND_KINDS.to_vec();
    kinds.sort_unstable();
    assert_eq!(types, kinds);
    assert_eq!(
        gitaverse_app_local::local_handlers(&gitaverse_app_local::LocalHandlerDeps::new(Arc::new(
            gitaverse_testing::InMemoryFileSystem::new()
        )))
        .len(),
        LOCAL_COMMAND_KINDS.len()
    );
    let mut with_signing = LOCAL_COMMAND_KINDS.to_vec();
    with_signing.push("signing.configure");
    with_signing.sort_unstable();
    let mut every = COMMAND_KINDS.to_vec();
    every.sort_unstable();
    assert_eq!(with_signing, every);
}

#[test]
fn registers_into_a_registry_without_conflicts() {
    let registry = CommandRegistry::new();
    for h in handlers().into_values() {
        registry.register(h).unwrap().detach();
    }
    let list = registry.list();
    assert_eq!(list.len(), LOCAL_COMMAND_KINDS.len());
    assert!(list.iter().all(|d| d.category == CommandCategory::Local));
}

#[test]
fn every_handler_has_an_undo_guarantees_row_only_prune_and_submodule_update_are_not_undoable() {
    let all = handlers();
    for kind in all.keys() {
        assert!(undo_guarantee(kind).is_some(), "{kind}");
    }
    let mut not_undoable: Vec<&str> = all
        .values()
        .filter(|h| !h.undoable())
        .map(|h| h.command_type())
        .collect();
    not_undoable.sort_unstable();
    assert_eq!(not_undoable, ["submodule.update", "worktree.prune"]);
}

#[test]
fn local_writes_are_queued_only_except_submodule_update_cooperative() {
    for h in handlers().values() {
        let want = if h.command_type() == "submodule.update" {
            CancellationClass::Cooperative
        } else {
            CancellationClass::QueuedOnly
        };
        assert_eq!(h.cancellable(), want, "{}", h.command_type());
    }
}

#[test]
fn commands_that_discard_worktree_data_are_the_ones_whose_guarantee_is_backup_only_or_that_back_up()
{
    for kind in LOCAL_COMMAND_KINDS {
        let p = parse(kind, samples(kind).0);
        let guarantee = undo_guarantee(kind).unwrap();
        if guarantee.worktree == WorktreeGuarantee::BackupOnly && kind != "stash.drop" {
            assert!(p.discards_worktree().is_some(), "{kind}");
        }
    }
}

// describe.each(localCommandKinds)

#[test]
fn accepts_a_valid_sample_and_rejects_invalid_ones() {
    for kind in LOCAL_COMMAND_KINDS {
        let h = handler(kind);
        let (valid, invalid) = samples(kind);
        if let Err(issues) = Arc::clone(&h).prepare(&valid) {
            panic!("{kind}: {valid} rejected: {issues:?}");
        }
        for bad in invalid {
            assert!(
                Arc::clone(&h).prepare(&bad).is_err(),
                "{kind}: {bad} accepted"
            );
        }
    }
}

#[test]
fn parsing_is_idempotent_the_journal_stores_parsed_params_and_parses_them_again() {
    for kind in LOCAL_COMMAND_KINDS {
        let once = parse(kind, samples(kind).0).params().clone();
        let twice = parse(kind, once.clone()).params().clone();
        assert_eq!(twice, once, "{kind}");
        let text = serde_json::to_string(&once).unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&text).unwrap(),
            once,
            "{kind}"
        );
    }
}

#[test]
fn describes_touches_and_scopes_its_snapshot() {
    for kind in LOCAL_COMMAND_KINDS {
        let p = parse(kind, samples(kind).0);
        let d = p.describe();
        assert!(d.key.starts_with("local."), "{kind}: {}", d.key);
        assert!(!d.fallback.is_empty(), "{kind}");
        let touches = p.touches();
        assert!(!touches.is_empty(), "{kind}");
        for a in touches {
            assert!(CHANGE_AREAS.contains(&a), "{kind}");
        }
        if let RefsTouched::Names(refs) = p.refs_touched() {
            for r in refs {
                assert!(r.as_str().starts_with("refs/"), "{kind}: {r}");
            }
        }
        if let Some(discards) = p.discards_worktree() {
            for ps in discards {
                assert!(!ps.path.is_empty(), "{kind}");
            }
        }
    }
}

// metadata details

#[test]
fn stage_unstage_touch_only_the_index() {
    let p = parse("stage", json!({ "paths": "all" }));
    assert_eq!(p.touches(), [ChangeArea::Index]);
    assert_eq!(p.discards_worktree(), None);
    assert_eq!(names(p.refs_touched()), Vec::<String>::new());
}

#[test]
fn discard_backs_up_its_paths_ignored_files_only_on_request_and_touches_the_index_with_staged() {
    let p = parse(
        "discard",
        json!({ "target": { "kind": "paths", "paths": ["a", "b"] } }),
    );
    assert_eq!(
        p.discards_worktree(),
        Some(vec![Pathspec::new("a"), Pathspec::new("b")])
    );
    assert!(!p.discards_ignored());
    assert_eq!(p.touches(), [ChangeArea::Worktree]);
    let all = parse(
        "discard",
        json!({ "target": { "kind": "paths", "paths": "all" }, "staged": true, "untracked": true, "ignored": true }),
    );
    assert_eq!(all.discards_worktree(), dot());
    assert!(all.discards_ignored());
    assert_eq!(all.touches(), [ChangeArea::Index, ChangeArea::Worktree]);
    let lines = parse(
        "discard",
        json!({ "target": { "kind": "hunks", "selection": sel() } }),
    );
    assert_eq!(
        lines.discards_worktree(),
        Some(vec![Pathspec::new("src/a.ts")])
    );
    assert!(lines.describe().fallback.contains("src/a.ts"));
    assert!(parse("clean", json!({ "ignored": true })).discards_ignored());
}

#[test]
fn commit_and_reset_snapshot_the_head_branch_reset_backs_up_the_worktree_only_for_hard_keep() {
    assert_eq!(
        parse("commit", json!({ "message": "x" })).refs_touched(),
        RefsTouched::Head
    );
    assert_eq!(
        parse("commit", json!({ "message": "Fix bug\n\nbody" }))
            .describe()
            .fallback,
        "Commit: Fix bug"
    );
    assert_eq!(
        parse("commit", json!({ "message": "x", "amend": true }))
            .describe()
            .key,
        "local.commit.describeAmend"
    );
    let reset = |mode: &str| parse("reset", json!({ "target": "HEAD", "mode": mode }));
    assert_eq!(reset("soft").discards_worktree(), None);
    assert_eq!(reset("mixed").discards_worktree(), None);
    assert_eq!(reset("hard").discards_worktree(), dot());
    assert_eq!(reset("keep").discards_worktree(), dot());
    assert_eq!(
        reset("soft").touches(),
        [ChangeArea::Head, ChangeArea::Refs]
    );
    assert_eq!(
        reset("mixed").touches(),
        [ChangeArea::Head, ChangeArea::Refs, ChangeArea::Index]
    );
}

#[test]
fn branch_and_tag_commands_name_the_refs_they_touch_short_names_completed() {
    assert_eq!(
        names(parse("branch.create", json!({ "name": "x" })).refs_touched()),
        ["refs/heads/x"]
    );
    assert_eq!(
        names(
            parse(
                "branch.delete",
                json!({ "names": ["x", "refs/heads/x", "y"] })
            )
            .refs_touched()
        ),
        ["refs/heads/x", "refs/heads/y"]
    );
    assert_eq!(
        names(
            parse(
                "branch.delete",
                json!({ "names": ["origin/x"], "remote": true })
            )
            .refs_touched()
        ),
        ["refs/remotes/origin/x"]
    );
    assert_eq!(
        names(parse("branch.rename", json!({ "from": "a", "to": "b" })).refs_touched()),
        ["refs/heads/a", "refs/heads/b"]
    );
    assert_eq!(
        names(parse("branch.checkout", json!({ "target": "main" })).refs_touched()),
        Vec::<String>::new()
    );
    assert_eq!(
        names(
            parse(
                "branch.checkout",
                json!({ "target": "main", "createBranch": "n" })
            )
            .refs_touched()
        ),
        ["refs/heads/n"]
    );
    assert_eq!(
        parse("branch.checkout", json!({ "target": "main" })).discards_worktree(),
        dot()
    );
    assert_eq!(
        names(parse("tag.rename", json!({ "from": "v1", "to": "v2" })).refs_touched()),
        ["refs/tags/v1", "refs/tags/v2"]
    );
    assert_eq!(
        names(parse("tag.move", json!({ "name": "v1", "target": "HEAD" })).refs_touched()),
        ["refs/tags/v1"]
    );
    assert_eq!(
        parse("tag.delete", json!({ "names": ["a", "b"] }))
            .describe()
            .fallback,
        "Delete 2 tags"
    );
}

#[test]
fn stash_commands_never_snapshot_refs_stash_their_undo_rewrites_the_list() {
    for k in [
        "stash.push",
        "stash.apply",
        "stash.pop",
        "stash.drop",
        "stash.applyPaths",
        "stash.rename",
    ] {
        assert_eq!(
            names(parse(k, samples(k).0).refs_touched()),
            Vec::<String>::new(),
            "{k}"
        );
    }
    assert_eq!(
        parse("stash.drop", json!({ "indices": [1, 2] }))
            .describe()
            .fallback,
        "Delete 2 stashes"
    );
}

#[test]
fn commit_and_staging_may_run_during_an_operation_history_rewrites_may_not() {
    assert_eq!(
        handler("commit").allow_during_operation(),
        AllowDuringOperation::Only(vec![
            OperationKind::Merge,
            OperationKind::CherryPick,
            OperationKind::Revert
        ])
    );
    assert_eq!(
        handler("stage").allow_during_operation(),
        AllowDuringOperation::Any
    );
    assert_eq!(
        handler("discard").allow_during_operation(),
        AllowDuringOperation::Any
    );
    for k in [
        "reset",
        "revert",
        "branch.checkout",
        "stash.push",
        "stash.pop",
    ] {
        assert_eq!(
            handler(k).allow_during_operation(),
            AllowDuringOperation::Never,
            "{k}"
        );
    }
}
