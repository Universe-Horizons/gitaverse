//! Methods of blame, search and authors through the API server over fakes and in-memory
//! services (port of `blame-search.test.ts`).

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

mod support;

use std::sync::Arc;

use gitaverse_api::{ApiCallOptions, ApiClient};
use gitaverse_api_productivity::methods::{AuthorsList, BlameFile, SearchQuery, SearchRebuild};
use gitaverse_api_productivity::{
    AuthorsListParams, BlameFileParams, SearchQueryParams, SearchRebuildParams,
};
use gitaverse_application::{
    AuthorSample, SearchEntry, SearchKind, SearchProvider, SearchScope, SearchSession,
};
use gitaverse_domain::Identity;
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::BlameOptions;
use support::fakes::{hunk, oid, previous, signature};
use support::unit_rig::{Omit, UnitOptions, boot, boot_unit, boot_without};
use support::{code_of, lock, must, run};

fn o() -> ApiCallOptions {
    ApiCallOptions::default()
}

fn blame_params(repo_id: &str, rev: &str, path: &str) -> BlameFileParams {
    BlameFileParams {
        repo_id: repo_id.to_owned(),
        rev: rev.to_owned(),
        path: path.to_owned(),
        ignore_whitespace: None,
        moves: None,
        copies: None,
        lines: None,
        max_lines: None,
    }
}

fn query(text: &str) -> SearchQueryParams {
    SearchQueryParams {
        text: text.to_owned(),
        kinds: None,
        limit: None,
        repo_id: None,
    }
}

async fn blame(
    client: &ApiClient,
    p: BlameFileParams,
) -> std::result::Result<gitaverse_api_productivity::BlameResultDto, gitaverse_api::ErrorDto> {
    client.call::<BlameFile>(p, &o()).await
}

// --- blame.file ---------------------------------------------------------------------------------

#[test]
fn maps_the_hunks_passes_the_request_to_the_engine_and_keeps_content_byte_exact() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let mut first = hunk(1, &["first\r", "zweite Zeile ü 日本語 🎉"]);
        first.oid = oid('b');
        first.previous = Some(previous('c', "old.txt"));
        first.summary = "Rename ✨".to_owned();
        let mut second = hunk(3, &["third"]);
        second.boundary = true;
        second.author = signature("Eve", 5);
        *lock(&rig.blame.hunks) = vec![first, second];
        let mut p = blame_params(&rig.repo_id, "HEAD~1", "dir/a.txt");
        p.ignore_whitespace = Some(true);
        p.moves = Some(true);
        let r = must(blame(&rig.client, p).await);
        assert_eq!(r.path, "dir/a.txt");
        assert_eq!(r.rev, "HEAD~1");
        assert_eq!(r.line_count, 3);
        assert!(!r.truncated);
        assert_eq!(r.hunks.len(), 2);
        let h = &r.hunks[0];
        assert_eq!(h.oid, "b".repeat(40));
        assert_eq!((h.final_start, h.line_count, h.orig_start), (1, 2, 1));
        assert_eq!(h.summary, "Rename ✨");
        assert!(!h.boundary);
        let prev = h.previous.as_ref().unwrap();
        assert_eq!(
            (prev.oid.as_str(), prev.path.as_str()),
            (&*"c".repeat(40), "old.txt")
        );
        assert_eq!(
            h.lines.as_deref().unwrap(),
            ["first\r", "zweite Zeile ü 日本語 🎉"]
        );
        assert_eq!(h.author.name, "Ada");
        assert_eq!(h.author.email, "ada@example.test");
        assert_eq!(h.author.time, 1_700_000_000);
        assert_eq!(h.author.offset_minutes, 60);
        assert_eq!(h.committer.name, "Bob");
        let h2 = &r.hunks[1];
        assert!(h2.boundary);
        assert_eq!((h2.author.name.as_str(), h2.author.time), ("Eve", 5));
        assert!(h2.previous.is_none());
        let calls = lock(&rig.blame.calls).clone();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].rev, "HEAD~1");
        assert_eq!(calls[0].path, "dir/a.txt");
        assert_eq!(
            calls[0].opts,
            BlameOptions {
                ignore_whitespace: true,
                moves: true,
                copies: false
            }
        );
        assert!(calls[0].options.correlation_id.is_some());
        rig.dispose().await;
    });
}

