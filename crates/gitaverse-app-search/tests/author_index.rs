//! Port of the `AuthorIndex` cases of `search/author-index.test.ts` (the pure `key helpers`,
//! `groupAuthors` and `resolveTeam` cases are unit tests in `src/author_index/tests.rs`).
//!
//! TS waits for background reloads with timers (`waitFor`, `setTimeout`); here the index's task
//! set is driven until idle (`when_idle`), which makes "nothing happened" checks exact. TS
//! replaces `engine.log.search` on a derived session (`Object.create`); here a clone of the
//! session core gets a commit-log port whose `search` fails.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    reason = "tests: assertions"
)]

mod support;

use std::sync::Arc;

use gitaverse_app_queries::QuerySession;
use gitaverse_app_search::{AuthorIndex, AuthorIndexOptions, AuthorSample, AuthorTeam};
use gitaverse_application_testing::queries::{
    QueryTestSession, changed, linear, repo_builder, session_of,
};
use gitaverse_domain::{
    ChangeArea, Commit, CommitSummary, Identity, Oid, RefName, RepositoryInfo, Revspec,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Message, Result, ResultStream,
};
use gitaverse_ports::{CommitLogPort, CommitQuery, ContainingRefKind};
use gitaverse_testing::RecordingLogger;
use gitaverse_testing::read_model::ScenarioCommit;
use support::{cancelled, code, must, o, run};

fn sample(name: &str, email: &str, commits: u64) -> AuthorSample {
    AuthorSample {
        identity: Identity {
            name: name.to_owned(),
            email: email.to_owned(),
        },
        commits,
        last_time: 0,
    }
}

async fn open_with(authors: &[(String, String)]) -> QueryTestSession {
    let mut b = repo_builder();
    for (i, (name, email)) in authors.iter().enumerate() {
        b = b.commit(
            &format!("c{i}"),
            ScenarioCommit::new()
                .file("f.txt", format!("{i}\n"))
                .author(Identity::new(name.clone(), email.clone())),
        );
    }
    session_of(b.build(), None).await
}

fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
    list.iter()
        .map(|(n, e)| ((*n).to_owned(), (*e).to_owned()))
        .collect()
}

fn numbered(n: usize) -> Vec<(String, String)> {
    (0..n)
        .map(|i| (format!("A{i}"), format!("a{i}@x.org")))
        .collect()
}

fn names(index: &AuthorIndex, s: &QueryTestSession) -> Vec<(String, u64)> {
    index
        .groups(&s.id)
        .iter()
        .map(|g| (g.name.clone(), g.commits))
        .collect()
}

/// A commit-log port whose `search` fails with `GitFailed` (the rest is the session's).
struct FailingSearch {
    inner: Arc<dyn CommitLogPort>,
}

impl CommitLogPort for FailingSearch {
    fn commit<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Commit>> {
        self.inner.commit(repo, oid, opts)
    }

    fn commits<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oids: &'a [Oid],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Commit>>> {
        self.inner.commits(repo, oids, opts)
    }

    fn search(
        &self,
        _repo: &RepositoryInfo,
        _query: &CommitQuery,
        _opts: &CallOptions,
    ) -> ResultStream<CommitSummary> {
        ResultStream::new(|_push, _token| async {
            Err(AppError::new(ErrorCode::GitFailed, Message::new("x", "x")))
        })
    }

    fn rev_parse<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        self.inner.rev_parse(repo, rev, opts)
    }

    fn merge_base<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        a: &'a Revspec,
        b: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Oid>>> {
        self.inner.merge_base(repo, a, b, opts)
    }

    fn is_ancestor<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        a: &'a Revspec,
        b: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<bool>> {
        self.inner.is_ancestor(repo, a, b, opts)
    }

    fn containing_refs<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        kind: ContainingRefKind,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<RefName>>> {
        self.inner.containing_refs(repo, oid, kind, opts)
    }
}

/// The session with a failing `log.search` (TS `Object.create(s, { engine })`): same id and
/// events.
fn failing(s: &QueryTestSession) -> QuerySession {
    let mut core = s.core().clone();
    core.engine.log = Arc::new(FailingSearch {
        inner: Arc::clone(&core.engine.log),
    });
    core
}

#[test]
fn has_no_groups_before_the_first_load() {
    run(async {
        let s = open_with(&pairs(&[("Ann", "a@x.org")])).await;
        let index = AuthorIndex::default();
        assert!(index.groups(&s.id).is_empty());
        assert!(!index.truncated(&s.id));
        assert!(index.teams(&s.id).is_empty());
        s.dispose().await;
    });
}

