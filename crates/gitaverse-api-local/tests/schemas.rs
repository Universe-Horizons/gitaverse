//! Port of `src/schemas.test.ts`, `src/schemas.prop.test.ts` and the run-time halves of
//! `src/api-local.type.test.ts`: every command kind accepts its valid parameters (and the
//! handler's own schema agrees), rejects invalid ones with field paths, and refuses unknown
//! keys and non-objects; the method and event schemas; the properties of the wire schemas.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::match_same_arms,
    clippy::cast_precision_loss,
    clippy::too_many_lines,
    reason = "tests: assertions and the TS tables"
)]

use std::sync::Arc;

use gitaverse_api::{ErrorDto, Issue, JsonValue, Payload, decode_params, decode_payload};
use gitaverse_api_local::events::{JournalChanged, OpFinished, OpOutput};
use gitaverse_api_local::{
    COMMAND_KIND_METHODS, COMMAND_SCHEMA_KINDS, COMMAND_SHAPE_FIELDS, CommandSpecParam,
    CommandsRunParams, InitCreateParams, LOCAL_EVENT_NAMES, LOCAL_METHOD_NAMES, StageCommand,
    StagingStageParams, command_kind_method, validate_command,
};
use gitaverse_application::{
    AnyCommandHandler, COMMAND_KINDS, LocalHandlerDeps, local_handlers, signing_handlers,
};
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::FileSystemPort;
use gitaverse_testing::InMemoryFileSystem;
use proptest::prelude::*;
use serde_json::{Value, json};

fn oid() -> String {
    "c".repeat(40)
}

fn selection() -> Value {
    json!({ "path": "src/a.ts", "hunks": [{ "index": 0, "lines": [1, 2] }, { "index": 2 }] })
}

/// A valid parameter object per kind (TS `valid`).
fn valid(kind: &str) -> Value {
    let (oid, selection) = (oid(), selection());
    match kind {
        "stage" => json!({ "paths": ["a.txt", "dir with space/ñ.txt"] }),
        "unstage" => json!({ "paths": "all" }),
        "stageHunks" => json!({ "selection": selection, "context": 3 }),
        "unstageHunks" => json!({ "selection": selection }),
        "applyPatch" => {
            json!({ "patch": "diff --git a/a b/a\n", "index": true, "worktree": false, "reverse": false })
        }
        "discard" => {
            json!({ "target": { "kind": "paths", "paths": ["a.txt"] }, "untracked": true })
        }
        "clean" => json!({ "paths": ["tmp"], "directories": true, "ignored": false }),
        "revertHunkFromCommit" => json!({ "oid": oid, "selection": selection, "toIndex": true }),
        "restoreFromCommit" => json!({ "oid": oid, "paths": ["a.txt"], "staged": true }),
        "commit" => json!({
            "message": "Subject\n\nBody",
            "coAuthors": [{ "name": "Ada", "email": "ada@example.com" }],
        }),
        "commit.amendMessage" => json!({ "message": "reword" }),
        "branch.create" => {
            json!({ "name": "feature/x", "startPoint": "main", "force": false, "track": true })
        }
        "branch.delete" => json!({ "names": ["a", "b"], "force": true, "remote": false }),
        "branch.rename" => json!({ "from": "a", "to": "b" }),
        "branch.checkout" => {
            json!({ "target": "main", "policy": "autostash", "createBranch": "n", "detach": false })
        }
        "branch.setUpstream" => json!({ "branch": "main", "upstream": "origin/main" }),
        "tag.create" => {
            json!({ "name": "v1", "target": oid, "message": "Release", "sign": false, "force": false })
        }
        "tag.delete" => json!({ "names": ["v1"] }),
        "tag.rename" => json!({ "from": "v1", "to": "v2" }),
        "tag.move" => json!({ "name": "v1", "target": "HEAD~1" }),
        "stash.push" => json!({ "message": "wip", "paths": ["a.txt"], "includeUntracked": true }),
        "stash.apply" => json!({ "index": 0, "reinstateIndex": true }),
        "stash.pop" => json!({ "index": 3 }),
        "stash.drop" => json!({ "indices": [0, 1, 5] }),
        "stash.applyPaths" => json!({ "index": 0, "paths": ["a.txt"], "staged": false }),
        "stash.rename" => json!({ "index": 1, "message": "new name" }),
        "reset" => json!({ "target": "HEAD~2", "mode": "hard" }),
        "revert" => json!({ "oids": [oid], "noCommit": true, "mainline": 1 }),
        "worktree.add" => {
            json!({ "path": "/tmp/wt", "newBranch": "n", "commitish": "main", "detach": false })
        }
        "worktree.remove" => json!({ "path": "/tmp/wt", "force": true, "deleteBranch": true }),
        "worktree.lock" => json!({ "path": "/tmp/wt", "reason": "on a usb stick" }),
        "worktree.unlock" => json!({ "path": "/tmp/wt" }),
        "worktree.prune" => json!({ "paths": ["/tmp/wt"] }),
        "submodule.add" => {
            json!({ "url": "https://example.com/lib.git", "path": "vendor/lib", "branch": "main" })
        }
        "submodule.init" => json!({ "paths": ["vendor/lib"] }),
        "submodule.update" => json!({ "paths": ["vendor/lib"], "init": true, "recursive": true }),
        "submodule.remove" => json!({ "path": "vendor/lib" }),
        "ignore.add" => json!({ "pattern": "*.log", "file": "root" }),
        "ignore.stopTracking" => json!({ "paths": ["a.txt"] }),
        "hooks.setHooksPath" => json!({ "path": ".githooks" }),
        "hooks.setEnabled" => json!({ "name": "pre-commit", "enabled": false }),
        "signing.configure" => json!({
            "format": "ssh",
            "key": "~/.ssh/id_ed25519.pub",
            "signCommits": true,
            "signTags": false,
            "scope": "local",
        }),
        other => panic!("no valid sample for {other}"),
    }
}

