//! Contract of `RefsPort` (cheap listing, lazy enrichment, stashes). Port of
//! `read/contracts/refs.contract.ts`.

use std::collections::HashSet;

use gitaverse_domain::{AheadBehind, Ref, RefName, RefObjectType};
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{RefEnrichField, RefListOptions, RefsPort};
use gitaverse_testing::contract::{ContractMake, ContractScenarioName as S};
use serde_json::json;

use crate::support::{ReadSubject, aborted, err_code, hex_length, json, o, ok};

/// The maker of every case.
pub(crate) type Make = ContractMake<ReadSubject<dyn RefsPort>>;

fn names(xs: &[&str]) -> Vec<RefName> {
    xs.iter().map(|n| RefName::parse(n).unwrap()).collect()
}

fn patterns(xs: &[&str]) -> RefListOptions {
    RefListOptions {
        patterns: xs.iter().map(|p| (*p).to_owned()).collect(),
    }
}

async fn list(s: &ReadSubject<dyn RefsPort>, xs: &[&str]) -> gitaverse_kernel::Result<Vec<Ref>> {
    s.port.list(&s.info, &patterns(xs), &o()).await
}

async fn enrich(
    s: &ReadSubject<dyn RefsPort>,
    refs: &[&str],
    fields: &[RefEnrichField],
) -> Vec<Ref> {
    ok(s.port.enrich(&s.info, &names(refs), fields, &o()).await)
}

fn ab(ahead: u32, behind: u32) -> AheadBehind {
    AheadBehind { ahead, behind }
}

/// `%s: well-formed refs, at most one HEAD, no internal refs`.
pub(crate) async fn well_formed_refs_at_most_one_head_no_internal_refs(make: &Make, scenario: S) {
    let s = make.make(scenario).await;
    let refs = ok(list(&s, &[]).await);
    let all: Vec<&str> = refs.iter().map(|r| r.name.as_str()).collect();
    assert!(all.iter().all(|n| !n.starts_with("refs/gitaverse/")));
    assert_eq!(all.iter().collect::<HashSet<_>>().len(), all.len());
    assert!(refs.iter().filter(|r| r.is_head).count() <= 1);
    for r in &refs {
        assert_eq!(r.oid.as_str().len(), hex_length(&s.info));
        if r.object_type == RefObjectType::Tag {
            assert_eq!(
                r.peeled.as_ref().map(|p| p.as_str().len()),
                Some(hex_length(&s.info))
            );
        }
    }
    if scenario == S::Empty {
        assert!(refs.is_empty());
    }
    if scenario == S::Detached {
        assert!(!refs.iter().any(|r| r.is_head));
    }
    assert!(ok(s.port.stashes(&s.info, &o()).await).is_empty());
}

pub(crate) async fn basic_branches_with_head_marker_filtered_by_pattern(make: &Make) {
    let s = make.make(S::Basic).await;
    let refs = ok(list(&s, &["refs/heads/"]).await);
    let rows: Vec<serde_json::Value> = refs
        .iter()
        .map(|r| {
            json!([
                r.name.as_str(),
                r.oid.as_str(),
                r.is_head,
                json(&r.object_type)
            ])
        })
        .collect();
    assert_eq!(
        rows,
        [
            json!([
                "refs/heads/feature",
                s.repo.oid("b").as_str(),
                false,
                "commit"
            ]),
            json!(["refs/heads/main", s.repo.oid("c").as_str(), true, "commit"]),
        ]
    );
    assert!(ok(list(&s, &["refs/tags/"]).await).is_empty());
    let main = ok(list(&s, &["refs/heads/main"]).await);
    let got: Vec<&str> = main.iter().map(|r| r.name.as_str()).collect();
    assert_eq!(got, ["refs/heads/main"]);
}

pub(crate) async fn invalid_patterns_are_invalid_argument(make: &Make) {
    let s = make.make(S::Basic).await;
    assert_eq!(
        err_code(list(&s, &["--all"]).await),
        ErrorCode::InvalidArgument
    );
    assert_eq!(
        err_code(list(&s, &["refs/heads/\nx"]).await),
        ErrorCode::InvalidArgument
    );
}

pub(crate) async fn tracked_branch_upstream_remote_name_and_ahead_behind_tracking(make: &Make) {
    let s = make.make(S::TrackedBranch).await;
    let refs = ok(list(&s, &[]).await);
    let find = |n: &str| refs.iter().find(|r| r.name.as_str() == n);
    let main = find("refs/heads/main").unwrap();
    assert_eq!(
        main.upstream.as_ref().map(RefName::as_str),
        Some("refs/remotes/origin/main")
    );
    assert_eq!(main.upstream_remote.as_deref(), Some("origin"));
    assert_eq!(json(&main.track), json!({ "ahead": 1, "behind": 0 }));
    assert_eq!(
        find("refs/remotes/origin/main").map(|r| r.oid.clone()),
        Some(s.repo.oid("b"))
    );
    assert_eq!(find("refs/heads/feature").unwrap().upstream, None);
}

