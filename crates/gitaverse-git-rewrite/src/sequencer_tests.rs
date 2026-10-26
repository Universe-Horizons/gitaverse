//! Port of `rewrite/sequencer.test.ts` (cherry-pick, sequencer and the todo helpers). Commit
//! lists and parent numbers the Rust types cannot hold (not an array, malformed or non-string
//! ids, `NaN`) are compile-time guarantees here; see `PARITY.md`.

use std::path::Path;

use gitaverse_domain::{Oid, RepositoryOperationState};
use gitaverse_kernel::{CallOptions, DetailValue, ErrorCode};
use gitaverse_ports::{
    CherryPickOptions, FileSystemPort, RemoveOptions, SequenceOutcome, SequencerState, StopReason,
    StoppedOutcome,
};
use gitaverse_testing::{FileSystemOp, InMemoryFileSystem};

use crate::cherry_pick::CHERRY_PICK_ARGV_LIMIT;
use crate::sequencer::{count_todo_commands, last_done_commit};
use crate::test_util::{
    FakeStack, StackOptions, code, err, o, oid_a, oid_b, oid_c, ok, reason, run, script_settle,
    script_settle_default, unmerged_record,
};

/// Removes `path` from the in-memory file system (inside a spawn effect).
fn remove(fs: &InMemoryFileSystem, path: &str, recursive: bool) {
    futures_lite::future::block_on(fs.remove(
        Path::new(path),
        &RemoveOptions { recursive },
        &CallOptions::default(),
    ))
    .unwrap();
}

fn seed_rebase(s: &FakeStack, extra: &[(&str, &str)]) {
    s.seed_git(&[
        ("rebase-merge/interactive", ""),
        ("rebase-merge/onto", &format!("{}\n", oid_c())),
    ]);
    s.seed_git(extra);
}

fn picks(oids: Vec<Oid>) -> CherryPickOptions {
    CherryPickOptions {
        oids,
        ..CherryPickOptions::default()
    }
}

// CherryPickCli.pick

#[test]
fn maps_every_option_oids_after_end_of_options_no_editor() {
    let s = FakeStack::new();
    s.on_git(&["cherry-pick"], || {}).stdout("[main 1234] t1\n");
    script_settle(&s, "", Some(&oid_c()));
    let pick = CherryPickOptions {
        oids: vec![oid_a(), oid_b()],
        no_commit: true,
        record_origin: true,
        mainline: Some(2),
        allow_empty: true,
        keep_redundant: true,
    };
    let r = ok(run(s.engine.cherry_pick.pick(&s.repo, &pick, &o())));
    assert_eq!(
        r,
        SequenceOutcome::Completed {
            head: Some(oid_c()),
            autostash: None
        }
    );
    let (a, b) = (oid_a().to_string(), oid_b().to_string());
    assert_eq!(
        s.argvs()[0],
        [
            "--literal-pathspecs",
            "cherry-pick",
            "--no-commit",
            "-x",
            "-m",
            "2",
            "--allow-empty",
            "--keep-redundant-commits",
            "--end-of-options",
            a.as_str(),
            b.as_str(),
        ]
    );
    assert_eq!(s.env_of(0)["GIT_EDITOR"], ":");
}

#[test]
fn passes_more_than_cherry_pick_argv_limit_ids_on_stdin_in_order() {
    let s = FakeStack::new();
    s.on_git(&["cherry-pick"], || {}).stdout("");
    script_settle(&s, "", Some(&oid_c()));
    let oids: Vec<Oid> = (0..=CHERRY_PICK_ARGV_LIMIT)
        .map(|i| if i % 2 == 0 { oid_a() } else { oid_b() })
        .collect();
    ok(run(s.engine.cherry_pick.pick(
        &s.repo,
        &picks(oids.clone()),
        &o(),
    )));
    assert_eq!(
        s.argvs()[0],
        ["--literal-pathspecs", "cherry-pick", "--stdin"]
    );
    let joined = oids.iter().map(Oid::as_str).collect::<Vec<_>>().join("\n");
    assert_eq!(s.stdin_of(0), format!("{joined}\n"));
}