#[test]
fn loads_and_groups_the_authors_of_the_whole_history() {
    run(async {
        let s = open_with(&pairs(&[
            ("Ann", "ann@x.org"),
            ("ANN", "ANN@x.org"),
            ("Bob", "bob@x.org"),
            ("Ann", "ann@x.org"),
        ]))
        .await;
        let index = AuthorIndex::default();
        let r = must(index.refresh(s.core(), &o()).await);
        let got: Vec<(String, u64)> = r.iter().map(|g| (g.name.clone(), g.commits)).collect();
        assert_eq!(got, [("Ann".to_owned(), 3), ("Bob".to_owned(), 1)]);
        assert!(Arc::ptr_eq(&index.groups(&s.id), &r));
        let queries: Vec<serde_json::Value> = s
            .calls_of("log.search")
            .into_iter()
            .map(|c| c.args[0].clone())
            .collect();
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0]["refs"], "all");
        s.dispose().await;
    });
}

#[test]
fn reads_at_most_max_commits_and_says_so() {
    run(async {
        let s = open_with(&numbered(10)).await;
        let index = AuthorIndex::new(AuthorIndexOptions {
            max_commits: Some(4),
            ..AuthorIndexOptions::default()
        });
        let r = must(index.refresh(s.core(), &o()).await);
        assert_eq!(r.iter().map(|g| g.commits).sum::<u64>(), 4);
        assert!(index.truncated(&s.id));
        let all = AuthorIndex::new(AuthorIndexOptions {
            max_commits: Some(10),
            ..AuthorIndexOptions::default()
        });
        must(all.refresh(s.core(), &o()).await);
        assert!(!all.truncated(&s.id));
        s.dispose().await;
    });
}

#[test]
fn can_be_fed_by_ingest() {
    run(async {
        let s = open_with(&pairs(&[("x", "x@x.org")])).await;
        let index = AuthorIndex::default();
        let g = index.ingest(&s.id, &[sample("Zoe", "z@x.org", 2)]);
        assert!(Arc::ptr_eq(&index.groups(&s.id), &g));
        assert_eq!(g[0].name, "Zoe");
        s.dispose().await;
    });
}

#[test]
fn resolves_configured_teams_against_the_loaded_groups() {
    run(async {
        let s = open_with(&pairs(&[("Ann", "ann@x.org"), ("Bob", "bob@x.org")])).await;
        let index = AuthorIndex::new(AuthorIndexOptions {
            teams: Some(Arc::new(|| {
                vec![AuthorTeam {
                    id: "t1".to_owned(),
                    name: "AuthorTeam".to_owned(),
                    members: vec!["bob@x.org".to_owned()],
                }]
            })),
            ..AuthorIndexOptions::default()
        });
        assert!(index.teams(&s.id)[0].authors.is_empty());
        must(index.refresh(s.core(), &o()).await);
        let authors: Vec<String> = index.teams(&s.id)[0]
            .authors
            .iter()
            .map(|a| a.name.clone())
            .collect();
        assert_eq!(authors, ["Bob"]);
        s.dispose().await;
    });
}

#[test]
fn fails_with_cancelled_for_an_aborted_signal_and_keeps_the_previous_groups() {
    run(async {
        let s = open_with(&pairs(&[("Ann", "a@x.org")])).await;
        let index = AuthorIndex::default();
        must(index.refresh(s.core(), &o()).await);
        let r = index.refresh(s.core(), &cancelled()).await;
        assert_eq!(code(r), ErrorCode::Cancelled);
        assert_eq!(index.groups(&s.id).len(), 1);
        s.dispose().await;
    });
}

#[test]
fn cancels_while_reading() {
    run(async {
        let s = open_with(&numbered(20)).await;
        let index = AuthorIndex::default();
        let c = CancellationToken::new();
        let running = index.refresh(s.core(), &CallOptions::with_cancel(c.clone()));
        c.cancel();
        assert_eq!(code(running.await), ErrorCode::Cancelled);
        assert!(index.groups(&s.id).is_empty());
        s.dispose().await;
    });
}

#[test]
fn keeps_the_previous_groups_when_the_engine_fails() {
    run(async {
        let s = open_with(&pairs(&[("Ann", "a@x.org")])).await;
        let index = AuthorIndex::default();
        must(index.refresh(s.core(), &o()).await);
        let r = index.refresh(&failing(&s), &o()).await;
        assert_eq!(code(r), ErrorCode::GitFailed);
        assert_eq!(index.groups(&s.id).len(), 1);
        s.dispose().await;
    });
}

