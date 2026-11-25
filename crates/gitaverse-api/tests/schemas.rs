//! Port of `packages/api/src/schemas/schemas.test.ts`. Field paths are written as the server
//! reports them (`refs[1]`; the TS test helper joined zod paths with dots: `refs.1`).

#![allow(
    clippy::unwrap_used,
    clippy::panic,
    clippy::expect_used,
    clippy::assert_is_empty,
    clippy::cast_precision_loss,
    clippy::float_cmp,
    clippy::type_complexity,
    reason = "test code"
)]

use gitaverse_api::{
    AppstateSetParams, BlobInfoParams, BlobReadParams, CommitDetailsParams, CommitsSearchParams,
    DiffSummaryParams, GraphOpenParams, GraphRowsParams, Method, NoParams, Payload,
    RefsEnrichParams, StatusGetParams, Validate, decode_params, is_envelope, methods,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

fn fields<T>(params: Value) -> Vec<String>
where
    T: DeserializeOwned + Validate + Clone + Send + Sync + 'static,
{
    match decode_params::<T>(Payload::Json(params)) {
        Ok(_) => Vec::new(),
        Err(issues) => {
            let mut out: Vec<String> = Vec::new();
            for i in issues {
                if !out.contains(&i.path) {
                    out.push(i.path);
                }
            }
            out
        }
    }
}

fn ok<T>(params: Value) -> bool
where
    T: DeserializeOwned + Validate + Clone + Send + Sync + 'static,
{
    decode_params::<T>(Payload::Json(params)).is_ok()
}

fn oid() -> String {
    "a".repeat(40)
}

fn oid256() -> String {
    "b".repeat(64)
}

// --- envelope schema --------------------------------------------------------------------------

#[test]
fn accepts_well_formed_envelopes() {
    let good = [
        json!({ "kind": "request", "id": "1", "method": "a.b", "params": {} }),
        json!({
            "kind": "request", "id": "1", "method": "a.b", "params": null,
            "meta": { "priority": "background", "timeoutMs": 5, "correlationId": "x" }
        }),
        json!({ "kind": "response", "id": "1", "result": { "$bin": "Uint8Array", "b64": "AA==" } }),
        json!({ "kind": "response", "id": "" }),
        json!({
            "kind": "error", "id": "1",
            "error": { "code": "Internal", "message": { "key": "k", "fallback": "f" }, "retryable": false, "details": {} }
        }),
        json!({ "kind": "event", "event": "repo.changed", "payload": { "x": 1 } }),
        json!({ "kind": "cancel", "id": "x" }),
    ];
    for e in good {
        assert!(is_envelope(&e), "{e}");
    }
}

#[test]
fn rejects_malformed_envelopes() {
    let bad = [
        json!(null),
        json!("request"),
        json!({ "kind": "request", "id": "", "method": "a", "params": {} }),
        json!({ "kind": "request", "id": "1", "method": "", "params": {} }),
        json!({ "kind": "request", "id": "1", "method": "a", "params": {}, "meta": { "priority": "urgent" } }),
        json!({ "kind": "request", "id": "1", "method": "a", "params": {}, "meta": { "timeoutMs": -1 } }),
        json!({ "kind": "request", "id": "1", "method": "a", "params": {}, "meta": { "extra": 1 } }),
        json!({ "kind": "request", "id": "x".repeat(257), "method": "a", "params": {} }),
        json!({
            "kind": "error", "id": "1",
            "error": { "code": "Nope", "message": { "key": "k", "fallback": "f" }, "retryable": false, "details": {} }
        }),
        json!({ "kind": "event", "event": "", "payload": 1 }),
        json!({ "kind": "cancel", "id": "" }),
        json!({ "kind": "other" }),
    ];
    for e in bad {
        assert!(!is_envelope(&e), "{e}");
    }
}

// --- method parameter schemas -----------------------------------------------------------------

#[test]
fn validate_object_ids_sha1_and_sha256_ref_names_revisions_and_paths() {
    assert!(ok::<CommitDetailsParams>(
        json!({ "repoId": "r", "oid": oid() })
    ));
    assert!(ok::<CommitDetailsParams>(
        json!({ "repoId": "r", "oid": oid256() })
    ));
    // Upper-case hex is accepted (the domain parser lower-cases it); other text is not.
    assert!(ok::<CommitDetailsParams>(
        json!({ "repoId": "r", "oid": "A".repeat(40) })
    ));
    assert_eq!(
        fields::<CommitDetailsParams>(json!({ "repoId": "r", "oid": "g".repeat(40) })),
        ["oid"]
    );
    assert_eq!(
        fields::<CommitDetailsParams>(json!({ "repoId": "r", "oid": "a".repeat(39) })),
        ["oid"]
    );
    assert_eq!(
        fields::<RefsEnrichParams>(json!({
            "repoId": "r", "refs": ["refs/heads/ok", "refs/heads/a..b", "x.lock"]
        })),
        ["refs[1]", "refs[2]"]
    );
    assert_eq!(
        fields::<BlobReadParams>(json!({ "repoId": "r", "rev": "--output=x", "path": "a" })),
        ["rev"]
    );
    for path in ["/abs", "../up", "a/../b", ""] {
        assert!(
            !ok::<BlobInfoParams>(json!({ "repoId": "r", "rev": "HEAD", "path": path })),
            "{path}"
        );
    }
    for path in ["dir with space/ñ ü.txt", "a/b/c", ".hidden", "emoji 🚀.md"] {
        assert!(
            ok::<BlobInfoParams>(json!({ "repoId": "r", "rev": "HEAD", "path": path })),
            "{path}"
        );
    }
    assert_eq!(
        fields::<StatusGetParams>(json!({ "repoId": "with space" })),
        ["repoId"]
    );
    assert_eq!(
        fields::<StatusGetParams>(json!({ "repoId": "a\u{0}b" })),
        ["repoId"]
    );
}

#[test]
fn diff_specs_every_kind_unknown_kinds_and_stray_keys() {
    let ok_specs = [
        json!({ "kind": "worktree" }),
        json!({ "kind": "index" }),
        json!({ "kind": "head" }),
        json!({ "kind": "commit", "oid": oid() }),
        json!({ "kind": "commit", "oid": oid(), "parent": "first" }),
        json!({ "kind": "commit", "oid": oid(), "parent": "all" }),
        json!({ "kind": "commit", "oid": oid(), "parent": oid256() }),
        json!({ "kind": "range", "from": "main~2", "to": "HEAD" }),
        json!({ "kind": "stash", "index": 0 }),
        json!({ "kind": "commitVsWorktree", "oid": oid() }),
    ];
    for spec in ok_specs {
        assert!(
            ok::<DiffSummaryParams>(json!({ "repoId": "r", "spec": spec })),
            "{spec}"
        );
    }
    let bad_specs = [
        json!({ "kind": "tree" }),
        json!({ "kind": "worktree", "extra": 1 }),
        json!({ "kind": "commit", "oid": oid(), "parent": "second" }),
        json!({ "kind": "stash", "index": -1 }),
        json!({ "kind": "stash", "index": 1.5 }),
    ];
    for spec in bad_specs {
        assert!(
            !ok::<DiffSummaryParams>(json!({ "repoId": "r", "spec": spec })),
            "{spec}"
        );
    }
    // Deviation (PARITY.md): serde reports the first structural error only (JSON object keys
    // are visited in document order, serde_json `preserve_order`); zod reports
    // `options.context` and `options.algorithm`.
    assert_eq!(
        fields::<DiffSummaryParams>(json!({
            "repoId": "r", "spec": { "kind": "head" }, "options": { "context": -1, "algorithm": "fast" }
        })),
        ["options.context"]
    );
    assert_eq!(
        fields::<DiffSummaryParams>(json!({
            "repoId": "r", "spec": { "kind": "head" }, "options": { "context": -1 }
        })),
        ["options.context"]
    );
    assert_eq!(
        fields::<DiffSummaryParams>(json!({
            "repoId": "r", "spec": { "kind": "head" }, "options": { "algorithm": "fast" }
        })),
        ["options.algorithm"]
    );
    assert_eq!(
        fields::<DiffSummaryParams>(json!({
            "repoId": "r", "spec": { "kind": "head" }, "options": { "context": 10001 }
        })),
        ["options.context"]
    );
}

#[test]
fn graph_rows_window_bounds() {
    let f = fields::<GraphRowsParams>;
    assert!(f(json!({ "handle": "g", "from": 0, "to": 1000 })).is_empty());
    assert_eq!(f(json!({ "handle": "g", "from": 0, "to": 1001 })), ["to"]);
    assert_eq!(f(json!({ "handle": "g", "from": 10, "to": 9 })), ["to"]);
    assert_eq!(f(json!({ "handle": "g", "from": -1, "to": 2 })), ["from"]);
    assert_eq!(f(json!({ "handle": "g", "from": 0.5, "to": 2 })), ["from"]);
    assert_eq!(f(json!({ "handle": "", "from": 0, "to": 2 })), ["handle"]);
}

#[test]
fn graph_open_options_and_commit_queries_are_strict() {
    assert_eq!(
        fields::<GraphOpenParams>(json!({ "repoId": "r", "order": "random" })),
        ["order"]
    );
    assert_eq!(
        fields::<GraphOpenParams>(
            json!({ "repoId": "r", "layout": { "compact": true, "lanes": 3 } })
        ),
        ["layout"]
    );
    assert_eq!(
        fields::<GraphOpenParams>(json!({ "repoId": "r", "initialLimit": 0 })),
        ["initialLimit"]
    );
    let q = fields::<CommitsSearchParams>;
    assert!(
        q(json!({
            "repoId": "r",
            "query": { "pickaxe": { "text": "x", "regex": true }, "paths": [{ "path": "a", "magic": "glob" }] }
        }))
        .is_empty()
    );
    assert_eq!(
        q(json!({ "repoId": "r", "query": { "paths": [{ "path": "a\u{0}b" }] } })),
        ["query.paths[0].path"]
    );
    assert_eq!(
        q(json!({ "repoId": "r", "query": { "textIn": ["subject"] } })),
        ["query.textIn[0]"]
    );
    assert_eq!(
        q(json!({ "repoId": "r", "query": { "limit": 5 } })),
        ["query"]
    );
}

#[test]
fn optional_members_refuse_null() {
    // zod `.optional()` is not `.nullable()`: an absent member is fine, `null` is not (serde
    // alone would read `null` as absent).
    let open = fields::<GraphOpenParams>;
    for key in ["initialLimit", "filters", "order", "layout"] {
        assert_eq!(open(json!({ "repoId": "r", key: null })), [key], "{key}");
    }
    assert_eq!(
        open(json!({ "repoId": "r", "filters": { "hidden": null } })),
        ["filters.hidden"]
    );
    assert!(open(json!({ "repoId": "r" })).is_empty());
    let q = fields::<CommitsSearchParams>;
    assert_eq!(
        q(json!({ "repoId": "r", "query": {}, "cursor": null })),
        ["cursor"]
    );
    assert_eq!(
        q(json!({ "repoId": "r", "query": { "text": null } })),
        ["query.text"]
    );
    assert!(!ok::<DiffSummaryParams>(
        json!({ "repoId": "r", "spec": { "kind": "commit", "oid": oid(), "parent": null } })
    ));
    assert!(!ok::<DiffSummaryParams>(
        json!({ "repoId": "r", "spec": { "kind": "worktree" }, "options": null })
    ));
    assert!(!ok::<BlobReadParams>(
        json!({ "repoId": "r", "rev": "HEAD", "path": "a", "maxBytes": null })
    ));
    assert!(!ok::<gitaverse_api::ReposOpenParams>(
        json!({ "path": "/r", "visibility": null })
    ));
    assert!(!ok::<gitaverse_api::ConfigListParams>(
        json!({ "repoId": null })
    ));
    assert!(ok::<gitaverse_api::ConfigListParams>(json!({})));
    assert!(ok::<AppstateSetParams>(
        json!({ "key": "recents", "op": "touch", "path": "/a", "alias": "A" })
    ));
    assert!(!ok::<AppstateSetParams>(
        json!({ "key": "recents", "op": "touch", "path": "/a", "alias": null })
    ));
}

#[test]
fn app_state_set_operations() {
    let ok = ok::<AppstateSetParams>;
    assert!(ok(
        json!({ "key": "tabs", "op": "set", "tabs": [{ "repoPath": "/a", "order": 0 }] })
    ));
    assert!(!ok(json!({ "key": "tabs", "op": "add", "tabs": [] })));
    assert!(!ok(
        json!({ "key": "favourites", "op": "touch", "path": "/a" })
    ));
    assert!(!ok(json!({ "key": "recents", "op": "touch", "path": "" })));
    assert!(!ok(
        json!({ "key": "repoUi", "op": "update", "repoKey": "/a", "patch": { "unknown": 1 } })
    ));
    // Only `touch` declares an alias.
    assert!(ok(
        json!({ "key": "recents", "op": "touch", "path": "/a", "alias": "A" })
    ));
    assert!(!ok(
        json!({ "key": "recents", "op": "remove", "path": "/a", "alias": "A" })
    ));
}

/// Rust addition (F-020): tab kinds, the active tab and the window document.
#[test]
fn app_state_session_parameters() {
    let super_ok = |v| ok::<gitaverse_api::AppstateGetParams>(v);
    let ok = ok::<AppstateSetParams>;
    assert!(ok(
        json!({ "key": "tabs", "op": "set", "active": 1, "tabs": [
        { "repoPath": "/a", "order": 0, "kind": "repo" },
        { "repoPath": "", "order": 1, "kind": "start" },
        { "repoPath": "", "order": 2, "kind": "imagination" }
    ] })
    ));
    // A start tab with a path.
    assert!(!ok(json!({ "key": "tabs", "op": "set", "tabs": [
        { "repoPath": "/a", "order": 0, "kind": "start" }
    ] })));
    // A folder tab without one.
    assert!(!ok(json!({ "key": "tabs", "op": "set", "tabs": [
        { "repoPath": "", "order": 0, "kind": "folder" }
    ] })));
    // The active tab out of range.
    assert!(!ok(
        json!({ "key": "tabs", "op": "set", "active": 1, "tabs": [
        { "repoPath": "/a", "order": 0 }
    ] })
    ));
    assert!(!ok(
        json!({ "key": "tabs", "op": "set", "active": null, "tabs": [] })
    ));
    assert!(!ok(json!({ "key": "tabs", "op": "set", "tabs": [
        { "repoPath": "/a", "order": 0, "kind": "sketch" }
    ] })));
    let window = |geometry: Value| json!({ "key": "window", "op": "set", "geometry": geometry, "layout": {} });
    assert!(ok(window(
        json!({ "x": -10, "y": 0, "width": 1440, "height": 900, "mode": "windowed" })
    )));
    assert!(!ok(window(
        json!({ "x": 0, "y": 0, "width": 0, "height": 900, "mode": "windowed" })
    )));
    assert!(!ok(window(
        json!({ "x": 0, "y": 0, "width": 900, "height": 900, "mode": "tiled" })
    )));
    assert!(ok(
        json!({ "key": "window", "op": "set", "layout": { "theme": "hc" } })
    ));
    assert!(!ok(
        json!({ "key": "window", "op": "set", "layout": { "graphZoomMilli": 20000 } })
    ));
    assert!(super_ok(json!({ "key": "window" })));
}

/// Rust addition (F-148): the "What's new" record keeps its hashes as 16 lowercase hex digits.
#[test]
fn app_state_whats_new_parameters() {
    let get_ok = |v| ok::<gitaverse_api::AppstateGetParams>(v);
    let ok = ok::<AppstateSetParams>;
    let record = |id: &str| {
        json!({ "key": "whatsNew", "op": "record", "value": {
            "build": "0.0.0+0123456789ab", "recordedAt": 1,
            "entries": [{ "id": id, "content": "0123456789abcdef" }],
            "lastShown": [id] } })
    };
    assert!(ok(record("fedcba9876543210")));
    // An id of 15 hex digits is refused, and so is upper case.
    assert!(!ok(record("fedcba987654321")));
    assert!(!ok(record("FEDCBA9876543210")));
    assert!(!ok(json!({ "key": "whatsNew", "op": "record", "value": {
            "build": "", "recordedAt": 1, "entries": [] } })));
    assert!(!ok(json!({ "key": "whatsNew", "op": "set", "value": {
            "build": "b", "recordedAt": 1, "entries": [] } })));
    assert!(get_ok(json!({ "key": "whatsNew" })));
}

#[test]
fn every_method_has_params_and_result_types_parameterless_methods_are_strict() {
    // The method table is the set of marker types (compile time); the names are TS's.
    assert_eq!(<methods::AppVersion as Method>::NAME, "app.version");
    assert_eq!(
        <methods::DiffCombinedSummary as Method>::NAME,
        "diff.combinedSummary"
    );
    assert!(ok::<NoParams>(json!({})));
    assert!(!ok::<NoParams>(json!({ "x": 1 })));
}
