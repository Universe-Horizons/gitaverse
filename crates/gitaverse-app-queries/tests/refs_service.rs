//! Port of `queries/refs-service.test.ts` (the `buildView` case is a unit test in
//! `src/refs_service.rs`).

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
use std::sync::atomic::{AtomicBool, Ordering};

use futures_lite::future::{yield_now, zip};
use gitaverse_app_queries::{RefsService, RefsView};
use gitaverse_application_testing::queries::{
    QueryTestSession, branchy, changed, linear, repo_builder, session_of,
};
use gitaverse_domain::{AheadBehind, ChangeArea, HeadKind, Ref, RefName};
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode, LogLevel, Priority};
use gitaverse_testing::RecordingLogger;
use gitaverse_testing::read_model::{FileChanges, ReadModelMethod, ScenarioBuilder, changes};
use serde_json::json;
use support::{code, o, run};

async fn open(b: ScenarioBuilder) -> QueryTestSession {
    session_of(b.build(), None).await
}

fn names(refs: &[Ref]) -> Vec<&str> {
    refs.iter().map(|r| r.name.as_str()).collect()
}

fn rn(name: &str) -> RefName {
    RefName::parse(name).unwrap()
}

fn stash_files(content: &str) -> FileChanges {
    changes(&[("a.txt", Some(content))])
}

#[test]
fn groups_branches_remote_branches_per_remote_tags_and_stashes_with_counts() {
    run(async {
        let b = branchy()
            .remote_branch("upstream", "main", Some("a"))
            .remote_branch("origin", "HEAD", Some("b"))
            .stash(Some("one"), stash_files("s1\n"))
            .stash(Some("two"), stash_files("s2\n"));
        let s = open(b).await;
        let v = RefsService::default().list(&s, &o()).await.unwrap();
        assert_eq!(
            names(&v.local),
            ["refs/heads/feature", "refs/heads/main", "refs/heads/topic"]
        );
        let remotes: Vec<(&str, Vec<&str>)> = v
            .remotes
            .iter()
            .map(|g| (g.remote.as_str(), names(&g.refs)))
            .collect();
        assert_eq!(
            remotes,
            [
                ("origin", vec!["refs/remotes/origin/main"]),
                ("upstream", vec!["refs/remotes/upstream/main"])
            ]
        );
        assert_eq!(names(&v.tags), ["refs/tags/v1"]);
        let indices: Vec<u32> = v.stashes.iter().map(|x| x.index).collect();
        assert_eq!(indices, [0, 1]);
        assert_eq!(v.stashes[0].message, "On main: two");
        assert_eq!(
            serde_json::to_value(v.counts).unwrap(),
            json!({"local": 3, "remote": 2, "tags": 1, "stashes": 2})
        );
        assert_eq!(v.head.kind, HeadKind::Branch);
        assert_eq!(
            v.head.ref_name.as_ref().unwrap().as_str(),
            "refs/heads/main"
        );
        assert_eq!(
            serde_json::to_value(v.generations).unwrap(),
            json!({"refs": 0, "head": 0, "stash": 0})
        );
        s.dispose().await;
    });
}

#[test]
fn caches_by_the_refs_head_and_stash_generations_only() {
    run(async {
        let s = open(branchy()).await;
        let refs = RefsService::default();
        let first = refs.list(&s, &o()).await.unwrap();
        let again = refs.list(&s, &o()).await.unwrap();
        assert_eq!(again, first);
        assert!(Arc::ptr_eq(&again, &first));
        assert_eq!(s.call_count(ReadModelMethod::RefsList), 1);
        changed(
            &s,
            &[
                ChangeArea::Worktree,
                ChangeArea::Index,
                ChangeArea::Config,
                ChangeArea::Objects,
            ],
        );
        refs.list(&s, &o()).await.unwrap();
        assert_eq!(s.call_count(ReadModelMethod::RefsList), 1);
        assert_eq!(s.call_count(ReadModelMethod::DiscoveryHead), 1);
        changed(&s, &[ChangeArea::Stash]);
        refs.list(&s, &o()).await.unwrap();
        assert_eq!(s.call_count(ReadModelMethod::RefsStashes), 2);
        // The refs list itself is still cached in SessionCaches (its area did not move).
        assert_eq!(s.call_count(ReadModelMethod::RefsList), 1);
        changed(&s, &[ChangeArea::Refs]);
        let after = refs.list(&s, &o()).await.unwrap();
        assert_eq!(s.call_count(ReadModelMethod::RefsList), 2);
        assert_eq!(after.generations.refs, 1);
        refs.invalidate(&s);
        refs.list(&s, &o()).await.unwrap();
        assert_eq!(s.call_count(ReadModelMethod::DiscoveryHead), 4);
        s.dispose().await;
    });
}

