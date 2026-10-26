//! `RebasePort` and the sequence-editor bridge on real git: plain, onto/range, root,
//! rebase-merges, autostash, update-refs, every interactive action, stops and continues across
//! calls, and a rebase whose git process was killed mid-way. Port of
//! `rewrite/rebase.int.test.ts`; every test builds its own isolated environment.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "test helpers fail like assertions; plain emptiness assertions as in TS"
)]

mod support;

use std::path::PathBuf;

use gitaverse_domain::{Oid, RefName, RepositoryInfo, RepositoryOperationState};
use gitaverse_git_fixtures::{
    BranchOptions, CheckoutOptions, CommitOptions, IsolatedGitEnv, MergeOptions as FixtureMerge,
    Repo, RepoFixtureBuilder,
};
use gitaverse_ports::{
    AutostashOutcome, ConflictSide, FixupMessage, RebaseCommitItem, RebaseMerges, RebaseRange,
    RebaseStartOptions, RebaseTodo, RebaseTodoItem, SequenceOutcome, StopReason,
};
use support::{
    IntStack, build, code, conflict_scenario, git_fail, git_text, info_of, int_stack, o, oid, rel,
    rev, run, unwrap,
};

fn commit(path: &str, content: &str, message: &str) -> CommitOptions {
    CommitOptions::with_files([(path, content)]).message(message)
}

/// main: base, m1; feature (checked out): base, c1, c2, c3.
fn topic(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    b.commit("base", CommitOptions::with_files([("base.txt", "base\n")]))
        .branch("feature", BranchOptions::checkout())
        .commit("c1", commit("f1.txt", "1\n", "c1 subject"))
        .commit("c2", commit("f2.txt", "2\n", "c2 subject"))
        .commit("c3", commit("f3.txt", "3\n", "c3 subject"))
        .checkout("main", CheckoutOptions::default())
        .commit("m1", CommitOptions::with_files([("m.txt", "m\n")]))
        .checkout("feature", CheckoutOptions::default())
}

/// [`topic`] with a `side` branch from c1 merged into feature (label `mf`).
fn with_side_merge(b: RepoFixtureBuilder) -> RepoFixtureBuilder {
    topic(b)
        .branch(
            "side",
            BranchOptions {
                at: Some("c1".to_owned()),
                checkout: true,
            },
        )
        .commit("s1", CommitOptions::with_files([("s.txt", "s\n")]))
        .checkout("feature", CheckoutOptions::default())
        .merge(["side"], FixtureMerge::label("mf").no_ff())
}

struct Case {
    stack: IntStack,
    repo: Repo,
    info: RepositoryInfo,
    _env: IsolatedGitEnv,
}

fn case(recipe: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder) -> Case {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = build(&env, recipe);
    let info = info_of(&repo, "rebase");
    Case {
        stack,
        repo,
        info,
        _env: env,
    }
}

fn label_oid(repo: &Repo, label: &str) -> Oid {
    oid(repo.oid(label))
}

fn subjects(repo: &Repo, range: &str) -> Vec<String> {
    let out = git_text(repo, &["log", "--format=%s", range]);
    if out.is_empty() {
        Vec::new()
    } else {
        out.split('\n').map(str::to_owned).collect()
    }
}

fn bridge_dir(repo: &Repo) -> PathBuf {
    repo.git_dir().join("gitaverse").join("rebase-bridge")
}

fn upstream(s: &str) -> RebaseStartOptions {
    RebaseStartOptions {
        upstream: Some(rev(s)),
        ..RebaseStartOptions::default()
    }
}

fn interactive(todo: RebaseTodo) -> RebaseStartOptions {
    RebaseStartOptions {
        interactive: Some(todo),
        ..upstream("main")
    }
}

fn pick(o: &Oid) -> RebaseTodoItem {
    RebaseTodoItem::Pick(RebaseCommitItem::new(o.clone()))
}

fn with_message(o: &Oid, message: &str) -> RebaseCommitItem {
    RebaseCommitItem {
        message: Some(message.to_owned()),
        ..RebaseCommitItem::new(o.clone())
    }
}

fn completed(out: &SequenceOutcome) {
    assert!(
        matches!(out, SequenceOutcome::Completed { .. }),
        "expected completed, got {out:?}"
    );
}

