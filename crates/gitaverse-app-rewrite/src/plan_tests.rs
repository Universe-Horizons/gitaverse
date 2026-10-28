//! `RebasePlan`: building, editing, validation, todo rendering and parsing (port of
//! `plan.test.ts`), the git 2.43 todo goldens (`plan.golden.test.ts`) and the properties
//! (`plan.prop.test.ts`).

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "the golden test reads the TypeScript corpus in place"
)]

use std::collections::HashMap;

use gitaverse_kernel::{ErrorCode, Result};
use gitaverse_ports::{FixupMessage, RebaseCommitAction};
use proptest::prelude::*;
use serde_json::Value;

use crate::plan::{
    FixupOptions, FromTodoOptions, PLAN_MESSAGE_PREFIX, PlanCommit, RebasePlan, one_line,
};
use crate::test_support::{expect_err, expect_ok};
use crate::types::{PlanCommitEntry, PlanEntry, RebaseRange};

fn a() -> String {
    "a".repeat(40)
}
fn b() -> String {
    "b".repeat(40)
}
fn c() -> String {
    "c".repeat(40)
}
fn d() -> String {
    "d".repeat(40)
}

fn e(action: RebaseCommitAction, oid: &str) -> PlanEntry {
    PlanEntry::commit(action, PlanCommitEntry::new(oid))
}

fn es(action: RebaseCommitAction, oid: &str, subject: &str) -> PlanEntry {
    PlanEntry::commit(action, PlanCommitEntry::new(oid).with_subject(subject))
}

fn em(action: RebaseCommitAction, oid: &str, message: &str) -> PlanEntry {
    PlanEntry::commit(action, PlanCommitEntry::new(oid).with_message(message))
}

fn fixup_use(oid: &str) -> PlanEntry {
    PlanEntry::Fixup(PlanCommitEntry {
        fixup_message: Some(FixupMessage::Use),
        ..PlanCommitEntry::new(oid)
    })
}

fn merge(heads: &[&str], original: Option<&str>, message: Option<&str>) -> PlanEntry {
    PlanEntry::Merge {
        heads: heads.iter().map(|h| (*h).to_owned()).collect(),
        original: original.map(str::to_owned),
        message: message.map(str::to_owned),
    }
}

fn exec(command: &str) -> PlanEntry {
    PlanEntry::Exec {
        command: command.to_owned(),
    }
}

fn label(l: &str) -> PlanEntry {
    PlanEntry::Label {
        label: l.to_owned(),
    }
}

fn reset(l: &str) -> PlanEntry {
    PlanEntry::Reset {
        label: l.to_owned(),
    }
}

fn update_ref(r: &str) -> PlanEntry {
    PlanEntry::UpdateRef {
        ref_name: r.to_owned(),
    }
}

use RebaseCommitAction::{Drop, Edit, Fixup, Pick, Reword, Squash};

fn picks() -> RebasePlan {
    RebasePlan::from_commits(
        &[
            PlanCommit::new(a(), Some("first".to_owned())),
            PlanCommit::new(b(), Some("second".to_owned())),
            PlanCommit::new(c(), Some("third".to_owned())),
        ],
        Some(RebaseRange::upstream("main")),
    )
}

fn no_opts() -> FromTodoOptions {
    FromTodoOptions::default()
}

// --- building and editing ---

#[test]
fn from_commits_makes_a_plain_pick_list_that_remembers_its_range() {
    let p = picks();
    assert_eq!(
        p.entries(),
        &[
            es(Pick, &a(), "first"),
            es(Pick, &b(), "second"),
            es(Pick, &c(), "third")
        ]
    );
    assert_eq!(p.range(), Some(&RebaseRange::upstream("main")));
    assert_eq!(p.original(), Some(&[a(), b(), c()][..]));
    assert!(p.is_plain());
    assert_eq!(p.commits(), vec![a(), b(), c()]);
    // TS checks `Object.isFrozen(p.entries)`; the entries are private and only readable here.
}

#[test]
fn every_edit_returns_a_new_plan_and_leaves_the_old_one_unchanged() {
    let p = picks();
    let q = expect_ok(p.drop(1));
    assert_eq!(p.entries()[1].action(), "pick");
    assert_eq!(q.entries()[1].action(), "drop");
    assert!(!q.is_plain());
    assert_eq!(q.commits(), vec![a(), c()]);
    assert_eq!(q.range(), p.range());
}

