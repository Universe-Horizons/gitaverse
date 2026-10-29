//! Port of `commands/journal-schema.test.ts`.
//!
//! The schema-1 fixtures are TS `journalFixtures` of `@gitaverse/application-testing`, inlined
//! here: `gitaverse-application-testing` has not ported `journal_fixtures` yet (and a unit test
//! could not use it anyway, rust-coding-standards.md §13.1).

use serde_json::json;

use super::*;
use crate::types::EntryStatus;

fn j(v: &Value) -> String {
    serde_json::to_string(v).unwrap()
}

/// TS `journalFixtures` (schema 1), by scenario.
fn fixtures() -> Vec<(&'static str, Vec<String>)> {
    let header = |worktree: &str| {
        j(&json!({"v": 1, "kind": "header", "repo": "fixture-repo", "worktree": worktree}))
    };
    let entry = |id: &str, at: u64, t: &str, params: Value, touches: &[&str]| {
        j(&json!({
            "v": 1, "kind": "entry", "id": id, "at": at, "type": t, "params": params,
            "description": {"key": format!("command.{t}"), "fallback": format!("Run {t}")},
            "touches": touches,
            "snapshot": format!("{}{}", "0".repeat(39), &id[id.len() - 1..]),
            "result": {"ok": true}
        }))
    };
    let marker =
        |kind: &str, id: &str, at: u64| j(&json!({"v": 1, "kind": kind, "id": id, "at": at}));
    let first = || {
        entry(
            "op-1",
            1_700_000_000_000,
            "commit",
            json!({"message": "first"}),
            &["head", "refs", "index"],
        )
    };
    vec![
        ("empty", vec![header("main")]),
        ("single", vec![header("main"), first()]),
        (
            "undo-redo",
            vec![
                header("main"),
                first(),
                entry(
                    "op-2",
                    1_700_000_001_000,
                    "branch.create",
                    json!({"name": "feature"}),
                    &["refs"],
                ),
                marker("undone", "op-2", 1_700_000_002_000),
                marker("redone", "op-2", 1_700_000_003_000),
            ],
        ),
        (
            "unicode-and-spaces",
            vec![
                header("wt with space"),
                entry(
                    "op-1",
                    1_700_000_000_000,
                    "commit",
                    json!({"message": "Änderung \u{1F600} \"quoted\"\nsecond line"}),
                    &["head"],
                ),
            ],
        ),
        (
            "torn-last-line",
            vec![
                header("main"),
                entry(
                    "op-1",
                    1_700_000_000_000,
                    "commit",
                    json!({"message": "first"}),
                    &["head"],
                ),
                r#"{"v":1,"kind":"entry","id":"op-2","at":17000"#.to_owned(),
            ],
        ),
    ]
}

fn fixture(name: &str) -> Vec<String> {
    fixtures()
        .into_iter()
        .find(|(n, _)| *n == name)
        .map(|(_, l)| l)
        .unwrap()
}

fn header() -> String {
    j(&json!({"v": 2, "kind": "header", "repo": "r", "worktree": "/w"}))
}

fn after() -> Value {
    json!({
        "head": {"kind": "branch", "ref": "refs/heads/main", "oid": "a".repeat(40)},
        "refs": {"refs/heads/main": "a".repeat(40)}
    })
}

fn entry(id: &str, extra: &Value) -> String {
    let mut v = json!({
        "v": 2, "kind": "entry", "id": id, "at": 1, "type": "commit",
        "params": {"message": id},
        "description": {"key": "k", "fallback": id},
        "touches": ["refs"], "snapshot": format!("s-{id}"), "result": null, "after": after()
    });
    if let (Value::Object(m), Value::Object(e)) = (&mut v, extra) {
        m.extend(e.clone());
    }
    j(&v)
}

fn marker(kind: &str, id: &str, extra: &Value) -> String {
    let mut v = json!({"v": 2, "kind": kind, "id": id, "at": 2});
    if let (Value::Object(m), Value::Object(e)) = (&mut v, extra) {
        m.extend(e.clone());
    }
    j(&v)
}

fn replay(lines: &[String]) -> ReplayedJournal {
    replay_journal(&parse_journal(lines).unwrap().lines)
}

fn ids(r: &ReplayedJournal) -> Vec<(String, EntryStatus)> {
    r.entries.iter().map(|e| (e.id.clone(), e.status)).collect()
}

fn s(x: &str) -> String {
    x.to_owned()
}

