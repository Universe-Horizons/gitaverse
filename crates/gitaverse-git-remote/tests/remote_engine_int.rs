//! Integration tests (ADR-0003 layer I; port of `remote/remote-engine.int.test.ts`) of the
//! remote engine against real git: local bare remotes over paths and file:// URLs, a local
//! `git daemon`, clone variants, push rejections, kill-class cancellation (a slowed-down
//! upload-pack), the stall watchdog and the lock policy. Every test builds its own isolated
//! environment and engine.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "test code: failures are assertions"
)]

mod support;

use std::path::{Path, PathBuf};
use std::time::Duration;

use async_io::Timer;
use futures_lite::future::{or, pending};
use gitaverse_git_fixtures::{
    BranchOptions, CommitOptions, IsolatedGitEnv, IsolatedGitEnvOptions, RemoteOptions, Repo,
    RepoFixture, TagOptions,
};
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{
    CloneFilter, CloneKind, CloneOptions, FetchOptions, FetchRemotes, LfsStatus, LsRemoteOptions,
    NetworkOperation, NetworkOptions, ProgressEvent, ProgressPhase, ProgressSource, PushOptions,
    RefChangeKind, RemoteAddOptions, RemoteSetUrlOptions, StallTimeout,
};
use support::servers::start_git_daemon;
use support::{
    IntStack, drain, expect_err, git_ok, git_text, info_of, info_of_clone, int_stack,
    int_stack_with, make_executable, o, origin_of, parent_of, reason, run, sibling, unwrap,
};

fn files(n: usize, salt: &str) -> CommitOptions {
    let mut o = CommitOptions::default();
    for i in 0..n {
        o = o.file(format!("dir{}/f{i}.txt", i % 3), format!("{salt} {i}\n"));
    }
    o
}

/// A repository with three commits, a feature branch and a tag, pushed to a bare `origin`.
fn upstream(env: &IsolatedGitEnv) -> Repo {
    RepoFixture::in_env(env)
        .commit("a", files(12, "one").file("README.md", "a\n"))
        .commit(
            "b",
            CommitOptions::with_files([
                ("src/main.ts", "export {};\n"),
                ("docs/guide.md", "guide\n"),
            ]),
        )
        .branch("feature", BranchOptions::at("b"))
        .commit(
            "c",
            CommitOptions::with_files([("ünïcødé dir/fïlé.txt", "x\r\ny\r\n")]),
        )
        .tag("v1", TagOptions::at("b").message("release"))
        .remote("origin", RemoteOptions::default())
        .build()
        .expect("upstream")
}

fn file_url(path: &str) -> String {
    format!("file://{path}")
}

fn names(list: &[&str]) -> FetchOptions {
    FetchOptions {
        remotes: FetchRemotes::Names(list.iter().map(|s| (*s).to_owned()).collect()),
        ..FetchOptions::default()
    }
}

fn push_opts(remote: &str, refspecs: &[&str]) -> PushOptions {
    PushOptions {
        remote: remote.to_owned(),
        refspecs: refspecs.iter().map(|s| (*s).to_owned()).collect(),
        ..PushOptions::default()
    }
}

fn net() -> NetworkOptions {
    NetworkOptions::default()
}

fn clone_op(
    s: &IntStack,
    url: &str,
    dest: &Path,
    opts: &CloneOptions,
) -> NetworkOperation<gitaverse_ports::CloneResult> {
    s.remote.clone_repository(url, dest, opts, &net(), &o())
}

fn temp_in(repo: &Repo, prefix: &str) -> PathBuf {
    tempfile::Builder::new()
        .prefix(prefix)
        .tempdir_in(parent_of(repo))
        .unwrap()
        .keep()
}

// clone variants

#[test]
fn full_clone_over_a_path_unicode_spaces_and_crlf_content_survive() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = upstream(&env);
    let dest = parent_of(&repo).join("with space").join("ünï clone");
    let (events, result) = drain(clone_op(
        &stack,
        &origin_of(&repo),
        &dest,
        &CloneOptions::default(),
    ));
    let r = unwrap(result);
    assert_eq!(Path::new(r.path.as_str()), dest);
    assert_eq!(r.kinds, [CloneKind::Full]);
    assert_eq!(
        git_text(&repo, &["rev-parse", "HEAD"], Some(&dest)),
        repo.oid("c")
    );
    assert!(
        git_text(
            &repo,
            &["-c", "core.quotepath=false", "ls-files"],
            Some(&dest)
        )
        .contains("ünïcødé dir/fïlé.txt")
    );
    assert_eq!(
        std::fs::read_to_string(dest.join("ünïcødé dir").join("fïlé.txt")).unwrap(),
        "x\r\ny\r\n"
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, ProgressEvent::Message(_)))
    );
}

