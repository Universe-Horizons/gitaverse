//! Port of `local/commit.int.test.ts`: commit commands on real repositories: co-author
//! trailers, amend (published warning), reword, hooks that decline, templates, the first commit;
//! each with undo/redo against the observable state.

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

use std::sync::{Arc, Mutex, PoisonError};

use gitaverse_app_commands::OpEvent;
use gitaverse_app_local::{
    CheckoutPolicy, CheckoutRequest, CommitRequest, CommitTemplateSource, CommitTemplateView,
    LocalPathList, LocalResetMode,
};
use gitaverse_application_testing::local::{RoundTripHooks, expect_err, expect_ok, round_trip};
use gitaverse_domain::Identity;
use gitaverse_git_fixtures::{CommitOptions, ConflictSpec, HeadKind, RepoFixtureBuilder};
use gitaverse_kernel::{CallOptions, ErrorCode};
use support::block;
use support::real::{Stack, open_with, ro};

async fn open(build: impl FnOnce(RepoFixtureBuilder) -> RepoFixtureBuilder) -> Stack {
    open_with(|b| {
        build(b.commit(
            "a",
            CommitOptions::with_files([("README.md", "hello\n"), ("b.txt", "b\n")]),
        ))
    })
    .await
}

fn message_of(s: &Stack, rev: &str) -> String {
    s.git(&["log", "-1", "--format=%B", rev])
}

fn stage_file(s: &Stack, rel: &str, text: &str) {
    s.write(rel, text);
    s.git(&["add", "--", rel]);
}

fn req(message: &str) -> CommitRequest {
    CommitRequest {
        message: message.to_owned(),
        ..CommitRequest::default()
    }
}

