//! Port of `rewrite/rewrite.prop.test.ts`: the parsers, the todo renderer, the comment
//! character, the merge-tool templates and merge argv under random input.

use std::collections::HashSet;
use std::fmt::Write as _;

use gitaverse_domain::{Oid, Revspec};
use gitaverse_ports::{
    ConflictEntry, FastForwardMode, MergeMessage, MergeOptions, RebaseCommitItem, RebaseTodoItem,
    StageInfo,
};
use gitaverse_testing::arb::{OidFormat, arb_branch_name, arb_oid, arb_repo_relative_path};
use proptest::prelude::*;
use proptest::test_runner::{Config, TestRunner};

use crate::mergetool::{MergeToolFiles, expand_tool_args};
use crate::parse::{conflict_kind_of, parse_merge_tree_output, parse_unmerged_entries};
use crate::test_util::{FakeStack, o, run, script_settle_default};
use crate::todo::{choose_comment_char, render_rebase_todo};

fn stage_info() -> impl Strategy<Value = StageInfo> {
    (
        prop::sample::select(&["100644", "100755", "120000", "160000"][..]),
        arb_oid(OidFormat::Any),
    )
        .prop_map(|(mode, oid)| StageInfo {
            mode: mode.to_owned(),
            oid,
        })
}

type Model = [Option<StageInfo>; 3];

/// A conflicted path model: at least one of the three stages.
fn conflict_model() -> impl Strategy<Value = Model> {
    (1u8..=7, stage_info(), stage_info(), stage_info()).prop_map(|(mask, b, o, t)| {
        [
            (mask & 1 != 0).then_some(b),
            (mask & 2 != 0).then_some(o),
            (mask & 4 != 0).then_some(t),
        ]
    })
}

/// Up to 12 models with distinct paths.
fn models() -> impl Strategy<Value = Vec<(String, Model)>> {
    prop::collection::vec((arb_repo_relative_path(4), conflict_model()), 0..=12).prop_map(|list| {
        let mut seen = HashSet::new();
        list.into_iter()
            .filter(|(p, _)| seen.insert(p.clone()))
            .collect()
    })
}

fn stage_records(path: &str, m: &Model) -> String {
    m.iter()
        .enumerate()
        .filter_map(|(i, s)| {
            s.as_ref()
                .map(|s| format!("{} {} {}\t{path}\0", s.mode, s.oid, i + 1))
        })
        .collect()
}

fn check_entries(entries: &[ConflictEntry], list: &[(String, Model)]) {
    let paths: Vec<&str> = entries.iter().map(|e| e.path.as_str()).collect();
    let expected: Vec<&str> = list.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(paths, expected);
    for (e, (_, [base, ours, theirs])) in entries.iter().zip(list) {
        assert_eq!(
            Some(e.kind),
            conflict_kind_of(base.is_some(), ours.is_some(), theirs.is_some())
        );
        assert_eq!(&e.base, base);
        assert_eq!(&e.ours, ours);
        assert_eq!(&e.theirs, theirs);
        assert!(!e.path_lossy);
    }
}

fn message() -> impl Strategy<Value = MergeMessage> {
    (
        prop::collection::vec(arb_repo_relative_path(4), 0..=3),
        "[A-Za-z][A-Za-z ()/-]{0,20}",
        "[^\\x00\\n][^\\x00]{0,40}",
    )
        .prop_map(|(paths, t, m)| MergeMessage {
            paths: paths
                .iter()
                .map(|p| gitaverse_domain::RepoRelativePath::parse(p).unwrap())
                .collect(),
            message_type: t,
            message: m.trim_end_matches('\n').to_owned(),
        })
}

fn todo_item() -> impl Strategy<Value = RebaseTodoItem> {
    let oid = || arb_oid(OidFormat::Sha1);
    let text = || "[\\x00-\\x7f]{0,30}";
    prop_oneof![
        (oid(), text()).prop_map(|(oid, subject)| RebaseTodoItem::Pick(RebaseCommitItem {
            subject: Some(subject),
            ..RebaseCommitItem::new(oid)
        })),
        (oid(), text()).prop_map(|(oid, t)| RebaseTodoItem::Reword(RebaseCommitItem {
            message: Some(format!("m {t}")),
            ..RebaseCommitItem::new(oid)
        })),
        oid().prop_map(|oid| RebaseTodoItem::Edit(RebaseCommitItem::new(oid))),
        oid().prop_map(|oid| RebaseTodoItem::Drop(RebaseCommitItem::new(oid))),
        oid().prop_map(|oid| RebaseTodoItem::Squash(RebaseCommitItem::new(oid))),
        oid().prop_map(|oid| RebaseTodoItem::Fixup(RebaseCommitItem::new(oid))),
        text().prop_map(|command| RebaseTodoItem::Exec { command }),
        Just(RebaseTodoItem::Break),
    ]
}

