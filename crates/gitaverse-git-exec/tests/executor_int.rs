//! Port of `exec/executor.int.test.ts`: the executor against real git (run with
//! `cargo test -p gitaverse-git-exec -- --include-ignored`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use std::time::Duration;

use common::{IntStack, Repo, files, int_stack};
use futures_lite::StreamExt;
use futures_lite::future::zip;
use gitaverse_domain::Revspec;
use gitaverse_git_exec::{GitCommand, GitCommandBuilder, GitOutput, GitStream, RunOptions};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode, Result, Secret};
use gitaverse_ports::Pathspec;
use gitaverse_test_support::git_env::IsolatedGitEnv;

fn rev(s: &str) -> Revspec {
    Revspec::parse(s).unwrap()
}

fn dec(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

fn run(stack: &IntStack, cmd: &GitCommand) -> Result<GitOutput> {
    smol::block_on(
        stack
            .executor
            .run(cmd, RunOptions::default(), &CallOptions::default()),
    )
}

fn git(stack: &IntStack, repo: &Repo) -> GitCommandBuilder {
    GitCommandBuilder::new(Some(&repo.info("fixture")), &stack.installation)
}

/// The shared fixture of the TypeScript suite: a stack whose environment carries repository
/// redirections that must be ignored, and a repository with unicode and dash-led paths.
fn fixture(env: &IsolatedGitEnv) -> (IntStack, Repo) {
    let stack = int_stack(
        env,
        &[
            ("GIT_DIR", "/nonexistent/evil/.git"),
            ("GIT_WORK_TREE", "/nonexistent"),
        ],
    );
    let repo = Repo::build(env, |b| {
        b.commit(
            "a",
            files(&[
                ("README.md", b"hello\n"),
                ("dïr/ファイル name.txt", b"unicode\n"),
                ("-rf", b"dash\n"),
            ]),
        )
        .commit("b", files(&[("README.md", b"hello world\n")]))
    });
    (stack, repo)
}

#[test]
#[ignore = "real-git"]
fn runs_hardened_commands_inherited_git_dir_git_work_tree_are_ignored_quotepath_is_off() {
    let env = IsolatedGitEnv::new();
    let (stack, repo) = fixture(&env);
    repo.write("dïr/ファイル name.txt", "changed\n");
    let out = run(
        &stack,
        &git(&stack, &repo)
            .sub("status")
            .flag("--porcelain=v2")
            .flag("-z")
            .read_only()
            .build(),
    )
    .unwrap();
    let text = dec(&out.stdout);
    assert!(text.contains("dïr/ファイル name.txt"), "{text}");
    assert!(!text.contains('\\'));
}

#[test]
#[ignore = "real-git"]
fn places_revisions_after_end_of_options_and_pathspecs_after_double_dash_also_for_rf() {
    let env = IsolatedGitEnv::new();
    let (stack, repo) = fixture(&env);
    let out = run(
        &stack,
        &git(&stack, &repo)
            .sub("log")
            .opt("--format", "%s")
            .rev(&rev("HEAD"))
            .pathspecs(&[Pathspec::new("-rf")])
            .read_only()
            .build(),
    )
    .unwrap();
    assert_eq!(dec(&out.stdout).trim(), "a");
    let glob = run(
        &stack,
        &git(&stack, &repo)
            .sub("ls-files")
            .pathspecs(&[Pathspec::with_magic(
                "*.md",
                gitaverse_ports::PathspecMagic::Glob,
            )])
            .read_only()
            .build(),
    )
    .unwrap();
    assert_eq!(dec(&glob.stdout).trim(), "README.md");
    let literal = run(
        &stack,
        &git(&stack, &repo)
            .sub("ls-files")
            .pathspecs(&[Pathspec::new("*.md")])
            .read_only()
            .build(),
    )
    .unwrap();
    assert_eq!(dec(&literal.stdout), "");
}

#[test]
#[ignore = "real-git"]
fn the_subcommands_that_accept_end_of_options_run_with_it() {
    let env = IsolatedGitEnv::new();
    let (stack, repo) = fixture(&env);
    let g = || git(&stack, &repo);
    let head = rev("HEAD");
    let cases: Vec<GitCommandBuilder> = vec![
        g().sub("rev-parse").flag("--verify").rev(&head),
        g().sub("show").flag("-s").rev(&head),
        g().sub("rev-list").rev(&head),
        g().sub("cat-file").flag("-t").rev(&head),
        g().sub("merge-base").rev(&head).rev(&rev("HEAD~1")),
        g().sub("diff")
            .flag("--stat")
            .rev(&rev("HEAD~1"))
            .rev(&head),
        g().sub("ls-tree").rev(&head),
        g().sub("for-each-ref").arg("refs/heads"),
        g().sub("name-rev").rev(&head),
        g().sub("describe").flag("--always").rev(&head),
        g().sub("config").flag("--get").arg("core.bare"),
        g().sub("diff-tree").flag("-r").rev(&head),
        g().sub("stash list"),
    ];
    for b in cases {
        let cmd = b.read_only().build();
        assert!(run(&stack, &cmd).is_ok(), "{}", cmd.args.join(" "));
    }
    let checkout = run(&stack, &g().sub("checkout").flag("-q").rev(&head).build());
    assert!(checkout.is_ok());
    repo.git(&["checkout", "-q", "main"]);
    // Subcommands that reject or misread the marker run without it; the builder refuses
    // dash-led positionals for them instead.
    let readme = [Pathspec::new("README.md")];
    let without: Vec<GitCommandBuilder> = vec![
        g().sub("archive")
            .flag("--format=tar")
            .rev(&head)
            .pathspecs(&readme),
        g().sub("check-attr").arg("diff").pathspecs(&readme),
        g().sub("var").arg("GIT_COMMITTER_IDENT"),
        g().sub("submodule status"),
        g().sub("update-index").flag("--refresh").pathspecs(&readme),
        g().sub("blame").flag("-p").rev(&head).pathspecs(&readme),
    ];
    for b in without {
        let cmd = b.read_only().build();
        assert!(!cmd.args.iter().any(|a| a == "--end-of-options"));
        let r = run(&stack, &cmd);
        assert!(r.is_ok(), "{}: {r:?}", cmd.args.join(" "));
    }
}

#[test]
#[ignore = "real-git"]
fn commits_with_a_message_on_stdin_a_secret_on_stdin_never_reaches_argv() {
    let env = IsolatedGitEnv::new();
    let (stack, _) = fixture(&env);
    let r = Repo::build(&env, |b| b.commit("base", files(&[("f.txt", b"1\n")])));
    r.write("f.txt", "2\n");
    run(
        &stack,
        &git(&stack, &r)
            .sub("add")
            .pathspecs(&[Pathspec::new("f.txt")])
            .build(),
    )
    .unwrap();
    let msg = Secret::new("token-in-commit-message-xyz");
    let cmd = git(&stack, &r)
        .sub("commit")
        .flag("-q")
        .opt("-F", "-")
        .stdin(format!("subject\n\nbody {}\n", msg.expose()))
        .env(&[
            ("GIT_AUTHOR_DATE", "2024-01-01T00:00:00+0000"),
            ("GIT_COMMITTER_DATE", "2024-01-01T00:00:00+0000"),
        ])
        .build();
    assert!(!cmd.args.join(" ").contains(msg.expose()));
    run(&stack, &cmd).unwrap();
    let log = r.git(&["log", "-1", "--format=%B"]);
    assert!(dec(&log.stdout).contains(msg.expose()));
}

#[test]
#[ignore = "real-git"]
fn adds_thousands_of_pathspecs_through_pathspec_from_file() {
    let env = IsolatedGitEnv::new();
    let (stack, _) = fixture(&env);
    let r = Repo::build(&env, |b| b.commit("base", files(&[("x.txt", b"x\n")])));
    let names: Vec<String> = (0..1500)
        .map(|i| format!("many/file with space {i:04}.txt"))
        .collect();
    for (i, name) in names.iter().enumerate() {
        r.write(name, format!("{i}\n"));
    }
    let specs: Vec<Pathspec> = names.iter().map(Pathspec::new).collect();
    let cmd = git(&stack, &r).sub("add").pathspecs(&specs).build();
    assert!(cmd.args.iter().any(|a| a == "--pathspec-from-file=-"));
    run(&stack, &cmd).unwrap();
    let staged = r.git(&["diff", "--cached", "--name-only", "-z"]);
    assert_eq!(
        dec(&staged.stdout)
            .split('\0')
            .filter(|x| !x.is_empty())
            .count(),
        1500
    );
}

#[test]
#[ignore = "real-git"]
fn classifies_real_failures() {
    let env = IsolatedGitEnv::new();
    let (stack, repo) = fixture(&env);
    let not_repo = run(
        &stack,
        &GitCommandBuilder::new(None, &stack.installation)
            .sub("status")
            .cwd(env.home())
            .read_only()
            .build(),
    );
    assert_eq!(not_repo.unwrap_err().code(), ErrorCode::NotARepository);
    let unknown = run(
        &stack,
        &git(&stack, &repo)
            .sub("log")
            .rev(&rev("no-such-branch"))
            .read_only()
            .build(),
    );
    assert_eq!(unknown.unwrap_err().code(), ErrorCode::UnknownRevision);
    let nothing = run(
        &stack,
        &git(&stack, &repo).sub("commit").opt("-m", "x").build(),
    );
    assert_eq!(nothing.unwrap_err().code(), ErrorCode::NothingToCommit);
    let bad_object = run(
        &stack,
        &git(&stack, &repo)
            .sub("cat-file")
            .flag("-p")
            .rev(&rev("0123456789abcdef0123456789abcdef01234567"))
            .read_only()
            .build(),
    );
    assert!(matches!(
        bad_object.unwrap_err().code(),
        ErrorCode::UnknownRevision | ErrorCode::NotFound
    ));
    let expected = run(
        &stack,
        &git(&stack, &repo)
            .sub("merge-base")
            .flag("--is-ancestor")
            .rev(&rev("HEAD"))
            .rev(&rev("HEAD~1"))
            .expect_exit(&[0, 1])
            .read_only()
            .build(),
    );
    assert_eq!(expected.unwrap().exit_code, 1);
}

#[test]
#[ignore = "real-git"]
fn index_locked_optional_lock_reads_pass_a_locked_read_is_retried_once_writes_fail_at_once() {
    let env = IsolatedGitEnv::new();
    let (stack, _) = fixture(&env);
    let r = Repo::build(&env, |b| {
        b.commit("base", files(&[("f.txt", b"1\n")])).lock()
    });
    // GIT_OPTIONAL_LOCKS=0: status does not need the index lock.
    run(
        &stack,
        &git(&stack, &r)
            .sub("status")
            .flag("--porcelain=v2")
            .read_only()
            .build(),
    )
    .unwrap();
    let before = stack.spawner.spawned_count();
    let refresh = run(
        &stack,
        &git(&stack, &r)
            .sub("update-index")
            .flag("--refresh")
            .read_only()
            .build(),
    );
    assert_eq!(refresh.unwrap_err().code(), ErrorCode::IndexLocked);
    assert_eq!(stack.spawner.spawned_count() - before, 2);
    let mid = stack.spawner.spawned_count();
    r.write("f.txt", "2\n");
    let add = run(
        &stack,
        &git(&stack, &r)
            .sub("add")
            .pathspecs(&[Pathspec::new("f.txt")])
            .build(),
    );
    assert_eq!(add.unwrap_err().code(), ErrorCode::IndexLocked);
    assert_eq!(stack.spawner.spawned_count() - mid, 1);
}

#[cfg(unix)]
#[test]
#[ignore = "real-git"]
fn a_timeout_kills_a_hung_git_child_and_its_hook_process_tree_no_orphans() {
    let env = IsolatedGitEnv::new();
    let (stack, _) = fixture(&env);
    let r = Repo::build(&env, |b| {
        b.commit("base", files(&[("f.txt", b"1\n")])).hook(
            "pre-commit",
            "sleep 60 &\necho $! > \"$(git rev-parse --git-dir)/sleeper.pid\"\nwait",
            0,
        )
    });
    r.write("f.txt", "2\n");
    r.git(&["add", "f.txt"]);
    let res = run(
        &stack,
        &git(&stack, &r)
            .sub("commit")
            .opt("-m", "hung")
            .timeout(Duration::from_millis(1500))
            .build(),
    );
    assert_eq!(res.unwrap_err().code(), ErrorCode::Timeout);
    let pid: i32 = std::fs::read_to_string(r.git_dir().join("sleeper.pid"))
        .unwrap()
        .trim()
        .parse()
        .unwrap();
    assert!(pid > 0);
    assert!(common::eventually(Duration::from_secs(5), || {
        !common::is_alive(pid)
    }));
    assert_eq!(stack.scheduler.stats().running, 0);
}

fn cancel_after(token: &CancellationToken, ms: u64) {
    let token = token.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(ms));
        token.cancel();
    });
}