#[test]
#[ignore = "real-git"]
fn commits_with_co_author_trailers_undo_moves_the_branch_back_keeping_the_staged_change() {
    block(async {
        let s = open(|b| b).await;
        stage_file(&s, "README.md", "v2\n");
        let request = CommitRequest {
            message: "Change readme\n\nBody text.".to_owned(),
            co_authors: vec![
                Identity::new("Ada Lovelace", "ada@example.com"),
                Identity::new("Dup", "ADA@example.com"),
                Identity::new("Grace Hopper", "grace@example.com"),
            ],
            ..CommitRequest::default()
        };
        let rt = round_trip(
            &s,
            s.services.commit.commit(&s.session, &request, &ro()),
            RoundTripHooks::default(),
        )
        .await;
        assert_eq!(rt.value.as_str().len(), 40);
        assert_eq!(
            message_of(&s, "HEAD"),
            "Change readme\n\nBody text.\n\nCo-authored-by: Ada Lovelace <ada@example.com>\nCo-authored-by: Grace Hopper <grace@example.com>\n\n"
        );
        expect_ok(s.undo().await);
        assert_eq!(s.state().index, rt.before.index);
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn makes_the_first_commit_of_an_unborn_branch_undo_makes_it_unborn_again() {
    block(async {
        let s = open_with(|b| b.files([("first.txt", "x\n")])).await;
        s.git(&["add", "first.txt"]);
        let rt = round_trip(
            &s,
            s.services.commit.commit(&s.session, &req("Initial"), &ro()),
            RoundTripHooks::default(),
        )
        .await;
        assert_eq!(rt.before.head.kind, HeadKind::Unborn);
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn reports_nothing_to_commit_and_journals_nothing() {
    block(async {
        let s = open(|b| b).await;
        expect_err(
            s.services
                .commit
                .commit(&s.session, &req("nothing"), &ro())
                .await,
            ErrorCode::NothingToCommit,
        );
        assert!(s.journal.entries(&s.session).is_empty());
        expect_ok(
            s.services
                .commit
                .commit(
                    &s.session,
                    &CommitRequest {
                        allow_empty: Some(true),
                        ..req("empty")
                    },
                    &ro(),
                )
                .await,
        );
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn amends_a_published_commit_gets_a_warning_undo_restores_the_old_commit() {
    block(async {
        let s = open(|b| b).await;
        s.git(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        stage_file(&s, "b.txt", "amended\n");
        let r = expect_ok(
            s.services
                .commit
                .commit(
                    &s.session,
                    &CommitRequest {
                        amend: Some(true),
                        ..req("a, amended")
                    },
                    &ro(),
                )
                .await,
        );
        let codes: Vec<&str> = r.warnings.iter().map(|w| w.code.as_str()).collect();
        assert_eq!(codes, ["commit.amendPublished"]);
        expect_ok(s.undo().await);
        assert_eq!(message_of(&s, "HEAD"), "a\n\n");
        expect_ok(s.redo().await);
        assert_eq!(message_of(&s, "HEAD"), "a, amended\n\n");
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn amends_an_unpublished_commit_without_warnings() {
    block(async {
        let s = open(|b| b.commit("local", CommitOptions::with_files([("c.txt", "c\n")]))).await;
        let a = s.repo.oid("a").to_owned();
        s.git(&["update-ref", "refs/remotes/origin/main", &a]);
        let r = expect_ok(
            s.services
                .commit
                .commit(
                    &s.session,
                    &CommitRequest {
                        amend: Some(true),
                        allow_empty: Some(true),
                        ..req("local, amended")
                    },
                    &ro(),
                )
                .await,
        );
        assert!(r.warnings.is_empty());
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn rewords_head_keeping_its_tree_and_the_staged_changes() {
    block(async {
        let s = open(|b| b).await;
        stage_file(&s, "README.md", "staged, not part of the reword\n");
        let tree = s.git(&["rev-parse", "HEAD^{tree}"]);
        round_trip(
            &s,
            s.services
                .commit
                .amend_message(&s.session, "Better subject\n\nMore.", &ro()),
            RoundTripHooks {
                after_run: Some(Box::new(|_: &gitaverse_domain::Oid| {
                    assert_eq!(message_of(&s, "HEAD"), "Better subject\n\nMore.\n\n");
                    assert_eq!(s.git(&["rev-parse", "HEAD^{tree}"]), tree);
                    assert_eq!(s.git(&["diff", "--cached", "--name-only"]), "README.md\n");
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
fn a_declining_hook_is_hook_rejected_with_its_output_op_output_carries_it_too() {
    block(async {
        let s = open(|b| b.hook("pre-commit", "echo \"lint failed: no semicolons\" >&2", 1)).await;
        stage_file(&s, "README.md", "v2\n");
        let outputs: Arc<Mutex<Vec<String>>> = Arc::default();
        let sink = Arc::clone(&outputs);
        let _subscription = s.executor.events.on(move |e| {
            if let OpEvent::Output { text, .. } = e {
                sink.lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(text.clone());
            }
        });
        let e = expect_err(
            s.services
                .commit
                .commit(&s.session, &req("blocked"), &ro())
                .await,
            ErrorCode::HookRejected,
        );
        let hook_output = e
            .details()
            .get("hookOutput")
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_owned();
        assert!(hook_output.contains("lint failed: no semicolons"));
        assert!(
            outputs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .join("")
                .contains("lint failed")
        );
        assert!(s.journal.entries(&s.session).is_empty());
        // `no_verify` skips the hook.
        expect_ok(
            s.services
                .commit
                .commit(
                    &s.session,
                    &CommitRequest {
                        no_verify: Some(true),
                        ..req("forced")
                    },
                    &ro(),
                )
                .await,
        );
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn reads_the_commit_template_without_comment_lines() {
    block(async {
        let s = open(|b| b).await;
        s.write(
            ".template",
            "Subject\n\n# explain why\nWhy:\n# trailing comment\n\n",
        );
        let o = CallOptions::default();
        assert_eq!(
            expect_ok(s.services.commit.template(&s.session, &o).await),
            CommitTemplateView {
                text: String::new(),
                source: CommitTemplateSource::None
            }
        );
        s.git(&["config", "commit.template", ".template"]);
        assert_eq!(
            expect_ok(s.services.commit.template(&s.session, &o).await),
            CommitTemplateView {
                text: "Subject\n\nWhy:".to_owned(),
                source: CommitTemplateSource::Repo
            }
        );
        s.git(&["config", "core.commentChar", ";"]);
        assert!(
            expect_ok(s.services.commit.template(&s.session, &o).await)
                .text
                .contains("# explain why")
        );
        s.git(&["config", "commit.template", "missing.txt"]);
        expect_err(
            s.services.commit.template(&s.session, &o).await,
            ErrorCode::NotFound,
        );
        assert!(s.read(".template").contains("Subject"));
        s.dispose().await;
    });
}

#[test]
#[ignore = "real-git"]
fn concludes_a_merge_after_its_conflicts_were_resolved() {
    block(async {
        let s = open(|b| {
            b.conflict(ConflictSpec {
                path: Some("conflict.txt".to_owned()),
                ..ConflictSpec::default()
            })
        })
        .await;
        // Commands that would clobber the merge are blocked; staging and commit are not.
        expect_err(
            s.services
                .history
                .reset(&s.session, "HEAD", LocalResetMode::Hard, &ro())
                .await,
            ErrorCode::OperationInProgress,
        );
        expect_err(
            s.services
                .branch
                .checkout(
                    &s.session,
                    "main",
                    &CheckoutRequest {
                        policy: CheckoutPolicy::Force,
                        ..CheckoutRequest::default()
                    },
                    &ro(),
                )
                .await,
            ErrorCode::OperationInProgress,
        );
        s.write("conflict.txt", "resolved\n");
        expect_ok(
            s.services
                .staging
                .stage(
                    &s.session,
                    &LocalPathList::Paths(vec!["conflict.txt".to_owned()]),
                    &ro(),
                )
                .await,
        );
        expect_ok(
            s.services
                .commit
                .commit(&s.session, &req("Merge resolved"), &ro())
                .await,
        );
        assert_eq!(message_of(&s, "HEAD"), "Merge resolved\n\n");
        let parents = s.git(&["log", "-1", "--format=%P"]);
        assert_eq!(parents.trim().split(' ').count(), 2);
        s.dispose().await;
    });
}