#[test]
fn streams_real_progress_over_the_file_transport() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = upstream(&env);
    let (events, result) = drain(clone_op(
        &stack,
        &file_url(&origin_of(&repo)),
        &sibling(&repo, "-p"),
        &CloneOptions::default(),
    ));
    unwrap(result);
    assert!(
        events.iter().any(
            |e| matches!(e, ProgressEvent::Progress(u) if u.phase == ProgressPhase::Receiving)
        )
    );
    assert!(
        events
            .iter()
            .any(|e| matches!(e, ProgressEvent::Progress(u) if u.source == ProgressSource::Remote))
    );
}

#[test]
fn shallow_by_depth_over_file_and_over_a_local_path_no_local() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = upstream(&env);
    for url in [file_url(&origin_of(&repo)), origin_of(&repo)] {
        let dest = temp_in(&repo, "shallow-");
        let r = unwrap(run(clone_op(
            &stack,
            &url,
            &dest,
            &CloneOptions {
                depth: Some(1),
                ..CloneOptions::default()
            },
        )
        .result));
        assert_eq!(r.kinds, [CloneKind::Shallow]);
        assert_eq!(
            git_text(
                &repo,
                &["rev-parse", "--is-shallow-repository"],
                Some(&dest)
            ),
            "true"
        );
        assert_eq!(
            git_text(&repo, &["rev-list", "--count", "HEAD"], Some(&dest)),
            "1"
        );
    }
}

#[test]
fn shallow_since_a_date() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = upstream(&env);
    let b_time: i64 = git_text(&repo, &["log", "-1", "--format=%ct", repo.oid("b")], None)
        .parse()
        .unwrap();
    let dest = sibling(&repo, "-since");
    unwrap(run(clone_op(
        &stack,
        &file_url(&origin_of(&repo)),
        &dest,
        &CloneOptions {
            since: Some(b_time),
            single_branch: true,
            ..CloneOptions::default()
        },
    )
    .result));
    assert_eq!(
        git_text(&repo, &["rev-list", "--count", "HEAD"], Some(&dest)),
        "2"
    );
}

#[test]
fn partial_clones_blobless_treeless_and_blob_size_limit() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = upstream(&env);
    let origin = PathBuf::from(origin_of(&repo));
    git_ok(
        &repo,
        &["config", "uploadpack.allowFilter", "true"],
        Some(&origin),
    );
    for (filter, spec) in [
        (CloneFilter::BlobNone, "blob:none"),
        (CloneFilter::TreeZero, "tree:0"),
        (
            CloneFilter::BlobLimit {
                blob_limit_bytes: 1024,
            },
            "blob:limit=1024",
        ),
    ] {
        let dest = temp_in(&repo, "partial-");
        let r = unwrap(run(clone_op(
            &stack,
            &file_url(&origin_of(&repo)),
            &dest,
            &CloneOptions {
                filter: Some(filter),
                ..CloneOptions::default()
            },
        )
        .result));
        assert_eq!(r.kinds, [CloneKind::Partial]);
        assert_eq!(
            git_text(
                &repo,
                &["config", "remote.origin.partialclonefilter"],
                Some(&dest)
            ),
            spec
        );
        assert_eq!(
            git_text(&repo, &["config", "remote.origin.promisor"], Some(&dest)),
            "true"
        );
    }
}

#[test]
fn sparse_cone_clone_checks_out_only_the_chosen_directories_blobless() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = upstream(&env);
    let origin = PathBuf::from(origin_of(&repo));
    git_ok(
        &repo,
        &["config", "uploadpack.allowFilter", "true"],
        Some(&origin),
    );
    let dest = sibling(&repo, "-sparse");
    let r = unwrap(run(clone_op(
        &stack,
        &file_url(&origin_of(&repo)),
        &dest,
        &CloneOptions {
            sparse_paths: Some(vec!["src".to_owned(), "/ünïcødé dir/".to_owned()]),
            filter: Some(CloneFilter::BlobNone),
            ..CloneOptions::default()
        },
    )
    .result));
    assert_eq!(r.kinds, [CloneKind::Partial, CloneKind::Sparse]);
    assert!(dest.join("src").join("main.ts").exists());
    assert!(dest.join("ünïcødé dir").join("fïlé.txt").exists());
    assert!(dest.join("README.md").exists());
    assert!(!dest.join("docs").exists());
    assert!(!dest.join("dir0").exists());
    assert_eq!(
        git_text(
            &repo,
            &["-c", "core.quotepath=false", "sparse-checkout", "list"],
            Some(&dest)
        )
        .split('\n')
        .collect::<Vec<_>>(),
        ["src", "ünïcødé dir"]
    );
}