#[test]
#[ignore = "real-git"]
fn cancelling_a_running_kill_class_command_kills_it_queued_only_commands_finish() {
    let env = IsolatedGitEnv::new();
    let (stack, repo) = fixture(&env);
    let token = CancellationToken::new();
    cancel_after(&token, 100);
    let hung = smol::block_on(
        stack.executor.run(
            &git(&stack, &repo)
                .sub("cat-file")
                .flag("--batch")
                .read_only()
                .interactive_stdin()
                .build(),
            RunOptions::default(),
            &CallOptions::with_cancel(token),
        ),
    );
    assert_eq!(hung.unwrap_err().code(), ErrorCode::Cancelled);

    let r = Repo::build(&env, |b| {
        b.commit("base", files(&[("f.txt", b"1\n")]))
            .hook("pre-commit", "sleep 1", 0)
    });
    r.write("f.txt", "2\n");
    r.git(&["add", "f.txt"]);
    let token2 = CancellationToken::new();
    cancel_after(&token2, 100);
    smol::block_on(stack.executor.run(
        &git(&stack, &r).sub("commit").opt("-m", "kept").build(),
        RunOptions::default(),
        &CallOptions::with_cancel(token2),
    ))
    .unwrap();
    assert_eq!(
        dec(&r.git(&["log", "-1", "--format=%s"]).stdout).trim(),
        "kept"
    );
}