#[test]
fn lets_the_newest_load_win_when_two_overlap() {
    run(async {
        let s = open_with(&pairs(&[("Ann", "a@x.org")])).await;
        let index = AuthorIndex::default();
        let first = index.refresh(s.core(), &o());
        index.ingest(&s.id, &[sample("Newer", "n@x.org", 1)]);
        // The ingest happened after the refresh started, so the refresh must not overwrite it.
        let loaded = must(first.await);
        assert_eq!(loaded[0].name, "Ann");
        assert_eq!(index.groups(&s.id)[0].name, "Newer");
        let second = index.refresh(s.core(), &o());
        let third = index.refresh(s.core(), &o());
        let (a, b) = futures_lite::future::zip(second, third).await;
        must(a);
        must(b);
        assert_eq!(index.groups(&s.id)[0].name, "Ann");
        s.dispose().await;
    });
}

#[test]
fn reloads_when_refs_change_but_not_for_other_areas() {
    run(async {
        let s = open_with(&pairs(&[("Ann", "a@x.org")])).await;
        let index = AuthorIndex::default();
        let _following = index.attach(s.core());
        changed(s.core(), &[ChangeArea::Worktree]);
        index.when_idle().await;
        assert!(index.groups(&s.id).is_empty());
        changed(s.core(), &[ChangeArea::Refs]);
        index.when_idle().await;
        assert_eq!(index.groups(&s.id).len(), 1);
        assert_eq!(index.groups(&s.id)[0].name, "Ann");
        s.dispose().await;
    });
}

#[test]
fn coalesces_a_burst_of_ref_changes_into_one_running_reload_and_one_more() {
    run(async {
        let s = open_with(&pairs(&[("Ann", "a@x.org")])).await;
        let index = AuthorIndex::default();
        let _following = index.attach(s.core());
        for _ in 0..10 {
            changed(s.core(), &[ChangeArea::Refs]);
        }
        index.when_idle().await;
        assert_eq!(index.groups(&s.id).len(), 1);
        assert_eq!(s.calls_of("log.search").len(), 2);
        s.dispose().await;
    });
}

#[test]
fn cancels_a_running_background_reload_on_release() {
    run(async {
        let s = open_with(&pairs(&[("Ann", "a@x.org")])).await;
        let index = AuthorIndex::default();
        let release = index.attach(s.core());
        changed(s.core(), &[ChangeArea::Refs]);
        release.release();
        index.when_idle().await;
        assert!(index.groups(&s.id).is_empty());
        s.dispose().await;
    });
}

#[test]
fn stops_following_on_release_and_on_forget() {
    run(async {
        let s = open_with(&pairs(&[("Ann", "a@x.org")])).await;
        let index = AuthorIndex::default();
        index.attach(s.core()).release();
        changed(s.core(), &[ChangeArea::Refs]);
        index.when_idle().await;
        assert!(index.groups(&s.id).is_empty());
        let _a = index.attach(s.core());
        let _b = index.attach(s.core());
        must(index.refresh(s.core(), &o()).await);
        index.forget(&s.id);
        assert!(index.groups(&s.id).is_empty());
        changed(s.core(), &[ChangeArea::Refs]);
        index.when_idle().await;
        assert!(index.groups(&s.id).is_empty());
        s.dispose().await;
    });
}

#[test]
fn logs_a_failed_background_reload() {
    let logger = RecordingLogger::new();
    let _guard = logger.install();
    run(async {
        let s = open_with(&pairs(&[("Ann", "a@x.org")])).await;
        let index = AuthorIndex::default();
        let _following = index.attach(&failing(&s));
        changed(s.core(), &[ChangeArea::Refs]);
        index.when_idle().await;
        s.dispose().await;
    });
    assert!(!logger.find("author refresh failed").is_empty());
}

#[test]
fn reads_many_authors() {
    run(async {
        let authors: Vec<(String, String)> = (0..300)
            .map(|i| (format!("Person {}", i % 40), format!("p{}@x.org", i % 40)))
            .collect();
        let s = open_with(&authors).await;
        let index = AuthorIndex::default();
        let r = must(index.refresh(s.core(), &o()).await);
        assert_eq!(r.len(), 40);
        s.dispose().await;
    });
}

#[test]
fn works_on_a_linear_fixture_history() {
    run(async {
        let s = session_of(linear(9, None).build(), None).await;
        let index = AuthorIndex::default();
        must(index.refresh(s.core(), &o()).await);
        assert_eq!(
            names(&index, &s),
            [
                ("Author 0".to_owned(), 3),
                ("Author 1".to_owned(), 3),
                ("Author 2".to_owned(), 3),
            ]
        );
        s.dispose().await;
    });
}
