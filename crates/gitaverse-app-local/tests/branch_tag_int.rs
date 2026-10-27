//! Port of `local/branch-tag.int.test.ts`: branch and tag commands on real repositories, each
//! with undo/redo against the observable state: create/delete/rename (upstreams follow),
//! checkout under every local-changes policy, tags lightweight and annotated, rename and move.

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

use gitaverse_app_local::{
    BranchCreateRequest, CheckoutPolicy, CheckoutRequest, CheckoutResult, TagCreateRequest,
};
use gitaverse_application_testing::local::{RoundTripHooks, expect_err, expect_ok, round_trip};
use gitaverse_git_fixtures::{
    BranchOptions, CheckoutOptions, CommitOptions, GitCallOptions, HeadKind, HeadState,
    with_external_git,
};
use gitaverse_kernel::ErrorCode;
use support::block;
use support::real::{Stack, open_with, ro};

async fn open() -> Stack {
    open_with(|b| {
        b.commit(
            "a",
            CommitOptions::with_files([("README.md", "hello\n"), ("shared.txt", "base\n")]),
        )
        .branch("feature", BranchOptions::checkout())
        .commit(
            "f",
            CommitOptions::with_files([
                ("feature.txt", "feature\n"),
                ("shared.txt", "feature side\n"),
            ]),
        )
        .checkout("main", CheckoutOptions::default())
        .commit("b", CommitOptions::with_files([("main.txt", "main\n")]))
    })
    .await
}

fn add_origin(s: &Stack) {
    s.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
    s.git(&[
        "config",
        "remote.origin.url",
        "https://example.invalid/r.git",
    ]);
    s.git(&[
        "config",
        "remote.origin.fetch",
        "+refs/heads/*:refs/remotes/origin/*",
    ]);
}

fn git(s: &Stack, args: &[&str]) -> String {
    s.git(args).trim().to_owned()
}

fn exit_code(s: &Stack, args: &[&str]) -> i32 {
    s.repo
        .git_with(args, &GitCallOptions::expect_fail())
        .unwrap()
        .code
}

fn names(n: &[&str]) -> Vec<String> {
    n.iter().map(|x| (*x).to_owned()).collect()
}

fn checkout(policy: CheckoutPolicy) -> CheckoutRequest {
    CheckoutRequest {
        policy,
        ..CheckoutRequest::default()
    }
}

// branches

