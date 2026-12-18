//! Wire schema validation: shapes, limits, injection-prone syntax, strictness, unicode, binary
//! (port of `schemas.test.ts`). Parameters are checked as the server checks them: JSON (the
//! wire form) decoded by the registered method, then `Validate`.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

mod support;

use std::sync::{Arc, OnceLock};

use gitaverse_api::{
    ApiLimits, EventSink, Issues, MethodSpec, Payload, RequestContext, RequestParts,
    decode_payload, wire,
};
use gitaverse_api_productivity::{
    MAX_BLAME_LINES, MAX_TERMINAL_WRITE_BYTES, PRODUCTIVITY_METHOD_NAMES, ProductivityDeps,
    ProductivityServices, ProductivitySessions, TerminalDataPayload, TerminalReplayResult,
    has_control, productivity_methods, repo_id_param,
};
use gitaverse_application::{RepoSummary, RepositorySession};
use gitaverse_domain::RepoId;
use gitaverse_kernel::CallOptions;
use serde_json::{Map, Value, json};

struct NoSessions;

impl ProductivitySessions for NoSessions {
    fn get(&self, _id: &RepoId) -> Option<Arc<RepositorySession>> {
        None
    }

    fn list(&self) -> Vec<RepoSummary> {
        Vec::new()
    }
}

/// The methods of the group without services (validation happens before any service is
/// used).
fn methods() -> &'static [MethodSpec] {
    static METHODS: OnceLock<Vec<MethodSpec>> = OnceLock::new();
    METHODS.get_or_init(|| {
        productivity_methods(ProductivityDeps {
            services: ProductivityServices::default(),
            sessions: Arc::new(NoSessions),
        })
        .methods()
        .to_vec()
    })
}

fn ctx() -> RequestContext {
    RequestContext::new(RequestParts {
        options: CallOptions::default(),
        limits: ApiLimits::default(),
        sink: EventSink::discard(),
        connection: None,
    })
}

/// Whether the method `name` accepts `params` (TS `schema.safeParse(v).success`).
fn valid(name: &str, params: Value) -> bool {
    let spec = methods()
        .iter()
        .find(|m| m.name() == name)
        .unwrap_or_else(|| panic!("no method {name}"));
    spec.invoke(ctx(), Payload::Json(params)).is_ok()
}

/// `base` with the members of `over` set (TS `{ ...base, ...over }`).
fn with(base: &Value, over: Value) -> Value {
    let mut out: Map<String, Value> = base.as_object().cloned().unwrap_or_default();
    if let Value::Object(o) = over {
        out.extend(o);
    }
    Value::Object(out)
}

/// A `Uint8Array` as the JSON codec writes it.
fn uint8(bytes: &[u8]) -> Value {
    json!({ "$bin": "Uint8Array", "b64": wire::to_base64(bytes) })
}

const REPO_ID: &str = "r-1";

// --- hasControl ---------------------------------------------------------------------------------

#[test]
fn has_control_table() {
    for (s, expected) in [
        ("", false),
        ("plain", false),
        ("ünïcödé 日本語 🎉", false),
        ("a\tb", true),
        ("a\nb", true),
        ("a\0b", true),
        ("a\x7fb", true),
        ("a b", false),
    ] {
        assert_eq!(has_control(s), expected, "{s:?}");
    }
}

// --- repository id ------------------------------------------------------------------------------

#[test]
fn repository_id_refuses_empty_and_overlong_ids() {
    for s in [String::new(), "x".repeat(4097)] {
        let mut issues = Issues::new();
        repo_id_param(&mut issues, &s);
        assert!(!issues.is_empty(), "{}", s.len());
    }
}

