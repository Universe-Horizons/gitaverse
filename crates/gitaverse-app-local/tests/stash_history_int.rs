//! Port of `local/stash-history.int.test.ts`: stash and history-safety commands on real
//! repositories, each with undo/redo against the observable state: stash push (partial,
//! keep-index, untracked), apply, pop, drop (bulk), applyPaths and rename keeping the order;
//! reset in every mode; revert incl. merges.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-git tests: assertions, and the tests read and write the fixture repositories \
              with std::fs (the crate under test still does no I/O)"
)]

mod support;

use gitaverse_app_commands::WarningDetail;
use gitaverse_app_local::{
    CommitRequest, LocalPathList, LocalResetMode, ResetResult, RevertRequest, StashPushRequest,
};
use gitaverse_application_testing::local::{RoundTripHooks, expect_err, expect_ok, round_trip};
use gitaverse_domain::Oid;
use gitaverse_git_fixtures::{
    BranchOptions, CheckoutOptions, CommitOptions, MergeOptions, RepoFixtureBuilder,
};
use gitaverse_kernel::ErrorCode;
use support::block;
use support::real::{Stack, open_with, ro};

async fn open(build: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder) -> Stack {
    open_with(|b| {
        build(
            b.commit(
                "a",
                CommitOptions::with_files([("a.txt", "a\n"), ("b.txt", "b\n"), ("c.txt", "c\n")]),
            )
            .commit("b", CommitOptions::with_files([("a.txt", "a2\n")]))
            .commit("c", CommitOptions::with_files([("b.txt", "b3\n")])),
        )
    })
    .await
}

fn text(s: &Stack, args: &[&str]) -> String {
    s.git(args).trim().to_owned()
}

fn stashes(s: &Stack) -> String {
    text(s, &["stash", "list", "--format=%H %gs"])
}

/// Three stash entries `one` (stash@{2}), `two`, `three` (stash@{0}).
fn with_stashes(s: &Stack) {
    for (i, name) in ["one", "two", "three"].iter().enumerate() {
        s.write("c.txt", &format!("c {i}\n"));
        s.git(&["stash", "push", "-q", "-m", name]);
    }
}

fn oid(s: &Stack, label: &str) -> Oid {
    Oid::parse(s.repo.oid(label)).unwrap()
}

// stash