#[test]
fn leaves_the_line_texts_out_on_request() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        *lock(&rig.blame.hunks) = vec![hunk(1, &["a", "b"])];
        let mut p = blame_params(&rig.repo_id, "HEAD", "a.txt");
        p.lines = Some(false);
        let r = must(blame(&rig.client, p).await);
        assert!(r.hunks[0].lines.is_none());
        assert_eq!(r.line_count, 2);
        rig.dispose().await;
    });
}

#[test]
fn an_empty_file_has_no_hunks() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let r = must(blame(&rig.client, blame_params(&rig.repo_id, "HEAD", "e.txt")).await);
        assert!(r.hunks.is_empty());
        assert_eq!(r.line_count, 0);
        assert!(!r.truncated);
        rig.dispose().await;
    });
}

#[test]
fn cuts_the_list_at_max_lines_on_a_hunk_boundary_and_stops_the_engine() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        *lock(&rig.blame.hunks) = vec![
            hunk(1, &["a", "b"]),
            hunk(3, &["c", "d"]),
            hunk(5, &["e", "f"]),
            hunk(7, &["g"]),
        ];
        let mut p = blame_params(&rig.repo_id, "HEAD", "a.txt");
        p.max_lines = Some(5);
        let r = must(blame(&rig.client, p).await);
        assert!(r.truncated);
        let starts: Vec<u32> = r.hunks.iter().map(|h| h.final_start).collect();
        assert_eq!(starts, [1, 3]);
        assert_eq!(r.line_count, 4);
        rig.dispose().await;
    });
}

#[test]
fn a_first_hunk_larger_than_max_lines_gives_an_empty_truncated_answer() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        *lock(&rig.blame.hunks) = vec![hunk(1, &["a", "b", "c"])];
        let mut p = blame_params(&rig.repo_id, "HEAD", "a.txt");
        p.max_lines = Some(2);
        let r = must(blame(&rig.client, p).await);
        assert!(r.hunks.is_empty());
        assert_eq!(r.line_count, 0);
        assert!(r.truncated);
        rig.dispose().await;
    });
}

#[test]
fn exactly_max_lines_is_not_truncated() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        *lock(&rig.blame.hunks) = vec![hunk(1, &["a", "b"]), hunk(3, &["c"])];
        let mut p = blame_params(&rig.repo_id, "HEAD", "a.txt");
        p.max_lines = Some(3);
        let r = must(blame(&rig.client, p).await);
        assert_eq!(r.line_count, 3);
        assert!(!r.truncated);
        rig.dispose().await;
    });
}

#[test]
fn passes_the_engine_failure_through_and_keeps_no_partial_answer() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        *lock(&rig.blame.failure) = Some(AppError::new(
            ErrorCode::NotFound,
            Message::new("git.pathNotFound", "no such path"),
        ));
        let r = blame(
            &rig.client,
            blame_params(&rig.repo_id, "HEAD", "missing.txt"),
        )
        .await;
        assert_eq!(code_of(r), ErrorCode::NotFound);
        rig.dispose().await;
    });
}

#[test]
fn refuses_an_unknown_repository_a_path_outside_the_tree_and_a_missing_service() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let other = blame(&rig.client, blame_params("r-999", "HEAD", "a.txt")).await;
        assert_eq!(code_of(other), ErrorCode::NotFound);
        let bad = blame(
            &rig.client,
            blame_params(&rig.repo_id, "HEAD", "../outside.txt"),
        )
        .await;
        assert_eq!(code_of(bad), ErrorCode::InvalidArgument);
        assert!(lock(&rig.blame.calls).is_empty());
        rig.dispose().await;
        let rig = boot_without(&spawn, &[Omit::Blame]).await;
        let r = blame(&rig.client, blame_params(&rig.repo_id, "HEAD", "a")).await;
        assert_eq!(code_of(r), ErrorCode::Unsupported);
        rig.dispose().await;
    });
}