fn stop_reason(out: &SequenceOutcome) -> StopReason {
    match out {
        SequenceOutcome::Stopped(s) => s.reason,
        other => panic!("expected stopped, got {other:?}"),
    }
}

// plain rebase

#[test]
#[ignore = "real-git"]
fn replays_the_branch_onto_its_upstream() {
    let c = case(topic);
    let out = unwrap(run(c.stack.engine.rebase.start(
        &c.info,
        &upstream("main"),
        &o(),
    )));
    let SequenceOutcome::Completed { head, .. } = &out else {
        panic!("expected completed, got {out:?}");
    };
    assert_eq!(
        head.as_ref().map(ToString::to_string),
        Some(git_text(&c.repo, &["rev-parse", "feature"]))
    );
    assert_eq!(
        subjects(&c.repo, "main..feature"),
        ["c3 subject", "c2 subject", "c1 subject"]
    );
    assert_eq!(
        git_text(&c.repo, &["merge-base", "main", "feature"]),
        c.repo.oid("m1")
    );
    assert_eq!(
        git_text(&c.repo, &["symbolic-ref", "HEAD"]),
        "refs/heads/feature"
    );
}

#[test]
#[ignore = "real-git"]
fn reports_up_to_date() {
    let c = case(topic);
    let out = unwrap(run(c.stack.engine.rebase.start(
        &c.info,
        &upstream(c.repo.oid("base")),
        &o(),
    )));
    assert_eq!(
        out,
        SequenceOutcome::UpToDate {
            head: Some(label_oid(&c.repo, "c3"))
        }
    );
}

#[test]
#[ignore = "real-git"]
fn replays_only_a_range_onto_a_target_checking_out_the_range_end() {
    let c = case(|b| topic(b).checkout("main", CheckoutOptions::default()));
    let opts = RebaseStartOptions {
        range: Some(RebaseRange {
            from: rev(c.repo.oid("c1")),
            to: Some(RefName::parse("refs/heads/feature").unwrap()),
        }),
        ..upstream("main")
    };
    completed(&unwrap(run(c.stack.engine.rebase.start(
        &c.info,
        &opts,
        &o(),
    ))));
    assert_eq!(
        git_text(&c.repo, &["symbolic-ref", "HEAD"]),
        "refs/heads/feature"
    );
    assert_eq!(
        subjects(&c.repo, "main..feature"),
        ["c3 subject", "c2 subject"]
    );
}

#[test]
#[ignore = "real-git"]
fn onto_moves_the_upstream_head_commits_to_another_base() {
    let c = case(topic);
    let opts = RebaseStartOptions {
        onto: Some(rev("main")),
        ..upstream(c.repo.oid("c2"))
    };
    completed(&unwrap(run(c.stack.engine.rebase.start(
        &c.info,
        &opts,
        &o(),
    ))));
    assert_eq!(subjects(&c.repo, "main..feature"), ["c3 subject"]);
}

#[test]
#[ignore = "real-git"]
fn keeps_merges_with_rebase_merges() {
    let c = case(with_side_merge);
    let opts = RebaseStartOptions {
        rebase_merges: RebaseMerges::On,
        ..upstream("main")
    };
    completed(&unwrap(run(c.stack.engine.rebase.start(
        &c.info,
        &opts,
        &o(),
    ))));
    assert_eq!(
        git_text(
            &c.repo,
            &["rev-list", "--merges", "--count", "main..feature"]
        ),
        "1"
    );
    let cousins = RebaseStartOptions {
        rebase_merges: RebaseMerges::RebaseCousins,
        ..upstream(c.repo.oid("base"))
    };
    let out = unwrap(run(c.stack.engine.rebase.start(&c.info, &cousins, &o())));
    assert!(
        matches!(
            out,
            SequenceOutcome::Completed { .. } | SequenceOutcome::UpToDate { .. }
        ),
        "{out:?}"
    );
}