#[test]
fn refuses_an_empty_list_and_parent_number_0() {
    for pick in [
        picks(vec![]),
        CherryPickOptions {
            mainline: Some(0),
            ..picks(vec![oid_a()])
        },
    ] {
        let s = FakeStack::new();
        let r = run(s.engine.cherry_pick.pick(&s.repo, &pick, &o()));
        assert_eq!(code(&r), "InvalidArgument");
        assert!(s.calls().is_empty());
    }
}

#[test]
fn cherry_pick_refuses_a_bare_repository_and_reports_unreadable_state() {
    let bare = FakeStack::with(StackOptions {
        bare: true,
        ..StackOptions::default()
    });
    let r = run(bare
        .engine
        .cherry_pick
        .pick(&bare.repo, &picks(vec![oid_a()]), &o()));
    assert_eq!(code(&r), "PreconditionFailed");
    let s = FakeStack::new();
    s.fs.fail_next(FileSystemOp::Stat, ErrorCode::Io);
    assert!(
        run(s
            .engine
            .cherry_pick
            .pick(&s.repo, &picks(vec![oid_a()]), &o()))
        .is_err()
    );
}

#[test]
fn maps_merge_and_mainline_refusals() {
    let a = oid_a();
    for (stderr, expected) in [
        (
            format!("error: commit {a} is a merge but no -m option was given.\n"),
            "mainlineRequired",
        ),
        (
            format!("error: mainline was specified but commit {a} is not a merge.\n"),
            "notAMerge",
        ),
    ] {
        let s = FakeStack::new();
        s.on_git(&["cherry-pick"], || {}).stderr(stderr).exit(128);
        script_settle_default(&s);
        let e = err(run(s.engine.cherry_pick.pick(
            &s.repo,
            &picks(vec![oid_a()]),
            &o(),
        )));
        assert_eq!(
            format!("{}/{}", e.code().as_str(), reason(&e)),
            format!("InvalidArgument/{expected}")
        );
    }
}

#[test]
fn an_emptied_pick_stops_as_empty_nothing_to_commit_too() {
    for (stdout, stderr) in [
        (
            "",
            "The previous cherry-pick is now empty, possibly due to conflict resolution.\n",
        ),
        ("nothing to commit, working tree clean\n", ""),
    ] {
        let s = FakeStack::new();
        let (fs, head) = (s.fs.clone(), s.git_path("CHERRY_PICK_HEAD"));
        s.on_git(&["cherry-pick"], move || {
            fs.seed_file(&head, format!("{}\n", oid_a()));
        })
        .stdout(stdout)
        .stderr(stderr)
        .exit(1);
        script_settle(&s, "", Some(&oid_b()));
        let r = ok(run(s.engine.cherry_pick.pick(
            &s.repo,
            &picks(vec![oid_a()]),
            &o(),
        )));
        assert_eq!(
            r,
            SequenceOutcome::Stopped(StoppedOutcome {
                reason: StopReason::Empty,
                operation: RepositoryOperationState::CherryPick { head: oid_a() },
                conflicts: vec![],
                head: Some(oid_b()),
            }),
            "{stdout:?} {stderr:?}"
        );
    }
}

#[test]
fn a_stop_for_another_reason_is_other() {
    let s = FakeStack::new();
    let (fs, head) = (s.fs.clone(), s.git_path("CHERRY_PICK_HEAD"));
    s.on_git(&["cherry-pick"], move || {
        fs.seed_file(&head, format!("{}\n", oid_a()));
    })
    .stderr("error: something\n")
    .exit(1);
    script_settle(&s, "", Some(&oid_b()));
    let r = ok(run(s.engine.cherry_pick.pick(
        &s.repo,
        &picks(vec![oid_a()]),
        &o(),
    )));
    let SequenceOutcome::Stopped(stopped) = r else {
        panic!("expected stopped, got {r:?}");
    };
    assert_eq!(stopped.reason, StopReason::Other);
}

// SequencerCli