#[test]
fn every_repo_method_refuses_a_missing_or_foreign_typed_id_and_unknown_members() {
    // The ones that require it (optional elsewhere): blame, authors, files, terminal.open.
    let required = [
        "authors.list",
        "blame.file",
        "files.changedSince",
        "files.read",
        "files.version",
        "files.write",
        "terminal.open",
    ];
    for name in required {
        assert!(!valid(name, json!({})), "{name}");
        assert!(!valid(name, json!({ "repoId": 5 })), "{name}");
        assert!(
            !valid(name, json!({ "repoId": REPO_ID, "surprise": 1 })),
            "{name}"
        );
    }
}

#[test]
fn every_method_refuses_unknown_members() {
    for name in PRODUCTIVITY_METHOD_NAMES {
        assert!(
            !valid(name, json!({ "surprise": 1, "repoId": REPO_ID })),
            "{name}"
        );
    }
}

#[test]
fn every_method_refuses_non_objects() {
    // zod `z.object` refuses every non-object; serde alone would read `["r-1"]` as
    // `{ repoId: "r-1" }` positionally.
    for name in PRODUCTIVITY_METHOD_NAMES {
        for bad in [
            json!(null),
            json!("x"),
            json!(3),
            json!(true),
            json!([]),
            json!([REPO_ID]),
            json!([REPO_ID, "key", 1]),
        ] {
            assert!(!valid(name, bad.clone()), "{name} accepted {bad}");
        }
    }
}

#[test]
fn optional_members_refuse_null_nullable_ones_take_it() {
    // zod `.optional()` refuses `null`; `.nullable()` members take it (serde alone would read
    // `null` as an absent optional member).
    assert!(!valid(
        "settings.get",
        json!({ "key": "ui.theme", "repoId": null })
    ));
    assert!(valid("settings.get", json!({ "key": "ui.theme" })));
    assert!(!valid("settings.getAll", json!({ "repoId": null })));
    assert!(!valid("search.rebuild", json!({ "repoId": null })));
    assert!(!valid(
        "blame.file",
        json!({ "repoId": REPO_ID, "path": "a", "rev": null })
    ));
    assert!(!file_write(json!({ "bom": null })));
    assert!(!valid(
        "terminal.open",
        json!({ "repoId": REPO_ID, "env": null })
    ));
    assert!(!valid(
        "terminal.open",
        json!({ "repoId": REPO_ID, "cols": null })
    ));
    assert!(!notify(json!({ "data": null })));
    assert!(!notify(json!({ "title": null })));
    assert!(!valid(
        "profiles.create",
        json!({ "name": "W", "preferences": null })
    ));
    assert!(!valid(
        "profiles.update",
        json!({ "id": "work", "patch": { "name": null } })
    ));
    // The nullable members.
    assert!(file_write(json!({ "expected": null })));
    assert!(valid(
        "workspaces.update",
        json!({ "id": "w", "patch": { "color": null } })
    ));
    assert!(!valid(
        "workspaces.update",
        json!({ "id": "w", "patch": { "hidden": null } })
    ));
    assert!(valid(
        "workspaces.setAlias",
        json!({ "repoId": REPO_ID, "alias": null })
    ));
}

#[test]
fn optional_repository_references_are_validated_when_present() {
    for name in ["search.rebuild", "settings.get", "settings.getAll"] {
        let base = if name == "settings.get" {
            json!({ "key": "ui.theme" })
        } else {
            json!({})
        };
        assert!(!valid(name, with(&base, json!({ "repoId": "" }))), "{name}");
        assert!(
            valid(name, with(&base, json!({ "repoId": REPO_ID }))),
            "{name}"
        );
        assert!(valid(name, base.clone()), "{name}");
    }
}

// --- blame.file ---------------------------------------------------------------------------------

fn blame(over: Value) -> bool {
    valid(
        "blame.file",
        with(
            &json!({ "repoId": REPO_ID, "rev": "HEAD", "path": "a.txt" }),
            over,
        ),
    )
}