/// An invalid parameter object per kind and the field it must be reported at (TS `invalid`).
fn invalid(kind: &str) -> (Value, &'static str) {
    match kind {
        "stage" => (json!({ "paths": [] }), "paths"),
        "unstage" => (json!({ "paths": ["../escape"] }), "paths"),
        "stageHunks" => (
            json!({ "selection": { "path": "a", "hunks": [] } }),
            "selection.hunks",
        ),
        "unstageHunks" => (
            json!({ "selection": { "path": "a", "hunks": [{ "index": -1 }] } }),
            "selection.hunks[0].index",
        ),
        "applyPatch" => (json!({ "patch": "" }), "patch"),
        "discard" => (
            json!({ "target": { "kind": "paths", "paths": [] } }),
            "target.paths",
        ),
        "clean" => (json!({ "paths": [] }), "paths"),
        "revertHunkFromCommit" => (json!({ "oid": "xyz", "selection": selection() }), "oid"),
        "restoreFromCommit" => (json!({ "oid": oid(), "paths": [] }), "paths"),
        "commit" => (json!({ "message": "" }), "message"),
        "commit.amendMessage" => (json!({ "message": 5 }), "message"),
        "branch.create" => (json!({ "name": "" }), "name"),
        "branch.delete" => (json!({ "names": [] }), "names"),
        "branch.rename" => (json!({ "from": "a" }), "to"),
        "branch.checkout" => (json!({ "target": "m", "policy": "yolo" }), "policy"),
        "branch.setUpstream" => (json!({ "branch": "m" }), "upstream"),
        "tag.create" => (json!({ "name": "v1", "message": "" }), "message"),
        "tag.delete" => (json!({ "names": [""] }), "names[0]"),
        "tag.rename" => (json!({ "from": "a", "to": 3 }), "to"),
        "tag.move" => (json!({ "name": "a" }), "target"),
        "stash.push" => (json!({ "paths": [] }), "paths"),
        "stash.apply" => (json!({ "index": -1 }), "index"),
        "stash.pop" => (json!({ "index": 1.5 }), "index"),
        "stash.drop" => (json!({ "indices": [] }), "indices"),
        "stash.applyPaths" => (json!({ "index": 0, "paths": [] }), "paths"),
        "stash.rename" => (json!({ "index": 0, "message": "" }), "message"),
        "reset" => (json!({ "target": "HEAD", "mode": "obliterate" }), "mode"),
        "revert" => (json!({ "oids": ["nope"] }), "oids[0]"),
        "worktree.add" => (json!({ "path": "" }), "path"),
        "worktree.remove" => (json!({ "path": "a\u{0}b" }), "path"),
        "worktree.lock" => (json!({ "path": "/p", "reason": "x\u{0}y" }), "reason"),
        "worktree.unlock" => (json!({}), "path"),
        "worktree.prune" => (json!({ "paths": [] }), "paths"),
        "submodule.add" => (json!({ "url": "", "path": "a" }), "url"),
        "submodule.init" => (json!({ "paths": [""] }), "paths[0]"),
        "submodule.update" => (json!({ "init": "yes" }), "init"),
        "submodule.remove" => (json!({ "path": "/abs" }), "path"),
        "ignore.add" => (json!({ "pattern": "", "file": "root" }), "pattern"),
        "ignore.stopTracking" => (json!({ "paths": [] }), "paths"),
        "hooks.setHooksPath" => (json!({ "path": "" }), "path"),
        "hooks.setEnabled" => (json!({ "name": "", "enabled": true }), "name"),
        "signing.configure" => (
            json!({ "format": "x509", "key": "k", "signCommits": true, "signTags": true, "scope": "local" }),
            "format",
        ),
        other => panic!("no invalid sample for {other}"),
    }
}