#[test]
fn single_branch_named_branch_custom_origin_no_tags_no_checkout() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = upstream(&env);
    let dest = sibling(&repo, "-opts");
    unwrap(run(clone_op(
        &stack,
        &origin_of(&repo),
        &dest,
        &CloneOptions {
            branch: Some("feature".to_owned()),
            single_branch: true,
            origin: Some("upstream".to_owned()),
            no_tags: true,
            no_checkout: true,
            ..CloneOptions::default()
        },
    )
    .result));
    assert_eq!(
        git_text(&repo, &["for-each-ref", "--format=%(refname)"], Some(&dest)),
        "refs/heads/feature\nrefs/remotes/upstream/feature"
    );
    assert!(!dest.join("README.md").exists());
}

#[test]
fn bare_clone() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = upstream(&env);
    let dest = sibling(&repo, "-bare.git");
    assert_eq!(
        unwrap(run(clone_op(
            &stack,
            &origin_of(&repo),
            &dest,
            &CloneOptions {
                bare: true,
                ..CloneOptions::default()
            },
        )
        .result))
        .kinds,
        [CloneKind::Full, CloneKind::Bare]
    );
    assert_eq!(
        git_text(&repo, &["rev-parse", "--is-bare-repository"], Some(&dest)),
        "true"
    );
}

#[test]
fn recurses_into_submodules() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let sub = RepoFixture::in_env(&env)
        .commit("s", CommitOptions::with_files([("lib.txt", "lib\n")]))
        .remote("origin", RemoteOptions::default())
        .build()
        .unwrap();
    let super_repo = RepoFixture::in_env(&env)
        .commit("root", CommitOptions::with_files([("a.txt", "a\n")]))
        .exec(["submodule", "add", "-q", &origin_of(&sub), "vendor/lib"])
        .exec(["commit", "-q", "-m", "add submodule"])
        .remote("origin", RemoteOptions::default())
        .build()
        .unwrap();
    let dest = sibling(&super_repo, "-recursive");
    unwrap(run(clone_op(
        &stack,
        &origin_of(&super_repo),
        &dest,
        &CloneOptions {
            recurse_submodules: true,
            ..CloneOptions::default()
        },
    )
    .result));
    assert!(dest.join("vendor").join("lib").join("lib.txt").exists());
}

#[test]
fn clone_into_an_existing_empty_directory_a_missing_source_fails_and_leaves_nothing() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = upstream(&env);
    let empty = temp_in(&repo, "empty-");
    unwrap(run(clone_op(
        &stack,
        &origin_of(&repo),
        &empty,
        &CloneOptions::default(),
    )
    .result));
    let missing = parent_of(&repo).join("nowhere.git");
    let missing = missing.to_string_lossy().into_owned();
    let dest = sibling(&repo, "-fail");
    expect_err(
        run(clone_op(&stack, &missing, &dest, &CloneOptions::default()).result),
        ErrorCode::NotFound,
    );
    assert!(!dest.exists());
    let empty2 = temp_in(&repo, "empty2-");
    expect_err(
        run(clone_op(&stack, &missing, &empty2, &CloneOptions::default()).result),
        ErrorCode::NotFound,
    );
    assert_eq!(std::fs::read_dir(&empty2).unwrap().count(), 0);
}

#[test]
fn lfs_skip_smudge_clones_normally_without_git_lfs_installed() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = upstream(&env);
    unwrap(run(clone_op(
        &stack,
        &origin_of(&repo),
        &sibling(&repo, "-lfs"),
        &CloneOptions {
            lfs_skip_smudge: true,
            ..CloneOptions::default()
        },
    )
    .result));
}

// SSH login URLs

#[test]
fn adds_a_remote_with_an_ssh_login_name_and_custom_port_and_reads_it_back_unredacted() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = upstream(&env);
    let info = info_of(&repo, "ssh-login");
    let url = "ssh://git@scm.example.test:7999/prj/app.git";
    unwrap(run(stack.remote.add(
        &info,
        &RemoteAddOptions {
            name: "dc".to_owned(),
            url: url.to_owned(),
            no_tags: false,
        },
        &o(),
    )));
    let listed = unwrap(run(stack.remote.list(&info, &o())));
    let dc = listed.iter().find(|r| r.name == "dc").expect("dc");
    assert_eq!(dc.fetch_url.as_deref(), Some(url));
    assert_eq!(
        git_text(&repo, &["config", "--get", "remote.dc.url"], None),
        url
    );
    expect_err(
        run(stack.remote.add(
            &info,
            &RemoteAddOptions {
                name: "dc2".to_owned(),
                url: "ssh://git:pw@scm.example.test/x.git".to_owned(),
                no_tags: false,
            },
            &o(),
        )),
        ErrorCode::InvalidArgument,
    );
}