#[test]
fn blame_accepts_revisions_paths_and_options() {
    assert!(blame(json!({})));
    assert!(blame(
        json!({ "rev": "refs/heads/feat/x~2", "path": "dir/ünï 日本.txt" })
    ));
    assert!(blame(
        json!({ "ignoreWhitespace": true, "moves": false, "copies": true, "lines": false })
    ));
    assert!(blame(json!({ "maxLines": 1 })));
    assert!(blame(json!({ "maxLines": MAX_BLAME_LINES })));
}

#[test]
fn blame_refuses_the_revisions_table() {
    for rev in [
        String::new(),
        "-".into(),
        "--contents=/etc/passwd".into(),
        "-b".into(),
        "a\nb".into(),
        "a\0b".into(),
        "a".repeat(1025),
    ] {
        assert!(!blame(json!({ "rev": rev })), "{rev:?}");
    }
}

#[test]
fn blame_refuses_the_paths_table() {
    for path in [
        String::new(),
        "a\0b".into(),
        "a\nb".into(),
        "a".repeat(4097),
    ] {
        assert!(!blame(json!({ "path": path })), "{path:?}");
    }
}

#[test]
fn blame_refuses_the_max_lines_table() {
    for max in [
        json!(0),
        json!(-1),
        json!(1.5),
        json!(MAX_BLAME_LINES + 1),
        json!("5"),
    ] {
        assert!(!blame(json!({ "maxLines": max })), "{max}");
    }
}

// --- search -------------------------------------------------------------------------------------

#[test]
fn search_takes_any_text_up_to_1024_code_units_including_unicode_and_empty_text() {
    let q = |p: Value| valid("search.query", p);
    assert!(q(json!({ "text": "" })));
    assert!(q(json!({ "text": "ünï 日本語 🎉" })));
    assert!(q(json!({ "text": "x".repeat(1024) })));
    assert!(!q(json!({ "text": "x".repeat(1025) })));
    assert!(!q(json!({})));
}

#[test]
fn search_limits_kinds_and_limit() {
    let q = |p: Value| valid("search.query", p);
    assert!(q(
        json!({ "text": "a", "kinds": ["branch", "tag"], "limit": 1000 })
    ));
    assert!(!q(json!({ "text": "a", "kinds": ["nope"] })));
    assert!(!q(json!({ "text": "a", "limit": 0 })));
    assert!(!q(json!({ "text": "a", "limit": 1001 })));
    assert!(!q(json!({ "text": "a", "limit": 1.5 })));
}

// --- settings -----------------------------------------------------------------------------------

#[test]
fn keys_are_bounded_and_control_free_values_are_free_form_json() {
    let set = |p: Value| valid("settings.set", p);
    assert!(set(json!({ "key": "ui.theme", "value": "dark" })));
    assert!(set(
        json!({ "key": "x".repeat(100), "value": { "a": [1, 2, null] } })
    ));
    assert!(!set(json!({ "key": "x".repeat(101), "value": 1 })));
    assert!(!set(json!({ "key": "", "value": 1 })));
    assert!(!set(json!({ "key": "a\nb", "value": 1 })));
}

#[test]
fn keybinding_imports_are_bounded() {
    assert!(valid(
        "keybindings.import",
        json!({ "text": "x".repeat(1_000_000) })
    ));
    assert!(!valid(
        "keybindings.import",
        json!({ "text": "x".repeat(1_000_001) })
    ));
    let entries = |n: usize| json!({ "entries": vec![json!({}); n] });
    assert!(valid("keybindings.setUser", entries(5000)));
    assert!(!valid("keybindings.setUser", entries(5001)));
}

#[test]
fn themes_active_takes_the_os_colour_scheme_only() {
    assert!(valid("themes.active", json!({ "system": "dark" })));
    assert!(!valid("themes.active", json!({ "system": "blue" })));
}

// --- profiles -----------------------------------------------------------------------------------