// describe('journal schema migrations')

#[test]
fn reads_every_application_testing_fixture_schema_1_through_the_migrations() {
    assert_eq!(JOURNAL_SCHEMA_VERSION, 2);
    for (name, lines) in fixtures() {
        // The schema-1 entries of the fixture (TS `parseJournalLines`, counted on the raw JSON).
        let fixture_entries = lines
            .iter()
            .filter_map(|l| serde_json::from_str::<Value>(l).ok())
            .filter(|v| v["kind"] == "entry")
            .count();
        let parsed = parse_journal(&lines).unwrap();
        assert_eq!(
            parsed
                .lines
                .iter()
                .filter(|l| matches!(l, JournalLine::Entry(_)))
                .count(),
            fixture_entries,
            "{name}"
        );
        assert!(parsed.migrated, "{name}");
        for l in &parsed.lines {
            if let JournalLine::Entry(e) = l {
                assert_eq!(e.after, None, "{name}");
            }
            // Every parsed line serialises at the current version.
            assert_eq!(serde_json::to_value(l).unwrap()["v"], json!(2), "{name}");
        }
    }
}

#[test]
fn replays_the_fixtures_into_the_expected_undo_stacks() {
    assert_eq!(replay(&fixture("empty")).entries.len(), 0);
    let single = replay(&fixture("single"));
    assert_eq!(
        single.header,
        Some(JournalHeader {
            repo: s("fixture-repo"),
            worktree: s("main")
        })
    );
    assert_eq!(
        single
            .entries
            .iter()
            .map(|e| (e.id.clone(), e.status, e.after.clone()))
            .collect::<Vec<_>>(),
        [(s("op-1"), EntryStatus::Done, None)]
    );
    let ur = replay(&fixture("undo-redo"));
    assert_eq!(
        ur.entries
            .iter()
            .map(|e| (e.id.clone(), e.entry_type.clone(), e.status))
            .collect::<Vec<_>>(),
        [
            (s("op-1"), s("commit"), EntryStatus::Done),
            (s("op-2"), s("branch.create"), EntryStatus::Done)
        ]
    );
    let uni = replay(&fixture("unicode-and-spaces"));
    assert_eq!(uni.header.unwrap().worktree, "wt with space");
    assert_eq!(
        uni.entries[0].params,
        json!({"message": "Änderung \u{1F600} \"quoted\"\nsecond line"})
    );
    let torn = parse_journal(&fixture("torn-last-line")).unwrap();
    assert_eq!(
        torn.dropped,
        [DroppedLine {
            line: 3,
            reason: DropReason::Json
        }]
    );
    assert_eq!(
        replay(&fixture("torn-last-line"))
            .entries
            .iter()
            .map(|e| e.id.as_str())
            .collect::<Vec<_>>(),
        ["op-1"]
    );
}

#[test]
fn migrates_header_and_marker_lines_too() {
    let step = journal_migration(1).unwrap();
    let obj = |v: Value| match v {
        Value::Object(m) => m,
        _ => unreachable!(),
    };
    assert_eq!(
        Value::Object(step(obj(
            json!({"v": 1, "kind": "header", "repo": "r", "worktree": "w"})
        ))),
        json!({"v": 2, "kind": "header", "repo": "r", "worktree": "w"})
    );
    assert_eq!(
        Value::Object(step(obj(json!({"v": 1, "kind": "entry", "id": "x"})))),
        json!({"v": 2, "kind": "entry", "id": "x", "after": null})
    );
    assert!(journal_migration(0).is_none());
    assert!(journal_migration(2).is_none());
}

// describe('parseJournal')

#[test]
fn refuses_a_journal_written_by_a_newer_schema() {
    let e = parse_journal(&[header(), j(&json!({"v": 3, "kind": "entry"}))]).unwrap_err();
    assert_eq!(e.code(), ErrorCode::ParseError);
    assert_eq!(
        e.details()
            .get("version")
            .and_then(gitaverse_kernel::DetailValue::as_i64),
        Some(3)
    );
}