fn action_of(item: &RebaseTodoItem) -> (&'static str, Option<&Oid>) {
    match item {
        RebaseTodoItem::Pick(c) => ("pick", Some(&c.oid)),
        RebaseTodoItem::Reword(c) => ("reword", Some(&c.oid)),
        RebaseTodoItem::Edit(c) => ("edit", Some(&c.oid)),
        RebaseTodoItem::Squash(c) => ("squash", Some(&c.oid)),
        RebaseTodoItem::Fixup(c) => ("fixup", Some(&c.oid)),
        RebaseTodoItem::Drop(c) => ("drop", Some(&c.oid)),
        RebaseTodoItem::Exec { .. } => ("exec", None),
        RebaseTodoItem::Break => ("break", None),
        RebaseTodoItem::Label { .. } => ("label", None),
        RebaseTodoItem::Reset { .. } => ("reset", None),
        RebaseTodoItem::Merge { .. } => ("merge", None),
        RebaseTodoItem::UpdateRef { .. } => ("update-ref", None),
    }
}

proptest! {
    #[test]
    fn render_parse_is_the_identity_on_stage_models(list in models()) {
        let bytes: String = list.iter().map(|(p, m)| stage_records(p, m)).collect();
        let entries = parse_unmerged_entries(bytes.as_bytes()).unwrap();
        check_entries(&entries, &list);
    }

    #[test]
    fn render_parse_is_the_identity_on_previews(
        tree in arb_oid(OidFormat::Any),
        list in models(),
        msgs in prop::collection::vec(message(), 0..=4),
    ) {
        let mut out = format!("{tree}\0");
        if !list.is_empty() || !msgs.is_empty() {
            out.push_str(&list.iter().map(|(p, m)| stage_records(p, m)).collect::<String>());
            out.push('\0');
            for m in &msgs {
                write!(out, "{}\0", m.paths.len()).unwrap();
                for p in &m.paths {
                    write!(out, "{p}\0").unwrap();
                }
                write!(out, "{}\0{}\n\0", m.message_type, m.message).unwrap();
            }
        }
        let r = parse_merge_tree_output(out.as_bytes()).unwrap();
        prop_assert_eq!(&r.tree, &tree);
        check_entries(&r.conflicts, &list);
        prop_assert_eq!(r.messages, msgs);
    }

    #[test]
    fn never_panics_on_arbitrary_bytes(b in prop::collection::vec(any::<u8>(), 0..=300)) {
        let _ = parse_merge_tree_output(&b);
        let _ = parse_unmerged_entries(&b);
    }

    #[test]
    fn one_line_per_item_no_subject_or_command_can_inject_a_line(
        todo in prop::collection::vec(todo_item(), 1..=15),
    ) {
        match render_rebase_todo(&todo) {
            Err(e) => prop_assert_eq!(e.code(), gitaverse_kernel::ErrorCode::InvalidArgument),
            Ok(r) => {
                let mut lines: Vec<&str> = r.text.split('\n').collect();
                prop_assert_eq!(lines.pop(), Some(""));
                prop_assert_eq!(lines.len(), todo.len());
                for (line, item) in lines.iter().zip(&todo) {
                    let (action, oid) = action_of(item);
                    prop_assert!(line.starts_with(action), "{line:?} {action}");
                    if let Some(oid) = oid {
                        prop_assert!(line.split(' ').any(|w| w == oid.as_str()));
                    }
                }
                for (k, _) in &r.messages {
                    prop_assert!(todo.iter().any(|t| action_of(t).1 == Some(k)));
                }
            }
        }
    }

    #[test]
    fn the_chosen_comment_char_starts_no_line_of_any_message(
        messages in prop::collection::vec(".{0,60}", 0..=6),
    ) {
        if let Ok(Some(c)) = choose_comment_char(messages.iter().map(String::as_str)) {
            for m in &messages {
                for line in m.split('\n') {
                    prop_assert!(!line.starts_with(c));
                }
            }
        }
    }

    #[test]
    fn leaves_arguments_without_dollar_unchanged_and_never_leaves_a_whole_placeholder(
        args in prop::collection::vec(
            prop_oneof![".{0,20}", "[${}A-Z_a-z0-9]{0,20}"],
            0..=8,
        ),
    ) {
        let files = MergeToolFiles {
            base: "/b".to_owned(),
            local: "/l".to_owned(),
            remote: "/r".to_owned(),
            merged: "/m".to_owned(),
        };
        let out = expand_tool_args(&args, &files);
        for (a, x) in args.iter().zip(&out) {
            if !a.contains('$') {
                prop_assert_eq!(a, x);
            }
            for name in ["BASE", "LOCAL", "REMOTE", "MERGED"] {
                let braced = format!("${{{name}}}");
                prop_assert!(!x.contains(&braced));
            }
        }
    }
}

#[test]
fn any_valid_revision_follows_end_of_options_and_never_becomes_an_option() {
    let mut runner = TestRunner::new(Config::with_cases(40));
    runner
        .run(&arb_branch_name(), |name| {
            let short = name
                .as_str()
                .strip_prefix("refs/heads/")
                .unwrap_or(name.as_str())
                .to_owned();
            let s = FakeStack::new();
            s.spawner.on(["merge"]).stdout("Merge made\n");
            script_settle_default(&s);
            let merge = MergeOptions::new(Revspec::parse(&short).unwrap(), FastForwardMode::No);
            let _ = run(s.engine.merge.merge(&s.repo, &merge, &o()));
            let argv = s.argvs().into_iter().next().unwrap_or_default();
            prop_assert_eq!(
                argv.get(argv.len().saturating_sub(2)..).unwrap_or_default(),
                ["--end-of-options".to_owned(), short]
            );
            Ok(())
        })
        .unwrap();
}