#[test]
#[ignore = "real-git"]
fn autostash_restores_local_changes_without_it_a_dirty_tree_is_refused() {
    let c = case(topic);
    c.repo.write_file("f1.txt", "dirty\n").unwrap();
    let before = c.repo.state().unwrap();
    let refused = run(c.stack.engine.rebase.start(
        &c.info,
        &RebaseStartOptions {
            autostash: Some(false),
            ..upstream("main")
        },
        &o(),
    ));
    assert_eq!(code(&refused), "UnstagedChanges");
    assert_eq!(c.repo.state().unwrap(), before);
    let out = unwrap(run(c.stack.engine.rebase.start(
        &c.info,
        &RebaseStartOptions {
            autostash: Some(true),
            ..upstream("main")
        },
        &o(),
    )));
    assert!(
        matches!(
            out,
            SequenceOutcome::Completed {
                autostash: Some(AutostashOutcome::Applied),
                ..
            }
        ),
        "{out:?}"
    );
    assert_eq!(
        std::fs::read_to_string(c.repo.path().join("f1.txt")).unwrap(),
        "dirty\n"
    );
}

#[test]
#[ignore = "real-git"]
fn update_refs_moves_branches_that_point_into_the_rebased_commits() {
    let c = case(|b| topic(b).branch("part", BranchOptions::at("c2")));
    let opts = RebaseStartOptions {
        update_refs: true,
        ..upstream("main")
    };
    completed(&unwrap(run(c.stack.engine.rebase.start(
        &c.info,
        &opts,
        &o(),
    ))));
    assert_eq!(
        git_text(&c.repo, &["rev-parse", "part"]),
        git_text(&c.repo, &["rev-parse", "feature~1"])
    );
    assert_eq!(
        git_text(&c.repo, &["merge-base", "main", "part"]),
        c.repo.oid("m1")
    );
}

#[test]
#[ignore = "real-git"]
fn refuses_invalid_option_sets_before_running_git() {
    let c = case(topic);
    let range = |to: Option<&str>| {
        Some(RebaseRange {
            from: rev("main"),
            to: to.map(|t| RefName::parse(t).unwrap()),
        })
    };
    let cases = [
        RebaseStartOptions::default(),
        RebaseStartOptions {
            root: true,
            ..upstream("main")
        },
        RebaseStartOptions {
            root: true,
            range: range(None),
            ..RebaseStartOptions::default()
        },
        RebaseStartOptions {
            range: range(None),
            ..RebaseStartOptions::default()
        },
        RebaseStartOptions {
            range: range(Some("refs/tags/x")),
            ..upstream("main")
        },
    ];
    for opts in cases {
        let r = run(c.stack.engine.rebase.start(&c.info, &opts, &o()));
        assert_eq!(code(&r), "InvalidArgument", "{opts:?}");
    }
}

#[test]
#[ignore = "real-git"]
fn reports_an_unknown_upstream() {
    let c = case(topic);
    let r = run(c
        .stack
        .engine
        .rebase
        .start(&c.info, &upstream("nope"), &o()));
    assert_eq!(code(&r), "UnknownRevision");
}

// interactive rebase through the bridge

#[test]
#[ignore = "real-git"]
fn reorders_drops_rewords_squashes_and_fixes_up_exactly_as_the_todo_says() {
    let c = case(|b| {
        topic(b)
            .commit("c4", commit("f4.txt", "4\n", "c4 subject"))
            .commit("c5", commit("f5.txt", "5\n", "c5 subject\n\nc5 body"))
    });
    let r = &c.repo;
    let todo = vec![
        RebaseTodoItem::Pick(RebaseCommitItem {
            subject: Some("c3 subject".to_owned()),
            ..RebaseCommitItem::new(label_oid(r, "c3"))
        }),
        RebaseTodoItem::Reword(with_message(
            &label_oid(r, "c1"),
            "c1 reworded\n\n#123 keeps this line\n; and this one\n",
        )),
        RebaseTodoItem::Drop(RebaseCommitItem::new(label_oid(r, "c2"))),
        pick(&label_oid(r, "c4")),
        RebaseTodoItem::Squash(with_message(
            &label_oid(r, "c5"),
            "c4+c5 squashed\r\n\r\n# hash body\r\n",
        )),
    ];
    completed(&unwrap(run(c.stack.engine.rebase.start(
        &c.info,
        &interactive(todo),
        &o(),
    ))));
    assert_eq!(
        subjects(r, "main..feature"),
        ["c4+c5 squashed", "c1 reworded", "c3 subject"]
    );
    assert_eq!(
        git_text(r, &["log", "-1", "--format=%B", "feature~1"]),
        "c1 reworded\n\n#123 keeps this line\n; and this one"
    );
    assert_eq!(
        git_text(r, &["log", "-1", "--format=%B", "feature"]),
        "c4+c5 squashed\n\n# hash body"
    );
    assert_eq!(
        git_text(r, &["ls-tree", "--name-only", "feature"]),
        "base.txt\nf1.txt\nf3.txt\nf4.txt\nf5.txt\nm.txt"
    );
    assert!(!bridge_dir(r).exists());
}

