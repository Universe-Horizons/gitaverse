//! Port of `pull-requests.test.ts`: list, get, create, merge, review and diff.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

mod support;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use futures_lite::future::{block_on, poll_once};
use gitaverse_kernel::{AppError, CallOptions, CancellationToken};
use gitaverse_ports::{
    HostedDiffSide, HostedMergeMethod, HostedMergeResult, HostedMergeSpec, HostedPageQuery,
    HostedPrHead, HostedPrQuery, HostedPrSpec, HostedPrState, HostedPrStateFilter,
    HostedPullRequest, HostedRepoId, HostedReview, HostedReviewComment, HostedReviewEvent,
    HostedReviewSpec, HostedReviewState, HostingProviderPort,
};
use gitaverse_testing::{FakeClock, FakeHttpResponse};
use serde_json::{Value, json};
use support::fake_azure::FakeChange;
use support::{
    HangingClock, Harness, TestClock, code, detail, make_harness, make_harness_with, must, none,
    reason, repo, sha, with_cancel,
};

fn spec() -> HostedPrSpec {
    HostedPrSpec {
        title: "New feature".into(),
        body: "Body ünï".into(),
        head: HostedPrHead {
            branch: "topic".into(),
            repo: None,
        },
        base: "main".into(),
        draft: false,
        reviewers: Vec::new(),
        assignees: Vec::new(),
        labels: Vec::new(),
    }
}

fn numbers(items: &[HostedPullRequest]) -> Vec<u64> {
    items.iter().map(|p| p.number).collect()
}

fn state(s: HostedPrStateFilter) -> HostedPrQuery {
    HostedPrQuery {
        state: Some(s),
        ..HostedPrQuery::default()
    }
}

fn last_q(h: &Harness, key: &str) -> Option<String> {
    h.azure
        .log()
        .last()
        .and_then(|l| l.q(key).map(str::to_owned))
}

fn first_body(h: &Harness, method: &str, pred: impl Fn(&str) -> bool) -> Option<Value> {
    h.azure
        .log()
        .into_iter()
        .find(|l| l.method == method && pred(&l.path))
        .and_then(|l| l.body)
}

async fn list(h: &Harness, q: &HostedPrQuery) -> Vec<u64> {
    numbers(&must(h.provider.pull_requests().list(&repo(), q, &none()).await).items)
}

#[test]
fn lists_open_pull_requests_by_default_and_maps_the_query_to_azure_criteria() {
    block_on(async {
        let h = make_harness();
        let page = must(
            h.provider
                .pull_requests()
                .list(&repo(), &HostedPrQuery::default(), &none())
                .await,
        );
        assert_eq!(numbers(&page.items), [7]);
        assert_eq!(page.next_cursor, None);
        assert_eq!(
            last_q(&h, "searchCriteria.status").as_deref(),
            Some("active")
        );
        assert_eq!(last_q(&h, "$top").as_deref(), Some("31"));
        assert_eq!(last_q(&h, "api-version").as_deref(), Some("7.1"));
    });
}

#[test]
fn state_open_closed_merged_all() {
    block_on(async {
        for (s, expected) in [
            (HostedPrStateFilter::Open, vec![7]),
            (HostedPrStateFilter::Closed, vec![8]),
            (HostedPrStateFilter::Merged, vec![9]),
            (HostedPrStateFilter::All, vec![9, 8, 7]),
        ] {
            let h = make_harness();
            assert_eq!(list(&h, &state(s)).await, expected, "{s:?}");
        }
    });
}

#[test]
fn filters_by_head_and_base_branch_including_the_owner_branch_form() {
    block_on(async {
        let h = make_harness();
        let head = |b: &str| HostedPrQuery {
            head: Some(b.into()),
            ..HostedPrQuery::default()
        };
        assert_eq!(list(&h, &head("feature")).await, [7]);
        assert_eq!(list(&h, &head("someone:feature")).await, [7]);
        assert!(list(&h, &head("nope")).await.is_empty());
        let base = HostedPrQuery {
            base: Some("main".into()),
            ..state(HostedPrStateFilter::All)
        };
        assert_eq!(list(&h, &base).await.len(), 3);
        assert_eq!(
            last_q(&h, "searchCriteria.targetRefName").as_deref(),
            Some("refs/heads/main")
        );
    });
}

#[test]
fn sends_guid_authors_and_reviewers_to_the_server_filters_logins_and_names_locally() {
    block_on(async {
        let h = make_harness();
        let q = HostedPrQuery {
            author: Some("55555555-5555-4555-8555-555555555555".into()),
            reviewer: Some("66666666-6666-4666-8666-666666666666".into()),
            ..HostedPrQuery::default()
        };
        let _ = h.provider.pull_requests().list(&repo(), &q, &none()).await;
        assert_eq!(
            last_q(&h, "searchCriteria.creatorId").as_deref(),
            Some("55555555-5555-4555-8555-555555555555")
        );
        assert_eq!(
            last_q(&h, "searchCriteria.reviewerId").as_deref(),
            Some("66666666-6666-4666-8666-666666666666")
        );
        let author = |a: &str| HostedPrQuery {
            author: Some(a.into()),
            ..HostedPrQuery::default()
        };
        assert_eq!(list(&h, &author("ADA@example.com")).await.len(), 1);
        assert_eq!(list(&h, &author("Ada Lovelace")).await.len(), 1);
        assert_eq!(list(&h, &author("nobody")).await.len(), 0);
        assert_eq!(last_q(&h, "searchCriteria.creatorId"), None);
        let reviewer = |r: &str| HostedPrQuery {
            reviewer: Some(r.into()),
            ..HostedPrQuery::default()
        };
        assert_eq!(list(&h, &reviewer("grace@example.com")).await.len(), 1);
        assert_eq!(list(&h, &reviewer("nobody")).await.len(), 0);
    });
}

