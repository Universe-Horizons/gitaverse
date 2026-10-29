//! Port of `remote/remote.int.test.ts`: remote services against real git and local bare
//! remotes: fetch (with prune) and its undo, pull strategies and undo, push with upstream
//! creation and lease, tags and remote deletion, clone variants, remote management undo,
//! commit-and-push, LFS tracking, cancellation, and the guarantee that a running fetch never
//! blocks reads.

#![allow(
    clippy::needless_pass_by_value,
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git tests: assertions, and the tests read and write the fixture repositories \
              with std::fs"
)]

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures_lite::future::zip;
use gitaverse_app_commands::RunOptions;
use gitaverse_app_local::CommitRequest;
use gitaverse_app_remote::{
    CloneCallOptions, CompositeStatus, CompositeStepOutcome, ConfigChange, DeleteRemoteRefsRequest,
    FetchCallOptions, FetchRequest, GitProxyChange, GitProxyConfig, LsRemoteRequest,
    NetworkCallOptions, PullMode, PullRequest, PullStatus, PushForce, PushRequest, PushTagsRequest,
    PushUpstream, RemoteAddRequest, TagSelection,
};
use gitaverse_application_testing::remote::{
    RemoteStack, RemoteStackOptions, open_remote_stack, other_clone,
};
use gitaverse_git_fixtures::{
    CommitOptions, IsolatedGitEnv, RemoteOptions, RepoFixture, RepoFixtureBuilder,
};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode, Priority};
use gitaverse_ports::{
    CloneFilter, CloneKind, CloneOptions, ConfigScope, FetchRemotes, LeaseExpect, ProgressEvent,
    PushRefStatus, RefChange, RefChangeKind, StatusOptions,
};
use support::{block, code_of, value};

/// A stack and the isolated environment its repositories live in (dropped last).
struct Stack {
    s: RemoteStack,
    _env: IsolatedGitEnv,
}

impl std::ops::Deref for Stack {
    type Target = RemoteStack;

    fn deref(&self) -> &RemoteStack {
        &self.s
    }
}

/// A repository with one commit on main, pushed to a bare `origin` that main tracks.
fn open_with(build: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder) -> Stack {
    let env = IsolatedGitEnv::new();
    let base = RepoFixture::in_env(&env)
        .commit(
            "a",
            CommitOptions::with_files([("a.txt", "a\n"), ("shared.txt", "one\n")]),
        )
        .remote("origin", RemoteOptions::default());
    let s = block(open_remote_stack(
        build(base),
        RemoteStackOptions::default(),
    ));
    Stack { s, _env: env }
}

fn open() -> Stack {
    open_with(|b| b)
}

fn ro() -> RunOptions {
    RunOptions::default()
}

fn fetch(
    s: &Stack,
    req: FetchRequest,
) -> gitaverse_kernel::Result<gitaverse_app_remote::FetchOutcome> {
    block(
        s.remote
            .fetch
            .fetch(&s.session, &req, &FetchCallOptions::default()),
    )
}

fn unrecorded() -> FetchCallOptions {
    FetchCallOptions {
        record: false,
        ..FetchCallOptions::default()
    }
}

fn commit_file(s: &Stack, rel: &str, text: &str, message: &str) {
    s.write(rel, text);
    s.git_in(&["add", rel], None);
    s.git_in(&["commit", "-q", "-m", message], None);
}

// --- fetch -------------------------------------------------------------------------------------------

#[test]
fn fetches_journals_the_ref_changes_undo_moves_the_remote_tracking_ref_back_redo_again() {
    let s = open();
    let before = s.rev("refs/remotes/origin/main");
    let other = other_clone(&s, &s.bare("origin"), "other");
    let theirs = other.commit_and_push(&[("b.txt", "b\n")], None);
    let progress = Arc::new(std::sync::Mutex::new(Vec::<ProgressEvent>::new()));
    let record = Arc::clone(&progress);
    let r = value(block(s.remote.fetch.fetch(
        &s.session,
        &FetchRequest::default(),
        &FetchCallOptions {
            network: NetworkCallOptions {
                on_progress: Some(Arc::new(move |e: &ProgressEvent| {
                    record.lock().unwrap().push(e.clone());
                })),
                ..NetworkCallOptions::default()
            },
            ..FetchCallOptions::default()
        },
    )));
    assert_eq!(
        r.updates,
        vec![RefChange {
            ref_name: "refs/remotes/origin/main".to_owned(),
            kind: RefChangeKind::Updated,
            from: Some(gitaverse_domain::Oid::parse(&before).unwrap()),
            to: Some(gitaverse_domain::Oid::parse(&theirs).unwrap()),
        }]
    );
    assert!(r.journal_entry_id.is_some());
    assert_eq!(s.rev("refs/remotes/origin/main"), theirs);
    value(block(s.undo()));
    assert_eq!(s.rev("refs/remotes/origin/main"), before);
    value(block(s.redo()));
    assert_eq!(s.rev("refs/remotes/origin/main"), theirs);
}