#[test]
fn moves_items_reorder_and_reports_out_of_range_indices() {
    let p = picks();
    assert_eq!(expect_ok(p.move_entry(2, 0)).commits(), vec![c(), a(), b()]);
    assert_eq!(expect_ok(p.move_entry(0, 2)).commits(), vec![b(), c(), a()]);
    assert!(expect_ok(p.move_entry(1, 1)).is_plain());
    expect_err(p.move_entry(3, 0), ErrorCode::InvalidArgument);
    // TS also refuses -1 and 0.5: `usize` indices cannot express them.
    expect_err(p.move_entry(0, 3), ErrorCode::InvalidArgument);
    assert!(!expect_ok(p.move_entry(2, 0)).is_plain());
}

#[test]
fn sets_actions_messages_survive_only_on_actions_that_carry_them() {
    let p = expect_ok(picks().reword(1, "New\n"));
    assert_eq!(
        p.entries()[1],
        PlanEntry::Reword(
            PlanCommitEntry::new(b())
                .with_subject("second")
                .with_message("New\n")
        )
    );
    assert_eq!(
        expect_ok(p.set_action(1, Squash)).entries()[1],
        PlanEntry::Squash(
            PlanCommitEntry::new(b())
                .with_subject("second")
                .with_message("New\n")
        )
    );
    assert_eq!(expect_ok(p.pick(1)).entries()[1], es(Pick, &b(), "second"));
    assert_eq!(expect_ok(p.edit(1)).entries()[1], es(Edit, &b(), "second"));
    let f = expect_ok(picks().fixup(
        1,
        &FixupOptions {
            message: None,
            keep_message: true,
        },
    ));
    assert_eq!(
        f.entries()[1],
        PlanEntry::Fixup(PlanCommitEntry {
            fixup_message: Some(FixupMessage::Use),
            ..PlanCommitEntry::new(b()).with_subject("second")
        })
    );
    let kept = expect_ok(f.set_action(1, Fixup));
    assert_eq!(
        kept.entries()[1].as_commit().unwrap().1.fixup_message,
        Some(FixupMessage::Use)
    );
    let squashed = expect_ok(f.set_action(1, Squash));
    assert_eq!(
        squashed.entries()[1].as_commit().unwrap().1.fixup_message,
        None
    );
    let with_message = expect_ok(picks().fixup(
        1,
        &FixupOptions {
            message: Some("M\n".to_owned()),
            keep_message: false,
        },
    ));
    assert_eq!(with_message.entries()[1].message(), Some("M\n"));
    assert_eq!(
        expect_ok(picks().squash(1, None)).entries()[1].message(),
        None
    );
}

#[test]
fn inserts_and_removes_items_editing_a_non_commit_item_is_refused() {
    let p = expect_ok(picks().insert(3, exec("  make test  ")));
    assert_eq!(p.entries()[3], exec("make test"));
    expect_err(p.reword(3, "x"), ErrorCode::InvalidArgument);
    expect_err(
        picks().insert(4, PlanEntry::Break),
        ErrorCode::InvalidArgument,
    );
    // TS also refuses index -1: `usize` cannot express it.
    assert!(expect_ok(p.remove(3)).equals(&picks()));
    expect_err(p.remove(9), ErrorCode::InvalidArgument);
    assert_eq!(
        expect_ok(picks().insert(0, PlanEntry::Break)).entries()[0],
        PlanEntry::Break
    );
}

#[test]
fn normalises_subjects_to_one_trimmed_line_and_ids_to_lower_case() {
    let p = RebasePlan::of(
        &[
            es(Pick, &a().to_uppercase(), "  multi\nline\tsubject \r\n"),
            es(Pick, &b(), "   "),
            merge(&["x"], Some(&c().to_uppercase()), None),
        ],
        None,
    );
    assert_eq!(p.entries()[0], es(Pick, &a(), "multi line\tsubject"));
    assert_eq!(p.entries()[1], e(Pick, &b()));
    assert_eq!(p.entries()[2], merge(&["x"], Some(&c()), None));
    assert_eq!(one_line("\u{0}a\u{7}b\n"), "a b");
    assert!(PlanEntry::Break.as_commit().is_none());
}