#[test]
fn continue_runs_git_op_continue_for_each_operation() {
    let a = format!("{}\n", oid_a());
    for (file, family) in [
        ("MERGE_HEAD", "merge"),
        ("CHERRY_PICK_HEAD", "cherry-pick"),
        ("REVERT_HEAD", "revert"),
        ("rebase-merge/onto", "rebase"),
    ] {
        let s = FakeStack::new();
        s.seed_git(&[(file, &a)]);
        let fs = s.fs.clone();
        let (state_file, rebase_dir) = (s.git_path(file), s.git_path("rebase-merge"));
        s.on_git(&[family, "--continue"], move || {
            remove(&fs, &state_file, false);
            remove(&fs, &rebase_dir, true);
        });
        script_settle(&s, "", Some(&oid_b()));
        let r = ok(run(s.engine.sequencer.continue_operation(&s.repo, &o())));
        assert_eq!(
            r,
            SequenceOutcome::Completed {
                head: Some(oid_b()),
                autostash: None
            },
            "{family}"
        );
        let argv = s
            .argvs()
            .into_iter()
            .find(|a| a.iter().any(|x| x == "--continue"));
        assert_eq!(argv.unwrap(), ["--literal-pathspecs", family, "--continue"]);
    }
}

#[test]
fn continue_refuses_unresolved_conflicts_without_running_the_command() {
    let s = FakeStack::new();
    s.seed_git(&[("MERGE_HEAD", &format!("{}\n", oid_a()))]);
    script_settle(
        &s,
        &unmerged_record("100644", &oid_a(), 2, "a b"),
        Some(&oid_a()),
    );
    let e = err(run(s.engine.sequencer.continue_operation(&s.repo, &o())));
    assert_eq!(e.code(), ErrorCode::Conflict);
    assert_eq!(reason(&e), "unresolvedConflicts");
    assert_eq!(
        e.details().get("paths"),
        Some(&DetailValue::List(vec!["a b".into()]))
    );
    assert!(
        !s.argvs()
            .iter()
            .any(|a| a.iter().any(|x| x == "--continue"))
    );
}

#[test]
fn no_operation_for_none_and_bisect_skip_unsupported_for_a_merge() {
    let s = FakeStack::new();
    assert_eq!(
        reason(&err(run(s
            .engine
            .sequencer
            .continue_operation(&s.repo, &o())))),
        "noOperation"
    );
    assert_eq!(
        reason(&err(run(s.engine.sequencer.skip(&s.repo, &o())))),
        "noOperation"
    );
    assert_eq!(
        reason(&err(run(s.engine.sequencer.abort(&s.repo, &o())))),
        "noOperation"
    );
    s.seed_git(&[("BISECT_START", "main\n")]);
    assert_eq!(
        reason(&err(run(s
            .engine
            .sequencer
            .continue_operation(&s.repo, &o())))),
        "noOperation"
    );
    let m = FakeStack::new();
    m.seed_git(&[("MERGE_HEAD", &format!("{}\n", oid_a()))]);
    assert_eq!(
        reason(&err(run(m.engine.sequencer.skip(&m.repo, &o())))),
        "skipUnsupported"
    );
    assert!(m.calls().is_empty());
}

#[test]
fn refuses_a_git_am_session_rebase_apply_applying_without_running_git() {
    let s = FakeStack::new();
    s.seed_git(&[
        ("rebase-apply/applying", ""),
        ("rebase-apply/next", "1\n"),
        ("rebase-apply/last", "2\n"),
    ]);
    let code_reason =
        |e: gitaverse_kernel::AppError| format!("{}:{}", e.code().as_str(), reason(&e));
    assert_eq!(
        code_reason(err(run(s
            .engine
            .sequencer
            .continue_operation(&s.repo, &o())))),
        "Unsupported:amInProgress"
    );
    assert_eq!(
        code_reason(err(run(s.engine.sequencer.skip(&s.repo, &o())))),
        "Unsupported:amInProgress"
    );
    assert_eq!(
        code_reason(err(run(s.engine.sequencer.abort(&s.repo, &o())))),
        "Unsupported:amInProgress"
    );
    assert!(s.calls().is_empty());
}