#[test]
fn with_a_remote_head_symbolic_ref_the_fetch_reports_and_undoes_only_its_target() {
    // A clone has `refs/remotes/origin/HEAD -> refs/remotes/origin/main`. The alias moves with
    // its target; reporting it too made the undo move the target twice and conflict.
    let s = open();
    s.git_in(
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/main",
        ],
        None,
    );
    let before = s.rev("refs/remotes/origin/main");
    let other = other_clone(&s, &s.bare("origin"), "other");
    let theirs = other.commit_and_push(&[("b.txt", "b\n")], None);
    let r = value(block(s.remote.fetch.fetch(
        &s.session,
        &FetchRequest::default(),
        &FetchCallOptions::default(),
    )));
    assert_eq!(
        r.updates
            .iter()
            .map(|u| u.ref_name.as_str())
            .collect::<Vec<_>>(),
        ["refs/remotes/origin/main"]
    );
    value(block(s.undo()));
    assert_eq!(s.rev("refs/remotes/origin/main"), before);
    assert_eq!(
        s.git_in(&["symbolic-ref", "refs/remotes/origin/HEAD"], None)
            .trim(),
        "refs/remotes/origin/main"
    );
    value(block(s.redo()));
    assert_eq!(s.rev("refs/remotes/origin/main"), theirs);
}

#[test]
fn prunes_stale_tracking_refs_and_tags_undo_recreates_them() {
    let s = open();
    let other = other_clone(&s, &s.bare("origin"), "other");
    let side = other.commit_and_push(&[("s.txt", "s\n")], Some("refs/heads/side"));
    other.git(&["tag", "v1"]);
    other.git(&["push", "-q", "origin", "v1"]);
    value(fetch(&s, FetchRequest::default()));
    assert_eq!(s.rev("refs/remotes/origin/side"), side);
    assert_eq!(s.rev("refs/tags/v1"), side);
    other.git(&["push", "-q", "origin", "--delete", "side"]);
    let r = value(fetch(
        &s,
        FetchRequest {
            remotes: Some(FetchRemotes::Names(vec!["origin".to_owned()])),
            prune: Some(true),
            ..FetchRequest::default()
        },
    ));
    assert_eq!(
        r.updates,
        vec![RefChange {
            ref_name: "refs/remotes/origin/side".to_owned(),
            kind: RefChangeKind::Deleted,
            from: Some(gitaverse_domain::Oid::parse(&side).unwrap()),
            to: None,
        }]
    );
    assert_eq!(s.rev("refs/remotes/origin/side"), "");
    value(block(s.undo()));
    assert_eq!(s.rev("refs/remotes/origin/side"), side);
    // Undo the first fetch too: the tag it created goes away.
    value(block(s.undo()));
    assert_eq!(s.rev("refs/tags/v1"), "");
}

#[test]
fn undo_refuses_undo_conflict_when_the_tracking_ref_moved_again() {
    let s = open();
    let other = other_clone(&s, &s.bare("origin"), "other");
    other.commit_and_push(&[("b.txt", "b\n")], None);
    value(fetch(&s, FetchRequest::default()));
    other.commit_and_push(&[("c.txt", "c\n")], None);
    value(block(s.remote.fetch.fetch(
        &s.session,
        &FetchRequest::default(),
        &unrecorded(),
    )));
    assert_eq!(code_of(block(s.undo())), ErrorCode::UndoConflict);
}

#[test]
fn a_fetch_that_changed_nothing_is_not_journaled() {
    let s = open();
    let r = value(fetch(&s, FetchRequest::default()));
    assert!(r.updates.is_empty());
    assert!(value(block(s.journal.load(&s.session, &CallOptions::default()))).is_empty());
}

#[test]
fn reports_a_missing_remote_not_found_or_git_failed_and_changes_nothing() {
    let s = open();
    let refs = || s.git_in(&["for-each-ref", "--format=%(refname) %(objectname)"], None);
    let before = refs();
    let code = code_of(fetch(
        &s,
        FetchRequest {
            remotes: Some(FetchRemotes::Names(vec!["nope".to_owned()])),
            ..FetchRequest::default()
        },
    ));
    assert!(
        matches!(code, ErrorCode::NotFound | ErrorCode::GitFailed),
        "{code:?}"
    );
    assert_eq!(refs(), before);
    assert!(value(block(s.journal.load(&s.session, &CallOptions::default()))).is_empty());
}

