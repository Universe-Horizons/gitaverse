//! Port of `src/schemas.test.ts`: wire schema validation (shapes, limits, injection-prone
//! syntax, strictness, unicode). A zod `safeParse` is `decode_params` of the JSON value here
//! (serde for the structure, `Validate` for the refinements), as the server does.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "test code"
)]

use gitaverse_api::{Issues, Payload, Validate, check, decode_params};
use gitaverse_api_rewrite::{
    CherryPickPlanParams, CherryPickRunParams, CherryPickRunPlanParams, ConflictsLaunchToolParams,
    ConflictsListParams, ConflictsMarkResolvedParams, ConflictsParseParams, ConflictsResolveParams,
    ConflictsStagesParams, ConflictsTakeSideParams, MergeAnalyzeParams, MergeFastForwardParams,
    MergeRunParams, MergeSquashMessageParams, MergeSquashParams, OperationAbortParams,
    OperationChangedPayload, OperationContinueParams, OperationSkipParams, OperationStateParams,
    PlanEntryDto, RebaseDropParams, RebaseParseTodoParams, RebasePlanParams, RebaseRewordParams,
    RebaseRunParams, RebaseTodoParams, has_control,
};
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

const REPO_ID: &str = "r-1";

fn oid() -> String {
    "a".repeat(40)
}

/// zod `safeParse(v).success`.
fn valid<P>(v: Value) -> bool
where
    P: DeserializeOwned + Validate + Clone + Send + Sync + 'static,
{
    decode_params::<P>(Payload::Json(v)).is_ok()
}

/// `{ repoId, ...extra }`.
fn with_repo(extra: Value) -> Value {
    let mut m = serde_json::Map::new();
    m.insert("repoId".into(), json!(REPO_ID));
    if let Value::Object(extra) = extra {
        m.extend(extra);
    }
    Value::Object(m)
}

// --- hasControl -------------------------------------------------------------------------------

