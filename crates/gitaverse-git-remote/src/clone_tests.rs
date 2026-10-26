//! Port of `remote/clone.test.ts`.

use std::path::Path;

use gitaverse_kernel::{ErrorCode, Result};
use gitaverse_ports::{
    CloneFilter, CloneKind, CloneOptions, CloneResult, FileSystemPort, KillMode, NetworkOperation,
    NetworkOptions, Platform, ProgressEvent,
};
use gitaverse_testing::FileSystemOp;

use crate::clone::{
    CLONE_STRATEGIES, clone_kinds, is_local_path, patterns_compile, shallow_since_date,
};
use crate::fixtures::{
    ControllableStack, FakeStack, StackOptions, controllable_stack, drain, expect_err, fake_stack,
    fake_stack_with, o, reason, run, tail, unwrap,
};

const URL: &str = "https://example.com/team/repo.git";

fn strings(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| (*s).to_owned()).collect()
}

fn clone_result(s: &FakeStack, url: &str, dest: &str, opts: &CloneOptions) -> Result<CloneResult> {
    run(s
        .remote
        .clone_repository(url, Path::new(dest), opts, &NetworkOptions::default(), &o())
        .result)
}

fn clone_args_from(opts: &CloneOptions, url: &str) -> (Vec<String>, FakeStack) {
    let s = fake_stack();
    s.fs.seed_dir("/dest");
    s.spawner.on(["clone"]).exit(0);
    s.spawner.on(["sparse-checkout"]).exit(0);
    unwrap(clone_result(&s, url, "/dest/repo", opts));
    let args = s.argvs().into_iter().next().unwrap_or_default();
    (args, s)
}

fn clone_args(opts: &CloneOptions) -> Vec<String> {
    clone_args_from(opts, URL).0
}

fn has(args: &[String], value: &str) -> bool {
    args.iter().any(|a| a == value)
}

#[test]
fn constant_patterns_compile() {
    assert!(patterns_compile());
}

// helpers

#[test]
fn shallow_since_date_renders_utc_in_git_date_syntax() {
    assert_eq!(shallow_since_date(0), "1970-01-01 00:00:00 +0000");
    assert_eq!(
        shallow_since_date(1_700_000_000),
        "2023-11-14 22:13:20 +0000"
    );
}

#[test]
fn is_local_path_tells_paths_from_urls_and_scp_like_addresses() {
    for p in [
        "/srv/r.git",
        "./r",
        "../r",
        "~/r",
        "C:\\r",
        "D:/r",
        "relative/dir",
        "plain",
    ] {
        assert!(is_local_path(p), "{p}");
    }
    for u in [
        "https://h/r",
        "file:///r",
        "git@h:r.git",
        "h:r",
        "ssh://h/r",
    ] {
        assert!(!is_local_path(u), "{u}");
    }
}

#[test]
fn clone_kinds_combines_strategies_and_implies_full() {
    assert_eq!(clone_kinds(&CloneOptions::default()), [CloneKind::Full]);
    assert_eq!(
        clone_kinds(&CloneOptions {
            bare: true,
            ..CloneOptions::default()
        }),
        [CloneKind::Full, CloneKind::Bare]
    );
    assert_eq!(
        clone_kinds(&CloneOptions {
            depth: Some(1),
            filter: Some(CloneFilter::BlobNone),
            sparse_paths: Some(strings(&["src"])),
            ..CloneOptions::default()
        }),
        [CloneKind::Shallow, CloneKind::Partial, CloneKind::Sparse]
    );
    assert_eq!(
        clone_kinds(&CloneOptions {
            since: Some(5),
            ..CloneOptions::default()
        }),
        [CloneKind::Shallow]
    );
    assert_eq!(
        CLONE_STRATEGIES.map(crate::clone::CloneStrategy::kind),
        [
            CloneKind::Bare,
            CloneKind::Shallow,
            CloneKind::Partial,
            CloneKind::Sparse
        ]
    );
}

// clone argv per kind

#[test]
fn full_clone_progress_positional_url_and_destination_cwd_at_the_parent() {
    let (args, s) = clone_args_from(&CloneOptions::default(), URL);
    assert_eq!(
        args,
        strings(&[
            "--literal-pathspecs",
            "clone",
            "--progress",
            "--end-of-options",
            URL,
            "/dest/repo"
        ])
    );
    assert_eq!(s.cwd_of(0).as_deref(), Some("/dest"));
}