#[test]
fn searches_titles_case_insensitively() {
    block_on(async {
        let h = make_harness();
        let search = |s: &str| HostedPrQuery {
            search: Some(s.into()),
            ..state(HostedPrStateFilter::All)
        };
        assert_eq!(list(&h, &search("LOGIN")).await, [7]);
        assert_eq!(list(&h, &search("  ")).await.len(), 3);
    });
}

#[test]
fn refuses_the_assignee_filter_azure_has_no_assignees() {
    block_on(async {
        let h = make_harness();
        let q = HostedPrQuery {
            assignee: Some("x".into()),
            ..HostedPrQuery::default()
        };
        let r = h.provider.pull_requests().list(&repo(), &q, &none()).await;
        assert_eq!(code(&r), "Unsupported");
        assert_eq!(detail(&r, "feature"), json!("pullRequests.assignee"));
        assert!(h.http.requests().is_empty());
    });
}

#[test]
fn pages_with_an_opaque_cursor_and_asks_for_one_extra_item_to_know_about_the_next_page() {
    block_on(async {
        let h = make_harness();
        let paged = |cursor: Option<String>| HostedPrQuery {
            page: HostedPageQuery {
                cursor,
                per_page: Some(2),
            },
            ..state(HostedPrStateFilter::All)
        };
        let pulls = h.provider.pull_requests();
        let first = must(pulls.list(&repo(), &paged(None), &none()).await);
        assert_eq!(numbers(&first.items), [9, 8]);
        assert_eq!(first.next_cursor.as_deref(), Some("skip:2"));
        assert_eq!(last_q(&h, "$top").as_deref(), Some("3"));
        let second = must(
            pulls
                .list(&repo(), &paged(first.next_cursor), &none())
                .await,
        );
        assert_eq!(numbers(&second.items), [7]);
        assert_eq!(second.next_cursor, None);
        assert_eq!(last_q(&h, "$skip").as_deref(), Some("2"));
    });
}

#[test]
fn clamps_per_page_to_1_100_and_rejects_foreign_cursors() {
    block_on(async {
        let h = make_harness();
        let pulls = h.provider.pull_requests();
        let per_page = |n: Option<u32>| HostedPrQuery {
            page: HostedPageQuery {
                cursor: None,
                per_page: n,
            },
            ..HostedPrQuery::default()
        };
        let _ = pulls.list(&repo(), &per_page(Some(0)), &none()).await;
        assert_eq!(last_q(&h, "$top").as_deref(), Some("2"));
        let _ = pulls.list(&repo(), &per_page(Some(100_000)), &none()).await;
        assert_eq!(last_q(&h, "$top").as_deref(), Some("101"));
        // TS `NaN` has no `u32` form; an absent page size is the default.
        let _ = pulls.list(&repo(), &per_page(None), &none()).await;
        assert_eq!(last_q(&h, "$top").as_deref(), Some("31"));
        for cursor in ["abc", "skip:-1", "skip:1e3", "skip:9999999999", "1"] {
            let q = HostedPrQuery {
                page: HostedPageQuery {
                    cursor: Some(cursor.into()),
                    per_page: None,
                },
                ..HostedPrQuery::default()
            };
            assert_eq!(
                code(&pulls.list(&repo(), &q, &none()).await),
                "InvalidArgument",
                "{cursor}"
            );
        }
    });
}

#[test]
fn rejects_owners_that_are_not_organization_project_without_a_request() {
    block_on(async {
        let h = make_harness();
        for owner in ["acme", "a/b/c"] {
            let id = HostedRepoId {
                owner: owner.into(),
                ..repo()
            };
            assert_eq!(
                code(
                    &h.provider
                        .pull_requests()
                        .list(&id, &HostedPrQuery::default(), &none())
                        .await
                ),
                "InvalidArgument"
            );
        }
        assert!(h.http.requests().is_empty());
    });
}

#[test]
fn skips_items_it_cannot_map_instead_of_failing_the_page() {
    block_on(async {
        let h = make_harness();
        h.azure.inject_status(
            |m, p| m == "GET" && p.ends_with("/pullrequests"),
            200,
            r#"{"value":[{"title":"no id"},{"pullRequestId":3,"title":"ok"}]}"#,
            true,
        );
        assert_eq!(list(&h, &HostedPrQuery::default()).await, [3]);
    });
}

#[test]
fn reports_a_malformed_body_as_parse_error() {
    block_on(async {
        let h = make_harness();
        h.azure.inject_status(
            |m, p| m == "GET" && p.ends_with("/pullrequests"),
            200,
            "<html>",
            true,
        );
        assert_eq!(
            code(
                &h.provider
                    .pull_requests()
                    .list(&repo(), &HostedPrQuery::default(), &none())
                    .await
            ),
            "ParseError"
        );
    });
}