#[test]
#[ignore = "real-git"]
fn fixup_discards_fixup_c_keeps_and_fixup_with_a_message_replaces() {
    let c = case(topic);
    let r = &c.repo;
    let run_todo = |todo: RebaseTodo| {
        r.git(&["reset", "-q", "--hard", r.oid("c3")]).unwrap();
        completed(&unwrap(run(c.stack.engine.rebase.start(
            &c.info,
            &interactive(todo),
            &o(),
        ))));
        git_text(r, &["log", "--format=%B", "main..feature"])
    };
    let (c1, c2, c3) = (label_oid(r, "c1"), label_oid(r, "c2"), label_oid(r, "c3"));
    assert_eq!(
        run_todo(vec![
            pick(&c1),
            RebaseTodoItem::Fixup(RebaseCommitItem::new(c2.clone()))
        ]),
        "c1 subject"
    );
    assert_eq!(
        run_todo(vec![
            pick(&c1),
            RebaseTodoItem::Fixup(RebaseCommitItem {
                fixup_message: Some(FixupMessage::Use),
                ..RebaseCommitItem::new(c2.clone())
            }),
        ]),
        "c2 subject"
    );
    assert_eq!(
        run_todo(vec![
            pick(&c1),
            RebaseTodoItem::Fixup(RebaseCommitItem::new(c2)),
            RebaseTodoItem::Fixup(with_message(&c3, "all three")),
        ]),
        "all three"
    );
}

#[test]
#[ignore = "real-git"]
fn stops_at_edit_reports_where_and_continues_with_the_amended_commit() {
    let c = case(topic);
    let r = &c.repo;
    let out = unwrap(run(c.stack.engine.rebase.start(
        &c.info,
        &interactive(vec![
            pick(&label_oid(r, "c1")),
            RebaseTodoItem::Edit(RebaseCommitItem::new(label_oid(r, "c2"))),
            RebaseTodoItem::Reword(with_message(&label_oid(r, "c3"), "c3 after edit")),
        ]),
        &o(),
    )));
    let SequenceOutcome::Stopped(stopped) = &out else {
        panic!("expected stopped, got {out:?}");
    };
    assert_eq!(stopped.reason, StopReason::Edit);
    assert!(stopped.conflicts.is_empty());
    let state = unwrap(run(c.stack.engine.sequencer.state(&c.info, &o())));
    assert_eq!(state.stopped_at, Some(label_oid(r, "c2")));
    assert_eq!(state.remaining, Some(1));
    assert!(bridge_dir(r).exists());
    r.write_file("f2.txt", "amended\n").unwrap();
    r.git(&["commit", "-q", "-a", "--amend", "--no-edit"])
        .unwrap();
    completed(&unwrap(run(c
        .stack
        .engine
        .sequencer
        .continue_operation(&c.info, &o()))));
    // The reword registered at start is still supplied by the bridge after the stop.
    assert_eq!(
        subjects(r, "main..feature"),
        ["c3 after edit", "c2 subject", "c1 subject"]
    );
    assert_eq!(git_text(r, &["show", "feature~1:f2.txt"]), "amended");
    assert!(!bridge_dir(r).exists());
}

#[test]
#[ignore = "real-git"]
fn stops_at_break_and_at_a_failed_exec_continue_finishes() {
    let c = case(topic);
    let r = &c.repo;
    let exec = |command: &str| RebaseTodoItem::Exec {
        command: command.to_owned(),
    };
    let out = unwrap(run(c.stack.engine.rebase.start(
        &c.info,
        &interactive(vec![
            pick(&label_oid(r, "c1")),
            RebaseTodoItem::Break,
            exec("test -f f1.txt"),
            exec("exit 3"),
            pick(&label_oid(r, "c2")),
        ]),
        &o(),
    )));
    assert_eq!(stop_reason(&out), StopReason::Break);
    let next = unwrap(run(c
        .stack
        .engine
        .sequencer
        .continue_operation(&c.info, &o())));
    assert_eq!(stop_reason(&next), StopReason::Exec);
    completed(&unwrap(run(c
        .stack
        .engine
        .sequencer
        .continue_operation(&c.info, &o()))));
    assert_eq!(subjects(r, "main..feature"), ["c2 subject", "c1 subject"]);
}