#[test]
fn shares_concurrent_reads_a_cancelling_caller_does_not_cancel_the_others() {
    run(async {
        let s = open(branchy()).await;
        let gate = Arc::new(AtomicBool::new(false));
        let open_gate = Arc::clone(&gate);
        s.recorder.before("refs.list", move |_| {
            let gate = Arc::clone(&gate);
            async move {
                while !gate.load(Ordering::SeqCst) {
                    yield_now().await;
                }
            }
        });
        let refs = RefsService::default();
        let c = CancellationToken::new();
        let oa = CallOptions::with_cancel(c.clone());
        let ob = o();
        let a = refs.list(&s, &oa);
        let b = refs.list(&s, &ob);
        let driver = async {
            yield_now().await;
            c.cancel();
            yield_now().await;
            open_gate.store(true, Ordering::SeqCst);
        };
        let ((ra, rb), ()) = zip(zip(a, b), driver).await;
        assert_eq!(code(ra), ErrorCode::Cancelled);
        assert!(rb.is_ok());
        assert_eq!(s.call_count(ReadModelMethod::RefsList), 1);
        s.dispose().await;
    });
}

#[test]
fn does_not_store_a_view_read_while_refs_changed_compare_and_set() {
    run(async {
        let s = open(branchy()).await;
        let raced = Arc::new(AtomicBool::new(false));
        let core = s.core().clone();
        s.recorder.before("refs.stashes", move |_| {
            if !raced.swap(true, Ordering::SeqCst) {
                core.generations.bump(&[ChangeArea::Refs]);
            }
            async {}
        });
        let refs = RefsService::default();
        assert!(refs.list(&s, &o()).await.is_ok());
        refs.list(&s, &o()).await.unwrap();
        assert_eq!(s.call_count(ReadModelMethod::DiscoveryHead), 2);
        s.dispose().await;
    });
}

#[test]
fn propagates_engine_errors_and_cancellation() {
    run(async {
        let s = open(branchy()).await;
        let refs = RefsService::default();
        s.model
            .fail_next(ReadModelMethod::RefsStashes, ErrorCode::GitFailed);
        assert_eq!(code(refs.list(&s, &o()).await), ErrorCode::GitFailed);
        s.model
            .fail_next(ReadModelMethod::DiscoveryHead, ErrorCode::NotARepository);
        assert_eq!(code(refs.list(&s, &o()).await), ErrorCode::NotARepository);
        assert_eq!(
            code(refs.list(&s, &support::cancelled()).await),
            ErrorCode::Cancelled
        );
        assert!(refs.list(&s, &o()).await.is_ok());
        s.dispose().await;
    });
}

#[test]
fn an_unborn_repository_has_an_empty_view() {
    run(async {
        let s = open(repo_builder()).await;
        let v: Arc<RefsView> = RefsService::default().list(&s, &o()).await.unwrap();
        assert_eq!(v.head.kind, HeadKind::Unborn);
        assert_eq!(
            serde_json::to_value(v.counts).unwrap(),
            json!({"local": 0, "remote": 0, "tags": 0, "stashes": 0})
        );
        s.dispose().await;
    });
}