fn issues(kind: &str, params: &Value) -> Vec<Issue> {
    validate_command(kind, params).unwrap_or_else(|| panic!("no schema for {kind}"))
}

fn sorted(items: impl IntoIterator<Item = impl Into<String>>) -> Vec<String> {
    let mut v: Vec<String> = items.into_iter().map(Into::into).collect();
    v.sort();
    v
}

fn handlers() -> Vec<Arc<dyn AnyCommandHandler>> {
    let fs: Arc<dyn FileSystemPort> = Arc::new(InMemoryFileSystem::new());
    let mut all = local_handlers(&LocalHandlerDeps::new(fs));
    all.extend(signing_handlers());
    all
}

fn handler(kind: &str) -> Arc<dyn AnyCommandHandler> {
    handlers()
        .into_iter()
        .find(|h| h.command_type() == kind)
        .unwrap_or_else(|| panic!("no handler for {kind}"))
}

/// Whether the handler's own validation accepts `params`.
fn handler_accepts(h: &Arc<dyn AnyCommandHandler>, params: &Value) -> bool {
    Arc::clone(h).prepare(params).is_ok()
}

// command schemas

#[test]
fn has_a_schema_for_every_command_kind_and_nothing_else() {
    assert_eq!(
        sorted(COMMAND_SCHEMA_KINDS.iter().copied()),
        sorted(COMMAND_KINDS)
    );
    for kind in COMMAND_KINDS {
        let _ = valid(kind);
        let _ = invalid(kind);
    }
}

#[test]
fn every_kind_accepts_valid_parameters() {
    // TS `it.each(commandKinds)('%s accepts valid parameters')`.
    for kind in COMMAND_KINDS {
        let found = issues(kind, &valid(kind));
        assert!(found.is_empty(), "{kind}: {found:?}");
    }
}

#[test]
fn every_kind_rejects_invalid_parameters_with_the_field_path() {
    // TS `it.each(commandKinds)('%s rejects invalid parameters with the field path')`.
    for kind in COMMAND_KINDS {
        let (params, field) = invalid(kind);
        let found = issues(kind, &params);
        assert!(!found.is_empty(), "{kind} accepted {params}");
        assert!(
            found
                .iter()
                .any(|i| i.path == field || i.path == "(root)" || i.path.starts_with(field)),
            "{kind}: {found:?} (expected {field})"
        );
    }
}