#[test]
fn create_needs_a_name_and_validates_identity_avatar_and_integrations() {
    let c = |p: Value| valid("profiles.create", p);
    assert!(c(json!({ "name": "Work" })));
    assert!(!c(json!({})));
    assert!(c(
        json!({ "name": "W", "identity": { "name": "Ada", "email": "ada@example.test" } })
    ));
    assert!(!c(
        json!({ "name": "W", "identity": { "email": "not an email" } })
    ));
    assert!(!c(json!({ "name": "W", "identity": { "surprise": 1 } })));
    assert!(!c(
        json!({ "name": "W", "avatar": { "kind": "url", "url": "javascript:alert(1)" } })
    ));
    assert!(c(
        json!({ "name": "W", "avatar": { "kind": "url", "url": "https://example.test/a.png" } })
    ));
    assert!(c(
        json!({ "name": "W", "integrations": [{ "provider": "github", "accountId": "acct-1" }] })
    ));
    assert!(!c(
        json!({ "name": "W", "integrations": [{ "provider": "GitHub!", "accountId": "a" }] })
    ));
    assert!(!c(json!({
        "name": "W",
        "integrations": [{ "provider": "github", "accountId": "a", "token": "t" }]
    })));
    assert!(!c(json!({ "name": "a\nb" })));
}

#[test]
fn update_takes_a_patch_whose_members_are_all_optional() {
    let u = |p: Value| valid("profiles.update", p);
    assert!(u(json!({ "id": "work", "patch": {} })));
    assert!(u(
        json!({ "id": "work", "patch": { "gitconfigSync": true } })
    ));
    assert!(!u(json!({ "id": "work", "patch": { "name": "" } })));
    assert!(!u(json!({ "id": "work" })));
}

// --- workspaces ---------------------------------------------------------------------------------

#[test]
fn colours_are_rrggbb_ids_and_names_are_bounded() {
    let c = |p: Value| valid("workspaces.create", p);
    assert!(c(json!({ "name": "A", "color": "#aabbcc" })));
    assert!(!c(json!({ "name": "A", "color": "red" })));
    assert!(!c(json!({ "name": "A", "color": "#abc" })));
    assert!(!c(json!({ "name": "" })));
    assert!(!c(json!({ "name": "x".repeat(257) })));
    let u = |patch: Value| valid("workspaces.update", json!({ "id": "w", "patch": patch }));
    assert!(u(json!({ "color": null })));
    assert!(u(json!({ "color": "#000000", "hidden": true })));
}

#[test]
fn workspace_paths_refuse_control_characters() {
    for path in ["", "a\0b", "a\nb"] {
        assert!(!valid(
            "workspaces.addRepo",
            json!({ "workspaceId": "w", "path": path })
        ));
        assert!(!valid("workspaces.syncFolder", json!({ "path": path })));
        assert!(!valid(
            "workspaces.importCodeWorkspace",
            json!({ "path": path })
        ));
        assert!(!valid(
            "workspaces.relocate",
            json!({ "repoId": "r", "newPath": path })
        ));
    }
}

#[test]
fn scan_and_concurrency_limits() {
    let s = |p: Value| valid("workspaces.syncFolder", with(&json!({ "path": "/x" }), p));
    assert!(s(
        json!({ "maxDepth": 0, "maxRepos": 1, "maxDirectories": 1, "includeHidden": true })
    ));
    assert!(!s(json!({ "maxDepth": 33 })));
    assert!(!s(json!({ "maxRepos": 0 })));
    assert!(!s(json!({ "maxRepos": 10_001 })));
    let b = |p: Value| {
        valid(
            "workspaces.bulk",
            with(&json!({ "action": "fetch", "workspaceId": "w" }), p),
        )
    };
    assert!(b(json!({ "concurrency": 16 })));
    assert!(!b(json!({ "concurrency": 17 })));
    assert!(!b(json!({ "concurrency": 0 })));
    assert!(!b(json!({ "action": "push" })));
    assert!(b(
        json!({ "pull": { "mode": "rebase", "autostash": false } })
    ));
    assert!(!b(json!({ "pull": { "mode": "octopus" } })));
    assert!(b(json!({ "fetch": { "remotes": "all" } })));
    assert!(b(
        json!({ "fetch": { "remotes": ["origin", "upstream"], "prune": true } })
    ));
    assert!(!b(json!({ "fetch": { "remotes": [""] } })));
    assert!(!b(json!({ "fetch": { "depth": 1 } })));
}