#[test]
fn loads_annotations_of_annotated_tags_and_ahead_behind_of_branches_once() {
    run(async {
        let s = open(branchy().tag("light", Some("b"), None)).await;
        let refs = RefsService::default();
        refs.enrich_visible(
            &s,
            &[
                rn("refs/tags/v1"),
                rn("refs/tags/light"),
                rn("refs/heads/topic"),
                rn("refs/remotes/origin/main"),
                rn("refs/heads/gone"),
                rn("refs/heads/topic"),
            ],
            &o(),
        )
        .await
        .unwrap();
        let calls = s.calls_of("refs.enrich");
        let args: Vec<(serde_json::Value, serde_json::Value)> = calls
            .iter()
            .map(|c| (c.args[0].clone(), c.args[1].clone()))
            .collect();
        assert_eq!(
            args,
            [
                (json!(["refs/tags/v1"]), json!(["annotation"])),
                (
                    json!(["refs/heads/topic", "refs/remotes/origin/main"]),
                    json!(["aheadBehindHead"])
                ),
            ]
        );
        assert!(
            calls
                .iter()
                .all(|c| c.priority == Some(Priority::Background))
        );
        let view = refs.list(&s, &o()).await.unwrap();
        let v1 = view
            .tags
            .iter()
            .find(|t| t.name.as_str() == "refs/tags/v1")
            .unwrap();
        assert_eq!(v1.annotation.as_ref().unwrap().subject, "release 1");
        let topic = view
            .local
            .iter()
            .find(|t| t.name.as_str() == "refs/heads/topic")
            .unwrap();
        assert_eq!(
            topic.ahead_behind_head,
            Some(AheadBehind {
                ahead: 1,
                behind: 3
            })
        );
        // Already enriched: nothing asked again.
        refs.enrich_visible(&s, &[rn("refs/heads/topic")], &o())
            .await
            .unwrap();
        assert_eq!(s.call_count(ReadModelMethod::RefsEnrich), 2);
        // A rebuilt view (refs changed) keeps enrichments of unchanged refs.
        changed(&s, &[ChangeArea::Refs]);
        let rebuilt = refs.list(&s, &o()).await.unwrap();
        let v1 = rebuilt
            .tags
            .iter()
            .find(|t| t.name.as_str() == "refs/tags/v1")
            .unwrap();
        assert!(v1.annotation.is_some());
        s.dispose().await;
    });
}

#[test]
fn skips_ahead_behind_on_an_unborn_head_and_does_nothing_for_nothing() {
    run(async {
        let s = open(branchy()).await;
        let refs = RefsService::default();
        refs.enrich_visible(&s, &[], &o()).await.unwrap();
        assert_eq!(s.call_count(ReadModelMethod::RefsEnrich), 0);
        s.dispose().await;
        // An unborn HEAD: branches get no ahead/behind (there are none to ask about either).
        let unborn = open(repo_builder()).await;
        refs.enrich_visible(&unborn, &[rn("refs/heads/main")], &o())
            .await
            .unwrap();
        assert_eq!(unborn.call_count(ReadModelMethod::RefsEnrich), 0);
        unborn.dispose().await;
    });
}

#[test]
fn reports_enrichment_failures_and_logs_them() {
    let logger = RecordingLogger::new();
    let _log = logger.install();
    run(async {
        let s = open(branchy()).await;
        let refs = RefsService::default();
        s.model
            .fail_next(ReadModelMethod::RefsEnrich, ErrorCode::GitFailed);
        assert_eq!(
            code(refs.enrich_visible(&s, &[rn("refs/tags/v1")], &o()).await),
            ErrorCode::GitFailed
        );
        assert!(
            logger
                .messages(Some(LogLevel::Debug))
                .contains(&"ref enrichment failed".to_owned())
        );
        s.model.fail_next(ReadModelMethod::RefsList, ErrorCode::Io);
        changed(&s, &[ChangeArea::Refs]);
        assert_eq!(
            code(refs.enrich_visible(&s, &[rn("refs/tags/v1")], &o()).await),
            ErrorCode::Io
        );
        s.dispose().await;
    });
}

#[test]
fn chunks_large_requests() {
    run(async {
        let mut b = linear(1, None);
        for i in 0..230 {
            b = b.branch(&format!("b{i:03}"), None, false);
        }
        let s = open(b).await;
        let all = RefsService::default().list(&s, &o()).await.unwrap();
        let names: Vec<RefName> = all.local.iter().map(|r| r.name.clone()).collect();
        RefsService::default()
            .enrich_visible(&s, &names, &o())
            .await
            .unwrap();
        assert_eq!(s.call_count(ReadModelMethod::RefsEnrich), 3);
        s.dispose().await;
    });
}