#[test]
fn maps_git_saying_nothing_is_in_progress() {
    let s = FakeStack::new();
    s.seed_git(&[("CHERRY_PICK_HEAD", &format!("{}\n", oid_a()))]);
    let (fs, head) = (s.fs.clone(), s.git_path("CHERRY_PICK_HEAD"));
    s.on_git(&["cherry-pick", "--skip"], move || {
        remove(&fs, &head, false);
    })
    .stderr("error: no cherry-pick or revert in progress\n")
    .exit(128);
    script_settle_default(&s);
    let e = err(run(s.engine.sequencer.skip(&s.repo, &o())));
    assert_eq!(reason(&e), "noOperation");
}

#[test]
fn rebase_continue_resumes_the_bridge_editor_and_comment_char_then_cleans_up() {
    let s = FakeStack::new();
    seed_rebase(&s, &[]);
    s.seed_git(&[
        ("gitaverse/rebase-bridge/editor.sh", "#!/bin/sh\n"),
        ("gitaverse/rebase-bridge/comment-char", ";"),
    ]);
    let (fs, dir) = (s.fs.clone(), s.git_path("rebase-merge"));
    s.on_git(&["rebase", "--continue"], move || remove(&fs, &dir, true));
    script_settle(&s, "", Some(&oid_b()));
    let r = ok(run(s.engine.sequencer.continue_operation(&s.repo, &o())));
    assert!(matches!(r, SequenceOutcome::Completed { .. }));
    let argvs = s.argvs();
    let i = argvs
        .iter()
        .position(|a| a.iter().any(|x| x == "--continue"))
        .unwrap();
    assert_eq!(
        argvs[i],
        [
            "--literal-pathspecs",
            "-c",
            "core.commentChar=;",
            "rebase",
            "--continue"
        ]
    );
    let script = s.git_path("gitaverse/rebase-bridge/editor.sh");
    assert_eq!(s.env_of(i)["GIT_EDITOR"], format!("sh '{script}' msg"));
    assert_eq!(s.env_of(i)["GIT_SEQUENCE_EDITOR"], ":");
    assert!(!s.fs_has("rebase-bridge"));
}

#[test]
fn rebase_skip_without_bridge_files_uses_no_editor_and_keeps_nothing_a_stop_keeps_state() {
    let s = FakeStack::new();
    seed_rebase(&s, &[]);
    s.on_git(&["rebase", "--skip"], || {})
        .stderr("CONFLICT (content): x\n")
        .exit(1);
    script_settle(
        &s,
        &unmerged_record("100644", &oid_b(), 3, "x"),
        Some(&oid_a()),
    );
    let r = ok(run(s.engine.sequencer.skip(&s.repo, &o())));
    let SequenceOutcome::Stopped(stopped) = r else {
        panic!("expected stopped, got {r:?}");
    };
    assert_eq!(stopped.reason, StopReason::Conflicts);
    let editor = s
        .env_of(0)
        .get("GIT_EDITOR")
        .cloned()
        .or_else(|| s.env_of(1).get("GIT_EDITOR").cloned());
    assert_eq!(editor.as_deref(), Some(":"));
}

#[test]
fn a_bridge_without_a_comment_char_passes_none() {
    let s = FakeStack::new();
    seed_rebase(&s, &[]);
    s.seed_git(&[("gitaverse/rebase-bridge/editor.sh", "#!/bin/sh\n")]);
    script_settle_default(&s);
    s.on_git(&["rebase", "--continue"], || {}).exit(0);
    ok(run(s.engine.sequencer.continue_operation(&s.repo, &o())));
    let argv = s
        .argvs()
        .into_iter()
        .find(|a| a.iter().any(|x| x == "--continue"));
    assert_eq!(
        argv.unwrap(),
        ["--literal-pathspecs", "rebase", "--continue"]
    );
}

#[test]
fn abort_runs_git_op_abort_and_removes_the_bridge_once_the_rebase_is_gone() {
    let s = FakeStack::new();
    seed_rebase(&s, &[]);
    s.seed_git(&[("gitaverse/rebase-bridge/editor.sh", "#!/bin/sh\n")]);
    let (fs, dir) = (s.fs.clone(), s.git_path("rebase-merge"));
    s.on_git(&["rebase", "--abort"], move || remove(&fs, &dir, true));
    ok(run(s.engine.sequencer.abort(&s.repo, &o())));
    assert_eq!(s.argvs()[0], ["--literal-pathspecs", "rebase", "--abort"]);
    assert!(!s.fs_has("rebase-bridge"));

    let m = FakeStack::new();
    m.seed_git(&[("MERGE_HEAD", &format!("{}\n", oid_a()))]);
    m.on_git(&["merge", "--abort"], || {})
        .stderr("fatal: boom\n")
        .exit(128);
    let r2 = run(m.engine.sequencer.abort(&m.repo, &o()));
    assert_eq!(code(&r2), "GitFailed");
}