#[test]
fn maps_the_pull_request_with_both_sides() {
    block_on(async {
        let h = make_harness();
        let pr = must(h.provider.pull_requests().get(&repo(), 7, &none()).await);
        assert_eq!(pr.number, 7);
        assert_eq!(pr.state, HostedPrState::Open);
        assert_eq!(
            (pr.head.ref_name.as_str(), pr.head.sha.clone()),
            ("feature", sha(2))
        );
        assert_eq!(
            (pr.base.ref_name.as_str(), pr.base.sha.clone()),
            ("main", sha(1))
        );
        assert_eq!(pr.review_state, HostedReviewState::ReviewRequired);
        assert_eq!(pr.mergeable, Some(true));
        assert_eq!(
            pr.web_url,
            "https://dev.azure.com/acme/Web/_git/app/pullrequest/7"
        );
    });
}

#[test]
fn rejects_invalid_numbers_without_a_request_and_reports_missing_ones() {
    block_on(async {
        let h = make_harness();
        // TS also refuses -3, 1.5 and NaN, which a `u64` cannot hold.
        assert_eq!(
            code(&h.provider.pull_requests().get(&repo(), 0, &none()).await),
            "InvalidArgument"
        );
        assert!(h.http.requests().is_empty());
        assert_eq!(
            code(&h.provider.pull_requests().get(&repo(), 4040, &none()).await),
            "NotFound"
        );
    });
}

#[test]
fn encodes_repository_names_with_spaces_and_unicode() {
    block_on(async {
        let h = make_harness();
        let id = HostedRepoId {
            name: "ünï app".into(),
            ..repo()
        };
        let _ = h.provider.pull_requests().get(&id, 1, &none()).await;
        assert!(
            h.http.requests()[0]
                .url
                .contains("/repositories/%C3%BCn%C3%AF%20app/pullrequests/1")
        );
    });
}

#[test]
fn creates_a_pull_request_with_refs_draft_flag_labels_and_resolved_reviewers() {
    block_on(async {
        let h = make_harness();
        let s = HostedPrSpec {
            draft: true,
            labels: vec!["ui".into(), "x".into()],
            reviewers: vec![
                "grace@example.com".into(),
                "Grace Hopper".into(),
                "55555555-5555-4555-8555-555555555555".into(),
            ],
            ..spec()
        };
        let pr = must(
            h.provider
                .pull_requests()
                .create(&repo(), &s, &none())
                .await,
        );
        assert_eq!(pr.title, "New feature");
        assert_eq!(pr.body, "Body ünï");
        assert!(pr.draft);
        assert_eq!(pr.state, HostedPrState::Open);
        assert_eq!(
            first_body(&h, "POST", |p| p.ends_with("/pullrequests")),
            Some(json!({
                "sourceRefName": "refs/heads/topic",
                "targetRefName": "refs/heads/main",
                "title": "New feature",
                "description": "Body ünï",
                "isDraft": true,
                "reviewers": [
                    { "id": "66666666-6666-4666-8666-666666666666" },
                    { "id": "55555555-5555-4555-8555-555555555555" },
                ],
                "labels": [{ "name": "ui" }, { "name": "x" }],
            }))
        );
    });
}

#[test]
fn does_not_double_prefix_full_ref_names_and_omits_empty_optional_fields() {
    block_on(async {
        let h = make_harness();
        let s = HostedPrSpec {
            head: HostedPrHead {
                branch: "refs/heads/topic".into(),
                repo: None,
            },
            base: "refs/heads/main".into(),
            ..spec()
        };
        must(
            h.provider
                .pull_requests()
                .create(&repo(), &s, &none())
                .await,
        );
        let body = first_body(&h, "POST", |_| true).unwrap();
        assert_eq!(body["sourceRefName"], "refs/heads/topic");
        for key in ["reviewers", "labels", "forkSource"] {
            assert!(body.get(key).is_none(), "{key}");
        }
    });
}

#[test]
fn refuses_a_duplicate_active_pull_request_as_already_exists() {
    block_on(async {
        let h = make_harness();
        let pulls = h.provider.pull_requests();
        must(pulls.create(&repo(), &spec(), &none()).await);
        let again = pulls.create(&repo(), &spec(), &none()).await;
        assert_eq!(code(&again), "PreconditionFailed");
        assert_eq!(reason(&again).as_deref(), Some("alreadyExists"));
    });
}

#[test]
fn validates_before_sending_anything() {
    block_on(async {
        let h = make_harness();
        let pulls = h.provider.pull_requests();
        let cases = [
            HostedPrSpec {
                title: "  ".into(),
                ..spec()
            },
            HostedPrSpec {
                base: String::new(),
                ..spec()
            },
            HostedPrSpec {
                head: HostedPrHead {
                    branch: " ".into(),
                    repo: None,
                },
                ..spec()
            },
        ];
        for s in &cases {
            assert_eq!(
                code(&pulls.create(&repo(), s, &none()).await),
                "InvalidArgument"
            );
        }
        let assigned = HostedPrSpec {
            assignees: vec!["x".into()],
            ..spec()
        };
        assert_eq!(
            code(&pulls.create(&repo(), &assigned, &none()).await),
            "Unsupported"
        );
        assert!(h.http.requests().is_empty());
    });
}