#[test]
fn inbox_filters() {
    let l = |p: Value| valid("inbox.items", with(&json!({ "workspaceId": "w" }), p));
    assert!(l(
        json!({ "kinds": ["pr", "issue", "wip"], "scope": "mine", "state": "all", "limit": 5000 })
    ));
    assert!(!l(json!({ "kinds": ["mr"] })));
    assert!(!l(json!({ "scope": "everyone" })));
    assert!(!l(json!({ "limit": 5001 })));
    assert!(!l(json!({ "perPage": 101 })));
    assert!(!l(json!({ "maxPages": 21 })));
    assert!(!l(json!({ "text": "x".repeat(257) })));
}

// --- files --------------------------------------------------------------------------------------

fn file_write(over: Value) -> bool {
    valid(
        "files.write",
        with(
            &json!({
                "repoId": REPO_ID, "path": "a.txt", "content": "x",
                "encoding": "utf-8", "eol": "lf"
            }),
            over,
        ),
    )
}

#[test]
fn write_encodings_endings_expected_version() {
    assert!(file_write(json!({})));
    for encoding in ["utf-8", "utf-16le", "utf-16be", "latin1"] {
        assert!(file_write(json!({ "encoding": encoding })), "{encoding}");
    }
    assert!(!file_write(json!({ "encoding": "binary" })));
    assert!(!file_write(json!({ "encoding": "utf-32" })));
    for eol in ["lf", "crlf", "keep"] {
        assert!(file_write(json!({ "eol": eol })), "{eol}");
    }
    assert!(!file_write(json!({ "eol": "mixed" })));
    assert!(file_write(json!({ "expected": null })));
    assert!(file_write(
        json!({ "expected": { "mtimeMs": 1.5, "size": 3 } })
    ));
    assert!(!file_write(
        json!({ "expected": { "mtimeMs": -1, "size": 3 } })
    ));
    assert!(!file_write(
        json!({ "expected": { "mtimeMs": 1, "size": 3.5 } })
    ));
    assert!(file_write(json!({ "bom": true, "stage": true })));
}

#[test]
fn write_content_keeps_crlf_nul_free_or_not_unicode_bounded() {
    assert!(file_write(json!({ "content": "a\r\nb\r\n" })));
    assert!(file_write(json!({ "content": "ünï 日本語 🎉\u{0}" })));
    assert!(file_write(json!({ "content": "" })));
    assert!(!file_write(
        json!({ "content": "x".repeat(16 * 1024 * 1024 + 1) })
    ));
}

#[test]
fn file_paths_refuse_control_characters_read_caps_are_bounded() {
    for path in ["", "a\0b", "a\nb"] {
        assert!(!valid(
            "files.read",
            json!({ "repoId": REPO_ID, "path": path })
        ));
        assert!(!valid(
            "files.version",
            json!({ "repoId": REPO_ID, "path": path })
        ));
    }
    assert!(!valid(
        "files.read",
        json!({ "repoId": REPO_ID, "path": "a", "maxBytes": 0 })
    ));
    assert!(!valid(
        "files.read",
        json!({ "repoId": REPO_ID, "path": "a", "encoding": "binary" })
    ));
    assert!(valid(
        "files.changedSince",
        json!({ "repoId": REPO_ID, "path": "a", "seen": null })
    ));
    assert!(!valid(
        "files.changedSince",
        json!({ "repoId": REPO_ID, "path": "a" })
    ));
}

// --- terminal -----------------------------------------------------------------------------------