#[test]
fn is_plain_needs_the_original_order_all_picks_and_no_messages() {
    assert!(!RebasePlan::of(picks().entries(), None).is_plain());
    assert!(!expect_ok(picks().remove(2)).is_plain());
    assert!(picks().with_range(Some(RebaseRange::root())).is_plain());
    assert_eq!(
        picks().with_range(Some(RebaseRange::root())).range(),
        Some(&RebaseRange::root())
    );
    assert!(!expect_ok(picks().fixup(1, &FixupOptions::default())).is_plain());
}

#[test]
fn equals_compares_items_only() {
    assert!(picks().equals(&RebasePlan::of(
        picks().entries(),
        Some(RebaseRange::root())
    )));
    assert!(!picks().equals(&expect_ok(picks().drop(0))));
    assert!(!picks().equals(&expect_ok(picks().remove(0))));
}

// --- validate ---

#[track_caller]
fn invalid(entries: &[PlanEntry], key: &str) -> gitaverse_kernel::AppError {
    let e = expect_err(
        RebasePlan::of(entries, None).validate().map(|_| ()),
        ErrorCode::InvalidArgument,
    );
    assert_eq!(e.message().key, format!("rewrite.plan.{key}"));
    e
}

#[test]
fn accepts_the_plans_git_accepts() {
    let p = RebasePlan::of(
        &[
            e(Pick, &a()),
            e(Squash, &b()),
            em(Fixup, &c(), "Group\n"),
            exec("npm test"),
            PlanEntry::Break,
            label("onto"),
            reset("onto"),
            fixup_use(&d()),
            merge(&["onto"], Some(&a()), Some("Merge\n")),
            update_ref("refs/heads/stacked"),
            em(Reword, &d(), "R\n"),
        ],
        None,
    );
    assert_eq!(expect_ok(p.validate()), &p);
}

#[test]
fn refuses_an_empty_plan() {
    invalid(&[], "empty");
}

#[test]
fn refuses_abbreviated_ids() {
    invalid(&[e(Pick, "abc1234")], "oid");
    invalid(&[merge(&["x"], Some("abc"), None)], "oid");
}

#[test]
fn refuses_squash_fixup_without_an_earlier_commit_also_after_only_drops() {
    invalid(&[e(Squash, &a())], "squashFirst");
    invalid(&[e(Drop, &a()), e(Fixup, &b())], "squashFirst");
    expect_ok(RebasePlan::of(&[reset("onto"), e(Fixup, &b())], None).validate());
}

#[test]
fn enforces_message_rules() {
    invalid(&[e(Reword, &a())], "rewordMessage");
    invalid(&[em(Pick, &a(), "x")], "messageNotAllowed");
    invalid(
        &[e(Pick, &a()), em(Squash, &b(), "not last"), e(Squash, &c())],
        "messageNotAllowed",
    );
    invalid(
        &[
            e(Pick, &a()),
            PlanEntry::Fixup(PlanCommitEntry {
                fixup_message: Some(FixupMessage::Use),
                ..PlanCommitEntry::new(b()).with_message("x")
            }),
        ],
        "fixupMessage",
    );
    invalid(
        &[PlanEntry::Pick(PlanCommitEntry {
            fixup_message: Some(FixupMessage::Use),
            ..PlanCommitEntry::new(a())
        })],
        "fixupOnly",
    );
    invalid(&[em(Reword, &a(), "  \n ")], "messageEmpty");
    invalid(&[em(Reword, &a(), "a\u{0}b")], "messageNul");
    invalid(
        &[em(Reword, &a(), "one"), em(Reword, &a(), "two")],
        "duplicateMessage",
    );
    invalid(&[merge(&["x"], None, Some("m"))], "mergeMessage");
    invalid(
        &[
            em(Reword, &a(), "one"),
            merge(&["x"], Some(&a()), Some("two")),
        ],
        "duplicateMessage",
    );
    invalid(&[merge(&["x"], Some(&a()), Some(""))], "messageEmpty");
}

#[test]
fn enforces_exec_label_and_ref_rules() {
    invalid(&[exec("   ")], "exec");
    invalid(&[exec("a\nb")], "exec");
    invalid(&[label("has space")], "label");
    invalid(&[reset("x#y")], "label");
    invalid(&[label("")], "label");
    invalid(&[merge(&[], None, None)], "mergeHeads");
    invalid(&[merge(&["a..b"], None, None)], "mergeHeads");
    invalid(&[update_ref("heads/x")], "updateRef");
    invalid(&[update_ref("refs/heads/a..b")], "updateRef");
}

