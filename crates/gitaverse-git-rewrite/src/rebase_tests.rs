//! Port of `rewrite/rebase.test.ts`. Revisions and branch names the Rust types cannot hold
//! (`--exec=x`, an empty or multi-line revision, `not a ref`, a number) are compile-time
//! guarantees here; see `PARITY.md`.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use gitaverse_domain::{RefName, RepositoryOperationState, Revspec};
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{
    AutostashOutcome, FileKind, RebaseCommitItem, RebaseMerges, RebaseRange, RebaseStartOptions,
    RebaseTodoItem, SequenceOutcome, StopReason, StoppedOutcome,
};
use gitaverse_testing::{FileSystemOp, InMemoryFileSystem};

use crate::test_util::{
    FakeStack, StackOptions, code, key, o, oid_a, oid_b, oid_c, ok, run, script_settle,
    script_settle_default,
};

fn rev(s: &str) -> Revspec {
    Revspec::parse(s).unwrap()
}

fn upstream(s: &str) -> RebaseStartOptions {
    RebaseStartOptions {
        upstream: Some(rev(s)),
        ..RebaseStartOptions::default()
    }
}

fn pick(oid: &gitaverse_domain::Oid) -> RebaseTodoItem {
    RebaseTodoItem::Pick(RebaseCommitItem::new(oid.clone()))
}

/// Seeds an interactive rebase stopped at step 2 of 3 (plus `extra` files under the git dir).
fn seed_rebase(fs: &InMemoryFileSystem, git_path: &dyn Fn(&str) -> String, extra: &[(&str, &str)]) {
    let onto = format!("{}\n", oid_c());
    let files: [(&str, &str); 5] = [
        ("rebase-merge/interactive", ""),
        ("rebase-merge/onto", &onto),
        ("rebase-merge/head-name", "refs/heads/topic\n"),
        ("rebase-merge/msgnum", "2\n"),
        ("rebase-merge/end", "3\n"),
    ];
    for (rel, content) in files.iter().chain(extra) {
        fs.seed_file(&git_path(rel), content);
    }
}

/// An effect for [`FakeStack::on_git`] that leaves a rebase in progress.
fn leaves_rebase(
    s: &FakeStack,
    extra: &[(&'static str, &'static str)],
) -> impl Fn() + Send + Sync + 'static {
    let fs = s.fs.clone();
    let git_dir = s.repo.git_dir.as_str().to_owned();
    let extra = extra.to_vec();
    move || {
        let git_path = |rel: &str| format!("{git_dir}/{rel}");
        seed_rebase(&fs, &git_path, &extra);
    }
}

fn rebase_state() -> RepositoryOperationState {
    RepositoryOperationState::Rebase {
        interactive: true,
        onto: Some(oid_c()),
        head_name: Some(RefName::parse("refs/heads/topic").unwrap()),
        current: Some(2),
        total: Some(3),
    }
}

// RebaseCli.start argv

#[test]
fn maps_every_option_shape_to_argv() {
    let range = |from: &str, to: Option<&str>| {
        Some(RebaseRange {
            from: rev(from),
            to: to.map(|t| RefName::parse(t).unwrap()),
        })
    };
    let cases: Vec<(&str, RebaseStartOptions, Vec<&str>)> = vec![
        (
            "upstream",
            upstream("main"),
            vec!["--end-of-options", "main"],
        ),
        (
            "onto",
            RebaseStartOptions {
                onto: Some(rev("main")),
                ..upstream("a")
            },
            vec!["--onto=main", "--end-of-options", "a"],
        ),
        (
            "range with branch",
            RebaseStartOptions {
                range: range("a", Some("refs/heads/feat/x")),
                ..upstream("main")
            },
            vec!["--onto=main", "--end-of-options", "a", "feat/x"],
        ),
        (
            "range onto overrides upstream",
            RebaseStartOptions {
                onto: Some(rev("o")),
                range: range("a", None),
                ..upstream("main")
            },
            vec!["--onto=o", "--end-of-options", "a"],
        ),
        (
            "root",
            RebaseStartOptions {
                root: true,
                ..RebaseStartOptions::default()
            },
            vec!["--root"],
        ),
        (
            "root onto",
            RebaseStartOptions {
                root: true,
                onto: Some(rev("main")),
                ..RebaseStartOptions::default()
            },
            vec!["--onto=main", "--root"],
        ),
        (
            "every flag",
            RebaseStartOptions {
                rebase_merges: RebaseMerges::On,
                autostash: Some(true),
                update_refs: true,
                ..upstream("main")
            },
            vec![
                "--rebase-merges",
                "--autostash",
                "--update-refs",
                "--end-of-options",
                "main",
            ],
        ),
        (
            "cousins, no autostash",
            RebaseStartOptions {
                rebase_merges: RebaseMerges::RebaseCousins,
                autostash: Some(false),
                ..upstream("main")
            },
            vec![
                "--rebase-merges=rebase-cousins",
                "--no-autostash",
                "--end-of-options",
                "main",
            ],
        ),
    ];
    for (name, opts, tail) in cases {
        let s = FakeStack::new();
        s.on_git(&["rebase"], || {})
            .stderr("Successfully rebased and updated refs/heads/topic.\n");
        script_settle(&s, "", Some(&oid_b()));
        let r = ok(run(s.engine.rebase.start(&s.repo, &opts, &o())));
        assert_eq!(
            r,
            SequenceOutcome::Completed {
                head: Some(oid_b()),
                autostash: None
            },
            "{name}"
        );
        let mut expected = vec!["--literal-pathspecs", "rebase"];
        expected.extend(tail);
        assert_eq!(s.argvs()[0], expected, "{name}");
        assert_eq!(s.env_of(0)["GIT_EDITOR"], ":");
        assert_eq!(s.env_of(0)["GIT_SEQUENCE_EDITOR"], ":");
    }
}