#[test]
#[ignore = "real-git"]
fn a_reword_that_conflicts_gets_its_message_after_the_conflict_is_resolved() {
    let c =
        case(|b| conflict_scenario(b, "content").checkout("theirs", CheckoutOptions::default()));
    let r = &c.repo;
    let theirs = oid(&git_text(r, &["rev-parse", "theirs"]));
    let out = unwrap(run(c.stack.engine.rebase.start(
        &c.info,
        &interactive(vec![RebaseTodoItem::Reword(with_message(
            &theirs,
            "reworded after conflict",
        ))]),
        &o(),
    )));
    assert_eq!(stop_reason(&out), StopReason::Conflicts);
    let refused = run(c.stack.engine.sequencer.continue_operation(&c.info, &o()));
    assert_eq!(code(&refused), "Conflict");
    unwrap(run(c.stack.engine.conflicts.take_side(
        &c.info,
        &[rel("f.txt")],
        ConflictSide::Theirs,
        &o(),
    )));
    completed(&unwrap(run(c
        .stack
        .engine
        .sequencer
        .continue_operation(&c.info, &o()))));
    assert_eq!(
        git_text(r, &["log", "-1", "--format=%B"]),
        "reworded after conflict"
    );
    assert!(!bridge_dir(r).exists());
}

#[test]
#[ignore = "real-git"]
fn recreates_merges_from_a_rebase_merges_todo_with_labels() {
    let c = case(|b| with_side_merge(b).commit("after", commit("z.txt", "z\n", "after merge")));
    let r = &c.repo;
    let label = |l: &str| RebaseTodoItem::Label {
        label: l.to_owned(),
    };
    let reset = |l: &str| RebaseTodoItem::Reset {
        label: l.to_owned(),
    };
    let todo = vec![
        label("onto"),
        reset("onto"),
        pick(&label_oid(r, "c1")),
        label("at-c1"),
        pick(&label_oid(r, "s1")),
        label("side-tip"),
        reset("at-c1"),
        pick(&label_oid(r, "c2")),
        pick(&label_oid(r, "c3")),
        RebaseTodoItem::Merge {
            heads: vec!["side-tip".to_owned()],
            original: Some(label_oid(r, "mf")),
            message: Some("Merge side, reworded".to_owned()),
        },
        pick(&label_oid(r, "after")),
        RebaseTodoItem::UpdateRef {
            ref_name: RefName::parse("refs/heads/side").unwrap(),
        },
    ];
    let opts = RebaseStartOptions {
        rebase_merges: RebaseMerges::On,
        ..interactive(todo)
    };
    completed(&unwrap(run(c.stack.engine.rebase.start(
        &c.info,
        &opts,
        &o(),
    ))));
    assert_eq!(
        git_text(r, &["log", "-1", "--format=%s", "feature~1"]),
        "Merge side, reworded"
    );
    assert_eq!(
        git_text(r, &["rev-list", "--merges", "--count", "main..feature"]),
        "1"
    );
}

#[test]
#[ignore = "real-git"]
fn rewords_the_root_commit_with_root() {
    let c = case(topic);
    let r = &c.repo;
    let opts = RebaseStartOptions {
        root: true,
        interactive: Some(vec![
            RebaseTodoItem::Reword(with_message(&label_oid(r, "base"), "new root")),
            pick(&label_oid(r, "c1")),
        ]),
        ..RebaseStartOptions::default()
    };
    completed(&unwrap(run(c.stack.engine.rebase.start(
        &c.info,
        &opts,
        &o(),
    ))));
    assert_eq!(subjects(r, "HEAD"), ["c1 subject", "new root"]);
}