#[test]
#[ignore = "real-git"]
fn pushes_everything_undo_re_applies_index_included_and_drops_the_entry() {
    block(async {
        let s = open(|b| b).await;
        s.write("a.txt", "staged\n");
        s.git(&["add", "a.txt"]);
        s.write("b.txt", "unstaged\n");
        let rt = round_trip(
            &s,
            s.services.stash.push(
                &s.session,
                &StashPushRequest {
                    message: Some("wip".to_owned()),
                    ..StashPushRequest::default()
                },
                &ro(),
            ),
            RoundTripHooks {
                after_run: Some(Box::new(|_| assert_eq!(s.read("b.txt"), "b3\n"))),
                after_undo: Some(Box::new(|| {
                    assert_eq!(s.read("b.txt"), "unstaged\n");
                    assert_eq!(stashes(&s), "");
                })),
                changes: true,
            },
        )
        .await;
        // Redo keeps the entry the journal recorded.
        assert_eq!(
            stashes(&s),
            format!("{} On main: wip", rt.value.oid.unwrap_or_default())
        );
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn pushes_selected_paths_and_untracked_files_only() {
    block(async {
        let s = open(|b| b).await;
        s.write("a.txt", "one\n");
        s.write("b.txt", "two\n");
        s.write("new.txt", "untracked\n");
        round_trip(
            &s,
            s.services.stash.push(
                &s.session,
                &StashPushRequest {
                    paths: Some(vec!["a.txt".to_owned()]),
                    ..StashPushRequest::default()
                },
                &ro(),
            ),
            RoundTripHooks {
                after_run: Some(Box::new(|_| assert_eq!(s.read("b.txt"), "two\n"))),
                ..RoundTripHooks::default()
            },
        )
        .await;
        expect_ok(s.undo().await);
        round_trip(
            &s,
            s.services.stash.push(
                &s.session,
                &StashPushRequest {
                    include_untracked: true,
                    ..StashPushRequest::default()
                },
                &ro(),
            ),
            RoundTripHooks {
                after_run: Some(Box::new(|_| assert!(!s.exists("new.txt")))),
                after_undo: Some(Box::new(|| assert_eq!(s.read("new.txt"), "untracked\n"))),
                changes: true,
            },
        )
        .await;
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn pushes_with_keep_index_undo_restores_staged_and_unstaged_parts() {
    block(async {
        let s = open(|b| b).await;
        s.write("a.txt", "staged\n");
        s.git(&["add", "a.txt"]);
        s.write("b.txt", "unstaged\n");
        round_trip(
            &s,
            s.services.stash.push(
                &s.session,
                &StashPushRequest {
                    keep_index: true,
                    ..StashPushRequest::default()
                },
                &ro(),
            ),
            RoundTripHooks {
                after_run: Some(Box::new(|_| {
                    assert_eq!(s.read("a.txt"), "staged\n");
                    assert_eq!(s.read("b.txt"), "b3\n");
                })),
                ..RoundTripHooks::default()
            },
        )
        .await;
        s.dispose().await;
    });
}

/// Pushes with `keep_index` (`a.txt` staged and kept, `b.txt` stashed); returns the entry oid.
async fn push_keeping_index(s: &Stack) -> String {
    s.write("a.txt", "staged\n");
    s.git(&["add", "a.txt"]);
    s.write("b.txt", "unstaged\n");
    let r = expect_ok(
        s.services
            .stash
            .push(
                &s.session,
                &StashPushRequest {
                    keep_index: true,
                    ..StashPushRequest::default()
                },
                &ro(),
            )
            .await,
    );
    r.value.oid.unwrap()
}

// Rust-only regression (shared defect fixed in the port, PARITY.md): the undo used to reset the
// kept paths to the base before `apply --index`, overwriting a later edit nothing backed up.
#[test]
#[ignore = "real-git"]
fn keep_index_undo_refuses_when_a_kept_path_changed_since_and_keeps_the_edit() {
    block(async {
        let s = open(|b| b).await;
        let entry = push_keeping_index(&s).await;
        s.write("a.txt", "later edit\n");
        let before = s.state();
        let e = expect_err(s.undo().await, ErrorCode::UndoConflict);
        assert_eq!(e.details().path(), Some("a.txt"));
        assert_eq!(s.read("a.txt"), "later edit\n");
        assert_eq!(s.state(), before);
        assert!(stashes(&s).starts_with(&entry));
        // A staged later edit is refused the same way.
        s.git(&["add", "a.txt"]);
        s.write("a.txt", "staged\n");
        expect_err(s.undo().await, ErrorCode::UndoConflict);
        // Back to what the push left: the undo goes through.
        s.git(&["add", "a.txt"]);
        expect_ok(s.undo().await);
        assert_eq!(s.read("a.txt"), "staged\n");
        assert_eq!(s.read("b.txt"), "unstaged\n");
        assert_eq!(text(&s, &["diff", "--cached", "--name-only"]), "a.txt");
        assert_eq!(stashes(&s), "");
        s.dispose().await;
    });
}

// Rust-only regression: when `apply` refuses (a later edit of a stashed path is in the way), the
// kept paths reset before it are put back, so the refusal changes nothing.
#[test]
#[ignore = "real-git"]
fn keep_index_undo_leaves_everything_unchanged_when_apply_refuses() {
    block(async {
        let s = open(|b| b).await;
        let entry = push_keeping_index(&s).await;
        s.write("b.txt", "in the way\n");
        let before = s.state();
        expect_err(s.undo().await, ErrorCode::UndoConflict);
        assert_eq!(s.state(), before);
        assert_eq!(s.read("a.txt"), "staged\n");
        assert_eq!(s.read("b.txt"), "in the way\n");
        assert_eq!(text(&s, &["diff", "--cached", "--name-only"]), "a.txt");
        assert!(stashes(&s).starts_with(&entry));
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn reports_nothing_to_stash_as_a_null_entry() {
    block(async {
        let s = open(|b| b).await;
        let r = expect_ok(
            s.services
                .stash
                .push(&s.session, &StashPushRequest::default(), &ro())
                .await,
        );
        assert_eq!(r.value.oid, None);
        expect_ok(s.undo().await);
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn applies_an_entry_undo_restores_the_worktree_dirty_files_included() {
    block(async {
        let s = open(|b| b).await;
        with_stashes(&s);
        s.write("a.txt", "dirty before apply\n");
        round_trip(
            &s,
            s.services.stash.apply(&s.session, 1, false, &ro()),
            RoundTripHooks {
                after_run: Some(Box::new(|_| assert_eq!(s.read("c.txt"), "c 1\n"))),
                after_undo: Some(Box::new(|| {
                    assert_eq!(s.read("c.txt"), "c\n");
                    assert_eq!(s.read("a.txt"), "dirty before apply\n");
                })),
                changes: true,
            },
        )
        .await;
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn pops_a_middle_entry_undo_puts_it_back_at_its_position_with_its_object_id() {
    block(async {
        let s = open(|b| b).await;
        with_stashes(&s);
        let list = stashes(&s);
        round_trip(
            &s,
            s.services.stash.pop(&s.session, 1, false, &ro()),
            RoundTripHooks {
                after_run: Some(Box::new(|_| assert_eq!(stashes(&s).split('\n').count(), 2))),
                after_undo: Some(Box::new(|| assert_eq!(stashes(&s), list))),
                changes: true,
            },
        )
        .await;
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn drops_several_entries_bulk_undo_restores_the_exact_list() {
    block(async {
        let s = open(|b| b).await;
        with_stashes(&s);
        let list = stashes(&s);
        round_trip(
            &s,
            s.services.stash.drop(&s.session, &[0, 2], &ro()),
            RoundTripHooks {
                after_run: Some(Box::new(|_| assert!(stashes(&s).ends_with("On main: two")))),
                after_undo: Some(Box::new(|| assert_eq!(stashes(&s), list))),
                changes: true,
            },
        )
        .await;
        expect_err(
            s.services.stash.drop(&s.session, &[7], &ro()).await,
            ErrorCode::NotFound,
        );
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn applies_single_paths_from_an_entry_undo_restores_them() {
    block(async {
        let s = open(|b| b).await;
        s.write("a.txt", "stashed a\n");
        s.write("b.txt", "stashed b\n");
        s.git(&["stash", "push", "-q"]);
        round_trip(
            &s,
            s.services.stash.apply_paths(
                &s.session,
                0,
                &LocalPathList::Paths(vec!["b.txt".to_owned()]),
                false,
                &ro(),
            ),
            RoundTripHooks {
                after_run: Some(Box::new(|_| {
                    assert_eq!(s.read("b.txt"), "stashed b\n");
                    assert_eq!(s.read("a.txt"), "a2\n");
                })),
                ..RoundTripHooks::default()
            },
        )
        .await;
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn renames_an_entry_in_place_undo_restores_the_original_entry_and_order() {
    block(async {
        let s = open(|b| b).await;
        with_stashes(&s);
        let list = stashes(&s);
        round_trip(
            &s,
            s.services.stash.rename(&s.session, 1, "renamed", &ro()),
            RoundTripHooks {
                changes: false,
                after_run: Some(Box::new(|_| {
                    let now = stashes(&s);
                    let lines: Vec<&str> = now.split('\n').collect();
                    assert!(lines[1].ends_with(" renamed"));
                    assert!(lines[0].ends_with("three"));
                    assert!(lines[2].ends_with("one"));
                })),
                after_undo: Some(Box::new(|| assert_eq!(stashes(&s), list))),
            },
        )
        .await;
        s.dispose().await;
    });
}

// reset

fn resets_and_undoes(mode: LocalResetMode) {
    block(async {
        let s = open(|b| b).await;
        s.write("c.txt", "dirty c\n");
        let rt = round_trip(
            &s,
            s.services.history.reset(&s.session, "HEAD~2", mode, &ro()),
            RoundTripHooks {
                after_undo: Some(Box::new(|| assert_eq!(s.read("c.txt"), "dirty c\n"))),
                ..RoundTripHooks::default()
            },
        )
        .await;
        assert_eq!(
            rt.value,
            ResetResult {
                from: s.repo.oid("c").to_owned(),
                to: s.repo.oid("a").to_owned(),
            }
        );
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn resets_soft_and_undoes_it() {
    resets_and_undoes(LocalResetMode::Soft);
}

#[test]
#[ignore = "real-git"]
fn resets_mixed_and_undoes_it() {
    resets_and_undoes(LocalResetMode::Mixed);
}

#[test]
#[ignore = "real-git"]
fn resets_hard_and_undoes_it() {
    resets_and_undoes(LocalResetMode::Hard);
}

#[test]
#[ignore = "real-git"]
fn resets_keep_and_undoes_it() {
    resets_and_undoes(LocalResetMode::Keep);
}

#[test]
#[ignore = "real-git"]
fn hard_reset_discards_staged_and_untracked_safe_changes_undo_restores_them() {
    block(async {
        let s = open(|b| b).await;
        s.write("a.txt", "staged\n");
        s.git(&["add", "a.txt"]);
        s.write("a.txt", "staged then edited\n");
        s.write("untracked.txt", "stays\n");
        round_trip(
            &s,
            s.services
                .history
                .reset(&s.session, "HEAD", LocalResetMode::Hard, &ro()),
            RoundTripHooks {
                after_run: Some(Box::new(|_| {
                    assert_eq!(s.read("a.txt"), "a2\n");
                    assert_eq!(s.read("untracked.txt"), "stays\n");
                })),
                after_undo: Some(Box::new(|| {
                    assert_eq!(s.read("a.txt"), "staged then edited\n");
                })),
                changes: true,
            },
        )
        .await;
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn keep_refuses_when_local_changes_would_be_overwritten() {
    block(async {
        let s = open(|b| b).await;
        s.write("b.txt", "local\n");
        expect_err(
            s.services
                .history
                .reset(&s.session, "HEAD~2", LocalResetMode::Keep, &ro())
                .await,
            ErrorCode::WouldOverwrite,
        );
        assert_eq!(s.read("b.txt"), "local\n");
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn warns_before_dropping_published_commits_not_when_moving_forward() {
    block(async {
        let s = open(|b| b).await;
        s.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        let back = expect_ok(
            s.services
                .history
                .reset(&s.session, "HEAD~1", LocalResetMode::Mixed, &ro())
                .await,
        );
        let codes: Vec<&str> = back.warnings.iter().map(|w| w.code.as_str()).collect();
        assert_eq!(codes, ["reset.dropsPublished"]);
        let c = s.repo.oid("c").to_owned();
        let forward = expect_ok(
            s.services
                .history
                .reset(&s.session, &c, LocalResetMode::Mixed, &ro())
                .await,
        );
        assert!(forward.warnings.is_empty());
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn warns_when_a_published_commit_lies_below_unpublished_local_commits() {
    block(async {
        let s = open(|b| b).await;
        // origin/main is at `b`; `c` is local only. Dropping both drops the published `b`.
        let b = s.repo.oid("b").to_owned();
        let c = s.repo.oid("c").to_owned();
        s.git(&["update-ref", "refs/remotes/origin/main", &b]);
        let local = expect_ok(
            s.services
                .history
                .reset(&s.session, "HEAD~1", LocalResetMode::Soft, &ro())
                .await,
        );
        assert!(local.warnings.is_empty());
        s.git(&["reset", "-q", "--soft", &c]);
        let below = expect_ok(
            s.services
                .history
                .reset(&s.session, "HEAD~2", LocalResetMode::Soft, &ro())
                .await,
        );
        let codes: Vec<&str> = below.warnings.iter().map(|w| w.code.as_str()).collect();
        assert_eq!(codes, ["reset.dropsPublished"]);
        let details = below.warnings[0].details.clone().unwrap();
        assert_eq!(details.len(), 1);
        assert_eq!(details.get("commits"), Some(&WarningDetail::from(b)));
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn works_on_a_detached_head() {
    block(async {
        let s = open(|b| b).await;
        s.git(&["checkout", "-q", "--detach"]);
        round_trip(
            &s,
            s.services
                .history
                .reset(&s.session, "HEAD~1", LocalResetMode::Hard, &ro()),
            RoundTripHooks::default(),
        )
        .await;
        s.dispose().await;
    });
}

// revert

#[test]
#[ignore = "real-git"]
fn reverts_a_commit_undo_removes_the_revert_commit_redo_keeps_the_recorded_commit() {
    block(async {
        let s = open(|b| b).await;
        let b = oid(&s, "b");
        let rt = round_trip(
            &s,
            s.services
                .history
                .revert(&s.session, &[b], RevertRequest::default(), &ro()),
            RoundTripHooks {
                after_run: Some(Box::new(|_| assert_eq!(s.read("a.txt"), "a\n"))),
                ..RoundTripHooks::default()
            },
        )
        .await;
        assert_eq!(text(&s, &["rev-parse", "HEAD"]), rt.value.head);
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn reverts_several_commits_without_committing_the_revert_stays_in_progress_until_committed() {
    block(async {
        let s = open(|b| b).await;
        s.write("c.txt", "unrelated dirty\n");
        let before = s.state();
        expect_ok(
            s.services
                .history
                .revert(
                    &s.session,
                    &[oid(&s, "c"), oid(&s, "b")],
                    RevertRequest {
                        no_commit: true,
                        mainline: None,
                    },
                    &ro(),
                )
                .await,
        );
        let reverted = s.state();
        assert_eq!(s.read("a.txt"), "a\n");
        // Like git, the revert is in progress: undo waits until it is concluded.
        expect_err(s.undo().await, ErrorCode::OperationInProgress);
        expect_ok(
            s.services
                .commit
                .commit(
                    &s.session,
                    &CommitRequest {
                        message: "Revert b and c".to_owned(),
                        ..CommitRequest::default()
                    },
                    &ro(),
                )
                .await,
        );
        expect_ok(s.undo().await);
        assert_eq!(s.state().index, reverted.index);
        expect_ok(s.undo().await);
        assert_eq!(s.state(), before);
        assert_eq!(s.read("c.txt"), "unrelated dirty\n");
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn reverts_a_merge_with_a_mainline_parent_refuses_without_one() {
    block(async {
        let s = open(|b| {
            b.branch("topic", BranchOptions::checkout())
                .commit("t", CommitOptions::with_files([("topic.txt", "topic\n")]))
                .checkout("main", CheckoutOptions::default())
                .commit("m1", CommitOptions::with_files([("main.txt", "main\n")]))
                .merge(["topic"], MergeOptions::label("merge"))
        })
        .await;
        let merge = oid(&s, "merge");
        expect_err(
            s.services
                .history
                .revert(
                    &s.session,
                    std::slice::from_ref(&merge),
                    RevertRequest::default(),
                    &ro(),
                )
                .await,
            ErrorCode::InvalidArgument,
        );
        round_trip(
            &s,
            s.services.history.revert(
                &s.session,
                std::slice::from_ref(&merge),
                RevertRequest {
                    no_commit: false,
                    mainline: Some(1),
                },
                &ro(),
            ),
            RoundTripHooks {
                after_run: Some(Box::new(|_| assert!(!s.exists("topic.txt")))),
                ..RoundTripHooks::default()
            },
        )
        .await;
        s.dispose().await;
    });
}
