//! Port of `write/stash.test.ts`.

use std::fmt::Write as _;
use std::path::Path;

use gitaverse_domain::Oid;
use gitaverse_kernel::CallOptions;
use gitaverse_ports::{
    FileSystemPort, Pathspec, PathspecMagic, RemoveOptions, StashApplyOptions,
    StashApplyPathsOptions, StashPort, StashPushOptions,
};
use gitaverse_testing::FileSystemOp;
use gitaverse_testing::process::ArgvMatcher;

use crate::fixtures::{FakeStack, code, o, oid, oid_a, oid_b, oid_c, run};
use crate::stash::{RawChange, parse_raw_changes};

fn s0() -> Oid {
    oid('1')
}
fn s1() -> Oid {
    oid('2')
}
fn s2() -> Oid {
    oid('3')
}
fn u() -> Oid {
    oid('9')
}

fn argv(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| (*s).to_owned()).collect()
}

fn specs(paths: &[&str]) -> Vec<Pathspec> {
    paths.iter().map(|p| Pathspec::new(*p)).collect()
}

#[derive(Clone)]
struct Entry {
    oid: Oid,
    message: &'static str,
    untracked: Option<Oid>,
}

fn e(oid: Oid, message: &'static str) -> Entry {
    Entry {
        oid,
        message,
        untracked: None,
    }
}

/// `git stash list -z --format=<FormatSpec.stashList()>` output for `entries` (newest first).
fn stash_list_output(entries: &[Entry]) -> String {
    let mut out = String::new();
    for (i, en) in entries.iter().enumerate() {
        let mut parents = vec![oid_a().to_string(), oid_b().to_string()];
        if let Some(u) = &en.untracked {
            parents.push(u.to_string());
        }
        write!(
            out,
            "\x1estash@{{{i}}}\0{}\0{}\0{}\0{}\0",
            en.oid,
            parents.join(" "),
            1_700_000_000 + i,
            en.message
        )
        .unwrap();
    }
    out
}

fn on_list(s: &FakeStack, entries: &[Entry]) {
    s.spawner
        .on(["stash", "list"])
        .stdout(stash_list_output(entries));
}

fn three() -> Vec<Entry> {
    vec![
        e(s0(), "On main: three"),
        e(s1(), "On main: two"),
        e(s2(), "On main: one"),
    ]
}

fn push_opts() -> StashPushOptions {
    StashPushOptions::default()
}

// StashCli.push

#[test]
fn pushes_with_every_option_and_returns_stash_0() {
    let s = FakeStack::new();
    s.spawner.on(["rev-parse"]).exit(1);
    s.spawner.on(["stash", "push"]).exit(0);
    s.spawner.on(["rev-parse"]).stdout(format!("{}\n", s0()));
    on_list(
        &s,
        &[Entry {
            untracked: Some(u()),
            ..e(s0(), "On main: a b")
        }],
    );
    let entry = run(s.engine.stash.push(
        &s.repo,
        &StashPushOptions {
            message: Some("a\nb".to_owned()),
            include_untracked: true,
            keep_index: true,
            paths: specs(&["x y"]),
            staged: false,
        },
        &o(),
    ))
    .unwrap()
    .expect("an entry");
    assert_eq!(entry.index, 0);
    assert_eq!(entry.oid, s0());
    assert_eq!(entry.untracked_oid, Some(u()));
    assert_eq!(entry.message, "On main: a b");
    assert_eq!(
        s.argvs()[1],
        argv(&[
            "--literal-pathspecs",
            "stash",
            "push",
            "-m",
            "a b",
            "--include-untracked",
            "--keep-index",
            "--",
            "x y",
        ])
    );
    assert_eq!(
        s.argvs()[0],
        argv(&[
            "--literal-pathspecs",
            "rev-parse",
            "-q",
            "--verify",
            "--end-of-options",
            "refs/stash"
        ])
    );
}