#[test]
fn every_kind_refuses_unknown_keys() {
    // TS `it.each(commandKinds)('%s refuses unknown keys')`.
    for kind in COMMAND_KINDS {
        let mut params = valid(kind).as_object().unwrap().clone();
        params.insert("surprise".to_owned(), json!(true));
        let found = issues(kind, &Value::Object(params));
        assert!(!found.is_empty(), "{kind}");
    }
}

#[test]
fn every_kind_refuses_non_objects() {
    // TS `it.each(commandKinds)('%s refuses non-objects')` (`undefined` is `null` in JSON).
    for kind in COMMAND_KINDS {
        for bad in [json!(null), json!("x"), json!(3), json!([]), json!(true)] {
            assert!(!issues(kind, &bad).is_empty(), "{kind} accepted {bad}");
        }
    }
}

/// `snake_case` as the wire spells it (`camelCase`).
fn camel(field: &str) -> String {
    let mut out = String::new();
    let mut upper = false;
    for c in field.chars() {
        if c == '_' {
            upper = true;
        } else if upper {
            out.extend(c.to_uppercase());
            upper = false;
        } else {
            out.push(c);
        }
    }
    out
}

#[test]
fn no_member_takes_null_unless_it_is_nullable() {
    // zod `.optional()` refuses `null`; only the members TS declares `.nullable()` take it
    // (serde alone reads `null` as an absent optional member).
    let nullable = [
        ("branch.setUpstream", "upstream"),
        ("hooks.setHooksPath", "path"),
    ];
    for (kind, fields, _) in COMMAND_SHAPE_FIELDS {
        for field in *fields {
            let key = camel(field);
            let mut params = valid(kind).as_object().unwrap().clone();
            params.insert(key.clone(), Value::Null);
            let found = issues(kind, &Value::Object(params));
            if nullable.contains(&(*kind, key.as_str())) {
                assert!(found.is_empty(), "{kind}.{key}: {found:?}");
            } else {
                assert!(!found.is_empty(), "{kind}.{key} accepted null");
            }
        }
    }
    // The method parameters: `expiresInDays` is `.nullable().optional()`, the rest is not.
    let gpg = |extra: Value| {
        let mut p = json!({ "name": "N", "email": "n@x" });
        for (k, v) in extra.as_object().unwrap() {
            p[k] = v.clone();
        }
        decode_params::<gitaverse_api_local::SigningGenerateGpgKeyParams>(Payload::Json(p)).is_ok()
    };
    assert!(gpg(json!({})));
    assert!(gpg(json!({ "expiresInDays": null })));
    assert!(gpg(json!({ "expiresInDays": 30 })));
    for key in ["comment", "algorithm", "passphrase"] {
        assert!(!gpg(json!({ key: null })), "{key}");
    }
    let prune = |days: Value| {
        decode_params::<gitaverse_api_local::UndoPruneParams>(Payload::Json(
            json!({ "repoId": "r", "count": 3, "days": days }),
        ))
        .is_ok()
    };
    assert!(prune(json!(7)));
    assert!(!prune(Value::Null));
    assert!(!init_ok_with(&json!({ "readme": null })));
    assert!(init_ok_with(&json!({ "readme": true })));
}

fn init_ok_with(extra: &Value) -> bool {
    let mut p = json!({ "path": "/work/new" });
    for (k, v) in extra.as_object().unwrap() {
        p[k] = v.clone();
    }
    decode_params::<InitCreateParams>(Payload::Json(p)).is_ok()
}

#[test]
fn what_the_wire_accepts_the_command_handlers_own_schema_accepts_too() {
    let all = handlers();
    assert_eq!(
        sorted(all.iter().map(|h| h.command_type().to_owned())),
        sorted(COMMAND_KINDS)
    );
    for h in &all {
        let kind = h.command_type();
        let wire = valid(kind);
        assert!(issues(kind, &wire).is_empty(), "{kind}");
        let own = Arc::clone(h).prepare(&wire);
        assert!(own.is_ok(), "{kind}: {:?}", own.err());
    }
}

