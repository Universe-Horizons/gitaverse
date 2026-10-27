//! Port of `queries/file-history-service.test.ts`.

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

use gitaverse_app_queries::FileHistoryService;
use gitaverse_application_testing::queries::{
    ModelSource, QueryTestSession, linear, repo_builder, session_of,
};
use gitaverse_domain::{FileHistoryStatus, RepoRelativePath};
use gitaverse_kernel::{ErrorCode, MessageParam};
use gitaverse_testing::read_model::{InMemoryReadModel, ReadModelMethod, ScenarioCommit};
use serde_json::json;
use support::{cancelled, code, o, run};

async fn open(data: impl Into<ModelSource>) -> QueryTestSession {
    session_of(data, None).await
}

fn f() -> RepoRelativePath {
    RepoRelativePath::parse("f.txt").unwrap()
}

#[test]
fn pages_through_a_file_history_with_cursors() {
    run(async {
        let s = open(linear(10, None).build()).await;
        let history = FileHistoryService::default();
        let mut seen: Vec<String> = Vec::new();
        let mut cursor: Option<String> = None;
        let mut pages = 0;
        loop {
            let r = history
                .page(&s, &f(), cursor.as_deref(), Some(3), &o())
                .await
                .unwrap();
            seen.extend(r.items.iter().map(|e| e.commit.subject.clone()));
            pages += 1;
            cursor = r.next;
            if cursor.is_none() {
                break;
            }
        }
        let expected: Vec<String> = (0..10).map(|i| format!("c{}", 9 - i)).collect();
        assert_eq!(seen, expected);
        assert_eq!(pages, 4);
        let all = history.page(&s, &f(), None, None, &o()).await.unwrap();
        assert_eq!(all.items.len(), 10);
        assert_eq!(all.next, None);
        s.dispose().await;
    });
}

#[test]
fn keeps_the_walk_pinned_to_the_first_pages_head() {
    run(async {
        let model = Arc::new(InMemoryReadModel::new(&linear(6, None).build()));
        let s = open(Arc::clone(&model)).await;
        let history = FileHistoryService::default();
        let first = history.page(&s, &f(), None, Some(2), &o()).await.unwrap();
        let next = first.next.unwrap();
        let after = linear(9, None).build();
        model.mutate(|d| *d = after);
        let second = history
            .page(&s, &f(), Some(&next), Some(2), &o())
            .await
            .unwrap();
        let subjects: Vec<&str> = second
            .items
            .iter()
            .map(|e| e.commit.subject.as_str())
            .collect();
        assert_eq!(subjects, ["c3", "c2"]);
        s.dispose().await;
    });
}

#[test]
fn follows_renames() {
    run(async {
        let b = repo_builder()
            .commit(
                "a",
                ScenarioCommit::new().file("old name.txt", "same content\n"),
            )
            .commit(
                "b",
                ScenarioCommit::new()
                    .delete("old name.txt")
                    .file("new name.txt", "same content\n"),
            )
            .commit("c", ScenarioCommit::new().file("new name.txt", "changed\n"));
        let s = open(b.build()).await;
        let r = FileHistoryService::default()
            .page(
                &s,
                &RepoRelativePath::parse("new name.txt").unwrap(),
                None,
                None,
                &o(),
            )
            .await
            .unwrap();
        let rows: Vec<(&str, FileHistoryStatus, &str, Option<&str>)> = r
            .items
            .iter()
            .map(|e| {
                (
                    e.commit.subject.as_str(),
                    e.status,
                    e.path.as_str(),
                    e.previous_path.as_ref().map(RepoRelativePath::as_str),
                )
            })
            .collect();
        assert_eq!(
            rows,
            [
                ("c", FileHistoryStatus::Modified, "new name.txt", None),
                (
                    "b",
                    FileHistoryStatus::Renamed,
                    "new name.txt",
                    Some("old name.txt")
                ),
                ("a", FileHistoryStatus::Added, "old name.txt", None),
            ]
        );
        let call = s.calls_of("history.history").first().cloned().unwrap();
        assert_eq!(call.args[1]["follow"], json!(true));
        assert_eq!(call.args[1]["limit"], json!(101));
        assert_eq!(call.args[1]["skip"], json!(0));
        s.dispose().await;
    });
}

#[test]
fn an_unborn_head_has_no_history_bad_cursors_and_sizes_are_rejected() {
    run(async {
        let s = open(repo_builder().build()).await;
        let history = FileHistoryService::default();
        let r = history.page(&s, &f(), None, None, &o()).await.unwrap();
        assert!(r.items.is_empty());
        assert_eq!(r.next, None);
        let a40 = "a".repeat(40);
        let g40 = "g".repeat(40);
        for cursor in [
            String::new(),
            "fh1".into(),
            "fh1.zz.1".into(),
            format!("fh1.{a40}.-1"),
            format!("xx.{a40}.1"),
            format!("fh1.{a40}.01"),
            format!("fh1.{a40}.1.2"),
            format!("fh1.{g40}.1"),
        ] {
            assert_eq!(
                code(history.page(&s, &f(), Some(&cursor), None, &o()).await),
                ErrorCode::InvalidArgument,
                "{cursor:?}"
            );
        }
        // TS also rejects 2.5; a Rust page size is an integer.
        for size in [0, 1001] {
            let e = history
                .page(&s, &f(), None, Some(size), &o())
                .await
                .unwrap_err();
            assert_eq!(e.code(), ErrorCode::InvalidArgument);
            assert_eq!(e.message().param("max"), Some(&MessageParam::Number(1000)));
        }
        s.dispose().await;
    });
}

#[test]
fn propagates_engine_errors_and_cancellation() {
    run(async {
        let s = open(linear(10, None).build()).await;
        let history = FileHistoryService::default();
        s.model
            .fail_next(ReadModelMethod::HistoryHistory, ErrorCode::GitFailed);
        assert_eq!(
            code(history.page(&s, &f(), None, None, &o()).await),
            ErrorCode::GitFailed
        );
        s.model
            .fail_next(ReadModelMethod::DiscoveryHead, ErrorCode::NotARepository);
        assert_eq!(
            code(history.page(&s, &f(), None, None, &o()).await),
            ErrorCode::NotARepository
        );
        assert_eq!(
            code(history.page(&s, &f(), None, Some(5), &cancelled()).await),
            ErrorCode::Cancelled
        );
        s.dispose().await;
    });
}