#[test]
fn names_the_item_in_the_error() {
    let e = invalid(&[e(Pick, &a()), e(Reword, &b())], "rewordMessage");
    assert_eq!(
        e.details()
            .get("item")
            .and_then(gitaverse_kernel::DetailValue::as_i64),
        Some(1)
    );
}

// --- toTodo ---

#[test]
fn renders_git_todo_lines_with_full_ids_and_message_comments() {
    let p = RebasePlan::of(
        &[
            es(Pick, &a(), "first"),
            PlanEntry::Reword(
                PlanCommitEntry::new(b())
                    .with_subject("second")
                    .with_message("New \"msg\"\nbody ✓\n"),
            ),
            fixup_use(&c()),
            em(Fixup, &d(), "Group\n"),
            exec("make test"),
            PlanEntry::Break,
            label("onto"),
            reset("onto"),
            merge(&["x", "y"], None, None),
            merge(&["x"], Some(&a()), None),
            merge(&["x"], Some(&b()), Some("Merged\n")),
            update_ref("refs/heads/s"),
            es(Drop, &c(), "gone"),
            e(Edit, &d()),
        ],
        None,
    );
    let expected = [
        format!("pick {} first", a()),
        format!("reword {} second", b()),
        format!("{PLAN_MESSAGE_PREFIX}\"New \\\"msg\\\"\\nbody ✓\\n\""),
        format!("fixup -C {}", c()),
        format!("fixup -c {}", d()),
        format!("{PLAN_MESSAGE_PREFIX}\"Group\\n\""),
        "exec make test".to_owned(),
        "break".to_owned(),
        "label onto".to_owned(),
        "reset onto".to_owned(),
        "merge x y".to_owned(),
        format!("merge -C {} x", a()),
        format!("merge -c {} x", b()),
        format!("{PLAN_MESSAGE_PREFIX}\"Merged\\n\""),
        "update-ref refs/heads/s".to_owned(),
        format!("drop {} gone", c()),
        format!("edit {}", d()),
        String::new(),
    ]
    .join("\n");
    assert_eq!(p.to_todo(), expected);
    assert_eq!(RebasePlan::of(&[], None).to_todo(), "");
}

// --- fromTodo ---

#[test]
fn parses_git_syntax_short_commands_comments_noop_crlf_blank_lines() {
    let text = [
        "# Rebase 1234..5678 onto 1234 (3 commands)".to_owned(),
        format!("p {} first", a()),
        String::new(),
        format!("  r {} second subject", b()),
        format!("s {}", c()),
        format!("f -C {} fixed", d()),
        "x  echo hi && echo there".to_owned(),
        "b".to_owned(),
        "l onto".to_owned(),
        "t onto".to_owned(),
        format!("m -C {} onto # Merge branch", a()),
        "u refs/heads/stacked".to_owned(),
        format!("d {}", c()),
        format!("e {}", d()),
        "noop".to_owned(),
        "#   a comment".to_owned(),
    ]
    .join("\r\n");
    let p = expect_ok(RebasePlan::from_todo(
        &text,
        &FromTodoOptions {
            expand: None,
            range: Some(RebaseRange::upstream("x")),
        },
    ));
    assert_eq!(p.range(), Some(&RebaseRange::upstream("x")));
    assert_eq!(
        p.entries(),
        &[
            es(Pick, &a(), "first"),
            es(Reword, &b(), "second subject"),
            e(Squash, &c()),
            PlanEntry::Fixup(PlanCommitEntry {
                fixup_message: Some(FixupMessage::Use),
                ..PlanCommitEntry::new(d()).with_subject("fixed")
            }),
            exec("echo hi && echo there"),
            PlanEntry::Break,
            label("onto"),
            reset("onto"),
            merge(&["onto"], Some(&a()), None),
            update_ref("refs/heads/stacked"),
            e(Drop, &c()),
            e(Edit, &d()),
        ]
    );
}

#[test]
fn reads_message_comments_back_onto_their_item() {
    let text = [
        format!("reword {} s", a()),
        format!("{PLAN_MESSAGE_PREFIX}\"line 1\\nline 2 ✓\\n\""),
        format!("fixup -c {}", b()),
        format!("{PLAN_MESSAGE_PREFIX}\"Fixed\\n\""),
        format!("merge -c {} x", c()),
        format!("{PLAN_MESSAGE_PREFIX}\"Merge msg\""),
    ]
    .join("\n");
    let p = expect_ok(RebasePlan::from_todo(&text, &no_opts()));
    assert_eq!(
        p.entries(),
        &[
            PlanEntry::Reword(
                PlanCommitEntry::new(a())
                    .with_subject("s")
                    .with_message("line 1\nline 2 ✓\n")
            ),
            em(Fixup, &b(), "Fixed\n"),
            merge(&["x"], Some(&c()), Some("Merge msg")),
        ]
    );
}