#[test]
fn fails_on_an_unknown_reviewer_without_creating_anything() {
    block_on(async {
        let h = make_harness();
        let s = HostedPrSpec {
            reviewers: vec!["grace@example.com".into(), "ghost@example.com".into()],
            ..spec()
        };
        let r = h
            .provider
            .pull_requests()
            .create(&repo(), &s, &none())
            .await;
        assert_eq!(code(&r), "InvalidArgument");
        assert_eq!(detail(&r, "login"), json!("ghost@example.com"));
        assert_eq!(h.azure.count("POST", |p| p.ends_with("pullrequests")), 0);
    });
}

#[test]
fn does_not_match_reviewers_by_substring() {
    block_on(async {
        let h = make_harness();
        let s = HostedPrSpec {
            reviewers: vec!["grace".into()],
            ..spec()
        };
        assert_eq!(
            code(
                &h.provider
                    .pull_requests()
                    .create(&repo(), &s, &none())
                    .await
            ),
            "InvalidArgument"
        );
    });
}

#[test]
fn de_duplicates_reviewers() {
    block_on(async {
        let h = make_harness();
        let s = HostedPrSpec {
            reviewers: vec!["grace@example.com".into(), "GRACE@example.com".into()],
            ..spec()
        };
        must(
            h.provider
                .pull_requests()
                .create(&repo(), &s, &none())
                .await,
        );
        let body = first_body(&h, "POST", |_| true).unwrap();
        assert_eq!(body["reviewers"].as_array().unwrap().len(), 1);
    });
}

#[test]
fn sends_the_fork_repository_id_when_the_head_lives_in_a_fork() {
    block_on(async {
        let h = make_harness();
        let s = HostedPrSpec {
            head: HostedPrHead {
                branch: "topic".into(),
                repo: Some(HostedRepoId {
                    name: "app-fork".into(),
                    ..repo()
                }),
            },
            ..spec()
        };
        let pr = must(
            h.provider
                .pull_requests()
                .create(&repo(), &s, &none())
                .await,
        );
        let body = first_body(&h, "POST", |p| p.ends_with("/pullrequests")).unwrap();
        assert_eq!(
            body["forkSource"]["repository"]["id"],
            "33333333-3333-4333-8333-333333333333"
        );
        assert_eq!(pr.head.repo.unwrap().name, "app-fork");
    });
}

#[test]
fn treats_a_head_repo_equal_to_the_base_any_case_as_the_same_repository() {
    block_on(async {
        let h = make_harness();
        let s = HostedPrSpec {
            head: HostedPrHead {
                branch: "topic".into(),
                repo: Some(HostedRepoId {
                    host: "dev.azure.com".into(),
                    owner: "ACME/web".into(),
                    name: "APP".into(),
                }),
            },
            ..spec()
        };
        must(
            h.provider
                .pull_requests()
                .create(&repo(), &s, &none())
                .await,
        );
        assert!(
            first_body(&h, "POST", |_| true)
                .unwrap()
                .get("forkSource")
                .is_none()
        );
    });
}

#[test]
fn does_not_repeat_a_creation_that_failed_with_503() {
    block_on(async {
        let h = make_harness();
        h.azure.inject_status(
            |m, p| m == "POST" && p.ends_with("/pullrequests"),
            503,
            r#"{"message":"busy"}"#,
            true,
        );
        let r = h
            .provider
            .pull_requests()
            .create(&repo(), &spec(), &none())
            .await;
        assert_eq!(code(&r), "Io");
        assert_eq!(h.azure.count("POST", |p| p.ends_with("pullrequests")), 1);
        assert_eq!(h.azure.state().prs.len(), 3);
    });
}

fn merge_spec(method: HostedMergeMethod) -> HostedMergeSpec {
    HostedMergeSpec::new(method)
}

async fn merge(h: &Harness, s: &HostedMergeSpec) -> gitaverse_kernel::Result<HostedMergeResult> {
    h.provider
        .pull_requests()
        .merge(&repo(), 7, s, &none())
        .await
}

fn completion(h: &Harness) -> Value {
    first_body(h, "PATCH", |_| true).unwrap()["completionOptions"].clone()
}

#[test]
fn maps_merge_squash_rebase_to_the_azure_strategy_and_reports_the_merge_commit() {
    block_on(async {
        for (method, strategy) in [
            (HostedMergeMethod::Merge, "noFastForward"),
            (HostedMergeMethod::Squash, "squash"),
            (HostedMergeMethod::Rebase, "rebase"),
        ] {
            let h = make_harness();
            let r = must(merge(&h, &merge_spec(method)).await);
            assert_eq!(
                r,
                HostedMergeResult {
                    merged: true,
                    sha: Some(sha(0xabc)),
                }
            );
            let patch = first_body(&h, "PATCH", |_| true).unwrap();
            assert_eq!(patch["status"], "completed");
            assert_eq!(patch["lastMergeSourceCommit"]["commitId"], sha(2).as_str());
            assert_eq!(patch["completionOptions"]["mergeStrategy"], strategy);
            assert_eq!(patch["completionOptions"]["deleteSourceBranch"], false);
            assert!(
                patch["completionOptions"]
                    .get("mergeCommitMessage")
                    .is_none()
            );
        }
    });
}

/// Only `delete_branch: Some(true)` deletes (TS `deleteSourceBranch: spec.deleteBranch === true`).
#[test]
fn an_unset_or_false_delete_branch_keeps_the_source_branch() {
    block_on(async {
        for delete_branch in [None, Some(false)] {
            let h = make_harness();
            let s = HostedMergeSpec {
                delete_branch,
                ..merge_spec(HostedMergeMethod::Merge)
            };
            must(merge(&h, &s).await);
            assert_eq!(
                completion(&h)["deleteSourceBranch"],
                false,
                "{delete_branch:?}"
            );
        }
    });
}