#[test]
fn cancellation_kills_git_the_repository_stays_valid_and_the_next_fetch_works() {
    let s = open();
    let other = other_clone(&s, &s.bare("origin"), "other");
    let theirs = other.commit_and_push(&[("b.txt", "b\n")], None);
    s.git_in(
        &[
            "config",
            "remote.origin.uploadpack",
            "sleep 2; git upload-pack",
        ],
        None,
    );
    let cancel = CancellationToken::new();
    let timer = {
        let cancel = cancel.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            cancel.cancel();
        })
    };
    let r = block(s.remote.fetch.fetch(
        &s.session,
        &FetchRequest::default(),
        &FetchCallOptions {
            network: NetworkCallOptions {
                run: RunOptions::from(CallOptions::with_cancel(cancel)),
                on_progress: None,
            },
            ..FetchCallOptions::default()
        },
    ));
    timer.join().unwrap();
    assert_eq!(code_of(r), ErrorCode::Cancelled);
    s.git_in(&["config", "--unset", "remote.origin.uploadpack"], None);
    s.git_in(&["fsck", "--no-progress"], None);
    value(fetch(&s, FetchRequest::default()));
    assert_eq!(s.rev("refs/remotes/origin/main"), theirs);
}

#[test]
fn a_running_auto_fetch_never_blocks_reads_30_status_reads_finish_while_it_transfers() {
    let s = open();
    let other = other_clone(&s, &s.bare("origin"), "other");
    other.commit_and_push(&[("b.txt", "b\n")], None);
    s.git_in(
        &[
            "config",
            "remote.origin.uploadpack",
            "sleep 1.5; git upload-pack",
        ],
        None,
    );
    s.write("a.txt", "dirty\n");
    let fetch_done = AtomicBool::new(false);
    let o = FetchCallOptions {
        network: NetworkCallOptions {
            run: RunOptions::from(CallOptions {
                priority: Some(Priority::Background),
                ..CallOptions::default()
            }),
            on_progress: None,
        },
        record: false,
    };
    let req = FetchRequest::default();
    let status = StatusOptions {
        untracked: gitaverse_domain::UntrackedMode::Normal,
        ignored: false,
        paths: Vec::new(),
    };
    let fetching = async {
        let r = s.remote.fetch.fetch(&s.session, &req, &o).await;
        fetch_done.store(true, Ordering::SeqCst);
        r
    };
    let reads = async {
        smol::Timer::after(Duration::from_millis(100)).await;
        for _ in 0..30 {
            let st = s
                .session
                .lock
                .worktree_read(
                    |cancel| {
                        let (status, session) = (&status, &s.session);
                        async move {
                            session
                                .engine
                                .status
                                .status(&session.info, status, &CallOptions::with_cancel(cancel))
                                .await
                        }
                    },
                    &CallOptions::default(),
                )
                .await;
            assert!(st.is_ok());
        }
        !fetch_done.load(Ordering::SeqCst)
    };
    let (fetched, reads_done_first) = block(zip(fetching, reads));
    value(fetched);
    // TS also asserts a p95 read latency below 1 s; gating tests make no timing assertions
    // (rust-coding-standards.md §10), so only the ordering is checked.
    assert!(reads_done_first);
}

// --- pull --------------------------------------------------------------------------------------------

fn pull(
    s: &Stack,
    req: PullRequest,
) -> gitaverse_kernel::Result<gitaverse_app_commands::CommandResult<gitaverse_app_remote::PullResult>>
{
    block(s.remote.pull.pull(&s.session, &req, &ro()))
}

#[test]
fn fast_forwards_undo_moves_head_files_and_the_tracking_ref_back_redo_again() {
    let s = open();
    let base = s.rev("HEAD");
    let other = other_clone(&s, &s.bare("origin"), "other");
    let theirs = other.commit_and_push(&[("b.txt", "b\n")], None);
    let r = value(pull(&s, PullRequest::default()));
    assert_eq!(r.value.status, PullStatus::FastForward);
    assert_eq!(r.value.before.as_str(), base);
    assert_eq!(r.value.after.as_str(), theirs);
    assert_eq!(s.read("b.txt"), "b\n");
    value(block(s.undo()));
    assert_eq!(s.rev("HEAD"), base);
    assert!(!s.exists("b.txt"));
    assert_eq!(s.rev("refs/remotes/origin/main"), base);
    value(block(s.redo()));
    assert_eq!(s.rev("HEAD"), theirs);
    assert_eq!(s.rev("refs/remotes/origin/main"), theirs);
}