#[test]
fn stashes_everything_natively_top_star_only_for_u_and_keep_index() {
    let s = FakeStack::new();
    s.spawner.on(["rev-parse"]).exit(1).persist();
    s.spawner.on(["stash", "push"]).exit(0).persist();
    let st = &s.engine.stash;
    let _ = run(st.push(
        &s.repo,
        &StashPushOptions {
            message: Some("  ".to_owned()),
            ..push_opts()
        },
        &o(),
    ));
    let _ = run(st.push(
        &s.repo,
        &StashPushOptions {
            staged: true,
            ..push_opts()
        },
        &o(),
    ));
    let _ = run(st.push(
        &s.repo,
        &StashPushOptions {
            include_untracked: true,
            ..push_opts()
        },
        &o(),
    ));
    let _ = run(st.push(
        &s.repo,
        &StashPushOptions {
            keep_index: true,
            ..push_opts()
        },
        &o(),
    ));
    let pushes: Vec<Vec<String>> = s
        .argvs()
        .into_iter()
        .filter(|a| a.iter().any(|x| x == "push"))
        .collect();
    assert_eq!(
        pushes,
        vec![
            argv(&["--literal-pathspecs", "stash", "push"]),
            argv(&["--literal-pathspecs", "stash", "push", "--staged"]),
            argv(&["stash", "push", "--include-untracked", "--", ":(top)*"]),
            argv(&["stash", "push", "--keep-index", "--", ":(top)*"]),
        ]
    );
}

#[test]
fn returns_null_when_refs_stash_did_not_move() {
    let s = FakeStack::new();
    s.spawner
        .on(["rev-parse"])
        .stdout(format!("{}\n", s1()))
        .times(2);
    s.spawner
        .on(["stash", "push"])
        .stdout("No local changes to save\n");
    assert_eq!(
        run(s.engine.stash.push(&s.repo, &push_opts(), &o())).unwrap(),
        None
    );
}

#[test]
fn refuses_nul_in_the_message_and_staged_with_untracked_propagates_failures() {
    let s = FakeStack::new();
    let nul = run(s.engine.stash.push(
        &s.repo,
        &StashPushOptions {
            message: Some("a\0b".to_owned()),
            ..push_opts()
        },
        &o(),
    ));
    assert_eq!(code(&nul), "InvalidArgument");
    let both = run(s.engine.stash.push(
        &s.repo,
        &StashPushOptions {
            staged: true,
            include_untracked: true,
            ..push_opts()
        },
        &o(),
    ));
    assert_eq!(code(&both), "InvalidArgument");
    assert!(s.calls().is_empty());
    s.spawner.on(["rev-parse"]).exit(1).persist();
    s.spawner
        .on(["stash", "push"])
        .stderr("error: pathspec 'nope' did not match any file(s) known to git\n")
        .exit(1);
    let missing = run(s.engine.stash.push(
        &s.repo,
        &StashPushOptions {
            paths: specs(&["nope"]),
            ..push_opts()
        },
        &o(),
    ));
    assert_eq!(code(&missing), "NotFound");
}

// silent failures while index.lock exists

#[test]
fn reports_index_locked_only_when_the_lock_file_is_present_and_git_said_nothing() {
    let s = FakeStack::new();
    s.spawner.on(["rev-parse"]).exit(1).persist();
    s.spawner.on(["stash", "push"]).exit(1);
    s.spawner.on(["stash", "apply"]).exit(1);
    s.spawner.on(["stash", "push"]).exit(1);
    s.spawner
        .on(["stash", "push"])
        .stderr("fatal: other\n")
        .exit(1);
    let lock = "/work/my repo/.git/index.lock";
    s.fs.seed([(lock, "")]);
    assert_eq!(
        code(&run(s.engine.stash.push(&s.repo, &push_opts(), &o()))),
        "IndexLocked"
    );
    assert_eq!(
        code(&run(s.engine.stash.apply(
            &s.repo,
            0,
            &StashApplyOptions::default(),
            &o()
        ))),
        "IndexLocked"
    );
    run(s
        .fs
        .remove(Path::new(lock), &RemoveOptions { recursive: false }, &o()))
    .unwrap();
    assert_eq!(
        code(&run(s.engine.stash.push(&s.repo, &push_opts(), &o()))),
        "GitFailed"
    );
    s.fs.seed([(lock, "")]);
    assert_eq!(
        code(&run(s.engine.stash.push(&s.repo, &push_opts(), &o()))),
        "GitFailed"
    );
}

// StashCli apply / pop / drop / store