// fetch

fn fetch(
    stack: &IntStack,
    info: &gitaverse_domain::RepositoryInfo,
    opts: &FetchOptions,
) -> gitaverse_kernel::Result<gitaverse_ports::FetchResult> {
    run(stack.remote.fetch(info, opts, &net(), &o()).result)
}

#[test]
fn fetches_several_remotes_all_remotes_explicit_refspecs_and_deepens_a_shallow_clone() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = upstream(&env);
    let info = info_of(&repo, "fetch-multi");
    unwrap(run(stack.remote.add(
        &info,
        &RemoteAddOptions {
            name: "mirror".to_owned(),
            url: origin_of(&repo),
            no_tags: false,
        },
        &o(),
    )));
    let multi = unwrap(fetch(&stack, &info, &names(&["origin", "mirror"])));
    assert_eq!(
        multi
            .updates
            .iter()
            .map(|u| u.ref_name.as_str())
            .collect::<Vec<_>>(),
        ["refs/remotes/mirror/feature", "refs/remotes/mirror/main"]
    );
    assert!(
        unwrap(fetch(
            &stack,
            &info,
            &FetchOptions {
                remotes: FetchRemotes::All,
                ..FetchOptions::default()
            }
        ))
        .updates
        .is_empty()
    );
    let custom = unwrap(fetch(
        &stack,
        &info,
        &FetchOptions {
            refspecs: vec!["+refs/heads/*:refs/custom/*".to_owned()],
            ..names(&["origin"])
        },
    ));
    assert_eq!(
        custom
            .updates
            .iter()
            .map(|u| u.ref_name.as_str())
            .collect::<Vec<_>>(),
        ["refs/custom/feature", "refs/custom/main"]
    );

    let dest = sibling(&repo, "-deepen");
    unwrap(run(clone_op(
        &stack,
        &file_url(&origin_of(&repo)),
        &dest,
        &CloneOptions {
            depth: Some(1),
            ..CloneOptions::default()
        },
    )
    .result));
    let shallow = info_of_clone(&dest, &repo, "deepen");
    unwrap(fetch(
        &stack,
        &shallow,
        &FetchOptions {
            depth: Some(2),
            ..names(&["origin"])
        },
    ));
    assert_eq!(
        git_text(&repo, &["rev-list", "--count", "HEAD"], Some(&dest)),
        "2"
    );
    unwrap(fetch(
        &stack,
        &shallow,
        &FetchOptions {
            unshallow: true,
            ..names(&["origin"])
        },
    ));
    assert_eq!(
        git_text(
            &repo,
            &["rev-parse", "--is-shallow-repository"],
            Some(&dest)
        ),
        "false"
    );
}

#[test]
fn a_fetch_never_creates_the_remote_head_and_never_reports_a_symbolic_ref() {
    // git 2.48+ would create `refs/remotes/origin/HEAD` (followRemoteHEAD=create); the engine
    // pins `never`, so every git version reports the same changes.
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = upstream(&env);
    let info = info_of(&repo, "remote-head");
    let has_head = || {
        !git_text(
            &repo,
            &[
                "for-each-ref",
                "--format=%(refname)",
                "refs/remotes/origin/HEAD",
            ],
            None,
        )
        .is_empty()
    };
    git_ok(
        &repo,
        &["update-ref", "-d", "refs/remotes/origin/HEAD"],
        None,
    );
    git_ok(
        &repo,
        &["update-ref", "refs/remotes/origin/main", "HEAD~1"],
        None,
    );
    let named = unwrap(fetch(&stack, &info, &names(&["origin"])));
    assert_eq!(
        named
            .updates
            .iter()
            .map(|u| (u.ref_name.as_str(), u.kind))
            .collect::<Vec<_>>(),
        [("refs/remotes/origin/main", RefChangeKind::Updated)]
    );
    assert!(!has_head());
    let all = unwrap(fetch(
        &stack,
        &info,
        &FetchOptions {
            remotes: FetchRemotes::All,
            ..FetchOptions::default()
        },
    ));
    assert!(all.updates.is_empty());
    assert!(!has_head());
    // An existing symbolic ref (a clone's) moves with its target: only the target is reported.
    git_ok(
        &repo,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
        None,
    );
    git_ok(
        &repo,
        &["update-ref", "refs/remotes/origin/main", "HEAD~1"],
        None,
    );
    let moved = unwrap(fetch(&stack, &info, &names(&["origin"])));
    assert_eq!(
        moved
            .updates
            .iter()
            .map(|u| (u.ref_name.as_str(), u.kind))
            .collect::<Vec<_>>(),
        [("refs/remotes/origin/main", RefChangeKind::Updated)]
    );
    assert_eq!(
        git_text(&repo, &["symbolic-ref", "refs/remotes/origin/HEAD"], None),
        "refs/remotes/origin/main"
    );
}