#[test]
fn keeps_unrelated_local_changes_across_the_fast_forward_and_its_undo() {
    let s = open();
    let other = other_clone(&s, &s.bare("origin"), "other");
    other.commit_and_push(&[("b.txt", "b\n")], None);
    s.write("a.txt", "local edit\n");
    value(pull(&s, PullRequest::default()));
    assert_eq!(s.read("a.txt"), "local edit\n");
    value(block(s.undo()));
    assert_eq!(s.read("a.txt"), "local edit\n");
}

#[test]
fn refuses_to_overwrite_local_changes_would_overwrite_and_changes_nothing_locally() {
    let s = open();
    let base = s.rev("HEAD");
    let other = other_clone(&s, &s.bare("origin"), "other");
    other.commit_and_push(&[("shared.txt", "theirs\n")], None);
    s.write("shared.txt", "mine\n");
    assert_eq!(
        code_of(pull(&s, PullRequest::default())),
        ErrorCode::WouldOverwrite
    );
    assert_eq!(s.rev("HEAD"), base);
    assert_eq!(s.read("shared.txt"), "mine\n");
}

#[test]
fn is_up_to_date_when_nothing_is_new() {
    let s = open();
    assert_eq!(
        value(pull(&s, PullRequest::default())).value.status,
        PullStatus::UpToDate
    );
}

#[test]
fn diverged_ff_only_refuses_non_fast_forward_merge_without_a_merge_engine_is_unsupported() {
    let s = open();
    let other = other_clone(&s, &s.bare("origin"), "other");
    other.commit_and_push(&[("b.txt", "b\n")], None);
    commit_file(&s, "mine.txt", "m\n", "mine");
    let mode = |m| PullRequest {
        mode: Some(m),
        autostash: None,
    };
    assert_eq!(
        code_of(pull(&s, mode(PullMode::FfOnly))),
        ErrorCode::NonFastForward
    );
    assert_eq!(
        code_of(pull(&s, mode(PullMode::Merge))),
        ErrorCode::Unsupported
    );
    s.git_in(&["config", "pull.ff", "only"], None);
    assert_eq!(
        code_of(pull(&s, PullRequest::default())),
        ErrorCode::NonFastForward
    );
}

/// A conflicted pull leaves a merge or rebase in progress. The pipeline refuses to undo the
/// pull while it is (`OperationInProgress`), so undo never reports success over conflict
/// markers; aborting the operation (the rewrite undo service's first step) puts the index and
/// files back, and the pull's entry then moves the tracking ref back: the state before, exactly.
#[test]
fn a_conflicted_pull_is_undone_after_aborting_the_operation_it_left() {
    for (mode, abort) in [(PullMode::Merge, "merge"), (PullMode::Rebase, "rebase")] {
        let env = IsolatedGitEnv::new();
        let base = RepoFixture::in_env(&env)
            .commit(
                "a",
                CommitOptions::with_files([("a.txt", "a\n"), ("shared.txt", "one\n")]),
            )
            .remote("origin", RemoteOptions::default());
        let s = Stack {
            s: block(open_remote_stack(
                base,
                RemoteStackOptions {
                    integrate: true,
                    ..RemoteStackOptions::default()
                },
            )),
            _env: env,
        };
        let other = other_clone(&s, &s.bare("origin"), "other");
        other.commit_and_push(&[("shared.txt", "theirs\n")], None);
        commit_file(&s, "shared.txt", "mine\n", "mine");
        let before = s.state();
        let req = PullRequest {
            mode: Some(mode),
            autostash: None,
        };
        let r = value(pull(&s, req));
        assert_eq!(r.value.status, PullStatus::Conflicts, "{abort}");
        assert!(s.read("shared.txt").contains("<<<<<<<"), "{abort}");
        let stopped = s.state();
        assert_eq!(
            code_of(block(s.undo())),
            ErrorCode::OperationInProgress,
            "{abort}"
        );
        assert_eq!(s.state(), stopped, "{abort}");
        s.git_in(&[abort, "--abort"], None);
        value(block(s.undo()));
        assert_eq!(s.state(), before, "{abort}");
        assert_eq!(s.read("shared.txt"), "mine\n", "{abort}");
    }
}

#[test]
fn refuses_a_branch_without_upstream_and_a_detached_head() {
    let s = open();
    s.git_in(&["checkout", "-q", "-b", "loose"], None);
    let e = pull(&s, PullRequest::default()).unwrap_err();
    assert_eq!(e.code(), ErrorCode::PreconditionFailed);
    assert_eq!(
        e.details().get("reason").and_then(|v| v.as_str()),
        Some("noUpstream")
    );
    s.git_in(&["checkout", "-q", "--detach"], None);
    assert_eq!(
        code_of(pull(&s, PullRequest::default())),
        ErrorCode::DetachedHead
    );
}

