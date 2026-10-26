//! Port of `rewrite/todo.test.ts`. Rows that feed values the Rust types cannot hold (a todo
//! that is not an array, non-string or malformed commit ids, messages, commands and refs, an
//! unknown action, holes in the array) are compile-time guarantees here; see `PARITY.md`.

use gitaverse_domain::{Oid, RefName};
use gitaverse_ports::{FixupMessage, RebaseCommitItem, RebaseTodo, RebaseTodoItem};

use crate::test_util::{key, oid_a, oid_b, oid_c};
use crate::todo::{choose_comment_char, normalise_message, render_rebase_todo};

fn text(todo: &RebaseTodo) -> String {
    render_rebase_todo(todo).unwrap().text
}

fn item(oid: &Oid) -> RebaseCommitItem {
    RebaseCommitItem::new(oid.clone())
}

fn with_message(oid: &Oid, message: &str) -> RebaseCommitItem {
    RebaseCommitItem {
        message: Some(message.to_owned()),
        ..item(oid)
    }
}

fn label(l: &str) -> RebaseTodoItem {
    RebaseTodoItem::Label {
        label: l.to_owned(),
    }
}

fn reset(l: &str) -> RebaseTodoItem {
    RebaseTodoItem::Reset {
        label: l.to_owned(),
    }
}

fn merge(heads: &[&str], original: Option<&Oid>, message: Option<&str>) -> RebaseTodoItem {
    RebaseTodoItem::Merge {
        heads: heads.iter().map(|h| (*h).to_owned()).collect(),
        original: original.cloned(),
        message: message.map(str::to_owned),
    }
}

fn exec(command: &str) -> RebaseTodoItem {
    RebaseTodoItem::Exec {
        command: command.to_owned(),
    }
}

#[test]
fn renders_every_action_with_full_ids_one_line_each() {
    let (a, b, c) = (oid_a(), oid_b(), oid_c());
    let todo = vec![
        label("onto"),
        reset("onto"),
        RebaseTodoItem::Pick(RebaseCommitItem {
            subject: Some("first\nline two\tand\u{7}bell".to_owned()),
            ..item(&a)
        }),
        RebaseTodoItem::Reword(with_message(&b, "new")),
        RebaseTodoItem::Edit(item(&c)),
        RebaseTodoItem::Squash(item(&a)),
        RebaseTodoItem::Fixup(item(&b)),
        RebaseTodoItem::Fixup(RebaseCommitItem {
            fixup_message: Some(FixupMessage::Use),
            ..item(&c)
        }),
        RebaseTodoItem::Drop(item(&a)),
        exec("  make test  "),
        RebaseTodoItem::Break,
        label("feat/x-1"),
        merge(&["feat/x-1"], Some(&a), None),
        merge(&["a", "b"], None, None),
        RebaseTodoItem::UpdateRef {
            ref_name: RefName::parse("refs/heads/x").unwrap(),
        },
    ];
    assert_eq!(
        text(&todo),
        [
            "label onto".to_owned(),
            "reset onto".to_owned(),
            format!("pick {a} first line two\tand bell"),
            format!("reword {b}"),
            format!("edit {c}"),
            format!("squash {a}"),
            format!("fixup {b}"),
            format!("fixup -C {c}"),
            format!("drop {a}"),
            "exec make test".to_owned(),
            "break".to_owned(),
            "label feat/x-1".to_owned(),
            format!("merge -C {a} feat/x-1"),
            "merge a b".to_owned(),
            "update-ref refs/heads/x".to_owned(),
            String::new(),
        ]
        .join("\n")
    );
}

#[test]
fn collects_messages_reword_squash_group_end_fixup_c_merge_c() {
    let d = Oid::parse(&"d".repeat(40)).unwrap();
    let e = Oid::parse(&"e".repeat(40)).unwrap();
    let r = render_rebase_todo(&vec![
        RebaseTodoItem::Pick(item(&oid_a())),
        RebaseTodoItem::Squash(item(&oid_b())),
        RebaseTodoItem::Fixup(with_message(&oid_c(), "group\r\nmessage")),
        RebaseTodoItem::Reword(with_message(&d, "r\n")),
        merge(&["x"], Some(&e), Some("m")),
    ])
    .unwrap();
    let lines: Vec<&str> = r.text.split('\n').collect();
    assert_eq!(lines[2], format!("fixup -c {}", oid_c()));
    assert_eq!(lines[4], format!("merge -c {e} x"));
    assert_eq!(
        r.messages,
        [
            (oid_c(), "group\nmessage\n".to_owned()),
            (d, "r\n".to_owned()),
            (e, "m\n".to_owned()),
        ]
    );
}