pub(crate) async fn worktrees_the_branch_checked_out_elsewhere_carries_its_worktree_path(
    make: &Make,
) {
    let s = make.make(S::Worktrees).await;
    let refs = ok(list(&s, &["refs/heads/"]).await);
    let find = |n: &str| refs.iter().find(|r| r.name.as_str() == n).unwrap();
    assert!(
        find("refs/heads/feature")
            .worktree_path
            .as_deref()
            .is_some_and(|p| p.ends_with("wt-1"))
    );
    assert_eq!(
        find("refs/heads/main").worktree_path.as_deref(),
        Some(s.info.worktree.as_ref().map_or("", |w| w.as_str()))
    );
}

pub(crate) async fn bare_annotated_tag_with_peeled_commit_annotation_is_enriched_lazily(
    make: &Make,
) {
    let s = make.make(S::Bare).await;
    let listed = ok(list(&s, &["refs/tags/"]).await);
    assert_eq!(listed.len(), 1);
    let tag = &listed[0];
    assert_eq!(tag.object_type, RefObjectType::Tag);
    assert_eq!(tag.peeled, Some(s.repo.oid("b")));
    assert_eq!(tag.annotation, None);
    let enriched = enrich(&s, &["refs/tags/v1.0.0"], &[RefEnrichField::Annotation]).await;
    let annotation = enriched[0].annotation.as_ref().unwrap();
    assert_eq!(annotation.subject, "release");
    assert_eq!(
        annotation.tagger.as_ref().map(|t| t.name.as_str()),
        Some("Fixture User")
    );
}

pub(crate) async fn enrich_ahead_behind_head_input_order_missing_refs_omitted(make: &Make) {
    let s = make.make(S::Basic).await;
    let enriched = enrich(
        &s,
        &["refs/heads/main", "refs/heads/gone", "refs/heads/feature"],
        &[RefEnrichField::AheadBehindHead],
    )
    .await;
    let rows: Vec<(&str, Option<AheadBehind>)> = enriched
        .iter()
        .map(|r| (r.name.as_str(), r.ahead_behind_head))
        .collect();
    assert_eq!(
        rows,
        [
            ("refs/heads/main", Some(ab(0, 0))),
            ("refs/heads/feature", Some(ab(0, 1)))
        ]
    );
    assert!(
        ok(s.port
            .enrich(&s.info, &[], &[RefEnrichField::AheadBehindHead], &o())
            .await)
        .is_empty()
    );
}

pub(crate) async fn enrich_divergent_branches_count_both_sides(make: &Make) {
    let s = make.make(S::Octopus).await;
    let enriched = enrich(
        &s,
        &["refs/heads/b1"],
        &[RefEnrichField::AheadBehindHead, RefEnrichField::Annotation],
    )
    .await;
    // b1 is merged into HEAD (the octopus merge): nothing ahead, merge + m + b2 + b3 behind.
    assert_eq!(enriched[0].ahead_behind_head, Some(ab(0, 4)));
    let orphan = make.make(S::Orphan).await;
    let main = enrich(
        &orphan,
        &["refs/heads/main"],
        &[RefEnrichField::AheadBehindHead],
    )
    .await;
    assert_eq!(main[0].ahead_behind_head, Some(ab(1, 1)));
}

pub(crate) async fn large_tags_120_tags_listed_lightweight_and_annotated_alternate(make: &Make) {
    let s = make.make(S::LargeTags).await;
    let tags = ok(list(&s, &["refs/tags/"]).await);
    assert_eq!(tags.len(), 120);
    assert_eq!(
        tags.iter()
            .filter(|t| t.object_type == RefObjectType::Tag)
            .count(),
        60
    );
    let c = s.repo.oid("c");
    assert!(
        tags.iter()
            .all(|t| t.peeled.as_ref().unwrap_or(&t.oid) == &c)
    );
    let all: Vec<RefName> = tags.iter().map(|t| t.name.clone()).collect();
    let enriched = ok(s
        .port
        .enrich(
            &s.info,
            &all,
            &[RefEnrichField::Annotation, RefEnrichField::AheadBehindHead],
            &o(),
        )
        .await);
    assert_eq!(enriched.len(), 120);
    assert_eq!(
        enriched.iter().filter(|t| t.annotation.is_some()).count(),
        60
    );
    assert!(
        enriched
            .iter()
            .all(|t| t.ahead_behind_head.is_some_and(|a| a.ahead == 0))
    );
}

pub(crate) async fn enrich_of_an_unborn_head_leaves_ahead_behind_absent(make: &Make) {
    let s = make.make(S::Empty).await;
    assert!(
        enrich(&s, &["refs/heads/main"], &[RefEnrichField::AheadBehindHead])
            .await
            .is_empty()
    );
}

pub(crate) async fn an_aborted_signal_is_cancelled(make: &Make) {
    let s = make.make(S::Basic).await;
    let c = aborted();
    assert_eq!(
        err_code(s.port.list(&s.info, &RefListOptions::default(), &c).await),
        ErrorCode::Cancelled
    );
    assert_eq!(
        err_code(
            s.port
                .enrich(
                    &s.info,
                    &names(&["refs/heads/main"]),
                    &[RefEnrichField::Annotation],
                    &c
                )
                .await
        ),
        ErrorCode::Cancelled
    );
    assert_eq!(
        err_code(s.port.stashes(&s.info, &c).await),
        ErrorCode::Cancelled
    );
}