#[test]
fn has_control_cases() {
    // TS it.each: 8 rows.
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

// --- repository id ----------------------------------------------------------------------------

#[test]
fn repository_id_refuses_ish() {
    // TS it.each: 2 rows.
    for s in [String::new(), "x".repeat(4097)] {
        let mut issues = Issues::new();
        check::repo_id(&mut issues, &s);
        assert!(!issues.is_empty(), "{}", s.len());
    }
}

macro_rules! refuses_bad_ids {
    ($($p:ty),+ $(,)?) => {
        $(
            assert!(!valid::<$p>(json!({})), "{}", stringify!($p));
            assert!(!valid::<$p>(json!({ "repoId": 5 })), "{}", stringify!($p));
            assert!(
                !valid::<$p>(json!({ "repoId": REPO_ID, "surprise": 1 })),
                "{}",
                stringify!($p)
            );
        )+
    };
}

#[test]
fn every_repo_method_refuses_a_missing_or_foreign_typed_id_and_unknown_members() {
    refuses_bad_ids!(
        MergeRunParams,
        MergeFastForwardParams,
        MergeSquashParams,
        MergeSquashMessageParams,
        MergeAnalyzeParams,
        RebasePlanParams,
        RebaseRunParams,
        RebaseRewordParams,
        RebaseDropParams,
        CherryPickRunParams,
        CherryPickPlanParams,
        CherryPickRunPlanParams,
        OperationStateParams,
        OperationContinueParams,
        OperationSkipParams,
        OperationAbortParams,
        ConflictsListParams,
        ConflictsStagesParams,
        ConflictsParseParams,
        ConflictsTakeSideParams,
        ConflictsResolveParams,
        ConflictsMarkResolvedParams,
        ConflictsLaunchToolParams,
    );
}

// --- revisions and commit ids -----------------------------------------------------------------

fn merge(extra: Value) -> bool {
    let mut v = with_repo(json!({ "source": "topic" }));
    if let (Value::Object(m), Value::Object(extra)) = (&mut v, extra) {
        m.extend(extra);
    }
    valid::<MergeRunParams>(v)
}

#[test]
fn accepts_branch_names_refs_expressions_and_unicode() {
    for source in [
        "topic".to_owned(),
        "refs/heads/feat/x".to_owned(),
        "HEAD~3".to_owned(),
        "v1.0^{commit}".to_owned(),
        "ünï-日本".to_owned(),
        oid(),
    ] {
        assert!(merge(json!({ "source": source })), "{source}");
    }
    assert!(merge(json!({ "source": "a".repeat(1024) })));
}

#[test]
fn refuses_the_revision() {
    // TS it.each: 9 rows.
    for source in [
        String::new(),
        "-".to_owned(),
        "--upload-pack=x".to_owned(),
        "-b".to_owned(),
        "a\nb".to_owned(),
        "a\0b".to_owned(),
        "a\tb".to_owned(),
        "\x7f".to_owned(),
        "a".repeat(1025),
    ] {
        assert!(!merge(json!({ "source": source })), "{source:?}");
    }
}

#[test]
fn ff_is_one_of_auto_only_no() {
    for ff in ["auto", "only", "no"] {
        assert!(merge(json!({ "ff": ff })), "{ff}");
    }
    for ff in [json!("yes"), json!(""), json!(1), Value::Null] {
        assert!(!merge(json!({ "ff": ff })), "{ff}");
    }
}

#[test]
fn commit_ids_are_4_to_64_hex_digits() {
    let reword =
        |o: &str| valid::<RebaseRewordParams>(with_repo(json!({ "oid": o, "message": "m" })));
    assert!(reword("abcd"));
    assert!(reword("ABCDEF0123"));
    assert!(reword(&"f".repeat(64)));
    for bad in [
        "abc".to_owned(),
        "f".repeat(65),
        "xyz1".to_owned(),
        "-abcd".to_owned(),
        "abcd\n".to_owned(),
        String::new(),
    ] {
        assert!(!reword(&bad), "{bad:?}");
    }
}

#[test]
fn messages_refuse_nul_and_are_bounded() {
    let reword = |message: &str| {
        valid::<RebaseRewordParams>(with_repo(json!({ "oid": oid(), "message": message })))
    };
    assert!(reword("multi\nline\r\nmessage ✓"));
    assert!(reword(""));
    assert!(!reword("a\0b"));
    assert!(!reword(&"x".repeat(1_000_001)));
}

// --- plan entries -----------------------------------------------------------------------------

fn entry_ok(e: Value) -> bool {
    match serde_json::from_value::<PlanEntryDto>(e) {
        Ok(entry) => {
            let mut issues = Issues::new();
            entry.validate(&mut issues);
            issues.is_empty()
        }
        Err(_) => false,
    }
}

#[test]
fn plan_entries_accepts_every_entry_kind() {
    let oid = oid();
    for action in ["pick", "reword", "edit", "squash", "fixup", "drop"] {
        assert!(
            entry_ok(json!({ "action": action, "oid": oid })),
            "{action}"
        );
    }
    assert!(entry_ok(
        json!({ "action": "fixup", "oid": oid, "fixupMessage": "use", "subject": "s", "message": "m" })
    ));
    assert!(entry_ok(json!({ "action": "exec", "command": "npm test" })));
    assert!(entry_ok(json!({ "action": "break" })));
    assert!(entry_ok(json!({ "action": "label", "label": "onto" })));
    assert!(entry_ok(json!({ "action": "reset", "label": "onto" })));
    assert!(entry_ok(
        json!({ "action": "merge", "heads": ["a"], "original": oid, "message": "m" })
    ));
    assert!(entry_ok(
        json!({ "action": "update-ref", "ref": "refs/heads/x" })
    ));
}

#[test]
fn plan_entries_refuses_unknown_actions_missing_or_malformed_members_and_extras() {
    let oid = oid();
    assert!(!entry_ok(json!({ "action": "yolo", "oid": oid })));
    assert!(!entry_ok(json!({ "action": "pick" })));
    assert!(!entry_ok(json!({ "action": "pick", "oid": "nothex!" })));
    assert!(!entry_ok(
        json!({ "action": "pick", "oid": oid, "extra": 1 })
    ));
    assert!(!entry_ok(json!({ "action": "exec", "command": "" })));
    assert!(!entry_ok(json!({ "action": "exec", "command": "a\nb" })));
    assert!(!entry_ok(
        json!({ "action": "exec", "command": "x".repeat(8193) })
    ));
    assert!(!entry_ok(json!({ "action": "merge", "heads": [] })));
    assert!(!entry_ok(
        json!({ "action": "fixup", "oid": oid, "fixupMessage": "keep" })
    ));
    assert!(!entry_ok(json!({ "action": "update-ref", "ref": "-x" })));
    assert!(!entry_ok(json!({ "action": "label", "label": "a\nb" })));
    // Rust addition: the variants without members are strict too.
    assert!(!entry_ok(json!({ "action": "break", "extra": 1 })));
}

#[test]
fn rebase_run_and_cherry_pick_run_plan_refuse_an_empty_plan_rebase_todo_accepts_one_to_be_reported()
{
    assert!(!valid::<RebaseRunParams>(with_repo(json!({ "plan": [] }))));
    assert!(!valid::<CherryPickRunPlanParams>(with_repo(
        json!({ "plan": [] })
    )));
    assert!(valid::<RebaseTodoParams>(json!({ "entries": [] })));
}

#[test]
fn refuses_a_plan_above_20000_entries() {
    let entries: Vec<Value> = (0..20_001).map(|_| json!({ "action": "break" })).collect();
    assert!(!valid::<RebaseRunParams>(with_repo(
        json!({ "plan": entries })
    )));
    assert!(valid::<RebaseRunParams>(with_repo(
        json!({ "plan": &entries[1..] })
    )));
}

// --- ranges and options -----------------------------------------------------------------------

#[test]
fn rebase_ranges_are_strict_and_their_revisions_are_checked() {
    let plan = |range: Option<Value>| {
        let mut v = with_repo(json!({}));
        if let (Value::Object(m), Some(range)) = (&mut v, range) {
            m.insert("range".into(), range);
        }
        valid::<RebasePlanParams>(v)
    };
    assert!(plan(Some(json!({ "upstream": "main" }))));
    assert!(plan(Some(
        json!({ "onto": "main", "from": oid(), "to": "topic" })
    )));
    assert!(plan(Some(json!({ "root": true }))));
    assert!(plan(Some(json!({}))));
    assert!(!plan(Some(json!({ "upstream": "--onto=x" }))));
    assert!(!plan(Some(json!({ "upstream": "a\0" }))));
    assert!(!plan(Some(json!({ "other": 1 }))));
    assert!(!plan(None));
}

#[test]
fn rebase_plan_limit_is_1_to_10000() {
    let plan = |limit: Value| {
        valid::<RebasePlanParams>(with_repo(
            json!({ "range": { "upstream": "m" }, "limit": limit }),
        ))
    };
    assert!(plan(json!(1)));
    assert!(plan(json!(10_000)));
    assert!(!plan(json!(0)));
    assert!(!plan(json!(10_001)));
    assert!(!plan(json!(1.5)));
}

#[test]
fn rebase_merges_is_a_boolean_or_rebase_cousins() {
    let run = |rebase_merges: Value| {
        valid::<RebaseRunParams>(with_repo(
            json!({ "range": { "upstream": "m" }, "rebaseMerges": rebase_merges }),
        ))
    };
    assert!(run(json!(true)));
    assert!(run(json!(false)));
    assert!(run(json!("rebase-cousins")));
    assert!(!run(json!("yes")));
}

#[test]
fn cherry_pick_mainline_is_1_to_64_and_oids_are_bounded() {
    let pick = |extra: Value| {
        let mut v = with_repo(json!({ "oids": [oid()] }));
        if let (Value::Object(m), Value::Object(extra)) = (&mut v, extra) {
            m.extend(extra);
        }
        valid::<CherryPickRunParams>(v)
    };
    assert!(pick(json!({ "mainline": 1 })));
    assert!(!pick(json!({ "mainline": 0 })));
    assert!(!pick(json!({ "mainline": 65 })));
    assert!(!pick(json!({ "oids": [] })));
    let many: Vec<String> = (0..1001).map(|_| oid()).collect();
    assert!(!pick(json!({ "oids": many })));
    assert!(!pick(json!({ "oids": ["-x"] })));
}

// --- conflict methods -------------------------------------------------------------------------

#[test]
fn paths_bounded_lists_of_control_free_strings() {
    let mark =
        |paths: Value| valid::<ConflictsMarkResolvedParams>(with_repo(json!({ "paths": paths })));
    assert!(mark(json!(["a.txt", "dir/ü ñ.txt"])));
    assert!(!mark(json!([])));
    assert!(!mark(json!([""])));
    assert!(!mark(json!(["a\nb"])));
    assert!(!mark(json!(["a\0b"])));
    let many: Vec<String> = (0..10_001).map(|i| format!("f{i}")).collect();
    assert!(!mark(json!(many)));
}

#[test]
fn take_side_needs_ours_or_theirs() {
    let take = |side: &str| {
        valid::<ConflictsTakeSideParams>(with_repo(json!({ "paths": ["a"], "side": side })))
    };
    assert!(take("ours"));
    assert!(take("theirs"));
    assert!(!take("both"));
}

#[test]
fn resolutions_are_a_closed_union_and_the_text_refuses_nul() {
    let res = |resolution: Value| {
        valid::<ConflictsResolveParams>(with_repo(json!({ "path": "a", "resolution": resolution })))
    };
    assert!(res(json!({ "kind": "ours" })));
    assert!(res(json!({ "kind": "theirs" })));
    assert!(res(json!({ "kind": "delete" })));
    assert!(res(json!({ "kind": "text", "text": "a\r\nb\n" })));
    assert!(res(json!({ "kind": "text", "text": "" })));
    assert!(!res(json!({ "kind": "text", "text": "a\0b" })));
    assert!(!res(json!({ "kind": "text" })));
    assert!(!res(json!({ "kind": "file", "file": {} })));
    assert!(!res(json!({ "kind": "ours", "text": "x" })));
}

#[test]
fn merge_tools_a_program_name_or_absolute_path_never_an_option_or_a_relative_path() {
    let tool = |executable: &str, args: Value| {
        valid::<ConflictsLaunchToolParams>(with_repo(
            json!({ "path": "a", "tool": { "executable": executable, "args": args } }),
        ))
    };
    assert!(tool("meld", json!([])));
    assert!(tool("/usr/bin/meld", json!(["--auto-merge", "$LOCAL"])));
    assert!(tool("C:\\Program Files\\Meld\\Meld.exe", json!([])));
    assert!(tool("C:/tools/meld.exe", json!([])));
    assert!(tool("\\\\server\\share\\m.exe", json!([])));
    for bad in [
        String::new(),
        "-x".to_owned(),
        "--help".to_owned(),
        "./meld".to_owned(),
        "../meld".to_owned(),
        "bin/meld".to_owned(),
        "a\nb".to_owned(),
        "a\0b".to_owned(),
        "x".repeat(4097),
    ] {
        assert!(!tool(&bad, json!([])), "{bad:?}");
    }
    assert!(!tool("meld", json!(["a\0b"])));
    let many: Vec<&str> = (0..65).map(|_| "x").collect();
    assert!(!tool("meld", json!(many)));
    assert!(!valid::<ConflictsLaunchToolParams>(with_repo(json!({
        "path": "a",
        "tool": { "executable": "meld", "args": [], "shell": true },
    }))));
}

#[test]
fn stages_max_bytes_is_bounded() {
    let st = |max_bytes: i64| {
        valid::<ConflictsStagesParams>(with_repo(json!({ "path": "a", "maxBytes": max_bytes })))
    };
    assert!(st(0));
    assert!(st(64 * 1024 * 1024));
    assert!(!st(-1));
    assert!(!st(64 * 1024 * 1024 + 1));
}

// --- sequencer and todo methods ---------------------------------------------------------------

#[test]
fn expect_names_an_operation_kind() {
    for expect in ["merge", "rebase", "cherryPick", "revert", "bisect"] {
        assert!(
            valid::<OperationContinueParams>(with_repo(json!({ "expect": expect }))),
            "{expect}"
        );
    }
    assert!(!valid::<OperationContinueParams>(with_repo(
        json!({ "expect": "pull" })
    )));
    assert!(valid::<OperationAbortParams>(with_repo(json!({}))));
}

#[test]
fn parse_todo_refuses_nul_and_oversized_text() {
    assert!(valid::<RebaseParseTodoParams>(
        json!({ "text": "pick abc\r\n" })
    ));
    assert!(!valid::<RebaseParseTodoParams>(json!({ "text": "a\0" })));
    assert!(!valid::<RebaseParseTodoParams>(
        json!({ "text": "x".repeat(10_000_001) })
    ));
}

// --- event and result schemas -----------------------------------------------------------------

#[test]
fn operation_changed_carries_the_repository_and_a_banner() {
    let banner = json!({
        "operation": { "kind": "none" },
        "kind": "none",
        "conflicts": [],
        "sides": { "ours": "main", "theirs": "" },
        "actions": { "continue": false, "skip": false, "abort": false },
    });
    let parses = |v: Value| serde_json::from_value::<OperationChangedPayload>(v).is_ok();
    assert!(parses(json!({ "repoId": REPO_ID, "banner": banner })));
    assert!(!parses(json!({ "banner": banner })));
    let mut bad = banner.clone();
    bad["kind"] = json!("nope");
    assert!(!parses(json!({ "repoId": REPO_ID, "banner": bad })));
}