#[test]
fn refuses_invalid_todos() {
    let (a, b, c) = (oid_a(), oid_b(), oid_c());
    let cases: Vec<(&str, RebaseTodo, &str)> = vec![
        ("empty", vec![], "empty"),
        (
            "squash first",
            vec![RebaseTodoItem::Squash(item(&a))],
            "squashFirst",
        ),
        (
            "fixup after drop only",
            vec![
                RebaseTodoItem::Drop(item(&a)),
                RebaseTodoItem::Fixup(item(&b)),
            ],
            "squashFirst",
        ),
        (
            "reword without message",
            vec![RebaseTodoItem::Reword(item(&a))],
            "rewordMessage",
        ),
        (
            "message on pick",
            vec![RebaseTodoItem::Pick(with_message(&a, "m"))],
            "messageNotAllowed",
        ),
        (
            "message mid group",
            vec![
                RebaseTodoItem::Pick(item(&a)),
                RebaseTodoItem::Squash(with_message(&b, "m")),
                RebaseTodoItem::Squash(item(&c)),
            ],
            "messageNotAllowed",
        ),
        (
            "fixup keep and set",
            vec![
                RebaseTodoItem::Pick(item(&a)),
                RebaseTodoItem::Fixup(RebaseCommitItem {
                    fixup_message: Some(FixupMessage::Use),
                    ..with_message(&b, "m")
                }),
            ],
            "fixupMessage",
        ),
        (
            "fixupMessage on pick",
            vec![RebaseTodoItem::Pick(RebaseCommitItem {
                fixup_message: Some(FixupMessage::Use),
                ..item(&a)
            })],
            "fixupOnly",
        ),
        (
            "empty message",
            vec![RebaseTodoItem::Reword(with_message(&a, " \n "))],
            "messageEmpty",
        ),
        (
            "NUL message",
            vec![RebaseTodoItem::Reword(with_message(&a, "a\0b"))],
            "messageNul",
        ),
        (
            "two messages for one commit",
            vec![
                RebaseTodoItem::Reword(with_message(&a, "a")),
                RebaseTodoItem::Reword(with_message(&a, "b")),
            ],
            "duplicateMessage",
        ),
        ("empty exec", vec![exec("  ")], "exec"),
        ("multi-line exec", vec![exec("a\nb")], "exec"),
        ("label with space", vec![label("a b")], "label"),
        ("label with hash", vec![label("a#b")], "label"),
        ("label invalid ref", vec![reset("a..b")], "label"),
        ("empty label", vec![label("")], "label"),
        (
            "merge without heads",
            vec![merge(&[], None, None)],
            "mergeHeads",
        ),
        ("merge bad head", vec![merge(&["a b"], None, None)], "label"),
        (
            "merge message without original",
            vec![merge(&["a"], None, Some("m"))],
            "mergeMessage",
        ),
        (
            "merge empty message",
            vec![merge(&["a"], Some(&a), Some(""))],
            "messageEmpty",
        ),
        (
            "merge duplicate message",
            vec![
                RebaseTodoItem::Reword(with_message(&a, "a")),
                merge(&["a"], Some(&a), Some("m")),
            ],
            "duplicateMessage",
        ),
        (
            // `main` is not a `RefName` (one level); `heads/main` is, without `refs/`.
            "update-ref short name",
            vec![RebaseTodoItem::UpdateRef {
                ref_name: RefName::parse("heads/main").unwrap(),
            }],
            "updateRef",
        ),
    ];
    for (name, todo, expected) in cases {
        assert_eq!(
            key(&render_rebase_todo(&todo)),
            format!("error.rewrite.todo.{expected}"),
            "{name}"
        );
    }
}

#[test]
fn a_reset_gives_later_squashes_a_base() {
    let a = oid_a();
    assert_eq!(
        text(&vec![reset("onto"), RebaseTodoItem::Squash(item(&a))]),
        format!("reset onto\nsquash {a}\n")
    );
}

#[test]
fn keeps_git_default_without_messages_and_picks_the_first_free_candidate() {
    assert_eq!(choose_comment_char([]).unwrap(), None);
    assert_eq!(choose_comment_char(["plain\n"]).unwrap(), Some('#'));
    assert_eq!(choose_comment_char(["#1\n", "x\n;y\n"]).unwrap(), Some('%'));
    assert_eq!(
        choose_comment_char([" #indented is safe\n"]).unwrap(),
        Some('#')
    );
}

#[test]
fn uses_lf_and_ends_with_one_lf() {
    assert_eq!(normalise_message("a\r\nb\rc"), "a\nb\nc\n");
    assert_eq!(normalise_message("a\n"), "a\n");
}