#[test]
fn passes_branch_deletion_and_combines_title_and_message() {
    block_on(async {
        let h = make_harness();
        let s = HostedMergeSpec {
            delete_branch: Some(true),
            title: Some("T".into()),
            message: Some("M".into()),
            ..merge_spec(HostedMergeMethod::Squash)
        };
        must(merge(&h, &s).await);
        let c = completion(&h);
        assert_eq!(c["deleteSourceBranch"], true);
        assert_eq!(c["mergeCommitMessage"], "T\n\nM");
    });
}

#[test]
fn uses_the_title_alone_or_the_message_alone_as_the_merge_commit_message() {
    block_on(async {
        let a = make_harness();
        let title = HostedMergeSpec {
            title: Some("Only title".into()),
            ..merge_spec(HostedMergeMethod::Merge)
        };
        must(merge(&a, &title).await);
        assert_eq!(completion(&a)["mergeCommitMessage"], "Only title");
        let b = make_harness();
        let message = HostedMergeSpec {
            message: Some("Only message".into()),
            ..merge_spec(HostedMergeMethod::Merge)
        };
        must(merge(&b, &message).await);
        assert_eq!(completion(&b)["mergeCommitMessage"], "Only message");
    });
}

#[test]
fn refuses_when_the_head_moved_full_or_abbreviated_sha_without_sending_the_patch() {
    block_on(async {
        let h = make_harness();
        let moved = HostedMergeSpec {
            expected_head_sha: Some(sha(99)),
            ..merge_spec(HostedMergeMethod::Merge)
        };
        assert_eq!(
            reason(&merge(&h, &moved).await).as_deref(),
            Some("headChanged")
        );
        assert_eq!(h.azure.count("PATCH", |_| true), 0);
        let abbreviated = HostedMergeSpec {
            expected_head_sha: Some(sha(2)[..12].to_uppercase()),
            ..merge_spec(HostedMergeMethod::Merge)
        };
        must(merge(&h, &abbreviated).await);
    });
}

#[test]
fn refuses_drafts_and_pull_requests_that_are_not_open() {
    block_on(async {
        let h = make_harness();
        h.azure.state().prs[0].is_draft = true;
        let m = merge_spec(HostedMergeMethod::Merge);
        assert_eq!(reason(&merge(&h, &m).await).as_deref(), Some("draft"));
        let pulls = h.provider.pull_requests();
        assert_eq!(
            reason(&pulls.merge(&repo(), 9, &m, &none()).await).as_deref(),
            Some("notOpen")
        );
        assert_eq!(
            reason(&pulls.merge(&repo(), 8, &m, &none()).await).as_deref(),
            Some("notOpen")
        );
        assert_eq!(h.azure.count("PATCH", |_| true), 0);
    });
}

#[test]
fn polls_while_azure_completes_asynchronously_with_growing_waits() {
    block_on(async {
        let h = make_harness();
        h.azure.state().prs[0].completion_polls = 2;
        let r = must(merge(&h, &merge_spec(HostedMergeMethod::Merge)).await);
        assert!(r.merged);
        assert_eq!(h.delays(), [500, 1000]);
        assert_eq!(h.azure.count("GET", |p| p.ends_with("pullrequests/7")), 3);
    });
}

#[test]
fn reports_merged_false_when_completion_is_still_pending_after_the_poll_budget() {
    block_on(async {
        let h = make_harness();
        h.azure.state().prs[0].completion_polls = 1000;
        assert_eq!(
            must(merge(&h, &merge_spec(HostedMergeMethod::Merge)).await),
            HostedMergeResult {
                merged: false,
                sha: None,
            }
        );
        assert_eq!(h.delays(), [500, 1000, 2000, 4000, 4000, 4000]);
    });
}

#[test]
fn reports_conflicts_as_not_mergeable_with_the_server_detail() {
    block_on(async {
        let h = make_harness();
        h.azure.state().prs[0].merge_status = "conflicts".into();
        let r = merge(&h, &merge_spec(HostedMergeMethod::Merge)).await;
        assert_eq!(reason(&r).as_deref(), Some("notMergeable"));
        assert_eq!(detail(&r, "detail"), json!("Merge conflicts"));
    });
}

#[test]
fn maps_a_stale_last_merge_source_commit_rejection_to_head_changed_and_policy_rejections_to_not_mergeable()
 {
    block_on(async {
        let h = make_harness();
        // Changes between our GET and PATCH.
        h.azure.state().prs[0].source_sha = sha(77);
        h.azure.inject_status(
            |m, _| m == "PATCH",
            400,
            r#"{"message":"TF401181: lastMergeSourceCommit does not match"}"#,
            true,
        );
        let m = merge_spec(HostedMergeMethod::Merge);
        assert_eq!(reason(&merge(&h, &m).await).as_deref(), Some("headChanged"));
        h.azure.inject_status(
            |m, _| m == "PATCH",
            409,
            r#"{"message":"TF402455: Required policy not satisfied"}"#,
            true,
        );
        assert_eq!(
            reason(&merge(&h, &m).await).as_deref(),
            Some("notMergeable")
        );
    });
}