#[test]
fn drops_corrupt_lines_json_shape_unknown_kinds_old_unknown_versions_and_blank_ones() {
    let r = parse_journal(&[
        header(),
        s(""),
        s("   "),
        s("{oops"),
        j(&json!([1, 2])),
        j(&json!({"v": "two"})),
        j(&json!({"v": 2.5, "kind": "entry"})),
        j(&json!({"v": 2, "kind": "mystery"})),
        j(&json!({"v": 0, "kind": "header", "repo": "r", "worktree": "w"})),
        entry("ok", &json!({})),
        j(&json!({
            "v": 2, "kind": "entry", "id": "bad-area", "at": 1, "type": "t",
            "description": {"key": "k", "fallback": "f"}, "touches": ["nope"],
            "snapshot": null, "after": null
        })),
    ])
    .unwrap();
    assert_eq!(
        r.lines.iter().map(JournalLine::kind).collect::<Vec<_>>(),
        ["header", "entry"]
    );
    let dropped = |line, reason| DroppedLine { line, reason };
    assert_eq!(
        r.dropped,
        [
            dropped(4, DropReason::Json),
            dropped(5, DropReason::Schema),
            dropped(6, DropReason::Schema),
            dropped(7, DropReason::Schema),
            dropped(8, DropReason::Schema),
            dropped(9, DropReason::Schema),
            dropped(11, DropReason::Schema),
        ]
    );
    assert!(!r.migrated);
}

#[test]
fn reads_an_integral_float_version_and_drops_fractional_or_huge_ones() {
    // JSON numbers like `1.0` are integers to zod (the line is migrated); `1.5` and numbers
    // beyond any version are not.
    let with_v = |v: Value| {
        let mut line: Value = serde_json::from_str(&entry("x", &json!({}))).unwrap();
        line["v"] = v;
        j(&line)
    };
    let r = parse_journal(&[with_v(json!(1.0)), with_v(json!(1.5)), with_v(json!(1e30))]).unwrap();
    assert_eq!(r.lines.len(), 1);
    assert_eq!(
        r.dropped,
        [
            DroppedLine {
                line: 2,
                reason: DropReason::Schema
            },
            DroppedLine {
                line: 3,
                reason: DropReason::Schema
            },
        ]
    );
}

#[test]
fn drops_entries_that_break_the_zod_rules_beyond_structure() {
    // Rust addition: the zod rules serde cannot express (`.min(1)`, required nullable keys,
    // message params of strings and numbers).
    for bad in [
        entry("", &json!({})),
        entry("x", &json!({"type": ""})),
        entry(
            "x",
            &json!({"description": {"key": "k", "fallback": "f", "params": {"a": true}}}),
        ),
        {
            let mut v: Value = serde_json::from_str(&entry("x", &json!({}))).unwrap();
            v.as_object_mut().unwrap().remove("snapshot");
            j(&v)
        },
        {
            let mut v: Value = serde_json::from_str(&entry("x", &json!({}))).unwrap();
            v.as_object_mut().unwrap().remove("after");
            j(&v)
        },
    ] {
        let r = parse_journal(std::slice::from_ref(&bad)).unwrap();
        assert!(r.lines.is_empty(), "{bad}");
    }
    // Message params of strings and numbers are kept.
    let mixed = entry(
        "x",
        &json!({"description": {"key": "k", "fallback": "f", "params": {"s": "a", "n": 1}}}),
    );
    assert_eq!(parse_journal(&[mixed]).unwrap().lines.len(), 1);
    // A missing result or params is `null` (zod `z.unknown()` accepts undefined).
    let mut v: Value = serde_json::from_str(&entry("x", &json!({}))).unwrap();
    v.as_object_mut().unwrap().remove("result");
    v.as_object_mut().unwrap().remove("params");
    assert_eq!(parse_journal(&[j(&v)]).unwrap().lines.len(), 1);
}