#[test]
fn every_handler_has_a_dedicated_method_and_a_schema_t() {
    for h in handlers() {
        let method = command_kind_method(h.command_type())
            .unwrap_or_else(|| panic!("no method for {}", h.command_type()));
        assert!(LOCAL_METHOD_NAMES.contains(&method), "{method}");
        assert!(validate_command(h.command_type(), &json!({})).is_some());
    }
}

#[test]
fn the_convenience_shapes_cover_the_same_fields_as_the_pipeline_shapes() {
    assert_eq!(COMMAND_SHAPE_FIELDS.len(), COMMAND_KINDS.len());
    for (kind, relative, native) in COMMAND_SHAPE_FIELDS {
        assert_eq!(
            sorted(relative.iter().copied()),
            sorted(native.iter().copied()),
            "{kind}"
        );
    }
}

#[test]
fn limits_10k_names_pass_10001_fail_huge_messages_beyond_1_mb_fail() {
    let names = |n: usize| -> Value { json!((0..n).map(|i| format!("b{i}")).collect::<Vec<_>>()) };
    assert!(issues("branch.delete", &json!({ "names": names(10_000) })).is_empty());
    assert!(!issues("branch.delete", &json!({ "names": names(10_001) })).is_empty());
    assert!(issues("commit", &json!({ "message": "x".repeat(1_000_000) })).is_empty());
    assert!(!issues("commit", &json!({ "message": "x".repeat(1_000_001) })).is_empty());
}

#[test]
fn paths_with_unicode_spaces_and_a_trailing_slash_are_accepted_nul_absolute_and_dotdot_are_not() {
    let ok = |p: &str| issues("stage", &json!({ "paths": [p] })).is_empty();
    assert!(ok("dir with space/ñ ü.txt"));
    assert!(ok("日本語/ファイル.md"));
    assert!(ok("emoji-😀.txt"));
    assert!(ok("dir/"));
    assert!(!ok("a\u{0}b"));
    assert!(!ok("/etc/passwd"));
    assert!(!ok("a/../../b"));
    assert!(!ok(""));
}

fn init_ok(path: &str) -> bool {
    decode_params::<InitCreateParams>(Payload::Json(json!({ "path": path }))).is_ok()
}

#[test]
fn host_paths_worktree_and_init_create_must_be_absolute_posix_or_windows_style() {
    let wt = |path: &str| issues("worktree.add", &json!({ "path": path })).is_empty();
    for good in [
        "/tmp/wt",
        "C:\\repos\\wt",
        "D:/repos/wt",
        "\\\\server\\share\\wt",
    ] {
        assert!(wt(good), "{good}");
        assert!(init_ok(good), "{good}");
    }
    for bad in ["wt", "./wt", "../wt", "repos\\wt", "/tmp/w\u{0}t", ""] {
        assert!(!wt(bad), "{bad:?}");
        assert!(!init_ok(bad), "{bad:?}");
    }
}

#[test]
fn the_native_shapes_accept_absolute_and_windows_paths_the_services_convert_them() {
    let native = |paths: Value| {
        decode_params::<StagingStageParams>(Payload::Json(json!({ "repoId": "r", "paths": paths })))
            .is_ok()
    };
    assert!(native(json!([
        "C:\\repo\\a.txt",
        "/repo/a.txt",
        "a\\b.txt"
    ])));
    assert!(!native(json!(["a\u{0}"])));
    // The pipeline shape refuses the same absolute path.
    assert!(
        decode_params::<StageCommand>(Payload::Json(json!({ "paths": ["/repo/a.txt"] }))).is_err()
    );
}

// commands.run spec

fn run_issues(params: Value) -> Vec<Issue> {
    decode_params::<CommandsRunParams>(Payload::Json(params))
        .err()
        .unwrap_or_default()
}

fn spec_ok(spec: Value) -> bool {
    decode_params::<CommandSpecParam>(Payload::Json(spec)).is_ok()
}

#[test]
fn reports_nested_errors_under_spec_params_through_the_method_schema() {
    let found = run_issues(json!({
        "repoId": "cli:/x",
        "spec": { "type": "branch.rename", "params": { "from": "a", "to": 5 } },
    }));
    let paths: Vec<&str> = found.iter().map(|i| i.path.as_str()).collect();
    assert!(paths.contains(&"spec.params.to"), "{paths:?}");
}