#[test]
fn is_cancelled_while_waiting_for_completion() {
    let clock = Arc::new(HangingClock::new());
    let h = make_harness_with(TestClock::Hanging(Arc::clone(&clock)));
    h.azure.state().prs[0].completion_polls = 5;
    let cancel = CancellationToken::new();
    let opts = with_cancel(&cancel);
    let spec = merge_spec(HostedMergeMethod::Merge);
    let pulls = h.provider.pull_requests();
    let id = repo();
    let mut call = Box::pin(pulls.merge(&id, 7, &spec, &opts));
    assert!(block_on(poll_once(&mut call)).is_none());
    assert_eq!(clock.delays(), [500]);
    cancel.cancel();
    assert_eq!(code(&block_on(call)), "Cancelled");
}

#[test]
fn honours_one_deadline_shared_by_all_steps_of_the_call() {
    let clock = Arc::new(FakeClock::new());
    let h = make_harness_with(TestClock::Fake(Arc::clone(&clock)));
    h.azure.state().prs[0].completion_polls = 50;
    let opts = CallOptions {
        timeout: Some(Duration::from_millis(1200)),
        ..CallOptions::default()
    };
    let spec = merge_spec(HostedMergeMethod::Merge);
    let pulls = h.provider.pull_requests();
    let id = repo();
    let mut call = Box::pin(pulls.merge(&id, 7, &spec, &opts));
    assert!(block_on(poll_once(&mut call)).is_none());
    // The deadline and the first poll wait.
    assert_eq!(clock.pending_timers(), 2);
    clock.advance(Duration::from_millis(1300));
    assert_eq!(code(&block_on(call)), "Timeout");
    assert_eq!(clock.pending_timers(), 0);
}

fn review_spec(event: HostedReviewEvent, body: &str) -> HostedReviewSpec {
    HostedReviewSpec {
        event,
        body: body.into(),
        comments: Vec::new(),
    }
}

fn comment(path: &str, line: u32, side: HostedDiffSide, body: &str) -> HostedReviewComment {
    HostedReviewComment {
        path: path.into(),
        line,
        side,
        body: body.into(),
        suggestion: None,
    }
}

async fn review(
    h: &Harness,
    n: u64,
    s: &HostedReviewSpec,
) -> gitaverse_kernel::Result<HostedReview> {
    h.provider
        .pull_requests()
        .review(&repo(), n, s, &none())
        .await
}

#[test]
fn approves_with_vote_10_for_the_authenticated_user() {
    block_on(async {
        let h = make_harness();
        let r = must(review(&h, 7, &review_spec(HostedReviewEvent::Approve, "")).await);
        assert_eq!(
            r,
            HostedReview {
                id: "vote:7:55555555-5555-4555-8555-555555555555".into(),
                state: HostedReviewEvent::Approve,
                web_url: Some("https://dev.azure.com/acme/Web/_git/app/pullrequest/7".into()),
            }
        );
        let put = h
            .azure
            .log()
            .into_iter()
            .find(|l| l.method == "PUT")
            .unwrap();
        assert!(
            put.path
                .contains("/reviewers/55555555-5555-4555-8555-555555555555")
        );
        assert_eq!(put.body, Some(json!({ "vote": 10 })));
        assert_eq!(
            must(h.provider.pull_requests().get(&repo(), 7, &none()).await).review_state,
            HostedReviewState::Approved
        );
    });
}

#[test]
fn requests_changes_with_vote_minus_5_waiting_for_author() {
    block_on(async {
        let h = make_harness();
        must(
            review(
                &h,
                7,
                &review_spec(HostedReviewEvent::RequestChanges, "Please fix"),
            )
            .await,
        );
        assert_eq!(first_body(&h, "PUT", |_| true), Some(json!({ "vote": -5 })));
        let contents: Vec<String> = h
            .azure
            .state()
            .threads
            .iter()
            .map(|t| t.content.clone())
            .collect();
        assert_eq!(contents, ["Please fix"]);
        assert_eq!(
            must(h.provider.pull_requests().get(&repo(), 7, &none()).await).review_state,
            HostedReviewState::ChangesRequested
        );
    });
}

#[test]
fn posts_a_comment_only_review_without_voting() {
    block_on(async {
        let h = make_harness();
        let r = must(review(&h, 7, &review_spec(HostedReviewEvent::Comment, "Nice")).await);
        let id = r.id.strip_prefix("thread:").unwrap();
        assert!(!id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()));
        assert!(r.web_url.unwrap().contains("?discussionId="));
        assert_eq!(h.azure.count("PUT", |_| true), 0);
    });
}

#[test]
fn anchors_line_comments_on_the_right_or_left_side_and_renders_suggestions() {
    block_on(async {
        let h = make_harness();
        let s = HostedReviewSpec {
            event: HostedReviewEvent::Comment,
            body: String::new(),
            comments: vec![
                HostedReviewComment {
                    suggestion: Some("better()".into()),
                    ..comment("src/a.txt", 3, HostedDiffSide::Right, "Rename")
                },
                comment("/src\\b.txt", 1, HostedDiffSide::Left, "Why?"),
            ],
        };
        must(review(&h, 7, &s).await);
        let state = h.azure.state();
        assert_eq!(
            state.threads[0].context,
            Some(json!({
                "filePath": "/src/a.txt",
                "rightFileStart": { "line": 3, "offset": 1 },
                "rightFileEnd": { "line": 3, "offset": 1 },
            }))
        );
        assert_eq!(
            state.threads[0].content,
            "Rename\n\nSuggested change:\n```\nbetter()\n```"
        );
        let second = state.threads[1].context.clone().unwrap();
        assert_eq!(second["filePath"], "/src\\b.txt");
        assert_eq!(second["leftFileStart"]["line"], 1);
    });
}