#[test]
fn state_reports_rebase_position_from_stopped_sha_done_and_the_todo() {
    let s = FakeStack::new();
    seed_rebase(
        &s,
        &[
            ("rebase-merge/stopped-sha", &format!("{}\n", oid_b())),
            (
                "rebase-merge/git-rebase-todo",
                &format!("pick {} x\n# comment\n\nexec make\nbreak\n", oid_a()),
            ),
        ],
    );
    script_settle_default(&s);
    let r = ok(run(s.engine.sequencer.state(&s.repo, &o())));
    assert_eq!(
        r,
        SequencerState {
            operation: RepositoryOperationState::Rebase {
                interactive: true,
                onto: Some(oid_c()),
                head_name: None,
                current: None,
                total: None,
            },
            conflicts: vec![],
            stopped_at: Some(oid_b()),
            remaining: Some(3),
        }
    );
    let t = FakeStack::new();
    seed_rebase(
        &t,
        &[
            ("rebase-merge/stopped-sha", "abc1234\n"),
            (
                "rebase-merge/done",
                &format!("pick {} a\nfixup -C {} c\nexec true\n", oid_a(), oid_c()),
            ),
        ],
    );
    script_settle_default(&t);
    let r2 = ok(run(t.engine.sequencer.state(&t.repo, &o())));
    assert_eq!(r2.stopped_at, Some(oid_c()));
    assert_eq!(r2.remaining, None);
}

#[test]
fn state_reports_errors_of_the_state_files_and_of_the_listing() {
    let s = FakeStack::new();
    s.fs.fail_next(FileSystemOp::Stat, ErrorCode::Io);
    assert!(run(s.engine.sequencer.state(&s.repo, &o())).is_err());
    let t = FakeStack::new();
    t.spawner
        .on(["ls-files"])
        .stderr("fatal: index file corrupt\n")
        .exit(128);
    assert!(run(t.engine.sequencer.state(&t.repo, &o())).is_err());
    let u = FakeStack::new();
    u.fs.fail_next(FileSystemOp::Stat, ErrorCode::Io);
    assert!(run(u.engine.sequencer.continue_operation(&u.repo, &o())).is_err());
    u.fs.fail_next(FileSystemOp::Stat, ErrorCode::Io);
    assert!(run(u.engine.sequencer.skip(&u.repo, &o())).is_err());
    u.fs.fail_next(FileSystemOp::Stat, ErrorCode::Io);
    assert!(run(u.engine.sequencer.abort(&u.repo, &o())).is_err());
    let v = FakeStack::new();
    v.seed_git(&[("MERGE_HEAD", &format!("{}\n", oid_a()))]);
    v.spawner
        .on(["ls-files"])
        .stderr("fatal: index file corrupt\n")
        .exit(128);
    assert!(run(v.engine.sequencer.continue_operation(&v.repo, &o())).is_err());
}

// todo helpers

#[test]
fn count_todo_commands_counts_commands_not_comments_or_blanks() {
    assert_eq!(count_todo_commands(""), 0);
    assert_eq!(
        count_todo_commands("pick a\r\n# x\n; y\n   \nu refs/heads/x\nnoop\n"),
        2
    );
}

#[test]
fn last_done_commit_takes_the_last_replay_line_with_a_full_id() {
    assert_eq!(
        last_done_commit(&format!(
            "pick {} a\nmerge -c {} lbl\nexec x\n",
            oid_a(),
            oid_b()
        )),
        Some(oid_b())
    );
    assert_eq!(
        last_done_commit(&format!("pick {}\npick abc123 short\n", oid_a())),
        None
    );
    assert_eq!(last_done_commit(""), None);
}