#[test]
fn prune_tags_removes_local_tags_that_are_gone_upstream() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = upstream(&env);
    let info = info_of(&repo, "prune-tags");
    git_ok(&repo, &["push", "-q", "origin", ":refs/tags/v1"], None);
    let r = unwrap(fetch(
        &stack,
        &info,
        &FetchOptions {
            prune_tags: true,
            ..names(&["origin"])
        },
    ));
    assert_eq!(
        r.updates
            .iter()
            .map(|u| (u.ref_name.as_str(), u.kind))
            .collect::<Vec<_>>(),
        [("refs/tags/v1", RefChangeKind::Deleted)]
    );
}

#[test]
fn unknown_remote_and_missing_repository_are_not_found() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = upstream(&env);
    let info = info_of(&repo, "fetch-missing");
    expect_err(fetch(&stack, &info, &names(&["nope"])), ErrorCode::NotFound);
    let gone = parent_of(&repo).join("gone.git");
    unwrap(run(stack.remote.set_url(
        &info,
        "origin",
        &gone.to_string_lossy(),
        &RemoteSetUrlOptions::default(),
        &o(),
    )));
    expect_err(
        fetch(&stack, &info, &names(&["origin"])),
        ErrorCode::NotFound,
    );
}

#[test]
fn closes_cat_file_pools_first_only_under_the_configured_policy() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = upstream(&env);
    let info = info_of(&repo, "pools");
    unwrap(fetch(&stack, &info, &names(&["origin"])));
    assert!(!stack.pools.disposed().contains(&"pools".to_owned()));
    let always = int_stack_with(&env, |d| {
        d.pool_disposal = gitaverse_git_remote::PoolDisposalPolicy::Always;
    });
    unwrap(fetch(&always, &info, &names(&["origin"])));
    assert_eq!(always.pools.disposed(), ["pools"]);
}

// push

fn push(
    stack: &IntStack,
    info: &gitaverse_domain::RepositoryInfo,
    opts: &PushOptions,
) -> gitaverse_kernel::Result<gitaverse_ports::PushResult> {
    run(stack.remote.push(info, opts, &net(), &o()).result)
}

fn rejected(e: &gitaverse_kernel::AppError) -> Vec<String> {
    match e.details().get("rejected") {
        Some(gitaverse_kernel::DetailValue::List(items)) => items
            .iter()
            .filter_map(|i| i.as_str().map(str::to_owned))
            .collect(),
        _ => Vec::new(),
    }
}

fn partial(e: &gitaverse_kernel::AppError) -> Option<bool> {
    e.details()
        .get("partial")
        .and_then(gitaverse_kernel::DetailValue::as_bool)
}

#[test]
fn a_pre_receive_hook_rejection_is_hook_rejected_with_per_ref_details() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = upstream(&env);
    let hook = PathBuf::from(origin_of(&repo))
        .join("hooks")
        .join("pre-receive");
    std::fs::write(
        &hook,
        "#!/bin/sh\necho \"policy: no pushes today\" >&2\nexit 1\n",
    )
    .unwrap();
    make_executable(&hook);
    git_ok(&repo, &["commit", "-q", "--allow-empty", "-m", "new"], None);
    let e = expect_err(
        push(
            &stack,
            &info_of(&repo, "hook"),
            &push_opts("origin", &["main"]),
        ),
        ErrorCode::HookRejected,
    );
    assert_eq!(rejected(&e), ["refs/heads/main"]);
}