#[test]
fn common_options_origin_branch_single_branch_no_tags_no_checkout_submodules() {
    assert_eq!(
        clone_args(&CloneOptions {
            origin: Some("upstream".to_owned()),
            branch: Some("release/1.0".to_owned()),
            single_branch: true,
            no_tags: true,
            no_checkout: true,
            recurse_submodules: true,
            ..CloneOptions::default()
        }),
        strings(&[
            "--literal-pathspecs",
            "clone",
            "--origin=upstream",
            "--branch=release/1.0",
            "--single-branch",
            "--no-tags",
            "--no-checkout",
            "--recurse-submodules",
            "--progress",
            "--end-of-options",
            URL,
            "/dest/repo"
        ])
    );
}

#[test]
fn shallow_depth_since_shallow_submodules() {
    let args = clone_args(&CloneOptions {
        depth: Some(1),
        since: Some(1_700_000_000),
        recurse_submodules: true,
        ..CloneOptions::default()
    });
    assert!(has(&args, "--depth=1"));
    assert!(has(&args, "--shallow-since=2023-11-14 22:13:20 +0000"));
    assert!(has(&args, "--shallow-submodules"));
}

#[test]
fn partial_blobless_treeless_and_blob_size_limit() {
    let filter = |f| CloneOptions {
        filter: Some(f),
        ..CloneOptions::default()
    };
    assert!(has(
        &clone_args(&filter(CloneFilter::BlobNone)),
        "--filter=blob:none"
    ));
    assert!(has(
        &clone_args(&filter(CloneFilter::TreeZero)),
        "--filter=tree:0"
    ));
    assert!(has(
        &clone_args(&filter(CloneFilter::BlobLimit {
            blob_limit_bytes: 1_048_576
        })),
        "--filter=blob:limit=1048576"
    ));
}

#[test]
fn shallow_or_partial_clones_of_local_paths_add_no_local_else_git_ignores_them() {
    let depth = CloneOptions {
        depth: Some(1),
        ..CloneOptions::default()
    };
    let blobless = CloneOptions {
        filter: Some(CloneFilter::BlobNone),
        ..CloneOptions::default()
    };
    assert!(has(&clone_args_from(&depth, "/srv/r.git").0, "--no-local"));
    assert!(has(&clone_args_from(&blobless, "../r.git").0, "--no-local"));
    assert!(!has(
        &clone_args_from(&CloneOptions::default(), "/srv/r.git").0,
        "--no-local"
    ));
    assert!(!has(
        &clone_args_from(&depth, "file:///srv/r.git").0,
        "--no-local"
    ));
}

#[test]
fn sparse_sparse_then_sparse_checkout_set_cone_with_paths_on_stdin_in_the_new_repo() {
    let (args, s) = clone_args_from(
        &CloneOptions {
            sparse_paths: Some(strings(&["/src/", "docs/ünï"])),
            filter: Some(CloneFilter::BlobNone),
            ..CloneOptions::default()
        },
        URL,
    );
    assert!(has(&args, "--sparse"));
    assert_eq!(
        s.argvs()[1],
        strings(&[
            "--literal-pathspecs",
            "sparse-checkout",
            "set",
            "--cone",
            "--stdin"
        ])
    );
    assert_eq!(s.stdin_of(1), "src\ndocs/ünï\n");
    assert_eq!(s.cwd_of(1).as_deref(), Some("/dest/repo"));
}

#[test]
fn bare_clone() {
    assert!(has(
        &clone_args(&CloneOptions {
            bare: true,
            ..CloneOptions::default()
        }),
        "--bare"
    ));
}

#[test]
fn lfs_skip_smudge_sets_git_lfs_skip_smudge_1() {
    let (_, s) = clone_args_from(
        &CloneOptions {
            lfs_skip_smudge: true,
            ..CloneOptions::default()
        },
        URL,
    );
    assert_eq!(
        s.env_of(0).get("GIT_LFS_SKIP_SMUDGE").map(String::as_str),
        Some("1")
    );
}

#[test]
fn returns_the_destination_and_the_kinds() {
    let s = fake_stack();
    s.fs.seed_dir("/dest");
    s.spawner
        .on(["clone"])
        .stderr("Cloning into '/dest/repo'...\nReceiving objects: 100% (3/3), done.\n")
        .exit(0);
    let (events, result) = drain(s.remote.clone_repository(
        URL,
        Path::new("/dest/repo"),
        &CloneOptions {
            depth: Some(2),
            ..CloneOptions::default()
        },
        &NetworkOptions::default(),
        &o(),
    ));
    let r = unwrap(result);
    assert_eq!(r.path.as_str(), "/dest/repo");
    assert_eq!(r.kinds, [CloneKind::Shallow]);
    let kinds: Vec<bool> = events
        .iter()
        .map(|e| matches!(e, ProgressEvent::Progress(_)))
        .collect();
    assert_eq!(kinds, [false, true]);
}