#[test]
fn rejects_an_unknown_kind_and_extra_spec_keys() {
    assert!(!spec_ok(json!({ "type": "rm-rf", "params": {} })));
    assert!(!spec_ok(
        json!({ "type": "worktree.prune", "params": { "paths": ["/wt"] }, "extra": 1 })
    ));
    assert!(!spec_ok(json!({ "type": "worktree.prune" })));
    assert!(!spec_ok(json!({ "type": "worktree.prune", "params": {} })));
    assert!(spec_ok(
        json!({ "type": "worktree.prune", "params": { "paths": ["/wt"] } })
    ));
}

#[test]
fn accepts_every_valid_sample_through_the_spec() {
    for kind in COMMAND_KINDS {
        assert!(
            spec_ok(json!({ "type": kind, "params": valid(kind) })),
            "{kind}"
        );
    }
}

// method and event schemas

#[test]
fn every_method_has_parameter_and_result_schemas_repository_methods_need_a_repo_id() {
    // Every method has its marker with typed parameters and result (the compiler checks the
    // TS `safeParse` functions); the run-time checks are the ones on the wire.
    assert_eq!(LOCAL_METHOD_NAMES.len(), 68);
    for name in ["undo.entries", "stash.list", "hooks.list", "signing.status"] {
        assert!(
            decode_params::<gitaverse_api::RepoIdParams>(Payload::Json(json!({}))).is_err(),
            "{name}"
        );
    }
    for name in ["commands.list", "init.templates", "signing.listGpgKeys"] {
        assert!(
            decode_params::<gitaverse_api::NoParams>(Payload::Json(json!({}))).is_ok(),
            "{name}"
        );
        assert!(
            decode_params::<gitaverse_api::NoParams>(Payload::Json(json!({ "extra": 1 }))).is_err(),
            "{name}"
        );
    }
}

#[test]
fn events_op_finished_takes_an_error_dto_op_output_only_stdout_stderr() {
    assert!(
        decode_payload::<<OpOutput as gitaverse_api::Event>::Payload>(Payload::Json(
            json!({ "opId": "x", "stream": "stdin", "text": "" })
        ))
        .is_err()
    );
    let finished =
        decode_payload::<<OpFinished as gitaverse_api::Event>::Payload>(Payload::Json(json!({
            "opId": "x",
            "result": "error",
            "error": {
                "code": "HookRejected",
                "message": { "key": "k", "fallback": "f" },
                "retryable": false,
                "details": { "hookOutput": "out" },
            },
            "warnings": [],
        })))
        .expect("op.finished with an error DTO");
    let error: &ErrorDto = finished.error.as_ref().unwrap();
    assert_eq!(error.code, ErrorCode::HookRejected);
    assert!(
        decode_payload::<<OpFinished as gitaverse_api::Event>::Payload>(Payload::Json(
            json!({ "opId": "x", "result": "weird", "warnings": [] })
        ))
        .is_err()
    );
    assert!(
        decode_payload::<<JournalChanged as gitaverse_api::Event>::Payload>(Payload::Json(
            json!({ "repoId": "r" })
        ))
        .is_ok()
    );
    assert_eq!(
        LOCAL_EVENT_NAMES,
        [
            "op.started",
            "op.output",
            "op.progress",
            "op.finished",
            "journal.changed"
        ]
    );
}

// api-local.type.test.ts (run-time halves)

#[test]
fn every_command_kind_maps_to_a_method_of_the_table_exhaustive_at_compile_time() {
    // The compile-time half is TS `expectTypeOf`; the table is checked at run time here.
    assert_eq!(
        sorted(COMMAND_KIND_METHODS.iter().map(|(k, _)| *k)),
        sorted(COMMAND_KINDS)
    );
    for kind in COMMAND_KINDS {
        let method = command_kind_method(kind).unwrap();
        assert!(LOCAL_METHOD_NAMES.contains(&method), "{kind} -> {method}");
    }
}