#[test]
#[ignore = "real-git"]
fn creates_a_branch_undo_deletes_it_redo_re_creates_it_at_the_same_commit() {
    block(async {
        let s = open().await;
        let rt = round_trip(
            &s,
            s.services.branch.create(
                &s.session,
                "topic/one",
                &BranchCreateRequest {
                    start_point: Some("feature".to_owned()),
                    ..BranchCreateRequest::default()
                },
                &ro(),
            ),
            RoundTripHooks::default(),
        )
        .await;
        assert_eq!(rt.value.ref_name, "refs/heads/topic/one");
        assert_eq!(rt.value.oid, s.repo.oid("f"));
        expect_err(
            s.services
                .branch
                .create(
                    &s.session,
                    "topic/one",
                    &BranchCreateRequest::default(),
                    &ro(),
                )
                .await,
            ErrorCode::PreconditionFailed,
        );
        expect_err(
            s.services
                .branch
                .create(
                    &s.session,
                    "bad..name",
                    &BranchCreateRequest::default(),
                    &ro(),
                )
                .await,
            ErrorCode::InvalidArgument,
        );
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn force_moves_an_existing_branch_undo_moves_it_back() {
    block(async {
        let s = open().await;
        round_trip(
            &s,
            s.services.branch.create(
                &s.session,
                "feature",
                &BranchCreateRequest {
                    start_point: Some("main".to_owned()),
                    force: true,
                    track: false,
                },
                &ro(),
            ),
            RoundTripHooks::default(),
        )
        .await;
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn creates_a_tracking_branch_undo_removes_its_upstream_config_too() {
    block(async {
        let s = open().await;
        let f = s.repo.oid("f").to_owned();
        s.git(&["update-ref", "refs/remotes/origin/feature", &f]);
        s.git(&[
            "config",
            "remote.origin.url",
            "https://example.invalid/r.git",
        ]);
        s.git(&[
            "config",
            "remote.origin.fetch",
            "+refs/heads/*:refs/remotes/origin/*",
        ]);
        let rt = round_trip(
            &s,
            s.services.branch.create(
                &s.session,
                "tracked",
                &BranchCreateRequest {
                    start_point: Some("origin/feature".to_owned()),
                    track: true,
                    force: false,
                },
                &ro(),
            ),
            RoundTripHooks::default(),
        )
        .await;
        assert_eq!(
            rt.value.upstream.as_deref(),
            Some("refs/remotes/origin/feature")
        );
        expect_ok(s.undo().await);
        assert_ne!(
            exit_code(&s, &["config", "--get", "branch.tracked.merge"]),
            0
        );
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn deletes_several_branches_undo_re_creates_them_with_their_upstream() {
    block(async {
        let s = open().await;
        s.git(&["branch", "other", "feature"]);
        add_origin(&s);
        s.git(&["branch", "--set-upstream-to=origin/main", "other"]);
        round_trip(
            &s,
            s.services.branch.delete(
                &s.session,
                &names(&["feature", "other"]),
                false,
                true,
                &ro(),
            ),
            RoundTripHooks {
                after_undo: Some(Box::new(|| {
                    assert_eq!(
                        git(&s, &["config", "--get", "branch.other.merge"]),
                        "refs/heads/main"
                    );
                })),
                ..RoundTripHooks::default()
            },
        )
        .await;
        expect_err(
            s.services
                .branch
                .delete(&s.session, &names(&["main"]), false, false, &ro())
                .await,
            ErrorCode::PreconditionFailed,
        );
        expect_err(
            s.services
                .branch
                .delete(&s.session, &names(&["nope"]), false, false, &ro())
                .await,
            ErrorCode::NotFound,
        );
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn refuses_to_delete_an_unmerged_branch_without_force() {
    block(async {
        let s = open().await;
        expect_err(
            s.services
                .branch
                .delete(&s.session, &names(&["feature"]), false, false, &ro())
                .await,
            ErrorCode::PreconditionFailed,
        );
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn a_failing_bulk_delete_puts_back_the_branches_it_already_deleted() {
    block(async {
        let s = open().await;
        add_origin(&s);
        s.git(&["branch", "--track", "merged", "origin/main"]);
        let listing = [
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/heads",
            "refs/remotes",
        ];
        let before = git(&s, &listing);
        // `merged` goes first and succeeds; the unmerged `feature` then fails without force.
        expect_err(
            s.services
                .branch
                .delete(
                    &s.session,
                    &names(&["merged", "feature"]),
                    false,
                    false,
                    &ro(),
                )
                .await,
            ErrorCode::PreconditionFailed,
        );
        assert_eq!(git(&s, &listing), before);
        assert_eq!(
            git(&s, &["config", "--get", "branch.merged.merge"]),
            "refs/heads/main"
        );
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn deletes_a_remote_tracking_branch_locally_undo_restores_it() {
    block(async {
        let s = open().await;
        s.git(&["update-ref", "refs/remotes/origin/gone", "HEAD"]);
        round_trip(
            &s,
            s.services
                .branch
                .delete(&s.session, &names(&["origin/gone"]), true, false, &ro()),
            RoundTripHooks::default(),
        )
        .await;
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn renames_the_checked_out_branch_head_follows_undo_renames_back() {
    block(async {
        let s = open().await;
        let rt = round_trip(
            &s,
            s.services
                .branch
                .rename(&s.session, "main", "trunk", false, &ro()),
            RoundTripHooks::default(),
        )
        .await;
        assert_eq!(rt.after.head.ref_name.as_deref(), Some("refs/heads/trunk"));
        expect_err(
            s.services
                .branch
                .rename(&s.session, "trunk", "feature", false, &ro())
                .await,
            ErrorCode::PreconditionFailed,
        );
        expect_err(
            s.services
                .branch
                .rename(&s.session, "main", "other", false, &ro())
                .await,
            ErrorCode::NotFound,
        );
        expect_err(
            s.services
                .branch
                .rename(&s.session, "trunk", "trunk", false, &ro())
                .await,
            ErrorCode::InvalidArgument,
        );
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn renames_over_an_existing_branch_with_force_undo_restores_both() {
    block(async {
        let s = open().await;
        round_trip(
            &s,
            s.services
                .branch
                .rename(&s.session, "feature", "main-copy", false, &ro()),
            RoundTripHooks::default(),
        )
        .await;
        s.git(&["branch", "victim", "HEAD"]);
        round_trip(
            &s,
            s.services
                .branch
                .rename(&s.session, "main-copy", "victim", true, &ro()),
            RoundTripHooks::default(),
        )
        .await;
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn sets_and_unsets_the_upstream_undo_restores_the_previous_one() {
    block(async {
        let s = open().await;
        add_origin(&s);
        let merge = || exit_code(&s, &["config", "--get", "branch.main.merge"]);
        round_trip(
            &s,
            s.services
                .branch
                .set_upstream(&s.session, "main", Some("origin/main"), &ro()),
            RoundTripHooks {
                changes: false,
                after_run: Some(Box::new(|_| assert_eq!(merge(), 0))),
                after_undo: Some(Box::new(|| assert_ne!(merge(), 0))),
            },
        )
        .await;
        expect_ok(
            s.services
                .branch
                .set_upstream(&s.session, "main", Some("origin/main"), &ro())
                .await,
        );
        round_trip(
            &s,
            s.services
                .branch
                .set_upstream(&s.session, "main", None, &ro()),
            RoundTripHooks {
                changes: false,
                after_undo: Some(Box::new(|| {
                    assert_eq!(
                        git(&s, &["config", "--get", "branch.main.merge"]),
                        "refs/heads/main"
                    );
                })),
                ..RoundTripHooks::default()
            },
        )
        .await;
        expect_err(
            s.services
                .branch
                .set_upstream(&s.session, "main", Some("origin/none"), &ro())
                .await,
            ErrorCode::NotFound,
        );
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn undo_refuses_undo_conflict_after_the_branch_moved_behind_our_back() {
    block(async {
        let s = open().await;
        expect_ok(
            s.services
                .branch
                .create(&s.session, "moving", &BranchCreateRequest::default(), &ro())
                .await,
        );
        with_external_git(&s.repo, |g| g(&["branch", "-f", "moving", "feature"])).unwrap();
        expect_err(s.undo().await, ErrorCode::UndoConflict);
        assert_eq!(git(&s, &["rev-parse", "moving"]), s.repo.oid("f"));
        s.dispose().await;
    });
}

// checkout

#[test]
#[ignore = "real-git"]
fn switches_branches_on_a_clean_tree_undo_switches_back() {
    block(async {
        let s = open().await;
        let rt = round_trip(
            &s,
            s.services.branch.checkout(
                &s.session,
                "feature",
                &checkout(CheckoutPolicy::Refuse),
                &ro(),
            ),
            RoundTripHooks::default(),
        )
        .await;
        assert_eq!(
            rt.after.head.ref_name.as_deref(),
            Some("refs/heads/feature")
        );
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn refuses_with_local_changes_under_refuse_journaling_nothing() {
    block(async {
        let s = open().await;
        s.write("README.md", "dirty\n");
        expect_err(
            s.services
                .branch
                .checkout(
                    &s.session,
                    "feature",
                    &checkout(CheckoutPolicy::Refuse),
                    &ro(),
                )
                .await,
            ErrorCode::UnstagedChanges,
        );
        assert!(s.journal.entries(&s.session).is_empty());
        assert_eq!(s.read("README.md"), "dirty\n");
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn carries_local_changes_over_with_autostash_undo_brings_them_back_to_the_old_branch() {
    block(async {
        let s = open().await;
        s.write("README.md", "dirty\n");
        round_trip(
            &s,
            s.services.branch.checkout(
                &s.session,
                "feature",
                &checkout(CheckoutPolicy::Autostash),
                &ro(),
            ),
            RoundTripHooks {
                after_run: Some(Box::new(|_: &CheckoutResult| {
                    assert_eq!(s.read("README.md"), "dirty\n");
                    assert_eq!(s.read("feature.txt"), "feature\n");
                    assert_eq!(git(&s, &["stash", "list"]), "");
                })),
                after_undo: Some(Box::new(|| assert_eq!(s.read("README.md"), "dirty\n"))),
                changes: true,
            },
        )
        .await;
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn keeps_the_autostash_when_it_conflicts_with_the_new_branch() {
    block(async {
        let s = open().await;
        s.write("shared.txt", "local edit\n");
        let r = expect_ok(
            s.services
                .branch
                .checkout(
                    &s.session,
                    "feature",
                    &checkout(CheckoutPolicy::Autostash),
                    &ro(),
                )
                .await,
        );
        assert_eq!(r.value.stash_left.as_deref().map(str::len), Some(40));
        assert_ne!(git(&s, &["stash", "list"]), "");
        // The conflicted index cannot be recorded: the command succeeds without an undo entry.
        assert!(r.warnings.iter().any(|w| w.code == "undo.unavailable"));
        expect_err(s.undo().await, ErrorCode::NotFound);
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn discards_local_changes_with_force_undo_restores_them() {
    block(async {
        let s = open().await;
        s.write("shared.txt", "local edit\n");
        s.write("untracked.txt", "keep me\n");
        round_trip(
            &s,
            s.services.branch.checkout(
                &s.session,
                "feature",
                &checkout(CheckoutPolicy::Force),
                &ro(),
            ),
            RoundTripHooks {
                after_run: Some(Box::new(|_: &CheckoutResult| {
                    assert_eq!(s.read("shared.txt"), "feature side\n");
                })),
                after_undo: Some(Box::new(|| {
                    assert_eq!(s.read("shared.txt"), "local edit\n");
                    assert_eq!(s.read("untracked.txt"), "keep me\n");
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
fn creates_and_checks_out_a_branch_or_detaches_undo_removes_the_branch() {
    block(async {
        let s = open().await;
        let a = s.repo.oid("a").to_owned();
        let rt = round_trip(
            &s,
            s.services.branch.checkout(
                &s.session,
                &a,
                &CheckoutRequest {
                    policy: CheckoutPolicy::Refuse,
                    create_branch: Some("from-a".to_owned()),
                    detach: false,
                },
                &ro(),
            ),
            RoundTripHooks::default(),
        )
        .await;
        assert_eq!(
            rt.after.refs.get("refs/heads/from-a").map(String::as_str),
            Some(a.as_str())
        );
        expect_ok(s.undo().await);
        assert!(!s.state().refs.contains_key("refs/heads/from-a"));
        let detached = round_trip(
            &s,
            s.services.branch.checkout(
                &s.session,
                "feature",
                &CheckoutRequest {
                    policy: CheckoutPolicy::Refuse,
                    create_branch: None,
                    detach: true,
                },
                &ro(),
            ),
            RoundTripHooks::default(),
        )
        .await;
        assert_eq!(
            detached.after.head,
            HeadState {
                kind: HeadKind::Detached,
                ref_name: None,
                oid: Some(s.repo.oid("f").to_owned()),
            }
        );
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn returns_from_a_detached_head_on_undo() {
    block(async {
        let s = open().await;
        let a = s.repo.oid("a").to_owned();
        s.git(&["checkout", "-q", "--detach", &a]);
        round_trip(
            &s,
            s.services.branch.checkout(
                &s.session,
                "main",
                &checkout(CheckoutPolicy::Refuse),
                &ro(),
            ),
            RoundTripHooks::default(),
        )
        .await;
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn refuses_an_unknown_target() {
    block(async {
        let s = open().await;
        expect_err(
            s.services
                .branch
                .checkout(
                    &s.session,
                    "no-such-branch",
                    &checkout(CheckoutPolicy::Refuse),
                    &ro(),
                )
                .await,
            ErrorCode::UnknownRevision,
        );
        s.dispose().await;
    });
}

// tags

#[test]
#[ignore = "real-git"]
fn creates_lightweight_and_annotated_tags_undo_deletes_them() {
    block(async {
        let s = open().await;
        round_trip(
            &s,
            s.services
                .tag
                .create(&s.session, "v1", &TagCreateRequest::default(), &ro()),
            RoundTripHooks::default(),
        )
        .await;
        round_trip(
            &s,
            s.services.tag.create(
                &s.session,
                "v2",
                &TagCreateRequest {
                    message: Some("Release 2\n\nNotes.".to_owned()),
                    target: Some("feature".to_owned()),
                    ..TagCreateRequest::default()
                },
                &ro(),
            ),
            RoundTripHooks::default(),
        )
        .await;
        assert_eq!(git(&s, &["cat-file", "-t", "v2"]), "tag");
        expect_err(
            s.services
                .tag
                .create(&s.session, "v1", &TagCreateRequest::default(), &ro())
                .await,
            ErrorCode::PreconditionFailed,
        );
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn deletes_tags_undo_brings_them_back_annotated_objects_included() {
    block(async {
        let s = open().await;
        s.git(&["tag", "light"]);
        s.git(&["tag", "-a", "-m", "annotated", "heavy", "feature"]);
        round_trip(
            &s,
            s.services
                .tag
                .delete(&s.session, &names(&["light", "heavy"]), &ro()),
            RoundTripHooks::default(),
        )
        .await;
        expect_err(
            s.services
                .tag
                .delete(&s.session, &names(&["missing"]), &ro())
                .await,
            ErrorCode::NotFound,
        );
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn renames_in_one_command_create_plus_delete_annotations_are_kept() {
    block(async {
        let s = open().await;
        s.git(&["tag", "-a", "-m", "Release notes", "old-name"]);
        let journaled = s.journal.entries(&s.session).len();
        let rt = round_trip(
            &s,
            s.services
                .tag
                .rename(&s.session, "old-name", "new-name", &ro()),
            RoundTripHooks {
                after_run: Some(Box::new(|_| {
                    assert_eq!(
                        git(
                            &s,
                            &["tag", "-l", "--format=%(contents:subject)", "new-name"]
                        ),
                        "Release notes"
                    );
                    assert_eq!(git(&s, &["tag", "-l", "old-name"]), "");
                })),
                ..RoundTripHooks::default()
            },
        )
        .await;
        assert_eq!(rt.value.ref_name, "refs/tags/new-name");
        assert_eq!(s.journal.entries(&s.session).len(), journaled + 1);
        s.git(&["tag", "light"]);
        round_trip(
            &s,
            s.services.tag.rename(&s.session, "light", "light2", &ro()),
            RoundTripHooks::default(),
        )
        .await;
        expect_err(
            s.services
                .tag
                .rename(&s.session, "light2", "new-name", &ro())
                .await,
            ErrorCode::PreconditionFailed,
        );
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn moves_lightweight_and_annotated_tags_undo_moves_them_back() {
    block(async {
        let s = open().await;
        let a = s.repo.oid("a").to_owned();
        s.git(&["tag", "light", &a]);
        s.git(&["tag", "-a", "-m", "moving release", "heavy", &a]);
        round_trip(
            &s,
            s.services
                .tag
                .move_to(&s.session, "light", "feature", &ro()),
            RoundTripHooks::default(),
        )
        .await;
        let f = s.repo.oid("f").to_owned();
        round_trip(
            &s,
            s.services
                .tag
                .move_to(&s.session, "heavy", "feature", &ro()),
            RoundTripHooks {
                after_run: Some(Box::new(|_| {
                    assert_eq!(git(&s, &["rev-parse", "heavy^{commit}"]), f);
                    assert_eq!(
                        git(&s, &["tag", "-l", "--format=%(contents:subject)", "heavy"]),
                        "moving release"
                    );
                })),
                ..RoundTripHooks::default()
            },
        )
        .await;
        s.dispose().await;
    });
}