#[test]
fn uses_the_nearest_existing_ancestor_as_cwd_when_parents_are_missing() {
    let s = fake_stack();
    s.fs.seed_dir("/base");
    s.spawner.on(["clone"]).exit(0);
    unwrap(clone_result(
        &s,
        URL,
        "/base/a/b/repo",
        &CloneOptions::default(),
    ));
    assert_eq!(s.cwd_of(0).as_deref(), Some("/base"));
}

// clone validation and rollback

#[test]
fn refuses_invalid_options_and_destinations_without_spawning() {
    let s = fake_stack();
    s.fs.seed([("/busy/file.txt", "x"), ("/afile", "x")]);
    let d = CloneOptions::default;
    let bad: Vec<(&str, &str, CloneOptions)> = vec![
        ("ext::sh -c x", "/d", d()),
        ("https://u:p@h/r.git", "/d", d()),
        (URL, "relative/dir", d()),
        (URL, "/d\nx", d()),
        (
            URL,
            "/d",
            CloneOptions {
                depth: Some(0),
                ..d()
            },
        ),
        (
            URL,
            "/d",
            CloneOptions {
                since: Some(-1),
                ..d()
            },
        ),
        // TS `since: 1.5` and `filter: 'blob:bogus'`: the Rust types rule them out.
        (
            URL,
            "/d",
            CloneOptions {
                filter: Some(CloneFilter::BlobLimit {
                    blob_limit_bytes: 0,
                }),
                ..d()
            },
        ),
        // TS `sparsePaths: []`: a sparse checkout without directories.
        (
            URL,
            "/d",
            CloneOptions {
                sparse_paths: Some(Vec::new()),
                ..d()
            },
        ),
        (
            URL,
            "/d",
            CloneOptions {
                sparse_paths: Some(strings(&["../x"])),
                ..d()
            },
        ),
        (
            URL,
            "/d",
            CloneOptions {
                sparse_paths: Some(strings(&["src"])),
                no_checkout: true,
                ..d()
            },
        ),
        (
            URL,
            "/d",
            CloneOptions {
                bare: true,
                sparse_paths: Some(strings(&["src"])),
                ..d()
            },
        ),
        (
            URL,
            "/d",
            CloneOptions {
                bare: true,
                recurse_submodules: true,
                ..d()
            },
        ),
        (
            URL,
            "/d",
            CloneOptions {
                origin: Some("a b".to_owned()),
                ..d()
            },
        ),
        (
            URL,
            "/d",
            CloneOptions {
                branch: Some("-b".to_owned()),
                ..d()
            },
        ),
    ];
    for (u, dest, opts) in &bad {
        expect_err(clone_result(&s, u, dest, opts), ErrorCode::InvalidArgument);
    }
    let busy = expect_err(
        clone_result(&s, URL, "/busy", &d()),
        ErrorCode::PreconditionFailed,
    );
    assert_eq!(reason(&busy).as_deref(), Some("alreadyExists"));
    expect_err(
        clone_result(&s, URL, "/afile", &d()),
        ErrorCode::PreconditionFailed,
    );
    assert_eq!(s.calls_len(), 0);
}

#[test]
fn sparse_needs_cone_support_unsupported_on_old_git() {
    let s = fake_stack_with(StackOptions {
        version: "2.24.0",
        ..StackOptions::default()
    });
    expect_err(
        clone_result(
            &s,
            URL,
            "/d",
            &CloneOptions {
                sparse_paths: Some(strings(&["src"])),
                ..CloneOptions::default()
            },
        ),
        ErrorCode::Unsupported,
    );
}

fn start_clone(
    s: &ControllableStack,
    dest: &str,
    opts: &CloneOptions,
) -> NetworkOperation<CloneResult> {
    s.remote
        .clone_repository(URL, Path::new(dest), opts, &NetworkOptions::default(), &o())
}

fn exists(s: &ControllableStack, p: &str) -> bool {
    run(s.fs.exists(Path::new(p), &o()))
}

#[test]
fn a_failed_clone_removes_the_destination_it_created() {
    let s = controllable_stack();
    s.fs.seed_dir("/dest");
    let NetworkOperation {
        progress: _progress,
        mut result,
    } = start_clone(&s, "/dest/repo", &CloneOptions::default());
    let proc = s.next_process(&mut result);
    s.fs.seed([("/dest/repo/.git/HEAD", "ref: refs/heads/main\n")]);
    proc.emit_stderr("fatal: Authentication failed for 'https://example.com/team/repo.git/'\n");
    proc.exit(128);
    expect_err(run(result), ErrorCode::AuthFailed);
    assert!(!exists(&s, "/dest/repo"));
    assert!(exists(&s, "/dest"));
}