#[test]
fn open_sizes_and_environment() {
    let o = |p: Value| valid("terminal.open", with(&json!({ "repoId": REPO_ID }), p));
    assert!(o(json!({})));
    assert!(o(
        json!({ "cols": 80, "rows": 24, "env": { "FOO": "bar", "_X1": "" } })
    ));
    assert!(!o(json!({ "cols": 0 })));
    assert!(!o(json!({ "rows": 10_001 })));
    assert!(!o(json!({ "cols": 1.5 })));
    assert!(!o(json!({ "env": { "1BAD": "x" } })));
    assert!(!o(json!({ "env": { "A=B": "x" } })));
    assert!(!o(json!({ "env": { "A": "x".repeat(4097) } })));
    let many: Map<String, Value> = (0..65).map(|i| (format!("V{i}"), json!("1"))).collect();
    assert!(!o(json!({ "env": many })));
    assert!(!o(json!({ "worktree": "a\u{0}b" })));
}

#[test]
fn write_text_or_bytes_bounded() {
    let w = |data: Value| valid("terminal.write", json!({ "id": "t", "data": data }));
    assert!(w(json!("ls\r")));
    assert!(w(json!("")));
    assert!(w(uint8(&[0x1b, 0x5b, 0x41])));
    assert!(w(json!("x".repeat(MAX_TERMINAL_WRITE_BYTES))));
    assert!(!w(json!("x".repeat(MAX_TERMINAL_WRITE_BYTES + 1))));
    assert!(!w(uint8(&vec![0; MAX_TERMINAL_WRITE_BYTES + 1])));
    assert!(!w(json!([1, 2])));
    assert!(!w(json!(5)));
    assert!(!w(
        json!({ "$bin": "Uint16Array", "b64": wire::to_base64(&[0, 0, 0, 0]) })
    ));
}

#[test]
fn resize_needs_positive_integer_sizes() {
    let r = |cols: Value, rows: Value| {
        valid(
            "terminal.resize",
            json!({ "id": "t", "cols": cols, "rows": rows }),
        )
    };
    assert!(r(json!(80), json!(24)));
    assert!(!r(json!(0), json!(24)));
    assert!(!r(json!(80), json!(-1)));
    assert!(!r(json!(80), json!("24")));
}

// --- notifications ------------------------------------------------------------------------------

fn notify(over: Value) -> bool {
    valid(
        "notifications.notify",
        with(
            &json!({
                "severity": "info", "source": "plugin.x",
                "message": { "key": "a.b", "fallback": "Hello" }
            }),
            over,
        ),
    )
}

#[test]
fn accepts_a_bounded_notification() {
    assert!(notify(json!({})));
    assert!(notify(
        json!({ "title": { "key": "a.t", "fallback": "T", "params": { "n": 1, "s": "x" } } })
    ));
    assert!(notify(
        json!({ "dedupeKey": "k", "data": { "a": 1, "b": "x", "c": null, "d": true } })
    ));
}

#[test]
fn refuses_bad_severity_source_keys_oversized_data() {
    assert!(!notify(json!({ "severity": "fatal" })));
    assert!(!notify(json!({ "source": "" })));
    assert!(!notify(json!({ "source": "has space" })));
    assert!(!notify(json!({ "source": "x".repeat(101) })));
    assert!(!notify(
        json!({ "message": { "key": "bad key!", "fallback": "x" } })
    ));
    assert!(!notify(
        json!({ "message": { "key": "a", "fallback": "" } })
    ));
    assert!(!notify(
        json!({ "message": { "key": "a", "fallback": "x".repeat(2001) } })
    ));
    assert!(!notify(json!({ "data": { "nested": { "a": 1 } } })));
    let big: Map<String, Value> = (0..33).map(|i| (format!("k{i}"), json!(i))).collect();
    assert!(!notify(json!({ "data": big })));
}

// --- events -------------------------------------------------------------------------------------

