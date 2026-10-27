//! Port of `queries/commit-details-service.test.ts`.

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

use gitaverse_app_queries::{
    CommitDetailsService, CommitDetailsServiceDeps, DiffService, RefsService,
};
use gitaverse_application_testing::queries::{QueryTestSession, branchy, changed, session_of};
use gitaverse_domain::{ChangeArea, Commit, DiffOptions, Identity, Oid};
use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_testing::read_model::{ReadModelMethod, ScenarioBuilder, ScenarioCommit};
use support::{cancelled, code, o, run};

fn scenario() -> ScenarioBuilder {
    branchy().commit(
        "x",
        ScenarioCommit::new().file("x.txt", "x\n").message(
            "Add x\n\nWhy x matters.\n\nCo-authored-by: Ada Lovelace <ada@example.com>\nco-authored-by: not an identity\nSigned-off-by: Bob <bob@example.com>",
        ),
    )
}

async fn open() -> (QueryTestSession, ScenarioBuilder) {
    let b = scenario();
    let s = session_of(b.build(), None).await;
    (s, b)
}

#[test]
fn returns_the_commit_with_parents_refs_on_it_files_trailers_and_co_authors() {
    run(async {
        let (s, b) = open().await;
        let v = CommitDetailsService::default()
            .get(&s, &b.oid("x"), &o())
            .await
            .unwrap();
        assert_eq!(v.commit.subject, "Add x");
        let parents: Vec<&str> = v.parents.iter().map(|p| p.subject.as_str()).collect();
        assert_eq!(parents, ["Merge 'feature'"]);
        let refs: Vec<&str> = v.refs.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(refs, ["refs/heads/main"]);
        let files: Vec<(&str, char)> = v
            .files
            .files
            .iter()
            .map(|f| (f.path.as_str(), f.status.as_char()))
            .collect();
        assert_eq!(files, [("x.txt", 'A')]);
        let tokens: Vec<&str> = v.trailers.iter().map(|t| t.token.as_str()).collect();
        assert_eq!(
            tokens,
            ["Co-authored-by", "co-authored-by", "Signed-off-by"]
        );
        assert_eq!(
            v.co_authors,
            [Identity::new("Ada Lovelace", "ada@example.com")]
        );
        assert_eq!(v.signature, None);
        s.dispose().await;
    });
}

#[test]
fn a_merge_lists_both_parents_a_tag_on_a_commit_is_among_its_refs() {
    run(async {
        let (s, b) = open().await;
        let details = CommitDetailsService::default();
        let m = details.get(&s, &b.oid("m"), &o()).await.unwrap();
        let parents: Vec<Oid> = m.parents.iter().map(|p| p.oid.clone()).collect();
        assert_eq!(parents, [b.oid("b"), b.oid("f2")]);
        let a = details.get(&s, &b.oid("a"), &o()).await.unwrap();
        let refs: Vec<&str> = a.refs.iter().map(|r| r.name.as_str()).collect();
        assert_eq!(refs, ["refs/tags/v1"]);
        assert!(a.parents.is_empty());
        s.dispose().await;
    });
}

#[test]
fn caches_commits_in_the_session_details_lru_and_reuses_shared_services() {
    run(async {
        let (s, b) = open().await;
        let details = CommitDetailsService::new(CommitDetailsServiceDeps {
            refs: Some(Arc::new(RefsService::default())),
            diffs: Some(Arc::new(DiffService::default())),
            diff_options: Some(DiffOptions::default()),
            ..CommitDetailsServiceDeps::default()
        });
        details.get(&s, &b.oid("m"), &o()).await.unwrap();
        let calls = s.total_calls();
        details.get(&s, &b.oid("m"), &o()).await.unwrap();
        assert_eq!(s.total_calls(), calls);
        // Parents loaded for `m` are reused when one of them is opened.
        details.get(&s, &b.oid("f2"), &o()).await.unwrap();
        assert_eq!(s.call_count(ReadModelMethod::LogCommit), 1);
        // Refs changes re-read refs but not the commit.
        changed(&s, &[ChangeArea::Refs]);
        details.get(&s, &b.oid("m"), &o()).await.unwrap();
        assert_eq!(s.call_count(ReadModelMethod::LogCommit), 1);
        assert_eq!(s.call_count(ReadModelMethod::RefsList), 2);
        s.dispose().await;
    });
}

#[test]
fn re_reads_a_parent_evicted_from_a_tiny_cache() {
    // TS fills the session's details LRU and makes a `peek` evict parent `b` between the batch
    // load and the read-back. The Rust cache cannot be patched; the batch load (`log.commits`)
    // answers without `b` instead, which takes the same path: `b` is missing when the parents
    // are read back, so it is read alone.
    run(async {
        let (s, b) = open().await;
        let model = Arc::clone(&s.model);
        let info = s.info.clone();
        let evicted = b.oid("b");
        s.recorder.hook(
            "log.commits",
            Arc::new(move |call| {
                let model = Arc::clone(&model);
                let info = info.clone();
                let evicted = evicted.clone();
                Box::pin(async move {
                    let oids: Vec<Oid> = serde_json::from_value(call.args[0].clone()).unwrap();
                    let all = model
                        .log
                        .commits(&info, &oids, &CallOptions::default())
                        .await
                        .unwrap();
                    let kept: Vec<Commit> = all.into_iter().filter(|c| c.oid != evicted).collect();
                    Some(Ok(serde_json::to_value(kept).unwrap()))
                })
            }),
        );
        let r = CommitDetailsService::default()
            .get(&s, &b.oid("m"), &o())
            .await
            .unwrap();
        let subjects: Vec<&str> = r.parents.iter().map(|p| p.subject.as_str()).collect();
        assert_eq!(subjects, ["b", "f2"]);
        assert_eq!(s.calls_of("log.commit").len(), 2);
        s.dispose().await;
    });
}

#[test]
fn propagates_not_found_engine_errors_and_cancellation() {
    run(async {
        let (s, b) = open().await;
        let details = CommitDetailsService::default();
        assert_eq!(
            code(
                details
                    .get(&s, &Oid::parse(&"e".repeat(40)).unwrap(), &o())
                    .await
            ),
            ErrorCode::NotFound
        );
        s.model
            .fail_next(ReadModelMethod::LogCommits, ErrorCode::GitFailed);
        assert_eq!(
            code(details.get(&s, &b.oid("x"), &o()).await),
            ErrorCode::GitFailed
        );
        s.model
            .fail_next(ReadModelMethod::DiffSummary, ErrorCode::Timeout);
        assert_eq!(
            code(details.get(&s, &b.oid("f1"), &o()).await),
            ErrorCode::Timeout
        );
        changed(&s, &[ChangeArea::Refs]);
        s.model.fail_next(ReadModelMethod::RefsList, ErrorCode::Io);
        assert_eq!(
            code(details.get(&s, &b.oid("f1"), &o()).await),
            ErrorCode::Io
        );
        assert_eq!(
            code(details.get(&s, &b.oid("a"), &cancelled()).await),
            ErrorCode::Cancelled
        );
        s.dispose().await;
    });
}