#[test]
fn atomic_pushes_all_or_nothing_non_atomic_pushes_the_accepted_refs_partial() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = upstream(&env);
    let info = info_of(&repo, "atomic");
    let other = sibling(&repo, "-o");
    git_ok(
        &repo,
        &["clone", "-q", &origin_of(&repo), &other.to_string_lossy()],
        Some(&parent_of(&repo)),
    );
    git_ok(
        &repo,
        &["commit", "-q", "--allow-empty", "-m", "theirs"],
        Some(&other),
    );
    git_ok(&repo, &["push", "-q", "origin", "main"], Some(&other));
    git_ok(
        &repo,
        &["commit", "-q", "--allow-empty", "-m", "ours"],
        None,
    );
    git_ok(&repo, &["branch", "topic"], None);
    let atomic = expect_err(
        push(
            &stack,
            &info,
            &PushOptions {
                atomic: true,
                ..push_opts("origin", &["main", "topic"])
            },
        ),
        ErrorCode::NonFastForward,
    );
    assert_eq!(partial(&atomic), Some(false));
    assert_eq!(
        git_text(&repo, &["ls-remote", "origin", "refs/heads/topic"], None),
        ""
    );
    let part = expect_err(
        push(&stack, &info, &push_opts("origin", &["main", "topic"])),
        ErrorCode::NonFastForward,
    );
    assert_eq!(partial(&part), Some(true));
    assert!(
        git_text(&repo, &["ls-remote", "origin", "refs/heads/topic"], None).contains(&git_text(
            &repo,
            &["rev-parse", "topic"],
            None
        ))
    );
}

#[test]
fn follow_tags_pushes_annotated_tags_reachable_from_the_pushed_commits() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = upstream(&env);
    git_ok(
        &repo,
        &["commit", "-q", "--allow-empty", "-m", "next"],
        None,
    );
    git_ok(&repo, &["tag", "-a", "-m", "two", "v2"], None);
    let r = unwrap(push(
        &stack,
        &info_of(&repo, "follow"),
        &PushOptions {
            follow_tags: true,
            ..push_opts("origin", &["main"])
        },
    ));
    let mut dsts: Vec<&str> = r.updates.iter().map(|u| u.dst.as_str()).collect();
    dsts.sort_unstable();
    assert_eq!(dsts, ["refs/heads/main", "refs/tags/v2"]);
}

#[test]
fn a_push_to_an_unknown_remote_is_not_found_nonexistent_local_refspec_is_git_failed() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = upstream(&env);
    let info = info_of(&repo, "push-errors");
    expect_err(
        push(&stack, &info, &push_opts("nope", &["main"])),
        ErrorCode::NotFound,
    );
    expect_err(
        push(&stack, &info, &push_opts("origin", &["no-such-branch"])),
        ErrorCode::GitFailed,
    );
}

// lsRemote and lfsStatus

#[test]
fn ls_remote_with_patterns_lfs_status_of_a_repository_using_lfs_attributes() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = upstream(&env);
    let info = info_of(&repo, "ls");
    let r = unwrap(run(stack.remote.ls_remote(
        Some(&info),
        "origin",
        &LsRemoteOptions {
            patterns: vec!["refs/tags/v*".to_owned()],
            ..LsRemoteOptions::default()
        },
        &net(),
        &o(),
    )));
    assert_eq!(
        r.refs.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(),
        ["refs/tags/v1"]
    );
    // `installed` reads the `filter.lfs.*` config the stack's git sees. The stack does not pass
    // the isolated env's GIT_CONFIG_NOSYSTEM on, so a host with git-lfs set up system-wide (as
    // GitHub's runners are) supplies it; the expectation follows that config.
    let lfs_config = |scope: &[&str]| {
        let mut args = vec!["config"];
        args.extend_from_slice(scope);
        args.extend(["--show-origin", "--get-regexp", r"^filter\.lfs\."]);
        env.run(repo.path(), &args)
    };
    let (seen, system) = (lfs_config(&[]), lfs_config(&["--system"]));
    assert_eq!(
        unwrap(run(stack.remote.lfs_status(&info, &o()))),
        LfsStatus {
            installed: seen.code == 0 || system.code == 0,
            ..LfsStatus::default()
        },
        "filter.lfs config: {}{}",
        String::from_utf8_lossy(&seen.stdout),
        String::from_utf8_lossy(&system.stdout)
    );
    repo.write_file(
        ".gitattributes",
        "*.psd filter=lfs diff=lfs merge=lfs -text\n",
    )
    .unwrap();
    git_ok(
        &repo,
        &["config", "filter.lfs.process", "git-lfs filter-process"],
        None,
    );
    assert_eq!(
        unwrap(run(stack.remote.lfs_status(&info, &o()))),
        LfsStatus {
            installed: true,
            tracked: true,
            patterns: vec!["*.psd".to_owned()],
        }
    );
}

// git daemon (git:// on 127.0.0.1)

