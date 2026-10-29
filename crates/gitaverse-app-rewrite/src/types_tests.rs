//! Rust additions (rust-coding-standards.md §13.4, §13.5): the parameters and results of every
//! rewrite command keep the TS JSON shape and survive a JSON round trip (the journal replays
//! them).

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use crate::types::{
    AbortResult, CherryPickParams, CherryPickResult, FastForwardParams, GitflowFinishParams,
    GitflowFinishResult, GitflowInitParams, GitflowInitResult, GitflowStartParams,
    GitflowStartResult, MarkResolvedParams, MergeParams, REWRITE_COMMAND_KINDS, RebaseParams,
    ResolveParams, ResolvedResult, RewriteOutcome, SequenceResult, SequencerParams,
    SquashMergeParams, TakeSideParams,
};

/// Parses `v` as `T`, writes it back and checks the JSON is unchanged.
#[track_caller]
fn round_trip<T: Serialize + DeserializeOwned>(v: &Value) {
    let parsed: T = serde_json::from_value(v.clone()).unwrap();
    assert_eq!(&serde_json::to_value(&parsed).unwrap(), v);
}

fn head() -> Value {
    json!({ "ref": "refs/heads/main", "oid": "a".repeat(40) })
}

fn outcome() -> Value {
    json!({
        "status": "stopped",
        "reason": "conflicts",
        "operation": "merge",
        "conflicts": [{ "path": "x.txt", "kind": "bothModified", "type": "file" }],
        "autostash": "applied",
        "pre": head(),
        "post": { "ref": null, "oid": null },
        "target": { "ref": null, "before": "b".repeat(40) },
        "refs": [{ "ref": "refs/heads/main", "before": null, "after": "c".repeat(40) }],
        "indexBefore": null,
        "staged": { "index": null }
    })
}

#[test]
fn every_result_survives_a_json_round_trip_in_the_ts_shape() {
    round_trip::<RewriteOutcome>(&outcome());
    let mut picked = outcome();
    picked["picked"] = json!(2);
    round_trip::<CherryPickResult>(&picked);
    round_trip::<SequenceResult>(&json!({
        "status": "stopped", "reason": "edit", "operation": "rebase", "conflicts": [], "head": null
    }));
    round_trip::<SequenceResult>(
        &json!({ "status": "upToDate", "conflicts": [], "head": "a".repeat(40) }),
    );
    round_trip::<AbortResult>(&json!({ "aborted": "cherryPick", "head": null }));
    round_trip::<ResolvedResult>(&json!({ "paths": ["a", "b"], "remaining": 3 }));
    round_trip::<GitflowInitResult>(&json!({
        "previous": { "gitflow.branch.master": null, "gitflow.prefix.feature": "f/" },
        "created": [{ "ref": "refs/heads/develop", "before": null, "after": "a".repeat(40) }]
    }));
    round_trip::<GitflowStartResult>(&json!({
        "branch": "refs/heads/feature/x", "oid": "a".repeat(40), "pre": head()
    }));
    round_trip::<GitflowFinishResult>(&json!({
        "branch": "refs/heads/release/1", "mergedInto": ["refs/heads/main"], "tag": "refs/tags/v1",
        "pre": head(), "post": head(), "refs": []
    }));
}

#[test]
fn every_parameter_record_keeps_the_ts_shape() {
    round_trip::<MergeParams>(&json!({
        "source": "feature", "ff": "no", "message": "M", "allowUnrelatedHistories": true, "noVerify": false
    }));
    round_trip::<FastForwardParams>(&json!({ "branch": "x", "target": "main" }));
    round_trip::<SquashMergeParams>(&json!({ "source": "f", "allowUnrelatedHistories": false }));
    for merges in [json!(false), json!(true), json!("rebase-cousins")] {
        round_trip::<RebaseParams>(&json!({
            "upstream": "main", "onto": "x", "from": "y", "to": "z", "root": false,
            "plan": [
                { "action": "pick", "oid": "a".repeat(40), "subject": "s" },
                { "action": "fixup", "oid": "b".repeat(40), "fixupMessage": "use" },
                { "action": "exec", "command": "make" },
                { "action": "break" },
                { "action": "label", "label": "l" },
                { "action": "reset", "label": "l" },
                { "action": "merge", "heads": ["l"], "original": "c".repeat(40), "message": "m" },
                { "action": "update-ref", "ref": "refs/heads/s" }
            ],
            "rebaseMerges": merges, "autostash": false, "updateRefs": true
        }));
    }
    assert!(
        serde_json::from_value::<RebaseParams>(json!({ "upstream": "m", "rebaseMerges": "x" }))
            .is_err()
    );
    round_trip::<CherryPickParams>(&json!({
        "oids": ["a".repeat(40)], "mainline": 1, "noCommit": true, "recordOrigin": false,
        "allowEmpty": false, "keepRedundant": true
    }));
    round_trip::<SequencerParams>(&json!({ "expect": "revert" }));
    round_trip::<SequencerParams>(&json!({}));
    round_trip::<TakeSideParams>(&json!({ "paths": ["a"], "side": "theirs" }));
    round_trip::<ResolveParams>(
        &json!({ "path": "a", "content": { "kind": "text", "text": "x" } }),
    );
    round_trip::<ResolveParams>(&json!({ "path": "a", "content": { "kind": "delete" } }));
    round_trip::<MarkResolvedParams>(&json!({ "paths": ["a"] }));
    round_trip::<GitflowInitParams>(&json!({ "config": {
        "main": "main", "develop": "develop",
        "prefixes": { "feature": "f/", "bugfix": "b/", "release": "r/", "hotfix": "h/", "support": "s/" },
        "versionTagPrefix": "v"
    }}));
    round_trip::<GitflowStartParams>(&json!({ "kind": "hotfix", "name": "1", "base": "main" }));
    round_trip::<GitflowFinishParams>(&json!({
        "kind": "release", "name": "1", "tagMessage": "t", "keepBranch": false, "rebase": true
    }));
}

#[test]
fn every_command_kind_has_a_handler_with_that_type() {
    let types: Vec<String> = crate::handlers::rewrite_handlers()
        .iter()
        .map(|h| h.command_type().to_owned())
        .collect();
    assert_eq!(types, REWRITE_COMMAND_KINDS);
}

#[test]
fn every_rewrite_handler_has_its_undo_guarantee_row() {
    // rust-coding-standards.md §13.4: the registry against the table, so a new kind cannot
    // ship without its row.
    let registry = gitaverse_app_commands::CommandRegistry::new();
    for h in crate::handlers::rewrite_handlers() {
        registry.register(h).unwrap().detach();
    }
    let gaps = gitaverse_app_commands::undo_guarantee_gaps(&registry);
    assert!(gaps.is_empty(), "{gaps:?}");
    // Conflict resolution and sequencer steps are undone through the operation's entry.
    let not_undoable: Vec<&str> = REWRITE_COMMAND_KINDS
        .into_iter()
        .filter(|k| !gitaverse_app_commands::undo_guarantee(k).unwrap().undoable)
        .collect();
    assert_eq!(
        not_undoable,
        [
            "rewrite.continue",
            "rewrite.skip",
            "rewrite.abort",
            "conflict.takeSide",
            "conflict.resolve",
            "conflict.markResolved",
        ]
    );
}
