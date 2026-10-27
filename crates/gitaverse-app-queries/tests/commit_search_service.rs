//! Port of `queries/commit-search-service.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "test assertions; one-letter names as in the TS suites"
)]

mod support;

use gitaverse_app_queries::CommitSearchService;
use gitaverse_application_testing::queries::{QueryTestSession, changed, linear, session_of};
use gitaverse_domain::ChangeArea;
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{CommitQuery, Pathspec, Pickaxe};
use gitaverse_testing::read_model::{ReadModelMethod, ScenarioBuilder, ScenarioCommit};
use serde_json::json;
use support::{cancelled, code, o, run};

async fn open() -> (QueryTestSession, ScenarioBuilder) {
    let b = linear(12, None).commit(
        "needle",
        ScenarioCommit::new()
            .file("g.txt", "the needle is here\n")
            .message("Fix: find the Needle\n\nbody"),
    );
    let s = session_of(b.build(), None).await;
    (s, b)
}

fn subjects(items: &[gitaverse_domain::CommitSummary]) -> Vec<&str> {
    items.iter().map(|c| c.subject.as_str()).collect()
}

#[test]
fn pages_through_matches_with_cursors_replacing_any_limit_skip_of_the_query() {
    run(async {
        let (s, _) = open().await;
        let search = CommitSearchService::default();
        let q = CommitQuery {
            authors: vec!["a1@example.com".into()],
            limit: Some(1),
            skip: Some(100),
            ..CommitQuery::default()
        };
        let mut seen: Vec<String> = Vec::new();
        let mut cursor: Option<String> = None;
        loop {
            let r = search
                .search(&s, &q, cursor.as_deref(), Some(2), &o())
                .await
                .unwrap();
            seen.extend(r.items.iter().map(|c| c.subject.clone()));
            cursor = r.next;
            if cursor.is_none() {
                break;
            }
        }
        assert_eq!(seen, ["c10", "c7", "c4", "c1"]);
        let queries: Vec<(serde_json::Value, serde_json::Value)> = s
            .calls_of("log.search")
            .iter()
            .map(|c| (c.args[0]["skip"].clone(), c.args[0]["limit"].clone()))
            .collect();
        assert_eq!(queries, [(json!(0), json!(3)), (json!(2), json!(3))]);
        s.dispose().await;
    });
}

#[test]
fn searches_message_text_content_ids_and_paths() {
    run(async {
        let (s, b) = open().await;
        let search = CommitSearchService::default();
        let text = search
            .search(
                &s,
                &CommitQuery {
                    text: Some("Needle".into()),
                    ..CommitQuery::default()
                },
                None,
                None,
                &o(),
            )
            .await
            .unwrap();
        assert_eq!(subjects(&text.items), ["Fix: find the Needle"]);
        let pick = search
            .search(
                &s,
                &CommitQuery {
                    pickaxe: Some(Pickaxe {
                        text: "needle".into(),
                        regex: false,
                    }),
                    ..CommitQuery::default()
                },
                None,
                None,
                &o(),
            )
            .await
            .unwrap();
        let oids: Vec<_> = pick.items.iter().map(|c| c.oid.clone()).collect();
        assert_eq!(oids, [b.oid("needle")]);
        let sha = search
            .search(
                &s,
                &CommitQuery {
                    sha_prefix: Some(b.oid("c3").as_str()[..8].to_uppercase()),
                    ..CommitQuery::default()
                },
                None,
                None,
                &o(),
            )
            .await
            .unwrap();
        assert_eq!(subjects(&sha.items), ["c3"]);
        let path = search
            .search(
                &s,
                &CommitQuery {
                    paths: vec![Pathspec::new("g.txt")],
                    ..CommitQuery::default()
                },
                None,
                None,
                &o(),
            )
            .await
            .unwrap();
        assert_eq!(path.items.len(), 1);
        let none = search
            .search(
                &s,
                &CommitQuery {
                    text: Some("no such thing".into()),
                    ..CommitQuery::default()
                },
                None,
                None,
                &o(),
            )
            .await
            .unwrap();
        assert!(none.items.is_empty());
        assert_eq!(none.next, None);
        s.dispose().await;
    });
}

#[test]
fn a_cursor_from_before_a_refs_change_is_stale() {
    run(async {
        let (s, _) = open().await;
        let search = CommitSearchService::default();
        let q = CommitQuery::default();
        let first = search.search(&s, &q, None, Some(5), &o()).await.unwrap();
        let next = first.next.unwrap();
        changed(&s, &[ChangeArea::Refs]);
        let e = search
            .search(&s, &q, Some(&next), Some(5), &o())
            .await
            .unwrap_err();
        assert_eq!(e.code(), ErrorCode::Stale);
        assert!(e.is_retryable());
        s.dispose().await;
    });
}

#[test]
fn validates_the_query_the_cursor_and_the_page_size() {
    run(async {
        let (s, _) = open().await;
        let search = CommitSearchService::default();
        let bad = [
            CommitQuery {
                sha_prefix: Some("xyz".into()),
                ..CommitQuery::default()
            },
            CommitQuery {
                sha_prefix: Some(String::new()),
                ..CommitQuery::default()
            },
            CommitQuery {
                pickaxe: Some(Pickaxe::default()),
                ..CommitQuery::default()
            },
            CommitQuery {
                since: Some(10),
                until: Some(5),
                ..CommitQuery::default()
            },
        ];
        for q in &bad {
            assert_eq!(
                code(search.search(&s, q, None, None, &o()).await),
                ErrorCode::InvalidArgument
            );
        }
        let q = CommitQuery::default();
        for cursor in ["cs1.0-0", "cs1.0-0.x", "fh1.0-0.1", "cs1.0-0.1.2"] {
            assert_eq!(
                code(search.search(&s, &q, Some(cursor), None, &o()).await),
                ErrorCode::InvalidArgument
            );
        }
        assert_eq!(
            code(search.search(&s, &q, None, Some(0), &o()).await),
            ErrorCode::InvalidArgument
        );
        s.dispose().await;
    });
}

#[test]
fn propagates_engine_errors_and_cancellation() {
    run(async {
        let (s, _) = open().await;
        let search = CommitSearchService::default();
        let q = CommitQuery::default();
        s.model
            .fail_next(ReadModelMethod::LogSearch, ErrorCode::GitFailed);
        assert_eq!(
            code(search.search(&s, &q, None, None, &o()).await),
            ErrorCode::GitFailed
        );
        let regex = CommitQuery {
            text: Some("(".into()),
            grep_regex: true,
            ..CommitQuery::default()
        };
        assert!(search.search(&s, &regex, None, None, &o()).await.is_err());
        assert_eq!(
            code(search.search(&s, &q, None, Some(5), &cancelled()).await),
            ErrorCode::Cancelled
        );
        s.dispose().await;
    });
}