#[test]
fn ls_remote_clone_and_fetch_over_the_git_protocol() {
    let env = IsolatedGitEnv::new();
    let stack = int_stack(&env);
    let repo = upstream(&env);
    let origin = PathBuf::from(origin_of(&repo));
    let daemon = start_git_daemon(env.git_program(), origin.parent().unwrap(), env.env());
    let url = format!(
        "{}/{}",
        daemon.url,
        origin.file_name().unwrap().to_string_lossy()
    );
    let listed = unwrap(run(stack.remote.ls_remote(
        None,
        &url,
        &LsRemoteOptions::default(),
        &net(),
        &o(),
    )));
    assert_eq!(
        listed
            .refs
            .iter()
            .find(|r| r.name == "refs/heads/main")
            .map(|r| r.oid.as_str()),
        Some(repo.oid("c"))
    );
    let dest = sibling(&repo, "-daemon");
    let (events, result) = drain(clone_op(
        &stack,
        &url,
        &dest,
        &CloneOptions {
            depth: Some(1),
            ..CloneOptions::default()
        },
    ));
    unwrap(result);
    assert!(!events.is_empty());
    let info = info_of_clone(&dest, &repo, "daemon");
    unwrap(fetch(
        &stack,
        &info,
        &FetchOptions {
            unshallow: true,
            ..names(&["origin"])
        },
    ));
    assert_eq!(
        git_text(&repo, &["rev-list", "--count", "HEAD"], Some(&dest)),
        "3"
    );
    expect_err(
        run(stack.remote.ls_remote(
            None,
            &format!("{}/missing.git", daemon.url),
            &LsRemoteOptions::default(),
            &net(),
            &o(),
        )),
        ErrorCode::NotFound,
    );
}

// kill-class cancellation, watchdog and lock policy

struct Slow {
    env: IsolatedGitEnv,
    stack: IntStack,
    _hook_dir: tempfile::TempDir,
}

fn slow() -> Slow {
    slow_with(|_| {})
}

fn slow_with(edit: impl FnOnce(&mut gitaverse_git_remote::GitCliRemoteEngineDeps)) -> Slow {
    let hook_dir = tempfile::Builder::new()
        .prefix("ga-slow-hook-")
        .tempdir()
        .unwrap();
    let hook = hook_dir.path().join("slow-pack-objects.sh");
    std::fs::write(&hook, "#!/bin/sh\nsleep 3\nexec \"$@\"\n").unwrap();
    make_executable(&hook);
    // uploadpack.packObjectsHook is honoured only from protected (global) configuration.
    let env = IsolatedGitEnv::with_options(IsolatedGitEnvOptions {
        extra_config: vec![(
            "uploadpack.packObjectsHook".to_owned(),
            hook.to_string_lossy().into_owned(),
        )],
        ..IsolatedGitEnvOptions::default()
    });
    let stack = int_stack_with(&env, edit);
    Slow {
        env,
        stack,
        _hook_dir: hook_dir,
    }
}

fn slow_repo(env: &IsolatedGitEnv) -> Repo {
    let repo = RepoFixture::in_env(env)
        .commit("a", files(30, "one"))
        .remote("origin", RemoteOptions::default())
        .build()
        .unwrap();
    let other = sibling(&repo, "-other");
    git_ok(
        &repo,
        &[
            "clone",
            "-q",
            "--no-local",
            &origin_of(&repo),
            &other.to_string_lossy(),
        ],
        Some(&parent_of(&repo)),
    );
    git_ok(
        &repo,
        &["commit", "-q", "--allow-empty", "-m", "more"],
        Some(&other),
    );
    git_ok(&repo, &["push", "-q", "origin", "main"], Some(&other));
    repo
}

/// Awaits the operation's result, cancelling its progress stream after `after` (TS
/// `setTimeout(() => op.cancel(), 300)`); `before_cancel` runs just before the cancellation.
fn cancel_after<R: Send + 'static>(
    op: NetworkOperation<R>,
    after: Duration,
    before_cancel: impl FnOnce(),
) -> gitaverse_kernel::Result<R> {
    let NetworkOperation { progress, result } = op;
    run(or(result, async move {
        Timer::after(after).await;
        before_cancel();
        progress.cancel();
        pending().await
    }))
}