#[test]
fn builds_the_selector_after_end_of_options() {
    let s = FakeStack::new();
    s.spawner.on(["stash"]).exit(0).persist();
    let st = &s.engine.stash;
    let _ = run(st.apply(
        &s.repo,
        2,
        &StashApplyOptions {
            reinstate_index: true,
        },
        &o(),
    ));
    let _ = run(st.pop(&s.repo, 0, &StashApplyOptions::default(), &o()));
    let _ = run(StashPort::drop(st.as_ref(), &s.repo, 1, &o()));
    let _ = run(st.store(&s.repo, &s2(), "line1\r\nline2", &o()));
    let _ = run(st.store(&s.repo, &s2(), "", &o()));
    assert_eq!(
        s.argvs(),
        vec![
            argv(&[
                "--literal-pathspecs",
                "stash",
                "apply",
                "-q",
                "--index",
                "--end-of-options",
                "stash@{2}"
            ]),
            argv(&[
                "--literal-pathspecs",
                "stash",
                "pop",
                "-q",
                "--end-of-options",
                "stash@{0}"
            ]),
            argv(&[
                "--literal-pathspecs",
                "stash",
                "drop",
                "-q",
                "--end-of-options",
                "stash@{1}"
            ]),
            argv(&[
                "--literal-pathspecs",
                "stash",
                "store",
                "-q",
                "-m",
                "line1 line2",
                "--end-of-options",
                s2().as_str(),
            ]),
            argv(&[
                "--literal-pathspecs",
                "stash",
                "store",
                "-q",
                "--end-of-options",
                s2().as_str()
            ]),
        ]
    );
}

#[test]
fn maps_missing_entries_to_not_found_and_conflicts_to_conflict() {
    let s = FakeStack::new();
    s.spawner
        .on(["stash"])
        .stderr("error: stash@{7} is not a valid reference\n")
        .exit(1);
    s.spawner
        .on(["stash"])
        .stderr("fatal: log for 'stash' only has 3 entries\n")
        .exit(128);
    s.spawner
        .on(["stash"])
        .stdout("CONFLICT (content): Merge conflict in a\n")
        .exit(1);
    s.spawner
        .on(["stash"])
        .stderr("Conflicts in index. Try without --index.\n")
        .exit(1);
    s.spawner
        .on(["stash"])
        .stderr("No stash entries found.\n")
        .exit(1);
    let st = &s.engine.stash;
    let plain = StashApplyOptions::default();
    let codes = [
        code(&run(st.apply(&s.repo, 7, &plain, &o()))),
        code(&run(StashPort::drop(st.as_ref(), &s.repo, 3, &o()))),
        code(&run(st.pop(&s.repo, 0, &plain, &o()))),
        code(&run(st.apply(
            &s.repo,
            0,
            &StashApplyOptions {
                reinstate_index: true,
            },
            &o(),
        ))),
        code(&run(st.apply(&s.repo, 0, &plain, &o()))),
    ];
    assert_eq!(
        codes,
        ["NotFound", "NotFound", "Conflict", "Conflict", "NotFound"]
    );
}

/// Negative, fractional and NaN indices cannot be passed in Rust (`u32`); the NUL message
/// check remains.
#[test]
fn refuses_bad_indices_and_nul_messages_before_spawning() {
    let s = FakeStack::new();
    assert_eq!(
        code(&run(s.engine.stash.store(&s.repo, &s0(), "a\0b", &o()))),
        "InvalidArgument"
    );
    assert!(s.calls().is_empty());
}

// StashCli.applyPaths

#[test]
fn checks_out_the_paths_from_the_stash_commit_then_unstages_them() {
    let s = FakeStack::new();
    on_list(&s, &three());
    s.spawner.on(["checkout"]).exit(0);
    s.spawner.on(["restore"]).exit(0);
    let r = run(s.engine.stash.apply_paths(
        &s.repo,
        1,
        &specs(&["a b"]),
        &StashApplyPathsOptions::default(),
        &o(),
    ));
    assert_eq!(code(&r), "ok");
    assert_eq!(
        s.argvs()[1..].to_vec(),
        vec![
            argv(&[
                "--literal-pathspecs",
                "checkout",
                s1().as_str(),
                "--",
                "a b"
            ]),
            argv(&["--literal-pathspecs", "restore", "--staged", "--", "a b"]),
        ]
    );
}