#[test]
fn terminal_data_carries_bytes_not_text() {
    let decode = |v: Value| decode_payload::<TerminalDataPayload>(Payload::Json(v)).is_ok();
    assert!(decode(
        json!({ "repoId": REPO_ID, "id": "t", "data": uint8(&[104, 105]), "offset": 0 })
    ));
    assert!(!decode(
        json!({ "repoId": REPO_ID, "id": "t", "data": "hi", "offset": 0 })
    ));
    assert!(!decode(
        json!({ "repoId": REPO_ID, "id": "t", "data": uint8(&[]), "offset": -1 })
    ));
}

#[test]
fn terminal_replay_answers_bytes() {
    let info = json!({
        "id": "t", "repoId": REPO_ID, "worktree": "/r", "cwd": "/r", "state": "running",
        "cols": 80, "rows": 24, "pid": 1, "bufferedChars": 0
    });
    let decode = |data: Value| {
        decode_payload::<TerminalReplayResult>(Payload::Json(
            json!({ "info": info, "data": data, "truncated": false, "offset": 0 }),
        ))
        .is_ok()
    };
    assert!(decode(uint8(&[])));
    assert!(!decode(json!("")));
}

// --- repositories in a folder (F-195, Rust addition) --------------------------------------------

#[test]
fn folders_scan_checks_the_path_the_scan_id_and_the_limits() {
    let base = json!({ "path": "/w" });
    assert!(valid("folders.scan", base.clone()));
    assert!(valid(
        "folders.scan",
        json!({
            "path": "/w", "scanId": "s-1", "maxDepth": 32, "maxRepos": 10_000,
            "maxDirectories": 200_000, "includeHidden": true
        })
    ));
    assert!(valid("folders.scan", with(&base, json!({ "maxDepth": 0 }))));
    for bad in [
        json!({}),
        json!({ "path": "" }),
        json!({ "path": "/w\n" }),
        json!({ "path": 5 }),
        with(&base, json!({ "maxDepth": 33 })),
        with(&base, json!({ "maxDepth": -1 })),
        with(&base, json!({ "maxRepos": 0 })),
        with(&base, json!({ "maxRepos": 10_001 })),
        with(&base, json!({ "maxDirectories": 0 })),
        with(&base, json!({ "maxDirectories": 200_001 })),
        with(&base, json!({ "scanId": "" })),
        with(&base, json!({ "scanId": "x".repeat(65) })),
        with(&base, json!({ "scanId": "a\u{7}b" })),
        with(&base, json!({ "includeHidden": "yes" })),
        with(&base, json!({ "maxDepth": null })),
        with(&base, json!({ "deeper": 1 })),
        json!(["/w"]),
        json!("/w"),
    ] {
        assert!(!valid("folders.scan", bad.clone()), "accepted {bad}");
    }
}

#[test]
fn folders_repos_takes_1_to_64_paths_and_a_bounded_concurrency() {
    let paths = |n: usize| (0..n).map(|i| format!("/w/r{i}")).collect::<Vec<_>>();
    assert!(valid("folders.repos", json!({ "paths": paths(1) })));
    assert!(valid("folders.repos", json!({ "paths": paths(64) })));
    // A relative path passes the schema: it is that path's failure.
    assert!(valid("folders.repos", json!({ "paths": ["relative"] })));
    assert!(valid(
        "folders.repos",
        json!({ "paths": paths(2), "concurrency": 16 })
    ));
    for bad in [
        json!({ "paths": [] }),
        json!({ "paths": paths(65) }),
        json!({ "paths": [""] }),
        json!({ "paths": ["/w\u{0}x"] }),
        json!({ "paths": "/w" }),
        json!({ "paths": paths(1), "concurrency": 0 }),
        json!({ "paths": paths(1), "concurrency": 17 }),
        json!({ "paths": paths(1), "surprise": true }),
        json!({}),
    ] {
        assert!(!valid("folders.repos", bad.clone()), "accepted {bad}");
    }
}