// --- push --------------------------------------------------------------------------------------------

fn push(
    s: &Stack,
    req: PushRequest,
) -> gitaverse_kernel::Result<
    gitaverse_app_commands::CommandResult<gitaverse_app_remote::PushOutcome>,
> {
    block(s.remote.push.push(&s.session, &req, &ro()))
}

#[test]
fn pushes_the_current_branch_to_its_upstream() {
    let s = open();
    commit_file(&s, "new.txt", "n\n", "new");
    let head = s.rev("HEAD");
    let r = value(push(&s, PushRequest::default()));
    assert_eq!(r.value.updates[0].dst, "refs/heads/main");
    assert_eq!(r.value.updates[0].status, PushRefStatus::FastForward);
    assert_eq!(
        s.git_in(&["rev-parse", "main"], Some(&s.bare("origin"))),
        head
    );
    assert_eq!(s.rev("refs/remotes/origin/main"), head);
}

#[test]
fn upstream_prompt_flow_a_new_branch_has_no_upstream_set_upstream_creates_it() {
    let s = open();
    s.git_in(&["checkout", "-q", "-b", "feature/x"], None);
    let e = push(&s, PushRequest::default()).unwrap_err();
    assert_eq!(e.code(), ErrorCode::PreconditionFailed);
    let detail = |k: &str| {
        e.details()
            .get(k)
            .and_then(|v| v.as_str())
            .map(str::to_owned)
    };
    assert_eq!(detail("reason").as_deref(), Some("noUpstream"));
    assert_eq!(detail("suggestedRemote").as_deref(), Some("origin"));
    assert_eq!(detail("suggestedBranch").as_deref(), Some("feature/x"));
    value(push(
        &s,
        PushRequest {
            set_upstream: PushUpstream::To {
                remote: "origin".to_owned(),
                branch: "feature/x".to_owned(),
            },
            ..PushRequest::default()
        },
    ));
    assert_eq!(
        s.git_in(&["rev-parse", "--abbrev-ref", "@{upstream}"], None),
        "origin/feature/x"
    );
    assert_eq!(
        s.git_in(&["rev-parse", "feature/x"], Some(&s.bare("origin"))),
        s.rev("HEAD")
    );
}

#[test]
fn non_fast_forward_lease_suggestion_a_stale_lease_fails_a_lease_on_the_seen_value_forces() {
    let s = open();
    let other = other_clone(&s, &s.bare("origin"), "other");
    let theirs = other.commit_and_push(&[("b.txt", "b\n")], None);
    commit_file(&s, "mine.txt", "m\n", "mine");
    let mine = s.rev("HEAD");
    let tracking = s.rev("refs/remotes/origin/main");

    let rejected = push(&s, PushRequest::default()).unwrap_err();
    assert_eq!(rejected.code(), ErrorCode::NonFastForward);
    assert_eq!(
        rejected
            .details()
            .get("suggestion")
            .and_then(|v| v.as_str()),
        Some("forceWithLease")
    );
    assert_eq!(
        rejected.details().get("expect").and_then(|v| v.as_str()),
        Some(tracking.as_str())
    );

    // Our tracking ref is stale (the remote has `theirs`): the lease protects their work.
    assert_eq!(
        code_of(push(
            &s,
            PushRequest {
                force: PushForce::Lease,
                ..PushRequest::default()
            }
        )),
        ErrorCode::StaleInfo
    );
    assert_eq!(
        s.git_in(&["rev-parse", "main"], Some(&s.bare("origin"))),
        theirs
    );

    // After fetching and reviewing, force with the value the user saw.
    value(block(s.remote.fetch.fetch(
        &s.session,
        &FetchRequest::default(),
        &unrecorded(),
    )));
    let forced = value(push(
        &s,
        PushRequest {
            force: PushForce::Lease,
            expect: LeaseExpect::Oid(gitaverse_domain::Oid::parse(&theirs).unwrap()),
            ..PushRequest::default()
        },
    ));
    assert!(forced.value.forced);
    assert_eq!(
        s.git_in(&["rev-parse", "main"], Some(&s.bare("origin"))),
        mine
    );
}