#[test]
fn keeps_the_index_with_staged_true_and_does_nothing_for_no_paths() {
    let s = FakeStack::new();
    on_list(&s, &three());
    s.spawner.on(["checkout"]).exit(0);
    let staged = StashApplyPathsOptions { staged: true };
    assert_eq!(
        code(&run(s.engine.stash.apply_paths(
            &s.repo,
            0,
            &specs(&["a"]),
            &staged,
            &o()
        ))),
        "ok"
    );
    assert_eq!(
        code(&run(s.engine.stash.apply_paths(
            &s.repo,
            0,
            &[],
            &StashApplyPathsOptions::default(),
            &o()
        ))),
        "ok"
    );
    assert_eq!(s.argvs().len(), 2);
}

#[test]
fn takes_untracked_paths_from_the_third_parent() {
    let s = FakeStack::new();
    on_list(
        &s,
        &[Entry {
            untracked: Some(u()),
            ..e(s0(), "On main: u")
        }],
    );
    s.spawner
        .on(["ls-tree"])
        .stdout("tracked.txt\0dir/inner.txt\0");
    s.spawner.on(["checkout"]).exit(0).times(2);
    s.spawner.on(["restore"]).exit(0);
    let paths = specs(&["tracked.txt", "dir", "new.txt"]);
    assert_eq!(
        code(&run(s.engine.stash.apply_paths(
            &s.repo,
            0,
            &paths,
            &StashApplyPathsOptions::default(),
            &o()
        ))),
        "ok"
    );
    let a = s.argvs();
    assert_eq!(
        a[1],
        argv(&[
            "--literal-pathspecs",
            "ls-tree",
            "-r",
            "-z",
            "--name-only",
            "--full-tree",
            "--end-of-options",
            s0().as_str(),
            "--",
            "tracked.txt",
            "dir",
            "new.txt",
        ])
    );
    assert_eq!(
        a[2],
        argv(&[
            "--literal-pathspecs",
            "checkout",
            s0().as_str(),
            "--",
            "tracked.txt",
            "dir"
        ])
    );
    assert_eq!(
        a[3],
        argv(&[
            "--literal-pathspecs",
            "checkout",
            u().as_str(),
            "--",
            "new.txt"
        ])
    );
    assert_eq!(
        a[4],
        argv(&[
            "--literal-pathspecs",
            "restore",
            "--staged",
            "--",
            "tracked.txt",
            "dir",
            "new.txt"
        ])
    );
}

#[test]
fn does_not_split_magic_pathspecs_not_found_for_a_missing_entry_or_path() {
    let s = FakeStack::new();
    on_list(
        &s,
        &[Entry {
            untracked: Some(u()),
            ..e(s0(), "On main: u")
        }],
    );
    s.spawner
        .on(["checkout"])
        .stderr("error: pathspec 'x' did not match any file(s) known to git\n")
        .exit(1);
    let glob = [Pathspec::with_magic("*.c", PathspecMagic::Glob)];
    let plain = StashApplyPathsOptions::default();
    assert_eq!(
        code(&run(s.engine.stash.apply_paths(
            &s.repo,
            0,
            &glob,
            &plain,
            &o()
        ))),
        "NotFound"
    );
    assert_eq!(
        s.argvs()[1],
        argv(&["checkout", s0().as_str(), "--", ":(glob)*.c"])
    );
    on_list(&s, &[]);
    assert_eq!(
        code(&run(s.engine.stash.apply_paths(
            &s.repo,
            0,
            &specs(&["a"]),
            &plain,
            &o()
        ))),
        "NotFound"
    );
}

// StashCli.rename (template: drop the top, store back)

