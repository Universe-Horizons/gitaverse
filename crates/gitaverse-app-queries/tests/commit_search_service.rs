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

use std::sync::Arc;
use std::time::Duration;

use gitaverse_app_queries::{CommitSearchService, QueryServiceDeps};
use gitaverse_application_testing::queries::{QueryTestSession, changed, linear, session_of};
use gitaverse_domain::ChangeArea;
use gitaverse_kernel::{ErrorCode, TimerSource};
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
        for open_walks in [false, true] {
            let (s, _) = open().await;
            let search = if open_walks {
                with_clock(&s)
            } else {
                CommitSearchService::default()
            };
            let q = CommitQuery::default();
            let first = search.search(&s, &q, None, Some(5), &o()).await.unwrap();
            // The second page leaves a walk open (with a clock).
            let second = search
                .search(&s, &q, first.next.as_deref(), Some(5), &o())
                .await
                .unwrap();
            changed(&s, &[ChangeArea::Refs]);
            for next in [first.next.unwrap(), second.next.unwrap()] {
                let e = search
                    .search(&s, &q, Some(&next), Some(5), &o())
                    .await
                    .unwrap_err();
                assert_eq!(e.code(), ErrorCode::Stale);
                assert!(e.is_retryable());
            }
            s.dispose().await;
        }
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
        for cursor in [
            "cs2.0-0.1",
            "cs2.0-0.x.0",
            "cs2.0-0.1.x",
            "fh1.0-0.1",
            "cs1.0-0.1",
            "cs2.0-0.1.2.3",
        ] {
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

/// A service whose walks stay open between pages (`clock` closes them).
fn with_clock(s: &QueryTestSession) -> CommitSearchService {
    let clock: Arc<dyn TimerSource> = Arc::new(s.clock.clone());
    CommitSearchService::new(QueryServiceDeps { clock: Some(clock) })
}

/// Every page of `q` (page size `size`), and the `(skip, limit)` of each `log.search`.
async fn all_pages(
    search: &CommitSearchService,
    s: &QueryTestSession,
    q: &CommitQuery,
    size: u32,
) -> Vec<String> {
    let mut seen = Vec::new();
    let mut cursor: Option<String> = None;
    loop {
        let r = search
            .search(s, q, cursor.as_deref(), Some(size), &o())
            .await
            .unwrap();
        seen.extend(r.items.iter().map(|c| c.subject.clone()));
        cursor = r.next;
        if cursor.is_none() {
            return seen;
        }
    }
}

fn walks(s: &QueryTestSession) -> Vec<(serde_json::Value, serde_json::Value)> {
    s.calls_of("log.search")
        .iter()
        .map(|c| (c.args[0]["skip"].clone(), c.args[0]["limit"].clone()))
        .collect()
}

#[test]
fn later_pages_continue_one_walk_instead_of_skipping_again() {
    run(async {
        let (s, _) = open().await;
        let q = CommitQuery::default();
        let reference = all_pages(&CommitSearchService::default(), &s, &q, 2).await;
        assert_eq!(reference.len(), 13);
        assert_eq!(
            walks(&s).len(),
            7,
            "one --skip walk per page without a clock"
        );

        let (s, _) = open().await;
        let search = with_clock(&s);
        assert_eq!(all_pages(&search, &s, &q, 2).await, reference);
        // The first page is bounded; the second opens the walk every later page continues.
        assert_eq!(
            walks(&s),
            [(json!(0), json!(3)), (json!(2), serde_json::Value::Null)]
        );
        // The walk ended with the history: nothing stays open.
        assert_eq!(search.open_walks(), 0);
        s.dispose().await;
    });
}

#[test]
fn an_open_walk_closes_after_a_while_and_its_cursor_still_works() {
    run(async {
        let (s, _) = open().await;
        let search = with_clock(&s);
        let q = CommitQuery::default();
        let first = search.search(&s, &q, None, Some(3), &o()).await.unwrap();
        let second = search
            .search(&s, &q, first.next.as_deref(), Some(3), &o())
            .await
            .unwrap();
        assert_eq!(search.open_walks(), 1);
        s.clock.advance(Duration::from_secs(3));
        assert_eq!(search.open_walks(), 0, "closed after the time to live");
        let third = search
            .search(&s, &q, second.next.as_deref(), Some(3), &o())
            .await
            .unwrap();
        let subjects: Vec<&str> = [&first, &second, &third]
            .iter()
            .flat_map(|p| p.items.iter().map(|c| c.subject.as_str()))
            .collect();
        assert_eq!(
            subjects,
            [
                "Fix: find the Needle",
                "c11",
                "c10",
                "c9",
                "c8",
                "c7",
                "c6",
                "c5",
                "c4"
            ]
        );
        // The third page walked again from its offset.
        assert_eq!(
            walks(&s),
            [
                (json!(0), json!(4)),
                (json!(3), serde_json::Value::Null),
                (json!(6), serde_json::Value::Null)
            ]
        );
        s.dispose().await;
    });
}

#[test]
fn a_cursor_used_twice_or_with_another_query_walks_again_from_its_offset() {
    run(async {
        let (s, _) = open().await;
        let search = with_clock(&s);
        let q = CommitQuery::default();
        let first = search.search(&s, &q, None, Some(2), &o()).await.unwrap();
        let second = search
            .search(&s, &q, first.next.as_deref(), Some(2), &o())
            .await
            .unwrap();
        let next = second.next.unwrap();
        let a = search
            .search(&s, &q, Some(&next), Some(2), &o())
            .await
            .unwrap();
        let b = search
            .search(&s, &q, Some(&next), Some(2), &o())
            .await
            .unwrap();
        assert_eq!(subjects(&a.items), ["c8", "c7"]);
        assert_eq!(subjects(&a.items), subjects(&b.items));
        let other = CommitQuery {
            authors: vec!["a1@example.com".into()],
            ..CommitQuery::default()
        };
        let c = search
            .search(&s, &other, a.next.as_deref(), Some(2), &o())
            .await
            .unwrap();
        // The open walk belongs to the default query: the other one skips its own matches.
        assert_eq!(walks(&s).last().unwrap().0, json!(6));
        assert!(c.items.iter().all(|x| x.author.email == "a1@example.com"));
        s.dispose().await;
    });
}

#[test]
fn a_cancelled_page_leaves_the_walk_for_the_next_one() {
    run(async {
        let (s, _) = open().await;
        let search = with_clock(&s);
        let q = CommitQuery::default();
        let first = search.search(&s, &q, None, Some(2), &o()).await.unwrap();
        let second = search
            .search(&s, &q, first.next.as_deref(), Some(2), &o())
            .await
            .unwrap();
        assert_eq!(
            code(
                search
                    .search(&s, &q, second.next.as_deref(), Some(2), &cancelled())
                    .await
            ),
            ErrorCode::Cancelled
        );
        let again = search
            .search(&s, &q, second.next.as_deref(), Some(2), &o())
            .await
            .unwrap();
        assert_eq!(subjects(&again.items), ["c8", "c7"]);
        s.dispose().await;
    });
}
