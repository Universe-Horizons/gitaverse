//! Port of `read/status.test.ts`. The TS row with an unknown untracked mode
//! (`'everything' as 'all'`) has no Rust input: `UntrackedMode` is an enum.

use gitaverse_domain::{StatusEntry, UntrackedMode};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_ports::{Pathspec, PathspecMagic, StatusOptions};
use gitaverse_testing::FileSystemOp;
use serde_json::json;

use crate::test_support::{FakeRepoOptions, err_code, fake_repo, repo, unwrap};
use crate::test_util::{UnitOpts, unit, unit_engine, with_clock};

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const H: &str = "1111111111111111111111111111111111111111";
const I: &str = "2222222222222222222222222222222222222222";

#[derive(Default)]
struct Headers<'a> {
    upstream: Option<&'a str>,
    ab: Option<&'a str>,
    stash: Option<u32>,
}

fn headers(o: &Headers<'_>) -> Vec<String> {
    let mut h = vec![format!("# branch.oid {A}"), "# branch.head main".to_owned()];
    if let Some(u) = o.upstream {
        h.push(format!("# branch.upstream {u}"));
    }
    if let Some(ab) = o.ab {
        h.push(format!("# branch.ab {ab}"));
    }
    if let Some(s) = o.stash {
        h.push(format!("# stash {s}"));
    }
    h
}

fn out(records: &[String]) -> String {
    records.iter().fold(String::new(), |mut out, r| {
        out.push_str(r);
        out.push('\0');
        out
    })
}

fn opts(untracked: UntrackedMode) -> StatusOptions {
    StatusOptions {
        untracked,
        ignored: false,
        paths: Vec::new(),
    }
}

fn all() -> StatusOptions {
    opts(UntrackedMode::All)
}