#[test]
fn drops_entries_0_to_n_and_stores_them_back_oldest_first_with_the_new_message() {
    let s = FakeStack::new();
    on_list(&s, &three());
    s.spawner.on(["stash", "drop"]).exit(0).times(2);
    s.spawner.on(["stash", "store"]).exit(0).times(2);
    let t = three();
    on_list(&s, &[t[0].clone(), e(s1(), "renamed"), t[2].clone()]);
    let renamed = run(s.engine.stash.rename(&s.repo, 1, "renamed", &o())).unwrap();
    assert_eq!(renamed.index, 1);
    assert_eq!(renamed.oid, s1());
    assert_eq!(renamed.message, "renamed");
    assert_eq!(
        s.argvs()[1..5].to_vec(),
        vec![
            argv(&[
                "--literal-pathspecs",
                "stash",
                "drop",
                "-q",
                "--end-of-options",
                "stash@{0}"
            ]),
            argv(&[
                "--literal-pathspecs",
                "stash",
                "drop",
                "-q",
                "--end-of-options",
                "stash@{0}"
            ]),
            argv(&[
                "--literal-pathspecs",
                "stash",
                "store",
                "-q",
                "-m",
                "renamed",
                "--end-of-options",
                s1().as_str()
            ]),
            argv(&[
                "--literal-pathspecs",
                "stash",
                "store",
                "-q",
                "-m",
                "On main: three",
                "--end-of-options",
                s0().as_str(),
            ]),
        ]
    );
}

#[test]
fn refuses_empty_messages_and_missing_entries_without_changing_anything() {
    let s = FakeStack::new();
    assert_eq!(
        code(&run(s.engine.stash.rename(&s.repo, 0, " \n ", &o()))),
        "InvalidArgument"
    );
    on_list(&s, &three());
    assert_eq!(
        code(&run(s.engine.stash.rename(&s.repo, 3, "x", &o()))),
        "NotFound"
    );
    assert_eq!(s.argvs().len(), 1);
}

#[test]
fn stores_dropped_entries_back_when_a_store_fails() {
    let s = FakeStack::new();
    on_list(&s, &three());
    s.spawner.on(["stash", "drop"]).exit(0).times(3);
    s.spawner.on(["stash", "store"]).exit(0);
    s.spawner
        .on(["stash", "store"])
        .stderr("fatal: disk full\n")
        .exit(128);
    s.spawner.on(["stash", "store"]).exit(0).times(2);
    let r = run(s.engine.stash.rename(&s.repo, 2, "x", &o()));
    assert_eq!(code(&r), "GitFailed");
    let stores: Vec<Vec<String>> = s
        .argvs()
        .into_iter()
        .filter(|a| a.get(2).is_some_and(|x| x == "store"))
        .collect();
    let last: Vec<String> = stores.iter().map(|a| a.last().unwrap().clone()).collect();
    assert_eq!(
        last,
        [
            s2().to_string(),
            s1().to_string(),
            s1().to_string(),
            s0().to_string()
        ]
    );
    assert!(stores[2].iter().any(|x| x == "On main: two"));
}

#[test]
fn stores_back_what_was_dropped_when_a_drop_fails_and_logs_failed_restores() {
    let s = FakeStack::new();
    let _g = s.logger.install();
    on_list(&s, &three());
    s.spawner.on(["stash", "drop"]).exit(0);
    s.spawner
        .on(["stash", "drop"])
        .stderr("fatal: cannot lock ref\n")
        .exit(128);
    s.spawner
        .on(["stash", "store"])
        .stderr("fatal: nope\n")
        .exit(128);
    let r = run(s.engine.stash.rename(&s.repo, 2, "x", &o()));
    assert_eq!(code(&r), "GitFailed");
    assert!(!s.logger.find("stash.reorder.restoreFailed").is_empty());
}

#[test]
fn completes_once_started_even_if_the_signal_aborts_in_between() {
    let s = FakeStack::new();
    let opts = CallOptions::default();
    let token = opts.cancel.clone();
    on_list(&s, &three());
    s.spawner
        .on(ArgvMatcher::predicate(move |spec| {
            let is_drop = spec.args.iter().any(|a| a == "drop");
            // The caller gives up while the rewrite runs.
            if is_drop {
                token.cancel();
            }
            is_drop
        }))
        .exit(0);
    s.spawner.on(["stash", "store"]).exit(0);
    on_list(&s, &three());
    let r = run(s.engine.stash.rename(&s.repo, 0, "x", &opts));
    let stores = s
        .argvs()
        .into_iter()
        .filter(|a| a.get(2).is_some_and(|x| x == "store"))
        .count();
    assert_eq!(stores, 1);
    assert_eq!(code(&r), "ok");
}