#[test]
fn refuses_an_option_looking_revision_at_the_boundary() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let r = blame(
            &rig.client,
            blame_params(&rig.repo_id, "--contents=/etc/passwd", "a.txt"),
        )
        .await;
        assert_eq!(code_of(r), ErrorCode::InvalidArgument);
        assert!(lock(&rig.blame.calls).is_empty());
        rig.dispose().await;
    });
}

// --- search -------------------------------------------------------------------------------------

#[test]
fn answers_ranked_hits_with_highlight_ranges() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let r = must(rig.client.call::<SearchQuery>(query("avat"), &o()).await);
        let ids: Vec<&str> = r.hits.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, ["ui.avatars"]);
        assert_eq!(r.hits[0].kind, SearchKind::Setting);
        assert_eq!(r.hits[0].label, "Avatars");
        assert_eq!(r.hits[0].ranges, [[0, 4]]);
        assert!(r.hits[0].score > 0);
        rig.dispose().await;
    });
}

#[test]
fn filters_by_kind_and_honours_the_limit() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let mut p = query("w");
        p.kinds = Some(vec![SearchKind::Profile]);
        let profiles = must(rig.client.call::<SearchQuery>(p, &o()).await);
        assert!(profiles.hits.iter().all(|h| h.kind == SearchKind::Profile));
        let ids: Vec<&str> = profiles.hits.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, ["work"]);
        let none = must(rig.client.call::<SearchQuery>(query("zzzz"), &o()).await);
        assert!(none.hits.is_empty());
        let mut p = query("a");
        p.limit = Some(1);
        let one = must(rig.client.call::<SearchQuery>(p, &o()).await);
        assert_eq!(one.hits.len(), 1);
        rig.dispose().await;
    });
}

#[test]
fn an_empty_query_lists_entries_without_a_crash() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let r = must(rig.client.call::<SearchQuery>(query(""), &o()).await);
        assert!(!r.hits.is_empty());
        rig.dispose().await;
    });
}

#[test]
fn matches_unicode_labels() {
    run(|spawn| async move {
        let rig = boot_unit(
            &spawn,
            UnitOptions {
                search_entries: Some(vec![SearchEntry::new(
                    SearchKind::Setting,
                    "u",
                    "Überschrift 日本語",
                )]),
                ..UnitOptions::default()
            },
        )
        .await;
        let r = must(rig.client.call::<SearchQuery>(query("日本"), &o()).await);
        let ids: Vec<&str> = r.hits.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, ["u"]);
        rig.dispose().await;
    });
}

/// A global provider whose listing fails with a secret in the message.
struct Broken;

impl SearchProvider for Broken {
    fn name(&self) -> &'static str {
        "broken"
    }

    fn kind(&self) -> SearchKind {
        SearchKind::Branch
    }

    fn scope(&self) -> SearchScope {
        SearchScope::Global
    }

    fn list<'a>(
        &'a self,
        _session: Option<&'a SearchSession>,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<SearchEntry>>> {
        Box::pin(std::future::ready(Err(AppError::new(
            ErrorCode::Io,
            Message::new(
                "x",
                "failed reading https://user:hunter2@example.test/x.git",
            ),
        ))))
    }
}

#[test]
fn rebuild_reports_the_entry_count_and_failing_providers_without_failing() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        rig.search.register(Arc::new(Broken)).unwrap().detach();
        let r = must(
            rig.client
                .call::<SearchRebuild>(SearchRebuildParams::default(), &o())
                .await,
        );
        assert!(r.entries >= 3);
        assert_eq!(r.failures.len(), 1);
        assert_eq!(r.failures[0].provider, "broken");
        assert_eq!(r.failures[0].error.code, ErrorCode::Io);
        assert!(!serde_json::to_string(&r).unwrap().contains("hunter2"));
        rig.dispose().await;
    });
}