#[test]
fn expands_abbreviated_ids_through_expand() {
    let all = [a(), b()];
    let p = expect_ok(RebasePlan::from_todo(
        "pick aaaaaaa one\npick BBBB two\n",
        &FromTodoOptions::expanding(move |prefix| {
            all.iter().find(|o| o.starts_with(prefix)).cloned()
        }),
    ));
    assert_eq!(p.commits(), vec![a(), b()]);
}

#[test]
fn reports_the_line_of_every_kind_of_error() {
    let line = |text: &str, key: &str, at: i64| {
        let e = expect_err(
            RebasePlan::from_todo(text, &no_opts()).map(|_| ()),
            ErrorCode::InvalidArgument,
        );
        assert_eq!(e.message().key, format!("rewrite.plan.{key}"), "{text}");
        assert_eq!(
            e.details()
                .get("line")
                .and_then(gitaverse_kernel::DetailValue::as_i64),
            Some(at)
        );
    };
    line("pick", "todoOid", 1);
    line(&format!("pick {}\npick zzz", a()), "todoOid", 2);
    line("pick abcdef1", "todoAbbrev", 1);
    line("frobnicate x", "todoCommand", 1);
    line("exec   ", "todoExec", 1);
    line("label", "todoLabel", 1);
    line("reset a#b", "todoLabel", 1);
    line("merge", "todoMerge", 1);
    line("merge -C", "todoOid", 1);
    line("merge a..b", "todoLabel", 1);
    line("update-ref heads/x", "todoRef", 1);
    line(
        &format!("{PLAN_MESSAGE_PREFIX}\"orphan\""),
        "todoMessage",
        1,
    );
    line(
        &format!("pick {}\n{PLAN_MESSAGE_PREFIX}not json", a()),
        "todoMessage",
        2,
    );
    line(
        &format!("pick {}\n{PLAN_MESSAGE_PREFIX}42", a()),
        "todoMessage",
        2,
    );
    line(
        &format!("exec x\n{PLAN_MESSAGE_PREFIX}\"m\""),
        "todoMessage",
        2,
    );
    line(
        &format!("merge x\n{PLAN_MESSAGE_PREFIX}\"m\""),
        "todoMessage",
        2,
    );
    line(
        &format!("pick {}\nbreak\n{PLAN_MESSAGE_PREFIX}\"m\"", a()),
        "todoMessage",
        3,
    );
}

#[test]
fn an_expander_answering_garbage_is_an_unknown_abbreviation() {
    let e = expect_err(
        RebasePlan::from_todo(
            "pick abcd",
            &FromTodoOptions::expanding(|_| Some("nope".to_owned())),
        )
        .map(|_| ()),
        ErrorCode::InvalidArgument,
    );
    assert_eq!(e.message().key, "rewrite.plan.todoAbbrev");
}

#[test]
fn round_trips_a_plan_through_its_todo_text() {
    let p = RebasePlan::of(
        &[
            es(Pick, &a(), "a # not a comment"),
            em(Squash, &b(), "# starts with hash\n\nbody"),
            exec("echo \"# in exec\""),
            merge(&["l1", "l2"], Some(&c()), Some("m")),
        ],
        None,
    );
    assert!(expect_ok(RebasePlan::from_todo(&p.to_todo(), &no_opts())).equals(&p));
}

// --- golden (plan.golden.test.ts) ---

fn golden(name: &str) -> String {
    let dir = gitaverse_test_support::golden::golden_dir(env!("CARGO_MANIFEST_DIR"), "rewrite")
        .join("git-2.43.0");
    std::fs::read_to_string(dir.join(name)).unwrap()
}

fn golden_commits() -> HashMap<String, String> {
    serde_json::from_str(&golden("commits.json")).unwrap()
}

fn golden_expand() -> FromTodoOptions {
    let all: Vec<String> = golden_commits().into_values().collect();
    FromTodoOptions::expanding(move |p| all.iter().find(|o| o.starts_with(p)).cloned())
}