#[test]
fn honours_a_signal_aborted_before_the_rewrite_starts() {
    let s = FakeStack::new();
    assert_eq!(
        code(&run(s.engine.stash.rename(
            &s.repo,
            0,
            "x",
            &crate::fixtures::cancelled()
        ))),
        "Cancelled"
    );
}

// StashCli.create

#[test]
fn uses_git_stash_create_without_paths() {
    let s = FakeStack::new();
    s.spawner
        .on(["stash", "create"])
        .stdout(format!("{}\n", s0()));
    s.spawner.on(["stash", "create"]).stdout("");
    s.spawner
        .on(["stash", "create"])
        .stderr("You do not have the initial commit yet\n")
        .exit(1);
    assert_eq!(
        run(s.engine.stash.create(&s.repo, None, &o())).unwrap(),
        Some(s0())
    );
    assert_eq!(
        run(s.engine.stash.create(&s.repo, None, &o())).unwrap(),
        None
    );
    assert_eq!(
        code(&run(s.engine.stash.create(&s.repo, None, &o()))),
        "PreconditionFailed"
    );
    assert_eq!(
        s.argvs()[0],
        argv(&["--literal-pathspecs", "stash", "create"])
    );
}

#[test]
fn builds_a_path_limited_stash_with_a_temporary_index_and_removes_it() {
    let s = FakeStack::new();
    s.spawner
        .on(["rev-parse", "-q", "--verify"])
        .stdout(format!("{}\n", oid_a()));
    s.spawner.on(["read-tree"]).exit(0);
    s.spawner.on(["diff-index"]).stdout(format!(
        ":100644 100644 {} {} M\0a b.txt\0:100644 000000 {} {} D\0gone\0",
        oid_b(),
        oid_c(),
        oid_b(),
        "0".repeat(40)
    ));
    s.spawner.on(["update-index"]).exit(0);
    s.spawner
        .on(["write-tree"])
        .stdout(format!("{}\n", oid('4')));
    s.spawner.on(["add", "-u"]).exit(0);
    s.spawner
        .on(["write-tree"])
        .stdout(format!("{}\n", oid('5')));
    s.spawner
        .on(["rev-parse", "--verify"])
        .stdout(format!("{}\n", oid('6')));
    s.spawner.on(["symbolic-ref"]).stdout("main\n");
    s.spawner.on(["log"]).stdout("aaaaaaa subject\n");
    s.spawner
        .on(["commit-tree"])
        .stdout(format!("{}\n", oid('7')));
    s.spawner
        .on(["commit-tree"])
        .stdout(format!("{}\n", oid('8')));
    s.fs.seed([("/work/my repo/.git/HEAD", "ref: refs/heads/main\n")]);
    let paths = specs(&["a b.txt", "gone"]);
    let created = run(s.engine.stash.create(&s.repo, Some(&paths), &o())).unwrap();
    assert_eq!(created, Some(oid('8')));
    s.spawner.verify_all_consumed();
    let a = s.argvs();
    let tmp = s
        .env_of(1)
        .get("GIT_INDEX_FILE")
        .cloned()
        .unwrap_or_default();
    let name = tmp
        .strip_prefix("/work/my repo/.git/gitaverse-stash-")
        .and_then(|rest| rest.strip_suffix("-0.index"))
        .expect("a temporary index under the git directory");
    assert!(name.chars().all(|c| c.is_ascii_digit()) && !name.is_empty());
    assert_eq!(
        a[1],
        argv(&[
            "--literal-pathspecs",
            "read-tree",
            "--end-of-options",
            oid_a().as_str()
        ])
    );
    assert_eq!(
        a[2],
        argv(&[
            "--literal-pathspecs",
            "diff-index",
            "--cached",
            "--raw",
            "-z",
            "--no-renames",
            "--end-of-options",
            oid_a().as_str(),
            "--",
            "a b.txt",
            "gone",
        ])
    );
    assert_eq!(s.env_of(2).get("GIT_INDEX_FILE"), None);
    assert_eq!(
        a[3],
        argv(&["--literal-pathspecs", "update-index", "-z", "--index-info"])
    );
    assert_eq!(
        s.stdin_of(3),
        format!(
            "100644 {}\ta b.txt\u{0}000000 {}\tgone\u{0}",
            oid_c(),
            "0".repeat(40)
        )
    );
    for i in [3, 4, 5, 6] {
        assert_eq!(s.env_of(i).get("GIT_INDEX_FILE"), Some(&tmp), "spawn {i}");
    }
    assert_eq!(
        a[5],
        argv(&["--literal-pathspecs", "add", "-u", "--", "a b.txt", "gone"])
    );
    assert_eq!(
        a[10],
        argv(&[
            "--literal-pathspecs",
            "commit-tree",
            "--no-gpg-sign",
            "-p",
            oid_a().as_str(),
            "-F",
            "-",
            "--end-of-options",
            oid('4').as_str(),
        ])
    );
    assert_eq!(s.stdin_of(10), "index on main: aaaaaaa subject\n");
    assert_eq!(
        a[11],
        argv(&[
            "--literal-pathspecs",
            "commit-tree",
            "--no-gpg-sign",
            "-p",
            oid_a().as_str(),
            "-p",
            oid('7').as_str(),
            "-F",
            "-",
            "--end-of-options",
            oid('5').as_str(),
        ])
    );
    assert_eq!(s.stdin_of(11), "WIP on main: aaaaaaa subject\n");
}