#[test]
fn lines_round_trip_in_the_typescript_key_order() {
    let line = entry(
        "a",
        &json!({"snapshotCommit": "d".repeat(40), "result": "x"}),
    );
    let parsed = parse_journal(std::slice::from_ref(&line)).unwrap();
    let text = serde_json::to_string(&parsed.lines[0]).unwrap();
    assert!(
        text.starts_with(r#"{"v":2,"kind":"entry","id":"a","at":1,"type":"commit","params""#),
        "{text}"
    );
    assert_eq!(
        serde_json::from_str::<Value>(&text).unwrap(),
        serde_json::from_str::<Value>(&line).unwrap()
    );
    // A null result is omitted, as TS `JSON.stringify` omits `undefined`.
    let plain = parse_journal(&[entry("b", &json!({}))]).unwrap();
    let text = serde_json::to_string(&plain.lines[0]).unwrap();
    assert!(!text.contains("\"result\""), "{text}");
    let undone = serde_json::to_string(&JournalLine::Undone { id: s("a"), at: 3 }).unwrap();
    assert_eq!(undone, r#"{"v":2,"kind":"undone","id":"a","at":3}"#);
}

// describe('replayJournal')

#[test]
fn is_a_stack_undo_marks_the_newest_done_entry_redo_the_oldest_undone_one() {
    let none = json!({});
    let r = replay(&[
        header(),
        entry("a", &none),
        entry("b", &none),
        entry("c", &none),
        marker("undone", "c", &none),
        marker("undone", "b", &none),
        marker("redone", "b", &none),
    ]);
    assert_eq!(
        ids(&r),
        [
            (s("a"), EntryStatus::Done),
            (s("b"), EntryStatus::Done),
            (s("c"), EntryStatus::Undone)
        ]
    );
}

#[test]
fn drops_the_redo_branch_when_a_new_entry_is_appended() {
    let none = json!({});
    let r = replay(&[
        header(),
        entry("a", &none),
        entry("b", &none),
        marker("undone", "b", &none),
        entry("c", &none),
    ]);
    assert_eq!(
        ids(&r),
        [(s("a"), EntryStatus::Done), (s("c"), EntryStatus::Done)]
    );
}

#[test]
fn ignores_markers_that_do_not_fit_and_keeps_the_first_header() {
    let none = json!({});
    let r = replay(&[
        header(),
        j(&json!({"v": 2, "kind": "header", "repo": "other", "worktree": "/x"})),
        entry("a", &none),
        entry("b", &none),
        marker("undone", "a", &none),
        marker("redone", "b", &none),
        marker("undone", "zzz", &none),
        marker("undone", "b", &none),
        marker("redone", "a", &none),
    ]);
    assert_eq!(
        r.header,
        Some(JournalHeader {
            repo: s("r"),
            worktree: s("/w")
        })
    );
    assert_eq!(
        ids(&r),
        [(s("a"), EntryStatus::Done), (s("b"), EntryStatus::Undone)]
    );
}

#[test]
fn applies_the_new_state_and_snapshot_of_a_re_executed_redo() {
    let new_after = json!({
        "head": {"kind": "detached", "oid": "b".repeat(40)},
        "refs": {},
        "indexTree": "c".repeat(40)
    });
    let none = json!({});
    let r = replay(&[
        header(),
        entry("a", &json!({"snapshotCommit": "d".repeat(40)})),
        marker("undone", "a", &none),
        marker(
            "redone",
            "a",
            &json!({"after": new_after, "snapshot": "s2", "snapshotCommit": "e".repeat(40)}),
        ),
    ]);
    let e = &r.entries[0];
    assert_eq!(e.status, EntryStatus::Done);
    assert_eq!(serde_json::to_value(&e.after).unwrap(), new_after);
    assert_eq!(e.snapshot.as_deref(), Some("s2"));
    assert_eq!(e.snapshot_commit, Some("e".repeat(40)));
    let plain = replay(&[
        header(),
        entry("a", &none),
        marker("undone", "a", &none),
        marker("redone", "a", &none),
    ]);
    assert_eq!(
        serde_json::to_value(&plain.entries[0].after).unwrap(),
        after()
    );
    assert_eq!(plain.entries[0].snapshot_commit, None);
}

#[test]
fn works_without_a_header() {
    assert_eq!(
        replay_journal(&[]),
        ReplayedJournal {
            header: None,
            entries: vec![]
        }
    );
}

// describe('record converters')

/// TS `toMessage`/`toRecordedState` drop `undefined` optionals; in Rust the records skip `None`
/// fields when serialised, so a parsed record writes back exactly the keys it was given.
#[test]
fn record_converters_drop_undefined_optionals() {
    use crate::types::{RecordedMessage, RecordedState};
    for message in [
        json!({"key": "k", "fallback": "f"}),
        json!({"key": "k", "fallback": "f", "params": {"n": 1}}),
    ] {
        let parsed: RecordedMessage = serde_json::from_value(message.clone()).unwrap();
        assert_eq!(serde_json::to_value(&parsed).unwrap(), message);
    }
    for state in [
        json!({"head": {"kind": "unborn"}, "refs": {"a": null}}),
        json!({"head": {"kind": "detached", "oid": "x"}, "refs": {}, "indexTree": "t"}),
    ] {
        let parsed: RecordedState = serde_json::from_value(state.clone()).unwrap();
        assert_eq!(serde_json::to_value(&parsed).unwrap(), state);
    }
}