#[test]
fn reads_up_to_date_and_autostash_results() {
    let s = FakeStack::new();
    s.on_git(&["rebase"], || {})
        .stdout("Current branch topic is up to date.\n");
    s.on_git(&["rebase"], || {})
        .stderr("Applied autostash.\nSuccessfully rebased\n");
    s.on_git(&["rebase"], || {})
        .stderr("Applying autostash resulted in conflicts.\nYour changes are safe in the stash.\n");
    script_settle(&s, "", Some(&oid_a()));
    let opts = RebaseStartOptions {
        autostash: Some(true),
        ..upstream("main")
    };
    let start = || ok(run(s.engine.rebase.start(&s.repo, &opts, &o())));
    assert_eq!(
        start(),
        SequenceOutcome::UpToDate {
            head: Some(oid_a())
        }
    );
    assert_eq!(
        start(),
        SequenceOutcome::Completed {
            head: Some(oid_a()),
            autostash: Some(AutostashOutcome::Applied)
        }
    );
    assert_eq!(
        start(),
        SequenceOutcome::Completed {
            head: Some(oid_a()),
            autostash: Some(AutostashOutcome::Conflicted)
        }
    );
}

#[test]
fn refuses_inconsistent_options_before_running_git() {
    let cases: Vec<(&str, RebaseStartOptions)> = vec![
        ("nothing", RebaseStartOptions::default()),
        (
            "root with upstream",
            RebaseStartOptions {
                root: true,
                ..upstream("x")
            },
        ),
        (
            "root with range",
            RebaseStartOptions {
                root: true,
                range: Some(RebaseRange {
                    from: rev("x"),
                    to: None,
                }),
                ..RebaseStartOptions::default()
            },
        ),
        (
            "range without target",
            RebaseStartOptions {
                range: Some(RebaseRange {
                    from: rev("x"),
                    to: None,
                }),
                ..RebaseStartOptions::default()
            },
        ),
        (
            "tag as branch",
            RebaseStartOptions {
                range: Some(RebaseRange {
                    from: rev("y"),
                    to: Some(RefName::parse("refs/tags/t").unwrap()),
                }),
                ..upstream("x")
            },
        ),
    ];
    for (name, opts) in cases {
        let s = FakeStack::new();
        let r = run(s.engine.rebase.start(&s.repo, &opts, &o()));
        assert_eq!(code(&r), "InvalidArgument", "{name}");
        assert!(s.calls().is_empty(), "{name}");
    }
}

#[test]
fn refuses_a_bare_repository_and_reports_unreadable_state() {
    let bare = FakeStack::with(StackOptions {
        bare: true,
        ..StackOptions::default()
    });
    let r = run(bare.engine.rebase.start(&bare.repo, &upstream("x"), &o()));
    assert_eq!(code(&r), "PreconditionFailed");
    let s = FakeStack::new();
    s.fs.fail_next(FileSystemOp::Stat, ErrorCode::Io);
    let r2 = run(s.engine.rebase.start(&s.repo, &upstream("x"), &o()));
    assert_eq!(code(&r2), "Io");
}