#[test]
fn rebuild_for_an_unknown_repository_is_not_found_for_an_open_one_it_works() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let unknown = rig
            .client
            .call::<SearchRebuild>(
                SearchRebuildParams {
                    repo_id: Some("r-77".to_owned()),
                },
                &o(),
            )
            .await;
        assert_eq!(code_of(unknown), ErrorCode::NotFound);
        let open = must(
            rig.client
                .call::<SearchRebuild>(
                    SearchRebuildParams {
                        repo_id: Some(rig.repo_id.clone()),
                    },
                    &o(),
                )
                .await,
        );
        assert!(open.entries > 0);
        rig.dispose().await;
    });
}

#[test]
fn a_missing_service_answers_unsupported() {
    run(|spawn| async move {
        let rig = boot_without(&spawn, &[Omit::Search, Omit::Authors]).await;
        let q = rig.client.call::<SearchQuery>(query("a"), &o()).await;
        assert_eq!(code_of(q), ErrorCode::Unsupported);
        let r = rig
            .client
            .call::<SearchRebuild>(SearchRebuildParams::default(), &o())
            .await;
        assert_eq!(code_of(r), ErrorCode::Unsupported);
        let a = rig
            .client
            .call::<AuthorsList>(
                AuthorsListParams {
                    repo_id: rig.repo_id.clone(),
                    refresh: None,
                },
                &o(),
            )
            .await;
        assert_eq!(code_of(a), ErrorCode::Unsupported);
        rig.dispose().await;
    });
}

// --- authors.list -------------------------------------------------------------------------------

fn authors(repo_id: &str, refresh: Option<bool>) -> AuthorsListParams {
    AuthorsListParams {
        repo_id: repo_id.to_owned(),
        refresh,
    }
}

#[test]
fn reads_the_repository_authors_on_first_use_and_merges_spellings() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let r = must(
            rig.client
                .call::<AuthorsList>(authors(&rig.repo_id, None), &o())
                .await,
        );
        assert!(!r.groups.is_empty());
        assert!(r.groups[0].commits > 0);
        assert!(!r.truncated);
        rig.dispose().await;
    });
}

#[test]
fn serves_the_loaded_groups_unless_a_refresh_is_requested() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let sample = |name: &str, email: &str, commits, last_time| AuthorSample {
            identity: Identity::new(name, email),
            commits,
            last_time,
        };
        rig.authors.ingest(
            &rig.session_id(),
            &[
                sample("Ada Lovelace", "ADA@example.test", 3, 10),
                sample("ada", "ada@example.test", 1, 20),
                sample("Bob", "bob@example.test", 2, 5),
            ],
        );
        let cached = must(
            rig.client
                .call::<AuthorsList>(authors(&rig.repo_id, Some(false)), &o())
                .await,
        );
        let mut names: Vec<&str> = cached.groups.iter().map(|g| g.name.as_str()).collect();
        names.sort_unstable();
        assert_eq!(names, ["Ada Lovelace", "Bob"]);
        let ada = cached
            .groups
            .iter()
            .find(|g| g.name == "Ada Lovelace")
            .unwrap();
        assert_eq!(ada.commits, 4);
        assert_eq!(ada.last_time, 20);
        assert_eq!(ada.emails, ["ada@example.test"]);
        assert_eq!(ada.identities.len(), 2);
        assert!(!ada.filter.is_empty());
        let implicit = must(
            rig.client
                .call::<AuthorsList>(authors(&rig.repo_id, None), &o())
                .await,
        );
        assert_eq!(implicit.groups.len(), 2);
        let refreshed = must(
            rig.client
                .call::<AuthorsList>(authors(&rig.repo_id, Some(true)), &o())
                .await,
        );
        assert!(refreshed.groups.iter().all(|g| g.name != "Bob"));
        rig.dispose().await;
    });
}

#[test]
fn refuses_an_unknown_repository() {
    run(|spawn| async move {
        let rig = boot(&spawn).await;
        let r = rig
            .client
            .call::<AuthorsList>(authors("r-5", None), &o())
            .await;
        assert_eq!(code_of(r), ErrorCode::NotFound);
        rig.dispose().await;
    });
}