#[test]
fn parses_the_rebase_merges_todo_git_writes() {
    let plan = expect_ok(RebasePlan::from_todo(
        &golden("rebase-merges.todo"),
        &golden_expand(),
    ));
    let expected: Value = serde_json::from_str(&golden("rebase-merges.expected.json")).unwrap();
    assert_eq!(serde_json::to_value(plan.entries()).unwrap(), expected);
    assert!(plan.validate().is_ok());
}

#[test]
fn parses_the_plain_todo_git_writes_into_the_plan_of_the_same_range() {
    let commits = golden_commits();
    let plan = expect_ok(RebasePlan::from_todo(
        &golden("plain.todo"),
        &golden_expand(),
    ));
    let expected = RebasePlan::from_commits(
        &[
            PlanCommit::new(commits["addB"].clone(), Some("Add b".to_owned())),
            PlanCommit::new(commits["addC"].clone(), Some("Add c # hash".to_owned())),
            PlanCommit::new(commits["addD"].clone(), Some("Add d ✓".to_owned())),
        ],
        None,
    );
    assert!(plan.equals(&expected));
}

#[test]
fn renders_every_kind_of_item_exactly_as_recorded_and_reads_it_back() {
    let commits = golden_commits();
    let merges = expect_ok(RebasePlan::from_todo(
        &golden("rebase-merges.todo"),
        &golden_expand(),
    ));
    let mut p = expect_ok(merges.reword(2, "Add b, reworded ✓\n\nWith a \"quoted\" body.\n"));
    p = expect_ok(p.move_entry(8, 5));
    p = expect_ok(p.fixup(
        5,
        &FixupOptions {
            message: None,
            keep_message: true,
        },
    ));
    let at = p
        .entries()
        .iter()
        .position(|e| e.action() == "merge")
        .unwrap();
    p = expect_ok(p.remove(at));
    p = expect_ok(p.insert(
        at,
        merge(&["side"], Some(&commits["merge"]), Some("Merge side\n")),
    ));
    let n = p.entries().len();
    p = expect_ok(p.insert(n, exec("make test")));
    let n = p.entries().len();
    p = expect_ok(p.insert(n, PlanEntry::Break));
    let n = p.entries().len();
    p = expect_ok(p.insert(n, update_ref("refs/heads/topic")));
    assert_eq!(p.to_todo(), golden("rendered.todo"));
    assert!(expect_ok(RebasePlan::from_todo(&golden("rendered.todo"), &no_opts())).equals(&p));
}

// --- properties (plan.prop.test.ts) ---

fn hex40() -> impl Strategy<Value = String> {
    proptest::collection::vec(
        proptest::sample::select("0123456789abcdef".chars().collect::<Vec<_>>()),
        40,
    )
    .prop_map(|v| v.into_iter().collect())
}

/// One line of text without control characters, possibly with `#`, quotes and unicode.
fn line_text() -> impl Strategy<Value = String> {
    proptest::collection::vec(
        proptest::sample::select(vec![
            'a', 'Z', ' ', '#', '"', '\\', '✓', 'ñ', '-', ':', '\t',
        ]),
        0..30,
    )
    .prop_map(|v| crate::internal::support::js_trim(&v.into_iter().collect::<String>()).to_owned())
    .prop_filter("non-empty, not a comment", |s| {
        !s.is_empty() && !s.starts_with('#')
    })
}

/// Any message (multi-line, unicode, CR) that is non-empty after trimming.
fn message_text() -> impl Strategy<Value = String> {
    proptest::collection::vec(
        proptest::sample::select(vec!['a', ' ', '\n', '\r', '#', '"', '✓', '😀', '\\']),
        0..40,
    )
    .prop_map(|v| v.into_iter().collect::<String>())
    .prop_filter("non-blank", |s| {
        !crate::internal::support::js_trim(s).is_empty()
    })
}

fn label_text() -> impl Strategy<Value = String> {
    proptest::collection::vec(
        proptest::sample::select(vec!['a', 'b', 'c', '-', '_', '1']),
        1..8,
    )
    .prop_map(|v| v.into_iter().collect::<String>())
    .prop_filter("no leading dash", |s| !s.starts_with('-'))
}