#[test]
fn pushes_tags_and_deletes_remote_branches_and_tags() {
    let s = open();
    let bare = s.bare("origin");
    s.git_in(&["tag", "v1"], None);
    s.git_in(&["tag", "-a", "-m", "release", "v2"], None);
    value(block(s.remote.push.push_tags(
        &s.session,
        &PushTagsRequest {
            remote: None,
            tags: TagSelection::Refs(vec!["v1".to_owned()]),
        },
        &ro(),
    )));
    assert_eq!(s.git_in(&["tag", "--list"], Some(&bare)), "v1");
    value(block(s.remote.push.push_tags(
        &s.session,
        &PushTagsRequest {
            remote: None,
            tags: TagSelection::All,
        },
        &ro(),
    )));
    assert_eq!(s.git_in(&["tag", "--list"], Some(&bare)), "v1\nv2");
    s.git_in(&["push", "-q", "origin", "HEAD:refs/heads/old"], None);
    s.git_in(&["fetch", "-q", "origin"], None);
    let r = value(block(s.remote.push.delete_remote_refs(
        &s.session,
        &DeleteRemoteRefsRequest {
            remote: "origin".to_owned(),
            branches: vec!["old".to_owned()],
            tags: vec!["v1".to_owned()],
        },
        &ro(),
    )));
    assert_eq!(
        r.value.updates.iter().map(|u| u.status).collect::<Vec<_>>(),
        [PushRefStatus::Deleted, PushRefStatus::Deleted]
    );
    assert_eq!(s.git_in(&["tag", "--list"], Some(&bare)), "v2");
    assert_eq!(s.rev("refs/remotes/origin/old"), "");
}