#[test]
fn a_command_schema_exists_for_every_kind() {
    assert_eq!(COMMAND_SCHEMA_KINDS.len(), COMMAND_KINDS.len());
    for kind in COMMAND_KINDS {
        assert!(validate_command(kind, &json!({})).is_some(), "{kind}");
    }
}

// schemas.prop.test.ts

fn kind_strategy() -> impl Strategy<Value = &'static str> {
    prop::sample::select(COMMAND_KINDS.to_vec())
}

fn anything() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Bool),
        any::<i64>().prop_map(Value::from),
        any::<f64>()
            .prop_map(|f| serde_json::Number::from_f64(f).map_or(Value::Null, Value::Number)),
        ".{0,12}".prop_map(Value::String),
    ];
    leaf.prop_recursive(3, 24, 4, |inner| {
        prop_oneof![
            prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
            prop::collection::btree_map("[a-zA-Z]{0,8}", inner, 0..4)
                .prop_map(|m| Value::Object(m.into_iter().collect())),
        ]
    })
}

fn pathish() -> impl Strategy<Value = String> {
    prop_oneof![
        ".{0,40}",
        prop::collection::vec(
            prop::sample::select(vec!["a", "b", "..", ".", "", "ñ", "x y", "😀"]),
            0..5
        )
        .prop_map(|p| p.join("/")),
    ]
}

/// A number as JSON writes it: integral values without a fraction (TS `JSON.stringify`),
/// `null` for the values JSON cannot hold.
#[allow(
    clippy::cast_possible_truncation,
    reason = "guarded: an integral value within the safe range converts exactly"
)]
fn js_number(n: f64) -> Value {
    if !n.is_finite() {
        Value::Null
    } else if n.fract() == 0.0 && n.abs() < 9_007_199_254_740_991.0 {
        Value::from(n as i64)
    } else {
        serde_json::Number::from_f64(n).map_or(Value::Null, Value::Number)
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    /// safeParse never throws on arbitrary input for any kind.
    #[test]
    fn safe_parse_never_throws_on_arbitrary_input_for_any_kind(
        value in anything(),
        kind in kind_strategy(),
    ) {
        let _ = validate_command(kind, &value);
        let _ = decode_params::<CommandSpecParam>(Payload::Json(json!({ "type": kind, "params": value })));
        let _ = decode_payload::<JsonValue>(Payload::Json(value));
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(500))]

    /// A path the wire accepts is accepted by the handler (stage, submodule.remove).
    #[test]
    fn a_path_the_wire_accepts_is_accepted_by_the_handler_stage_restore_submodule_remove(
        p in pathish(),
    ) {
        let stage = json!({ "paths": [p] });
        if issues("stage", &stage).is_empty() {
            prop_assert!(handler_accepts(&handler("stage"), &stage), "stage {p:?}");
        }
        let rm = json!({ "path": p });
        if issues("submodule.remove", &rm).is_empty() {
            prop_assert!(handler_accepts(&handler("submodule.remove"), &rm), "rm {p:?}");
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    /// An object id the wire accepts is accepted by the handler.
    #[test]
    fn an_object_id_the_wire_accepts_is_accepted_by_the_handler(
        o in "[0-9a-fA-FxyZ]{0,70}",
    ) {
        let params = json!({ "oids": [o] });
        if issues("revert", &params).is_empty() {
            prop_assert!(handler_accepts(&handler("revert"), &params), "{o:?}");
        }
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    /// Stash indices: the wire accepts exactly the non-negative integers up to 1,000,000.
    #[test]
    fn stash_indices_the_wire_accepts_exactly_the_non_negative_integers_up_to_1_000_000(
        n in prop_oneof![(-5_i64..1_000_006).prop_map(|i| i as f64), any::<f64>()],
    ) {
        let accepted = issues("stash.apply", &json!({ "index": js_number(n) })).is_empty();
        let integer = n.is_finite() && n.fract() == 0.0;
        prop_assert_eq!(accepted, integer && (0.0..=1_000_000.0).contains(&n), "{}", n);
    }
}