#[test]
fn a_killed_clone_into_an_existing_empty_directory_empties_it_but_keeps_it() {
    let s = controllable_stack();
    s.fs.seed_dir("/dest/repo");
    let NetworkOperation {
        progress,
        mut result,
    } = start_clone(&s, "/dest/repo", &CloneOptions::default());
    let proc = s.next_process(&mut result);
    assert!(tail(&proc).contains(&"clone".to_owned()));
    s.fs.seed([
        ("/dest/repo/.git/objects/pack/tmp_pack_1", "x"),
        ("/dest/repo/README", "x"),
    ]);
    progress.cancel();
    assert_eq!(run(proc.killed()), KillMode::Tree);
    expect_err(run(result), ErrorCode::Cancelled);
    assert!(exists(&s, "/dest/repo"));
    let left = unwrap(run(s.fs.read_dir(Path::new("/dest/repo"), &o())));
    assert!(left.is_empty());
}

#[test]
fn a_failing_sparse_step_rolls_the_clone_back() {
    let s = controllable_stack();
    s.fs.seed_dir("/dest");
    let NetworkOperation {
        progress: _progress,
        mut result,
    } = start_clone(
        &s,
        "/dest/repo",
        &CloneOptions {
            sparse_paths: Some(strings(&["src"])),
            ..CloneOptions::default()
        },
    );
    let clone_proc = s.next_process(&mut result);
    s.fs.seed([("/dest/repo/.git/HEAD", "x")]);
    clone_proc.exit(0);
    let sparse = s.next_process(&mut result);
    assert!(tail(&sparse).contains(&"sparse-checkout".to_owned()));
    sparse.emit_stderr("fatal: bad\n");
    sparse.exit(128);
    expect_err(run(result), ErrorCode::GitFailed);
    assert!(!exists(&s, "/dest/repo"));
}

#[test]
fn never_removes_a_destination_that_something_else_filled_after_the_check() {
    let s = controllable_stack();
    s.fs.seed_dir("/dest");
    let NetworkOperation {
        progress: _progress,
        mut result,
    } = start_clone(&s, "/dest/repo", &CloneOptions::default());
    let proc = s.next_process(&mut result);
    // A concurrent writer created the directory between our check and git's own.
    s.fs.seed([("/dest/repo/precious.txt", "theirs")]);
    proc.emit_stderr(
        "fatal: destination path '/dest/repo' already exists and is not an empty directory.\n",
    );
    proc.exit(128);
    assert!(run(result).is_err());
    assert!(exists(&s, "/dest/repo/precious.txt"));
}

#[test]
fn a_cleanup_failure_is_logged_the_original_error_returned() {
    let s = fake_stack();
    let _g = s.logger.install();
    s.fs.seed_dir("/dest");
    s.spawner
        .on(["clone"])
        .stderr("fatal: unable to access x: Could not resolve host: h\n")
        .exit(128);
    s.fs.fail_next(FileSystemOp::Remove, ErrorCode::Io);
    expect_err(
        clone_result(&s, URL, "/dest/repo", &CloneOptions::default()),
        ErrorCode::Io,
    );
    assert!(!s.logger.find("remote.clone.cleanupFailed").is_empty());
}

#[test]
fn a_stat_failure_on_the_destination_is_returned() {
    let s = fake_stack();
    s.fs.fail_next(FileSystemOp::Stat, ErrorCode::Io);
    expect_err(
        clone_result(&s, URL, "/dest/repo", &CloneOptions::default()),
        ErrorCode::Io,
    );
    let s2 = fake_stack();
    s2.fs.seed_dir("/dest/repo");
    s2.fs.fail_next(FileSystemOp::ReadDir, ErrorCode::Io);
    expect_err(
        clone_result(&s2, URL, "/dest/repo", &CloneOptions::default()),
        ErrorCode::Io,
    );
}

#[test]
fn windows_destinations() {
    let s = fake_stack_with(StackOptions::platform(Platform::Win32));
    s.fs.seed_dir("C:\\dest");
    s.spawner.on(["clone"]).exit(0);
    assert_eq!(
        unwrap(clone_result(
            &s,
            URL,
            "C:\\dest\\repo",
            &CloneOptions::default()
        ))
        .path
        .as_str(),
        "C:\\dest\\repo"
    );
    assert_eq!(s.cwd_of(0).as_deref(), Some("C:\\dest"));
    expect_err(
        clone_result(&s, URL, "/posix/abs", &CloneOptions::default()),
        ErrorCode::InvalidArgument,
    );
}