#[test]
fn rolls_back_the_comments_already_posted_when_a_later_one_fails() {
    block_on(async {
        let h = make_harness();
        h.azure.state().fail_thread_at = Some(3);
        let s = HostedReviewSpec {
            event: HostedReviewEvent::Approve,
            body: "overall".into(),
            comments: vec![
                comment("a", 1, HostedDiffSide::Right, "one"),
                comment("a", 2, HostedDiffSide::Right, "two"),
            ],
        };
        let r = review(&h, 7, &s).await;
        assert_eq!(code(&r), "Io");
        let deleted: Vec<bool> = h.azure.state().threads.iter().map(|t| t.deleted).collect();
        assert_eq!(deleted, [true, true]);
        assert_eq!(h.azure.count("PUT", |_| true), 0);
    });
}

#[test]
fn rolls_back_comments_when_the_vote_itself_fails() {
    block_on(async {
        let h = make_harness();
        h.azure.inject_status(
            |m, _| m == "PUT",
            403,
            r#"{"message":"TF401027: You need the GitPullRequestContribute permission"}"#,
            true,
        );
        let r = review(&h, 7, &review_spec(HostedReviewEvent::Approve, "LGTM")).await;
        assert_eq!(code(&r), "AuthFailed");
        let state = h.azure.state();
        assert!(state.threads.iter().all(|t| t.deleted));
        assert_eq!(state.threads.len(), 1);
    });
}

#[test]
fn validates_input_before_posting_anything() {
    block_on(async {
        let h = make_harness();
        assert_eq!(
            code(&review(&h, 7, &review_spec(HostedReviewEvent::Comment, " ")).await),
            "InvalidArgument"
        );
        // TS also refuses lines -1 and 1.5, which a `u32` cannot hold.
        let zero_line = HostedReviewSpec {
            comments: vec![comment("a", 0, HostedDiffSide::Right, "x")],
            ..review_spec(HostedReviewEvent::Comment, "")
        };
        assert_eq!(code(&review(&h, 7, &zero_line).await), "InvalidArgument");
        let blank_path = HostedReviewSpec {
            comments: vec![comment(" ", 1, HostedDiffSide::Right, "x")],
            ..review_spec(HostedReviewEvent::Comment, "")
        };
        assert_eq!(code(&review(&h, 7, &blank_path).await), "InvalidArgument");
        assert_eq!(
            code(&review(&h, 0, &review_spec(HostedReviewEvent::Approve, "")).await),
            "InvalidArgument"
        );
        assert!(h.azure.state().threads.is_empty());
    });
}

#[test]
fn needs_credentials() {
    block_on(async {
        let h = make_harness();
        let r = h
            .anonymous()
            .pull_requests()
            .review(
                &repo(),
                7,
                &review_spec(HostedReviewEvent::Approve, ""),
                &none(),
            )
            .await;
        assert_eq!(code(&r), "AuthFailed");
    });
}

async fn diff(h: &Harness, n: u64) -> gitaverse_kernel::Result<String> {
    h.provider.pull_requests().diff(&repo(), n, &none()).await
}

#[test]
fn assembles_a_unified_diff_from_iteration_changes_and_file_contents() {
    block_on(async {
        let h = make_harness();
        let expected = [
            "diff --git a/src/a.txt b/src/a.txt",
            "--- a/src/a.txt",
            "+++ b/src/a.txt",
            "@@ -1,3 +1,4 @@",
            " one",
            "-two",
            "+TWO",
            " three",
            "+four",
            "diff --git a/src/new.txt b/src/new.txt",
            "new file mode 100644",
            "--- /dev/null",
            "+++ b/src/new.txt",
            "@@ -0,0 +1 @@",
            "+fresh",
            "diff --git a/src/gone.txt b/src/gone.txt",
            "deleted file mode 100644",
            "--- a/src/gone.txt",
            "+++ /dev/null",
            "@@ -1 +0,0 @@",
            "-bye",
            "diff --git a/img.bin b/img.bin",
            "Binary files a/img.bin and b/img.bin differ",
            "",
        ]
        .join("\n");
        assert_eq!(must(diff(&h, 7).await), expected);
    });
}

#[test]
fn uses_the_last_iteration_and_compares_base_commit_with_source_commit() {
    block_on(async {
        let h = make_harness();
        must(diff(&h, 7).await);
        assert_eq!(
            h.azure
                .count("GET", |p| p.ends_with("iterations/2/changes")),
            1
        );
        let item = h
            .azure
            .log()
            .into_iter()
            .find(|l| l.path.ends_with("/items"))
            .unwrap();
        assert_eq!(item.q("versionDescriptor.versionType"), Some("commit"));
        assert_eq!(item.header("accept"), Some("application/octet-stream"));
    });
}

#[test]
fn is_empty_when_nothing_changed() {
    block_on(async {
        let h = make_harness();
        h.azure.state().changes.clear();
        assert_eq!(must(diff(&h, 7).await), "");
    });
}