#[test]
fn maps_git_refusals_to_error_codes() {
    let rows = [
        (
            "error: cannot rebase: You have unstaged changes.\n",
            "UnstagedChanges",
        ),
        (
            "error: cannot rebase: Your index contains uncommitted changes.\n",
            "UnstagedChanges",
        ),
        ("fatal: invalid upstream 'nope'\n", "UnknownRevision"),
        ("fatal: no such branch: x\n", "UnknownRevision"),
        ("error: nothing to do\n", "InvalidArgument"),
        (
            "fatal: It seems that there is already a rebase-merge directory\n",
            "OperationInProgress",
        ),
    ];
    for (stderr, expected) in rows {
        let s = FakeStack::new();
        s.on_git(&["rebase"], || {}).stderr(stderr).exit(1);
        script_settle_default(&s);
        let r = run(s.engine.rebase.start(&s.repo, &upstream("main"), &o()));
        assert_eq!(code(&r), expected, "{stderr:?}");
    }
}

// RebaseCli.start stops

/// Name, exit code, stderr, files left under the git directory, expected reason.
type StopRow = (
    &'static str,
    i32,
    &'static str,
    Vec<(&'static str, &'static str)>,
    StopReason,
);

#[test]
fn stops_with_the_reason_git_left() {
    let rows: [StopRow; 5] = [
        (
            "edit (amend file present, exit 0)",
            0,
            "",
            vec![(
                "rebase-merge/amend",
                "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            )],
            StopReason::Edit,
        ),
        (
            "break (exit 0, no amend file)",
            0,
            "Stopped at abc\n",
            vec![],
            StopReason::Break,
        ),
        (
            "failed exec",
            1,
            "warning: execution failed: false\n",
            vec![],
            StopReason::Exec,
        ),
        (
            "emptied commit",
            1,
            "The previous commit is now empty\n",
            vec![],
            StopReason::Empty,
        ),
        (
            "anything else",
            1,
            "error: something odd\n",
            vec![],
            StopReason::Other,
        ),
    ];
    for (name, exit, stderr, files, reason) in rows {
        let s = FakeStack::new();
        s.on_git(&["rebase"], leaves_rebase(&s, &files))
            .stderr(stderr)
            .exit(exit);
        script_settle(&s, "", Some(&oid_b()));
        let r = ok(run(s.engine.rebase.start(&s.repo, &upstream("main"), &o())));
        assert_eq!(
            r,
            SequenceOutcome::Stopped(StoppedOutcome {
                reason,
                operation: rebase_state(),
                conflicts: vec![],
                head: Some(oid_b()),
            }),
            "{name}"
        );
    }
}

#[test]
fn a_failure_that_changes_nothing_stays_an_error() {
    let s = FakeStack::new();
    s.on_git(&["rebase"], || {}).stderr("error: odd\n").exit(1);
    script_settle_default(&s);
    let r = run(s.engine.rebase.start(&s.repo, &upstream("main"), &o()));
    assert_eq!(code(&r), "GitFailed");
}

#[test]
fn returns_the_command_error_when_the_state_cannot_be_read_afterwards() {
    let s = FakeStack::new();
    let fs = s.fs.clone();
    s.on_git(&["rebase"], move || {
        fs.fail_next(FileSystemOp::Stat, ErrorCode::Io);
    })
    .stderr("error: odd\n")
    .exit(1);
    script_settle_default(&s);
    let r = run(s.engine.rebase.start(&s.repo, &upstream("main"), &o()));
    assert_eq!(code(&r), "GitFailed");
    let t = FakeStack::new();
    let fs = t.fs.clone();
    t.on_git(&["rebase"], move || {
        fs.fail_next(FileSystemOp::Stat, ErrorCode::Io);
    })
    .stdout("ok\n");
    script_settle_default(&t);
    let r2 = run(t.engine.rebase.start(&t.repo, &upstream("main"), &o()));
    assert_eq!(code(&r2), "Io");
}

#[test]
fn returns_the_command_error_when_listing_conflicts_fails_afterwards() {
    let s = FakeStack::new();
    s.on_git(&["rebase"], || {}).stderr("error: odd\n").exit(1);
    s.spawner
        .on(["ls-files"])
        .stderr("fatal: index file corrupt\n")
        .exit(128);
    let r = run(s.engine.rebase.start(&s.repo, &upstream("main"), &o()));
    assert_eq!(code(&r), "GitFailed");
    let t = FakeStack::new();
    t.on_git(&["rebase"], || {}).stdout("ok\n");
    t.spawner
        .on(["ls-files"])
        .stderr("fatal: index file corrupt\n")
        .exit(128);
    let r2 = run(t.engine.rebase.start(&t.repo, &upstream("main"), &o()));
    assert_eq!(code(&r2), "Io");
}

#[test]
fn reports_a_head_it_cannot_read_after_finishing_or_stopping() {
    let s = FakeStack::new();
    s.on_git(&["rebase"], || {}).stdout("ok\n");
    s.spawner.on(["ls-files"]).persist();
    s.spawner
        .on(["rev-parse"])
        .stderr("fatal: bad object HEAD\n")
        .exit(128)
        .persist();
    let r = run(s.engine.rebase.start(&s.repo, &upstream("main"), &o()));
    assert_eq!(code(&r), "UnknownRevision");
    let t = FakeStack::new();
    t.on_git(&["rebase"], leaves_rebase(&t, &[])).exit(0);
    t.spawner.on(["ls-files"]).persist();
    t.spawner
        .on(["rev-parse"])
        .stderr("fatal: bad object HEAD\n")
        .exit(128)
        .persist();
    let r2 = run(t.engine.rebase.start(&t.repo, &upstream("main"), &o()));
    assert_eq!(code(&r2), "UnknownRevision");
}

#[test]
fn an_unborn_head_after_the_command_is_reported_as_null() {
    let s = FakeStack::new();
    s.on_git(&["rebase"], || {}).stdout("ok\n");
    script_settle(&s, "", None);
    let root = RebaseStartOptions {
        root: true,
        ..RebaseStartOptions::default()
    };
    let r = ok(run(s.engine.rebase.start(&s.repo, &root, &o())));
    assert_eq!(
        r,
        SequenceOutcome::Completed {
            head: None,
            autostash: None
        }
    );
}

// RebaseCli.start interactive

fn interactive(todo: Vec<RebaseTodoItem>) -> RebaseStartOptions {
    RebaseStartOptions {
        interactive: Some(todo),
        ..upstream("main")
    }
}

fn bridge_files(fs: &InMemoryFileSystem) -> BTreeMap<String, String> {
    fs.list()
        .into_iter()
        .filter(|f| f.kind == FileKind::File && f.path.contains("rebase-bridge"))
        .map(|f| {
            let name = f.path.rsplit('/').next().unwrap_or_default().to_owned();
            (name, fs.peek_text(&f.path).unwrap_or_default())
        })
        .collect()
}

#[test]
fn prepares_the_bridge_passes_editors_and_comment_char_and_removes_it_when_done() {
    let s = FakeStack::new();
    let seen = Arc::new(Mutex::new(BTreeMap::new()));
    let (fs, sink) = (s.fs.clone(), Arc::clone(&seen));
    s.on_git(&["rebase"], move || {
        *sink.lock().unwrap() = bridge_files(&fs);
    })
    .stderr("Successfully rebased\n");
    script_settle(&s, "", Some(&oid_c()));
    let opts = interactive(vec![
        RebaseTodoItem::Pick(RebaseCommitItem {
            subject: Some("first".to_owned()),
            ..RebaseCommitItem::new(oid_a())
        }),
        RebaseTodoItem::Reword(RebaseCommitItem {
            message: Some("#1 starts with a hash".to_owned()),
            ..RebaseCommitItem::new(oid_b())
        }),
    ]);
    let r = ok(run(s.engine.rebase.start(&s.repo, &opts, &o())));
    assert_eq!(
        r,
        SequenceOutcome::Completed {
            head: Some(oid_c()),
            autostash: None
        }
    );
    assert_eq!(
        s.argvs()[0],
        [
            "--literal-pathspecs",
            "-c",
            "core.commentChar=;",
            "rebase",
            "--interactive",
            "--end-of-options",
            "main"
        ]
    );
    let script = s.git_path("gitaverse/rebase-bridge/editor.sh");
    assert_eq!(
        s.env_of(0)["GIT_SEQUENCE_EDITOR"],
        format!("sh '{script}' seq")
    );
    assert_eq!(s.env_of(0)["GIT_EDITOR"], format!("sh '{script}' msg"));
    let seen = seen.lock().unwrap();
    assert_eq!(
        seen["todo"],
        format!("pick {} first\nreword {}\n", oid_a(), oid_b())
    );
    assert_eq!(seen[&format!("msg-{}", oid_b())], "#1 starts with a hash\n");
    assert_eq!(seen["comment-char"], ";");
    assert!(seen["editor.sh"].contains(r#"cat "$bridge/todo" > "$2""#));
    assert!(!s.fs_has("rebase-bridge"));
}

#[test]
fn keeps_no_comment_char_without_messages_and_keeps_the_bridge_while_stopped() {
    let s = FakeStack::new();
    s.on_git(&["rebase"], leaves_rebase(&s, &[])).exit(0);
    script_settle(&s, "", Some(&oid_c()));
    let opts = interactive(vec![pick(&oid_a()), RebaseTodoItem::Break]);
    let r = ok(run(s.engine.rebase.start(&s.repo, &opts, &o())));
    assert!(matches!(r, SequenceOutcome::Stopped(_)));
    assert_eq!(s.argvs()[0][1], "rebase");
    assert_eq!(
        s.fs.peek_text(&s.git_path("gitaverse/rebase-bridge/todo")),
        Some(format!("pick {}\nbreak\n", oid_a()))
    );
}

#[test]
fn abandons_the_rebase_when_git_rejects_the_todo() {
    let s = FakeStack::new();
    s.on_git(&["--interactive"], leaves_rebase(&s, &[]))
        .stderr(format!("error: invalid line 1: pick {}\n", oid_a()))
        .exit(1);
    s.on_git(&["rebase", "--abort"], || {}).exit(0);
    let r = run(s
        .engine
        .rebase
        .start(&s.repo, &interactive(vec![pick(&oid_a())]), &o()));
    assert_eq!(code(&r), "InvalidArgument");
    assert_eq!(s.argvs()[1], ["--literal-pathspecs", "rebase", "--abort"]);
    assert!(!s.fs_has("rebase-bridge"));
}

#[test]
fn logs_a_failed_abandon_and_never_touches_a_rebase_git_did_not_leave() {
    let s = FakeStack::new();
    s.on_git(&["--interactive"], leaves_rebase(&s, &[]))
        .stderr("error: could not parse x\n")
        .exit(1);
    s.on_git(&["rebase", "--abort"], || {})
        .stderr("fatal: boom\n")
        .exit(128);
    let _g = s.logger.install();
    let r = run(s
        .engine
        .rebase
        .start(&s.repo, &interactive(vec![pick(&oid_a())]), &o()));
    assert!(r.is_err());
    assert_eq!(s.logger.find("rewrite.rebase.abandonFailed").len(), 1);
    let t = FakeStack::new();
    t.on_git(&["--interactive"], || {})
        .stderr("error: invalid command\n")
        .exit(1);
    let r2 = run(t
        .engine
        .rebase
        .start(&t.repo, &interactive(vec![pick(&oid_a())]), &o()));
    assert!(r2.is_err());
    assert_eq!(t.calls().len(), 1);
}

#[test]
fn refuses_a_todo_whose_messages_leave_no_comment_character() {
    let s = FakeStack::new();
    let message = ['#', ';', '%', '@', '!', '&', '|', '~', '^', '$']
        .iter()
        .map(|c| format!("{c}x"))
        .collect::<Vec<_>>()
        .join("\n");
    let opts = interactive(vec![RebaseTodoItem::Reword(RebaseCommitItem {
        message: Some(message),
        ..RebaseCommitItem::new(oid_a())
    })]);
    let r = run(s.engine.rebase.start(&s.repo, &opts, &o()));
    assert_eq!(key(&r), "error.rewrite.todo.commentChar");
}

#[test]
fn refuses_while_an_operation_is_in_progress_and_when_the_bridge_cannot_be_written() {
    let s = FakeStack::new();
    s.seed_git(&[("MERGE_HEAD", &format!("{}\n", oid_a()))]);
    let r = run(s
        .engine
        .rebase
        .start(&s.repo, &interactive(vec![pick(&oid_a())]), &o()));
    assert_eq!(code(&r), "OperationInProgress");
    let t = FakeStack::new();
    t.fs.fail_next(FileSystemOp::WriteFileAtomic, ErrorCode::Io);
    let r2 = run(t
        .engine
        .rebase
        .start(&t.repo, &interactive(vec![pick(&oid_a())]), &o()));
    assert_eq!(code(&r2), "Io");
    assert!(!t.fs_has("rebase-bridge/"));
    assert!(t.calls().is_empty());
}
