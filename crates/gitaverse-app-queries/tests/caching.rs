//! Port of `queries/caching.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::assert_is_empty,
    clippy::many_single_char_names,
    reason = "test assertions; one-letter names as in the TS suites"
)]

mod support;

use gitaverse_app_queries::{
    BlobReadRequest, BlobService, DiffService, RefsService, StatusService,
};
use gitaverse_application_testing::queries::{branchy, changed, session_of};
use gitaverse_domain::{ChangeArea, DiffOptions, RepoRelativePath, Revspec};
use gitaverse_ports::DiffSpec;
use gitaverse_testing::read_model::ReadModelMethod;
use support::{o, run};

#[test]
fn a_refs_bump_invalidates_the_refs_view_but_not_diffs_blobs_or_status() {
    run(async {
        let b = branchy();
        let s = session_of(b.build(), None).await;
        let refs = RefsService::default();
        let diffs = DiffService::default();
        let blobs = BlobService::default();
        let status = StatusService::default();
        let m = b.oid("m");
        let read = || async {
            refs.list(&s, &o()).await.unwrap();
            diffs
                .summary(
                    &s,
                    &DiffSpec::Commit {
                        oid: m.clone(),
                        parent: None,
                    },
                    &DiffOptions::default(),
                    &o(),
                )
                .await
                .unwrap();
            blobs
                .read(
                    &s,
                    &Revspec::from(m.clone()),
                    &RepoRelativePath::parse("a.txt").unwrap(),
                    &BlobReadRequest { max_bytes: 100 },
                    &o(),
                )
                .await
                .unwrap();
            status.get(&*s.session, &o()).await.unwrap();
        };
        let counts = || {
            [
                s.call_count(ReadModelMethod::RefsList),
                s.call_count(ReadModelMethod::DiffSummary),
                s.call_count(ReadModelMethod::BlobRead),
                s.call_count(ReadModelMethod::StatusStatus),
            ]
        };
        read().await;
        assert_eq!(counts(), [1, 1, 1, 1]);
        read().await;
        assert_eq!(counts(), [1, 1, 1, 1]);
        changed(&s, &[ChangeArea::Refs]);
        read().await;
        // Status reports upstream tracking, so a refs change re-reads it too (SessionCaches
        // areas).
        assert_eq!(counts(), [2, 1, 1, 2]);
        changed(&s, &[ChangeArea::Worktree]);
        read().await;
        assert_eq!(counts(), [2, 1, 1, 3]);
        s.dispose().await;
    });
}