#[test]
fn handles_renames_using_the_original_path_for_the_old_content() {
    block_on(async {
        let h = make_harness();
        {
            let mut s = h.azure.state();
            s.changes.clear();
            s.changes.push(FakeChange {
                original_path: Some("/src/a.txt".into()),
                ..FakeChange::new("/src/b.txt", "edit, rename")
            });
            s.file(&sha(2), "/src/b.txt", "one\ntwo\nthree\n");
        }
        let d = must(diff(&h, 7).await);
        assert!(d.contains("similarity index 100%\nrename from src/a.txt\nrename to src/b.txt\n"));
    });
}

#[test]
fn reports_files_above_the_size_limit_as_binary_instead_of_diffing_them() {
    block_on(async {
        let h = make_harness();
        {
            let mut s = h.azure.state();
            s.changes.clear();
            s.changes.push(FakeChange::new("/big.txt", "edit"));
            s.file(&sha(1), "/big.txt", "x".repeat(2 * 1024 * 1024 + 1));
            s.file(&sha(2), "/big.txt", "y".repeat(2 * 1024 * 1024 + 1));
        }
        assert_eq!(
            must(diff(&h, 7).await),
            "diff --git a/big.txt b/big.txt\nBinary files a/big.txt and b/big.txt differ\n"
        );
    });
}

#[test]
fn refuses_pull_requests_with_too_many_files() {
    block_on(async {
        let h = make_harness();
        {
            let mut s = h.azure.state();
            s.changes.clear();
            for i in 0..501 {
                s.changes
                    .push(FakeChange::new(&format!("/f{i}.txt"), "add"));
            }
        }
        let r = diff(&h, 7).await;
        assert_eq!(reason(&r).as_deref(), Some("tooLarge"));
        assert_eq!(detail(&r, "limit"), json!(500));
        assert_eq!(h.azure.count("GET", |p| p.ends_with("/items")), 0);
    });
}

#[test]
fn stops_fetching_contents_once_the_total_diff_budget_is_exceeded() {
    block_on(async {
        let h = make_harness();
        {
            let mut s = h.azure.state();
            s.changes.clear();
            // 40 added files of almost 2 MiB on one line each: about 80 MiB of diff if all
            // were fetched.
            let body = format!("{}\n", "z".repeat(2 * 1024 * 1024 - 64));
            for i in 0..40 {
                s.changes
                    .push(FakeChange::new(&format!("/big{i}.txt"), "add"));
                s.file(&sha(2), &format!("/big{i}.txt"), &body);
            }
        }
        let r = diff(&h, 7).await;
        assert_eq!(reason(&r).as_deref(), Some("tooLarge"));
        assert_eq!(detail(&r, "limit"), json!(32 * 1024 * 1024));
        // About 16 files fit; the pool (4 workers) stops shortly after instead of reading all 40.
        assert!(h.azure.count("GET", |p| p.ends_with("/items")) < 24);
    });
}

#[test]
fn follows_paged_change_lists() {
    block_on(async {
        let h = make_harness();
        let calls = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&calls);
        h.azure.inject(
            |m, p| m == "GET" && p.ends_with("/changes"),
            move || {
                let n = counter.fetch_add(1, Ordering::SeqCst) + 1;
                let body = if n == 1 {
                    json!({ "changeEntries": [{ "item": { "path": "/src/new.txt" }, "changeType": "add" }], "nextSkip": 1 })
                } else {
                    json!({ "changeEntries": [{ "item": { "path": "/src/gone.txt" }, "changeType": "delete" }], "nextSkip": 0 })
                };
                Some(FakeHttpResponse::status(200).body(body.to_string()))
            },
            false,
        );
        let d = must(diff(&h, 7).await);
        assert!(d.contains("b/src/new.txt"));
        assert!(d.contains("a/src/gone.txt"));
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    });
}

#[test]
fn propagates_content_failures_and_missing_iterations() {
    block_on(async {
        let h = make_harness();
        h.azure.inject_status(
            |m, p| m == "GET" && p.ends_with("/items"),
            403,
            r#"{"message":"denied"}"#,
            true,
        );
        assert_eq!(code(&diff(&h, 7).await), "AuthFailed");
        let e = make_harness();
        e.azure.inject_status(
            |m, p| m == "GET" && p.ends_with("/iterations"),
            200,
            r#"{"value":[]}"#,
            true,
        );
        assert_eq!(code(&diff(&e, 7).await), "NotFound");
        assert_eq!(code(&diff(&e, 4040).await), "NotFound");
    });
}

#[test]
fn stops_when_cancelled() {
    block_on(async {
        let h = make_harness();
        let cancel = CancellationToken::new();
        let during = cancel.clone();
        h.azure.inject(
            |m, p| m == "GET" && p.ends_with("/iterations"),
            move || {
                during.cancel();
                None
            },
            true,
        );
        assert_eq!(
            code(
                &h.provider
                    .pull_requests()
                    .diff(&repo(), 7, &with_cancel(&cancel))
                    .await
            ),
            "Cancelled"
        );
    });
}

#[test]
fn returns_timeout_when_the_deadline_reason_is_an_app_error_timeout() {
    block_on(async {
        let h = make_harness();
        let cancel = CancellationToken::new();
        cancel.cancel_with(AppError::timeout(Duration::from_millis(5)));
        assert_eq!(
            code(
                &h.provider
                    .pull_requests()
                    .diff(&repo(), 7, &with_cancel(&cancel))
                    .await
            ),
            "Timeout"
        );
    });
}