#[test]
#[ignore = "real-git"]
fn refuses_an_invalid_todo_without_writing_the_bridge() {
    let c = case(topic);
    let r = &c.repo;
    let c1 = label_oid(r, "c1");
    let bad: Vec<RebaseTodo> = vec![
        vec![],
        vec![RebaseTodoItem::Squash(RebaseCommitItem::new(c1.clone()))],
        vec![RebaseTodoItem::Reword(RebaseCommitItem::new(c1.clone()))],
        vec![RebaseTodoItem::Pick(with_message(&c1, "x"))],
        vec![RebaseTodoItem::Exec {
            command: "echo a\necho b".to_owned(),
        }],
        vec![RebaseTodoItem::Label {
            label: "has space".to_owned(),
        }],
    ];
    for todo in bad {
        let res = run(c
            .stack
            .engine
            .rebase
            .start(&c.info, &interactive(todo.clone()), &o()));
        assert_eq!(code(&res), "InvalidArgument", "{todo:?}");
        assert!(!bridge_dir(r).exists());
    }
}

#[test]
#[ignore = "real-git"]
fn git_rejecting_the_todo_leaves_no_rebase_and_no_bridge_behind() {
    let c = case(topic);
    let res = run(c.stack.engine.rebase.start(
        &c.info,
        &interactive(vec![pick(&oid(&"0".repeat(40)))]),
        &o(),
    ));
    assert!(res.is_err());
    assert_eq!(
        unwrap(run(c.stack.engine.sequencer.state(&c.info, &o()))).operation,
        RepositoryOperationState::None
    );
    assert!(!bridge_dir(&c.repo).exists());
}

#[test]
#[ignore = "real-git"]
fn does_not_start_an_interactive_rebase_over_an_operation_in_progress() {
    let c = case(|b| conflict_scenario(b, "content"));
    git_fail(&c.repo, &["merge", "theirs"]);
    let res = run(c.stack.engine.rebase.start(
        &c.info,
        &RebaseStartOptions {
            interactive: Some(vec![pick(&label_oid(&c.repo, "ours"))]),
            ..upstream("theirs")
        },
        &o(),
    ));
    assert_eq!(code(&res), "OperationInProgress");
    assert!(!bridge_dir(&c.repo).exists());
}

// interrupted rebase (git killed mid-way)

fn kill_midway() -> (Case, String) {
    let c = case(topic);
    let r = &c.repo;
    let head = git_text(r, &["rev-parse", "HEAD"]);
    let out = run(c.stack.engine.rebase.start(
        &c.info,
        &interactive(vec![
            pick(&label_oid(r, "c1")),
            // The exec's shell is a child of `git rebase`: this kills git itself.
            RebaseTodoItem::Exec {
                command: "kill -9 $PPID".to_owned(),
            },
            RebaseTodoItem::Reword(with_message(&label_oid(r, "c2"), "c2 reworded after crash")),
            pick(&label_oid(r, "c3")),
        ]),
        &o(),
    ));
    // Whatever git managed to say, the rebase is left in progress.
    if let Ok(out) = &out {
        assert!(matches!(out, SequenceOutcome::Stopped(_)), "{out:?}");
    }
    (c, head)
}

#[test]
#[ignore = "real-git"]
fn is_detected_as_a_rebase_in_progress() {
    let (c, _) = kill_midway();
    let state = unwrap(run(c.stack.engine.sequencer.state(&c.info, &o())));
    assert!(matches!(
        state.operation,
        RepositoryOperationState::Rebase {
            interactive: true,
            ..
        }
    ));
    assert!(state.conflicts.is_empty());
    assert_eq!(state.remaining, Some(2));
    assert!(c.repo.git_dir().join("rebase-merge").exists());
}

#[test]
#[ignore = "real-git"]
fn can_be_continued_the_bridge_still_supplies_messages_or_aborted() {
    let (first, _) = kill_midway();
    completed(&unwrap(run(first
        .stack
        .engine
        .sequencer
        .continue_operation(&first.info, &o()))));
    assert_eq!(
        subjects(&first.repo, "main..feature"),
        ["c3 subject", "c2 reworded after crash", "c1 subject"]
    );
    assert!(!bridge_dir(&first.repo).exists());

    let (second, head) = kill_midway();
    unwrap(run(second.stack.engine.sequencer.abort(&second.info, &o())));
    assert_eq!(git_text(&second.repo, &["rev-parse", "HEAD"]), head);
    assert_eq!(
        unwrap(run(second.stack.engine.sequencer.state(&second.info, &o()))).operation,
        RepositoryOperationState::None
    );
    assert!(!bridge_dir(&second.repo).exists());
}