#[test]
#[ignore = "real-git"]
fn streams_large_output_with_back_pressure_and_hook_output_on_stderr() {
    let env = IsolatedGitEnv::new();
    let (stack, _) = fixture(&env);
    let size = 3 * 1024 * 1024 + 17;
    let r = Repo::build(&env, |b| {
        b.commit("base", files(&[("x.txt", b"x\n")]))
            .large_file("big.bin", size)
    });
    r.git(&["add", "big.bin"]);
    r.git(&["commit", "-qm", "big"]);
    let GitStream {
        mut stdout, done, ..
    } = stack.executor.stream(
        &git(&stack, &r)
            .sub("cat-file")
            .arg("blob")
            .arg("HEAD:big.bin")
            .read_only()
            .build(),
        &CallOptions::default(),
    );
    let bytes = smol::block_on(async {
        let mut n = 0;
        while let Some(chunk) = stdout.next().await {
            n += chunk.len();
        }
        n
    });
    assert_eq!(bytes, size);
    assert_eq!(smol::block_on(done).unwrap().exit_code, 0);

    let h = Repo::build(&env, |b| {
        b.commit("base", files(&[("f.txt", b"1\n")])).hook(
            "pre-commit",
            "echo \"lint: checking\" >&2\necho \"lint: ok\" >&2",
            0,
        )
    });
    h.write("f.txt", "2\n");
    h.git(&["add", "f.txt"]);
    let GitStream {
        mut stdout,
        mut stderr,
        done,
        ..
    } = stack.executor.stream(
        &git(&stack, &h).sub("commit").opt("-m", "hooked").build(),
        &CallOptions::default(),
    );
    let (text, ()) = smol::block_on(zip(
        async {
            let mut t = String::new();
            while let Some(x) = stderr.next().await {
                t.push_str(&x);
            }
            t
        },
        async {
            while let Some(chunk) = stdout.next().await {
                assert_ne!(chunk.len(), 0);
            }
        },
    ));
    smol::block_on(done).unwrap();
    assert!(text.contains("lint: ok"), "{text}");
}