fn commit_entry() -> impl Strategy<Value = PlanEntry> {
    (
        proptest::sample::select(vec![Pick, Reword, Edit, Squash, Fixup, Drop]),
        hex40(),
        proptest::option::of(line_text()),
        proptest::option::of(message_text()),
        any::<bool>(),
    )
        .prop_map(|(action, oid, subject, message, keep)| {
            let mut entry = PlanCommitEntry::new(oid);
            entry.subject = subject;
            if action == Fixup && keep {
                entry.fixup_message = Some(FixupMessage::Use);
            } else if matches!(action, Reword | Squash | Fixup) {
                entry.message = message;
            }
            PlanEntry::commit(action, entry)
        })
}

fn other_entry() -> impl Strategy<Value = PlanEntry> {
    prop_oneof![
        line_text().prop_map(|command| PlanEntry::Exec { command }),
        Just(PlanEntry::Break),
        (any::<bool>(), label_text()).prop_map(|(l, label)| if l {
            PlanEntry::Label { label }
        } else {
            PlanEntry::Reset { label }
        }),
        (
            proptest::collection::vec(label_text(), 1..=3),
            proptest::option::of(hex40()),
            proptest::option::of(message_text())
        )
            .prop_map(|(heads, original, message)| PlanEntry::Merge {
                message: original.as_ref().and(message),
                heads,
                original,
            }),
        label_text().prop_map(|l| PlanEntry::UpdateRef {
            ref_name: format!("refs/heads/{l}")
        }),
    ]
}

fn entries() -> impl Strategy<Value = Vec<PlanEntry>> {
    proptest::collection::vec(prop_oneof![3 => commit_entry(), 1 => other_entry()], 0..=25)
}

fn parse(text: &str) -> Result<RebasePlan> {
    RebasePlan::from_todo(text, &no_opts())
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(400))]

    #[test]
    fn from_todo_to_todo_plan_equals_the_plan_valid_or_not(es in entries()) {
        let plan = RebasePlan::of(&es, None);
        let back = parse(&plan.to_todo());
        prop_assert!(back.is_ok());
        let back = back.unwrap();
        prop_assert_eq!(back.entries(), plan.entries());
    }

    #[test]
    fn rendering_is_stable_to_todo_from_todo_to_todo_p_equals_to_todo_p(es in entries()) {
        let text = RebasePlan::of(&es, None).to_todo();
        let back = parse(&text).map(|p| p.to_todo());
        prop_assert_eq!(back.ok(), Some(text));
    }

    #[test]
    fn from_todo_never_throws_on_arbitrary_text(text in ".{0,300}") {
        let r = RebasePlan::from_todo(&text, &FromTodoOptions::expanding(|_| None));
        prop_assert!(r.is_ok() || r.is_err());
    }

    #[test]
    fn moving_an_item_keeps_the_multiset_of_items_moving_it_back_restores_the_plan(
        es in entries().prop_filter("non-empty", |e| !e.is_empty()),
        a in any::<usize>(),
        b in any::<usize>(),
    ) {
        let plan = RebasePlan::of(&es, None);
        let from = a % es.len();
        let to = b % es.len();
        let moved = plan.move_entry(from, to);
        prop_assert!(moved.is_ok());
        let moved = moved.unwrap();
        let key = |e: &PlanEntry| serde_json::to_string(e).unwrap();
        let mut x: Vec<String> = moved.entries().iter().map(key).collect();
        let mut y: Vec<String> = plan.entries().iter().map(key).collect();
        x.sort();
        y.sort();
        prop_assert_eq!(x, y);
        let back = moved.move_entry(to, from);
        prop_assert!(back.is_ok_and(|p| p.equals(&plan)));
    }

    #[test]
    fn a_pick_list_from_commits_is_valid_and_plain_dropping_any_commit_keeps_it_valid(
        oids in proptest::collection::hash_set(hex40(), 1..=20),
        n in any::<usize>(),
    ) {
        let oids: Vec<String> = oids.into_iter().collect();
        let plan = RebasePlan::from_commits(
            &oids.iter().map(|o| PlanCommit::new(o.clone(), Some("s".to_owned()))).collect::<Vec<_>>(),
            None,
        );
        prop_assert!(plan.validate().is_ok());
        prop_assert!(plan.is_plain());
        let dropped = plan.drop(n % oids.len());
        prop_assert!(dropped.as_ref().is_ok_and(|p| p.validate().is_ok()));
        prop_assert_eq!(dropped.unwrap().commits().len(), oids.len() - 1);
    }
}