#[test]
fn returns_null_when_the_selected_paths_have_no_changes_labels_a_detached_head() {
    let s = FakeStack::new();
    s.spawner
        .on(["rev-parse", "-q", "--verify"])
        .stdout(format!("{}\n", oid_a()));
    s.spawner.on(["read-tree"]).exit(0);
    s.spawner.on(["diff-index"]).stdout("");
    s.spawner
        .on(["write-tree"])
        .stdout(format!("{}\n", oid('6')))
        .times(2);
    s.spawner.on(["add", "-u"]).exit(0);
    s.spawner
        .on(["rev-parse", "--verify"])
        .stdout(format!("{}\n", oid('6')));
    assert_eq!(
        run(s.engine.stash.create(&s.repo, Some(&specs(&["a"])), &o())).unwrap(),
        None
    );
    assert!(
        !s.argvs()
            .iter()
            .any(|a| a.iter().any(|x| x == "update-index"))
    );
    assert_eq!(
        run(s.engine.stash.create(&s.repo, Some(&[]), &o())).unwrap(),
        None
    );
}

#[test]
fn logs_when_the_temporary_index_cannot_be_removed_and_propagates_step_failures() {
    let s = FakeStack::new();
    let _g = s.logger.install();
    s.spawner
        .on(["rev-parse", "-q", "--verify"])
        .stdout(format!("{}\n", oid_a()));
    s.spawner
        .on(["read-tree"])
        .stderr("fatal: index file corrupt\n")
        .exit(128);
    s.fs.fail_next(FileSystemOp::Remove, gitaverse_kernel::ErrorCode::Io);
    assert_eq!(
        code(&run(s.engine.stash.create(
            &s.repo,
            Some(&specs(&["a"])),
            &o()
        ))),
        "Io"
    );
    assert!(!s.logger.find("stash.create.tmpIndexLeft").is_empty());
}

#[test]
fn refuses_an_unborn_head() {
    let s = FakeStack::new();
    s.spawner.on(["rev-parse"]).exit(1);
    assert_eq!(
        code(&run(s.engine.stash.create(
            &s.repo,
            Some(&specs(&["a"])),
            &o()
        ))),
        "PreconditionFailed"
    );
}

// parseRawChanges

#[test]
fn parses_records_and_rejects_malformed_ones() {
    assert_eq!(parse_raw_changes(b"").unwrap(), vec![]);
    let ok =
        parse_raw_changes(format!(":100644 100755 {} {} M\0x\ny\0", oid_a(), oid_b()).as_bytes())
            .unwrap();
    assert_eq!(
        ok,
        vec![RawChange {
            new_mode: "100755".to_owned(),
            new_oid: oid_b().to_string(),
            path: "x\ny".to_owned(),
        }]
    );
    assert!(parse_raw_changes(b"garbage\0x\0").is_err());
    assert!(
        parse_raw_changes(format!(":100644 100644 {} {} M\0", oid_a(), oid_b()).as_bytes())
            .is_err()
    );
}