#[test]
fn a_fetch_killed_mid_transfer_leaves_a_valid_repository_and_the_next_fetch_succeeds() {
    let s = slow();
    let repo = slow_repo(&s.env);
    let info = info_of(&repo, "kill-fetch");
    let before = git_text(&repo, &["for-each-ref"], None);
    let network = NetworkOptions {
        stall_timeout: StallTimeout::After(Duration::from_secs(60)),
        ..net()
    };
    let op = s
        .stack
        .remote
        .fetch(&info, &names(&["origin"]), &network, &o());
    expect_err(
        cancel_after(op, Duration::from_millis(300), || {}),
        ErrorCode::Cancelled,
    );
    assert_eq!(git_text(&repo, &["for-each-ref"], None), before);
    git_ok(&repo, &["fsck", "--no-progress"], None);
    assert!(!repo.git_dir().join("index.lock").exists());
    let again = unwrap(fetch(&s.stack, &info, &names(&["origin"])));
    assert_eq!(
        again
            .updates
            .iter()
            .map(|u| u.ref_name.as_str())
            .collect::<Vec<_>>(),
        ["refs/remotes/origin/main"]
    );
}

#[test]
fn the_watchdog_kills_a_stalled_fetch_timeout_network_stalled_and_the_repo_stays_usable() {
    let s = slow();
    let repo = slow_repo(&s.env);
    let info = info_of(&repo, "stall");
    let network = NetworkOptions {
        stall_timeout: StallTimeout::After(Duration::from_millis(400)),
        ..net()
    };
    let e = expect_err(
        run(s
            .stack
            .remote
            .fetch(&info, &names(&["origin"]), &network, &o())
            .result),
        ErrorCode::Timeout,
    );
    assert_eq!(reason(&e).as_deref(), Some("networkStalled"));
    git_ok(&repo, &["fsck", "--no-progress"], None);
    unwrap(run(s.stack.remote.ls_remote(
        Some(&info),
        "origin",
        &LsRemoteOptions::default(),
        &net(),
        &o(),
    )));
}

#[test]
fn a_clone_killed_mid_transfer_removes_its_destination() {
    let s = slow();
    let repo = slow_repo(&s.env);
    let dest = sibling(&repo, "-killed-clone");
    let op = clone_op(
        &s.stack,
        &file_url(&origin_of(&repo)),
        &dest,
        &CloneOptions::default(),
    );
    expect_err(
        cancel_after(op, Duration::from_millis(300), || {}),
        ErrorCode::Cancelled,
    );
    assert!(!dest.exists());
}

#[test]
fn removes_a_ref_lock_created_during_a_killed_fetch_keeps_a_pre_existing_one() {
    let s = slow();
    let repo = slow_repo(&s.env);
    let info = info_of(&repo, "locks");
    let refs = repo.git_dir().join("refs").join("remotes").join("origin");
    let old = refs.join("old.lock");
    std::fs::write(&old, "").unwrap();
    let op = s
        .stack
        .remote
        .fetch(&info, &names(&["origin"]), &net(), &o());
    let fresh = refs.join("main.lock");
    let created = fresh.clone();
    expect_err(
        cancel_after(op, Duration::from_millis(300), move || {
            // Stands in for the ref lock git holds while updating (written after our spawn).
            std::fs::write(&created, "").unwrap();
        }),
        ErrorCode::Cancelled,
    );
    assert!(!fresh.exists());
    assert!(old.exists());
}

/// Rust-only (TS promises always run to the end): with a task spawner in the engine's
/// dependencies, a fetch whose `progress` and `result` are both dropped mid-transfer is still
/// killed and finished in the background, so the stale lock policy removes the ref lock it
/// created (without a spawner the run is dropped and the lock stays; see PARITY.md).
#[test]
fn with_a_task_spawner_a_dropped_killed_fetch_still_removes_its_ref_lock() {
    let spawn: gitaverse_git_remote::TaskSpawner = std::sync::Arc::new(|task| {
        std::thread::spawn(move || futures_lite::future::block_on(task));
    });
    let s = slow_with(move |deps| deps.spawn = Some(spawn));
    let repo = slow_repo(&s.env);
    let info = info_of(&repo, "dropped");
    let refs = repo.git_dir().join("refs").join("remotes").join("origin");
    let old = refs.join("old.lock");
    std::fs::write(&old, "").unwrap();
    let op = s
        .stack
        .remote
        .fetch(&info, &names(&["origin"]), &net(), &o());
    std::thread::sleep(Duration::from_millis(300));
    // Stands in for the ref lock git holds while updating (written after our spawn).
    let fresh = refs.join("main.lock");
    std::fs::write(&fresh, "").unwrap();
    drop(op);
    let deadline = std::time::Instant::now() + Duration::from_secs(20);
    while fresh.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(
        !fresh.exists(),
        "the background driver removed the fresh lock"
    );
    assert!(old.exists());
}