fn brief(e: &StatusEntry) -> String {
    format!("{}{} {}", e.index.as_char(), e.worktree.as_char(), e.path)
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn json<T: serde::Serialize>(x: &T) -> serde_json::Value {
    serde_json::to_value(x).unwrap()
}

#[test]
fn runs_porcelain_v2_read_only_and_merges_the_operation_state() {
    let u = unit_engine(UnitOpts {
        files: vec![("/repo/.git/MERGE_HEAD", format!("{H}\n"))],
        ..UnitOpts::default()
    });
    let mut records = headers(&Headers {
        stash: Some(2),
        ..Headers::default()
    });
    records.push(format!("1 .M N... 100644 100644 100644 {H} {I} src/a b.ts"));
    records.push("? new.txt".to_owned());
    u.spawner.on(["status"]).stdout(out(&records));
    let st = unwrap(smol::block_on(u.engine.status.status(
        &repo(),
        &all(),
        &o(),
    )));
    assert_eq!(
        u.args(0),
        [
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--show-stash",
            "--renames",
            "--untracked-files=all",
            "--",
        ]
    );
    let call = &u.calls()[0];
    assert_eq!(
        call.spec.env.get("GIT_OPTIONAL_LOCKS").map(String::as_str),
        Some("0")
    );
    assert_eq!(call.spec.cwd, Some("/repo".into()));
    assert_eq!(
        json(&st.head),
        json!({ "kind": "branch", "ref": "refs/heads/main", "oid": A })
    );
    assert_eq!(st.stash_count, Some(2));
    let entries: Vec<String> = st.entries.iter().map(brief).collect();
    assert_eq!(entries, [".M src/a b.ts", "?? new.txt"]);
    assert_eq!(
        json(&st.operation),
        json!({ "kind": "merge", "heads": [H] })
    );
    assert_eq!(st.untracked_mode, UntrackedMode::All);
}

#[test]
fn untracked_modes_ignored_files_and_pathspecs_map_to_flags() {
    let u = unit();
    u.spawner
        .on(["status"])
        .stdout(out(&headers(&Headers::default())))
        .times(2);
    unwrap(smol::block_on(u.engine.status.status(
        &repo(),
        &StatusOptions {
            untracked: UntrackedMode::No,
            ignored: true,
            paths: vec![
                Pathspec::new("docs"),
                Pathspec::with_magic("*.md", PathspecMagic::Glob),
            ],
        },
        &o(),
    )));
    assert_eq!(
        u.args(0),
        [
            "status",
            "--porcelain=v2",
            "-z",
            "--branch",
            "--show-stash",
            "--renames",
            "--untracked-files=no",
            "--ignored",
            "--",
            ":(literal)docs",
            ":(glob)*.md",
        ]
    );
    unwrap(smol::block_on(u.engine.status.status(
        &repo(),
        &opts(UntrackedMode::Normal),
        &o(),
    )));
    assert!(u.args(1).iter().any(|a| a == "--untracked-files=normal"));
}

#[test]
fn a_remote_tracking_upstream_is_confirmed_against_git_remote() {
    let u = unit();
    u.spawner.on(["status"]).stdout(out(&headers(&Headers {
        upstream: Some("origin/main"),
        ab: Some("+1 -2"),
        ..Headers::default()
    })));
    u.spawner.on(["remote"]).stdout("origin\nupstream\n");
    let st = unwrap(smol::block_on(u.engine.status.status(
        &repo(),
        &all(),
        &o(),
    )));
    assert_eq!(
        json(&st.upstream),
        json!({ "ref": "refs/remotes/origin/main", "ahead": 1, "behind": 2 })
    );
    assert_eq!(u.args(1), ["remote"]);
}

fn remote_upstream() -> String {
    out(&headers(&Headers {
        upstream: Some("origin/main"),
        ab: Some("+0 -0"),
        ..Headers::default()
    }))
}

fn remote_calls(u: &crate::test_util::UnitEngine) -> usize {
    (0..u.calls().len())
        .filter(|i| u.args(*i).first().is_some_and(|a| a == "remote"))
        .count()
}

#[test]
fn remote_names_are_reused_while_the_config_file_is_unchanged() {
    let u = unit();
    u.fs.seed_file("/repo/.git/config", "[remote \"origin\"]\n");
    u.spawner.on(["status"]).stdout(remote_upstream()).times(3);
    u.spawner.on(["remote"]).stdout("origin\n").times(2);
    let read = || {
        unwrap(smol::block_on(u.engine.status.status(
            &repo(),
            &all(),
            &o(),
        )))
    };
    assert_eq!(
        read().upstream.unwrap().ref_name.as_str(),
        "refs/remotes/origin/main"
    );
    assert_eq!(
        read().upstream.unwrap().ref_name.as_str(),
        "refs/remotes/origin/main"
    );
    assert_eq!(remote_calls(&u), 1);
    // `git remote add` rewrites the config: the names are read again.
    u.fs.seed_file(
        "/repo/.git/config",
        "[remote \"origin\"]\n[remote \"fork\"]\n",
    );
    read();
    assert_eq!(remote_calls(&u), 2);
}

#[test]
fn cached_remote_names_missing_the_upstreams_remote_are_read_again() {
    let u = unit();
    u.spawner.on(["status"]).stdout(remote_upstream()).times(2);
    u.spawner.on(["remote"]).stdout("upstream\n");
    u.spawner.on(["remote"]).stdout("origin\nupstream\n");
    let read = || {
        unwrap(smol::block_on(u.engine.status.status(
            &repo(),
            &all(),
            &o(),
        )))
    };
    // The first read caches names without `origin` (e.g. it came from a global config later).
    assert_eq!(
        read().upstream.unwrap().ref_name.as_str(),
        "refs/heads/origin/main"
    );
    assert_eq!(
        read().upstream.unwrap().ref_name.as_str(),
        "refs/remotes/origin/main"
    );
    assert_eq!(remote_calls(&u), 2);
}

#[test]
fn a_local_upstream_with_a_slash_in_its_name_is_a_local_branch() {
    let u = unit();
    u.spawner.on(["status"]).stdout(out(&headers(&Headers {
        upstream: Some("feature/x"),
        ab: Some("+0 -0"),
        ..Headers::default()
    })));
    u.spawner.on(["remote"]).stdout("origin\n");
    let st = unwrap(smol::block_on(u.engine.status.status(
        &repo(),
        &all(),
        &o(),
    )));
    assert_eq!(
        st.upstream.unwrap().ref_name.as_str(),
        "refs/heads/feature/x"
    );
}

#[test]
fn a_local_upstream_without_a_slash_needs_no_remote_lookup() {
    let u = unit();
    u.spawner.on(["status"]).stdout(out(&headers(&Headers {
        upstream: Some("develop"),
        ab: Some("+0 -3"),
        ..Headers::default()
    })));
    let st = unwrap(smol::block_on(u.engine.status.status(
        &repo(),
        &all(),
        &o(),
    )));
    assert_eq!(
        json(&st.upstream),
        json!({ "ref": "refs/heads/develop", "ahead": 0, "behind": 3 })
    );
    assert_eq!(u.calls().len(), 1);
}

const LOCKED: &str = "fatal: Unable to create '/repo/.git/index.lock': File exists.\n";

#[test]
fn retries_once_when_index_lock_is_held_then_succeeds() {
    let u = unit();
    u.spawner.on(["status"]).stderr(LOCKED).exit(128);
    u.spawner
        .on(["status"])
        .stdout(out(&headers(&Headers::default())));
    let engine = u.engine.clone();
    let st = unwrap(with_clock(&u.clock, async move {
        engine.status.status(&repo(), &all(), &o()).await
    }));
    assert!(st.entries.is_empty());
    assert_eq!(u.calls().len(), 2);
}

#[test]
fn a_lock_held_across_the_retry_is_index_locked() {
    let u = unit();
    u.spawner.on(["status"]).stderr(LOCKED).exit(128).times(2);
    let engine = u.engine.clone();
    let r = with_clock(&u.clock, async move {
        engine.status.status(&repo(), &all(), &o()).await
    });
    assert_eq!(err_code(r), ErrorCode::IndexLocked);
}

#[test]
fn bare_repositories_are_unsupported_unknown_modes_invalid_argument_aborts_cancelled() {
    let u = unit();
    let bare = fake_repo(FakeRepoOptions {
        bare: true,
        ..FakeRepoOptions::default()
    });
    assert_eq!(
        err_code(smol::block_on(u.engine.status.status(&bare, &all(), &o()))),
        ErrorCode::Unsupported
    );
    let token = CancellationToken::new();
    token.cancel();
    assert_eq!(
        err_code(smol::block_on(u.engine.status.status(
            &repo(),
            &all(),
            &CallOptions::with_cancel(token)
        ))),
        ErrorCode::Cancelled
    );
    assert!(u.calls().is_empty());
}

#[test]
fn parse_errors_and_failing_operation_state_reads_propagate() {
    let u = unit();
    u.spawner.on(["status"]).stdout("Z unknown entry\0");
    assert_eq!(
        err_code(smol::block_on(u.engine.status.status(
            &repo(),
            &all(),
            &o()
        ))),
        ErrorCode::ParseError
    );
    u.spawner
        .on(["status"])
        .stdout(out(&headers(&Headers::default())));
    u.fs.fail_next(FileSystemOp::Stat, ErrorCode::Io);
    assert_eq!(
        err_code(smol::block_on(u.engine.status.status(
            &repo(),
            &all(),
            &o()
        ))),
        ErrorCode::Io
    );
    u.spawner.on(["status"]).stdout(out(&headers(&Headers {
        upstream: Some("origin/main"),
        ab: Some("+0 -0"),
        ..Headers::default()
    })));
    u.spawner.on(["remote"]).stderr("fatal: boom\n").exit(128);
    assert_eq!(
        err_code(smol::block_on(u.engine.status.status(
            &repo(),
            &all(),
            &o()
        ))),
        ErrorCode::GitFailed
    );
}

#[test]
fn ignored_directories_read_matching_ignored_entries_read_only_and_keep_directories() {
    let u = unit();
    u.spawner.on(["status"]).stdout(
        "!! target/\0!! notes.log\0?? new/\0 M src/a.rs\0!! sub/cache/\0!! dir with space/\0",
    );
    let dirs = unwrap(smol::block_on(
        u.engine.status.ignored_directories(&repo(), &o()),
    ));
    assert_eq!(dirs, ["target/", "sub/cache/", "dir with space/"]);
    u.spawner
        .on(["status"])
        .stdout("!! target/\0!! notes.log\0?? new/\0");
    let all = unwrap(smol::block_on(
        u.engine.status.ignored_entries(&repo(), &o()),
    ));
    assert_eq!(all, ["target/", "notes.log"]);
    assert_eq!(
        u.args(0),
        [
            "status",
            "--porcelain=v1",
            "-z",
            "--ignored=matching",
            "--untracked-files=normal",
            "--no-renames",
            "--ignore-submodules=all",
        ]
    );
    let call = &u.calls()[0];
    assert_eq!(
        call.spec.env.get("GIT_OPTIONAL_LOCKS").map(String::as_str),
        Some("0")
    );
    assert_eq!(call.spec.cwd, Some("/repo".into()));
}

#[test]
fn ignored_directories_of_a_bare_or_cancelled_read_fail_without_running_git() {
    let u = unit();
    let bare = fake_repo(FakeRepoOptions {
        bare: true,
        ..FakeRepoOptions::default()
    });
    assert_eq!(
        err_code(smol::block_on(
            u.engine.status.ignored_directories(&bare, &o())
        )),
        ErrorCode::Unsupported
    );
    let token = CancellationToken::new();
    token.cancel();
    assert_eq!(
        err_code(smol::block_on(
            u.engine
                .status
                .ignored_directories(&repo(), &CallOptions::with_cancel(token))
        )),
        ErrorCode::Cancelled
    );
    assert!(u.calls().is_empty());
}

#[test]
fn ignored_paths_check_through_stdin_keep_input_order_and_accept_exit_one() {
    let u = unit();
    u.spawner
        .on(["check-ignore"])
        .stdout(".env\0build/out.txt\0");
    let paths: Vec<String> = ["src/a.rs", "build/out.txt", ".env"]
        .map(String::from)
        .to_vec();
    let ignored = unwrap(smol::block_on(u.engine.status.ignored_paths(
        &repo(),
        &paths,
        &o(),
    )));
    assert_eq!(ignored, ["build/out.txt", ".env"]);
    assert_eq!(u.args(0), ["check-ignore", "--no-index", "-z", "--stdin"]);
    assert_eq!(
        u.calls()[0].stdin(),
        b"src/a.rs\0build/out.txt\0.env\0".to_vec()
    );

    let none = unit();
    none.spawner.on(["check-ignore"]).exit(1);
    let ignored = unwrap(smol::block_on(none.engine.status.ignored_paths(
        &repo(),
        &paths,
        &o(),
    )));
    assert!(ignored.is_empty());
    assert!(
        unwrap(smol::block_on(u.engine.status.ignored_paths(
            &repo(),
            &[],
            &o()
        )))
        .is_empty()
    );
}

#[test]
fn ignored_paths_of_a_bare_repository_fail_without_running_git() {
    let u = unit();
    let bare = fake_repo(FakeRepoOptions {
        bare: true,
        ..FakeRepoOptions::default()
    });
    let paths = vec![".env".to_owned()];
    assert_eq!(
        err_code(smol::block_on(u.engine.status.ignored_paths(
            &bare,
            &paths,
            &o()
        ))),
        ErrorCode::Unsupported
    );
    assert!(u.calls().is_empty());
}