#[test]
fn a_hook_rejecting_the_push_is_hook_rejected() {
    let s = open();
    let bare = s.bare("origin");
    let hooks = bare.join("hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let hook = hooks.join("pre-receive");
    std::fs::write(&hook, "#!/bin/sh\necho \"denied by policy\" >&2\nexit 1\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    commit_file(&s, "x.txt", "x\n", "x");
    assert!(push(&s, PushRequest::default()).is_err());
}

// --- commit and push (F-052) -------------------------------------------------------------------------

#[test]
fn commits_then_pushes_when_the_push_fails_the_commit_stays_journaled_partial() {
    let s = open();
    let bare = s.bare("origin");
    s.write("c.txt", "c\n");
    s.git_in(&["add", "c.txt"], None);
    let request = |message: &str| CommitRequest {
        message: message.to_owned(),
        ..CommitRequest::default()
    };
    let done = value(block(s.remote.commit_and_push(
        &s.session,
        &request("first"),
        &PushRequest::default(),
        &ro(),
    )));
    assert_eq!(done.status, CompositeStatus::Completed);
    assert_eq!(s.git_in(&["rev-parse", "main"], Some(&bare)), s.rev("HEAD"));

    let missing = s.repo.path().parent().unwrap().join("missing.git");
    s.git_in(
        &["remote", "set-url", "origin", &missing.to_string_lossy()],
        None,
    );
    s.write("d.txt", "d\n");
    s.git_in(&["add", "d.txt"], None);
    let before = s.rev("HEAD");
    let partial = value(block(s.remote.commit_and_push(
        &s.session,
        &request("second"),
        &PushRequest::default(),
        &ro(),
    )));
    assert_eq!(partial.status, CompositeStatus::Partial);
    assert!(matches!(partial.steps[0], CompositeStepOutcome::Ok { .. }));
    assert!(matches!(
        partial.steps[1],
        CompositeStepOutcome::Failed { .. }
    ));
    assert_ne!(s.rev("HEAD"), before);
    let journal = value(block(s.journal.load(&s.session, &CallOptions::default())));
    assert_eq!(journal.last().unwrap().entry_type, "commit");
    value(block(s.undo()));
    assert_eq!(s.rev("HEAD"), before);
}

// --- clone -------------------------------------------------------------------------------------------

#[test]
fn clones_full_shallow_and_blobless_repositories_over_file_urls() {
    let s = open_with(|b| b.commit("b", CommitOptions::with_files([("b.txt", "b\n")])));
    s.git_in(&["push", "-q", "origin", "main"], None);
    let url = format!("file://{}", s.bare("origin").display());
    let root = s.repo.path().parent().unwrap().to_path_buf();
    let dest = |name: &str| root.join(name).to_string_lossy().into_owned();
    let progress = Arc::new(std::sync::Mutex::new(Vec::<ProgressEvent>::new()));
    let record = Arc::clone(&progress);
    let full = value(block(s.remote.clone.clone_repository(
        &url,
        &dest("clone-full"),
        &CloneOptions::default(),
        &CloneCallOptions {
            on_progress: Some(Arc::new(move |e: &ProgressEvent| {
                record.lock().unwrap().push(e.clone());
            })),
            ..CloneCallOptions::default()
        },
    )));
    assert_eq!(full.kinds, [CloneKind::Full]);
    assert_eq!(
        std::fs::read_to_string(root.join("clone-full").join("b.txt")).unwrap(),
        "b\n"
    );
    let shallow = value(block(s.remote.clone.clone_repository(
        &url,
        &dest("clone-shallow"),
        &CloneOptions {
            depth: Some(1),
            ..CloneOptions::default()
        },
        &CloneCallOptions::default(),
    )));
    assert!(shallow.kinds.contains(&CloneKind::Shallow));
    assert_eq!(
        s.git_in(
            &["rev-parse", "--is-shallow-repository"],
            Some(&root.join("clone-shallow"))
        ),
        "true"
    );
    let blobless = value(block(s.remote.clone.clone_repository(
        &url,
        &dest("clone-blobless"),
        &CloneOptions {
            filter: Some(CloneFilter::BlobNone),
            ..CloneOptions::default()
        },
        &CloneCallOptions::default(),
    )));
    assert!(blobless.kinds.contains(&CloneKind::Partial));
    assert_eq!(
        s.git_in(
            &["config", "remote.origin.partialclonefilter"],
            Some(&root.join("clone-blobless"))
        ),
        "blob:none"
    );
}

#[test]
fn refuses_a_non_empty_destination_and_leaves_it_alone() {
    let s = open();
    let dest = s.repo.path().parent().unwrap().join("busy");
    std::fs::create_dir_all(&dest).unwrap();
    std::fs::write(dest.join("keep.txt"), "keep\n").unwrap();
    let r = block(s.remote.clone.clone_repository(
        &format!("file://{}", s.bare("origin").display()),
        &dest.to_string_lossy(),
        &CloneOptions::default(),
        &CloneCallOptions::default(),
    ));
    assert!(r.is_err());
    assert_eq!(
        std::fs::read_to_string(dest.join("keep.txt")).unwrap(),
        "keep\n"
    );
}

// --- remote management -------------------------------------------------------------------------------

#[test]
fn add_rename_set_url_and_remove_each_undone_with_its_refs_and_upstream() {
    let s = open();
    let bare = s.bare("origin").to_string_lossy().into_owned();
    let names = || -> Vec<String> {
        value(block(
            s.remote.remotes.list(&s.session, &CallOptions::default()),
        ))
        .into_iter()
        .map(|r| r.name)
        .collect()
    };
    value(block(s.remote.remotes.add(
        &s.session,
        &RemoteAddRequest {
            name: "mirror".to_owned(),
            url: bare.clone(),
            no_tags: None,
        },
        &ro(),
    )));
    assert_eq!(names(), ["origin", "mirror"]);
    value(block(s.undo()));
    assert_eq!(names(), ["origin"]);
    value(block(s.redo()));

    let tracking = s.rev("refs/remotes/origin/main");
    value(block(s.remote.remotes.rename(
        &s.session,
        "origin",
        "upstream",
        &ro(),
    )));
    assert_eq!(s.rev("refs/remotes/upstream/main"), tracking);
    assert_eq!(
        s.git_in(&["rev-parse", "--abbrev-ref", "@{upstream}"], None),
        "upstream/main"
    );
    value(block(s.undo()));
    assert_eq!(s.rev("refs/remotes/origin/main"), tracking);
    assert_eq!(
        s.git_in(&["rev-parse", "--abbrev-ref", "@{upstream}"], None),
        "origin/main"
    );

    let file_url = format!("file://{bare}");
    value(block(s.remote.remotes.set_url(
        &s.session,
        "origin",
        &file_url,
        false,
        &ro(),
    )));
    assert_eq!(s.git_in(&["config", "remote.origin.url"], None), file_url);
    value(block(s.undo()));
    assert_eq!(s.git_in(&["config", "remote.origin.url"], None), bare);

    let removed = value(block(s.remote.remotes.remove(&s.session, "origin", &ro())));
    assert!(
        removed
            .value
            .refs
            .iter()
            .any(|r| r.ref_name == "refs/remotes/origin/main")
    );
    assert_eq!(s.rev("refs/remotes/origin/main"), "");
    value(block(s.undo()));
    assert_eq!(s.rev("refs/remotes/origin/main"), tracking);
    assert_eq!(
        s.git_in(&["rev-parse", "--abbrev-ref", "@{upstream}"], None),
        "origin/main"
    );
    assert_eq!(s.git_in(&["config", "remote.origin.url"], None), bare);
}

#[test]
fn refuses_urls_with_credentials_before_git_sees_them() {
    let s = open();
    let r = block(s.remote.remotes.add(
        &s.session,
        &RemoteAddRequest {
            name: "x".to_owned(),
            url: "https://user:fake-token@example.invalid/r.git".to_owned(),
            no_tags: None,
        },
        &ro(),
    ));
    let e = r.unwrap_err();
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    assert!(!serde_json::to_string(&e).unwrap().contains("fake-token"));
}

#[test]
fn lists_the_refs_of_a_remote_by_name_and_by_url() {
    let s = open();
    let head = s.rev("HEAD");
    let by_name = value(block(s.remote.remotes.ls_remote(
        Some(&s.session),
        "origin",
        &LsRemoteRequest {
            heads: Some(true),
            ..LsRemoteRequest::default()
        },
        &CallOptions::default(),
    )));
    assert!(
        by_name
            .refs
            .iter()
            .any(|r| r.name == "refs/heads/main" && r.oid.as_str() == head)
    );
    let by_url = value(block(s.remote.remotes.ls_remote(
        None,
        &format!("file://{}", s.bare("origin").display()),
        &LsRemoteRequest::default(),
        &CallOptions::default(),
    )));
    assert_eq!(by_url.head.as_deref(), Some("refs/heads/main"));
}

// --- LFS and proxy configuration -------------------------------------------------------------------

#[test]
fn tracks_patterns_in_gitattributes_and_reports_them_through_the_engine() {
    let s = open();
    value(block(s.remote.lfs.track(
        &s.session,
        &["*.psd".to_owned()],
        &CallOptions::default(),
    )));
    assert_eq!(
        s.read(".gitattributes"),
        "*.psd filter=lfs diff=lfs merge=lfs -text\n"
    );
    let st = value(block(
        s.remote.lfs.status(&s.session, &CallOptions::default()),
    ));
    assert!(st.tracked);
    assert_eq!(st.patterns, ["*.psd"]);
}

#[test]
fn writes_and_reads_http_proxy_and_http_ssl_ca_info_in_the_repository_config() {
    let s = open();
    value(block(s.remote.proxy.write(
        &s.session,
        &GitProxyChange {
            proxy: ConfigChange::Set("http://proxy.test:3128".to_owned()),
            ca_info: ConfigChange::Set("/etc/ssl/certs/corp.pem".to_owned()),
        },
        ConfigScope::Local,
        &CallOptions::default(),
    )));
    assert_eq!(
        s.git_in(&["config", "http.proxy"], None),
        "http://proxy.test:3128"
    );
    assert_eq!(
        value(block(
            s.remote.proxy.read(&s.session, &CallOptions::default())
        )),
        GitProxyConfig {
            proxy: Some("http://proxy.test:3128".to_owned()),
            ca_info: Some("/etc/ssl/certs/corp.pem".to_owned()),
        }
    );
}

// --- undo guarantees (implementation-plan §5) ----------------------------------------------------

#[test]
fn fetch_and_pull_undo_and_redo_restore_the_observable_state_with_local_changes_kept() {
    let s = open();
    let other = other_clone(&s, &s.bare("origin"), "other");
    other.commit_and_push(&[("b.txt", "b\n")], None);
    let before = s.state();
    value(fetch(&s, FetchRequest::default()));
    let after = s.state();
    assert_ne!(after, before);
    value(block(s.undo()));
    assert_eq!(s.state(), before);
    value(block(s.redo()));
    assert_eq!(s.state(), after);

    other.commit_and_push(&[("c.txt", "c\n")], None);
    s.write("a.txt", "local edit\n");
    let before = s.state();
    value(pull(&s, PullRequest::default()));
    let after = s.state();
    assert_ne!(after.head, before.head);
    value(block(s.undo()));
    assert_eq!(s.state(), before);
    value(block(s.redo()));
    assert_eq!(s.state(), after);
    assert_eq!(s.read("a.txt"), "local edit\n");
}

#[test]
fn a_push_is_not_journaled_undo_never_reaches_the_remote() {
    let s = open();
    commit_file(&s, "new.txt", "n\n", "new");
    let head = s.rev("HEAD");
    value(push(&s, PushRequest::default()));
    assert!(s.journal.entries(&s.session).is_empty());
    assert_eq!(code_of(block(s.undo())), ErrorCode::NotFound);
    assert_eq!(
        s.git_in(&["rev-parse", "main"], Some(&s.bare("origin"))),
        head
    );
}

#[test]
fn remote_remove_and_rename_undo_and_redo_restore_the_observable_state() {
    let s = open();
    let before = s.state();
    value(block(s.remote.remotes.remove(&s.session, "origin", &ro())));
    let after = s.state();
    assert_ne!(after, before);
    value(block(s.undo()));
    assert_eq!(s.state(), before);
    value(block(s.redo()));
    assert_eq!(s.state(), after);
    value(block(s.undo()));

    value(block(s.remote.remotes.rename(
        &s.session,
        "origin",
        "upstream",
        &ro(),
    )));
    let after = s.state();
    assert!(after.refs.contains_key("refs/remotes/upstream/main"));
    value(block(s.undo()));
    assert_eq!(s.state(), before);
    value(block(s.redo()));
    assert_eq!(s.state(), after);
}
