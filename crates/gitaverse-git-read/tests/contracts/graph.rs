//! Contract of `GraphSourcePort` (columnar revision walks). Port of
//! `read/contracts/graph.contract.ts`. The TS case `invalid limits are InvalidArgument` (`limit: -1`) has no
//! Rust input (`u32`); `limits_are_unsigned_the_largest_limit_walks_everything` replaces it.

use std::collections::{HashMap, HashSet};

use gitaverse_domain::{ObjectFormat, Oid, Revspec};
use gitaverse_graph::GraphOrder;
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{ColumnarBatch, GraphQuery, GraphSourcePort, Pathspec};
use gitaverse_testing::contract::{ContractMake, ContractScenarioName as S};

use crate::support::{ReadSubject, aborted, collect, drain_ok, err_code, is_unborn, o};

/// The maker of every case.
pub(crate) type Make = ContractMake<ReadSubject<dyn GraphSourcePort>>;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Row {
    oid: Oid,
    parents: Vec<Oid>,
    subject: String,
    author: String,
    time: i64,
    merge: bool,
}

/// Rows of batches, checking every documented batch invariant on the way.
fn rows_of(batches: &[ColumnarBatch], format: ObjectFormat) -> Vec<Row> {
    let oid_len = match format {
        ObjectFormat::Sha1 => 20,
        ObjectFormat::Sha256 => 32,
    };
    let mut rows = Vec::new();
    for b in batches {
        assert_eq!(b.object_format, format);
        assert!(b.count > 0);
        assert_eq!(b.oids.len(), b.count * oid_len);
        assert_eq!(b.parent_offsets.len(), b.count + 1);
        assert_eq!(b.parent_offsets[0], 0);
        assert_eq!(
            b.parent_oids.len(),
            usize::try_from(b.parent_offsets[b.count]).unwrap() * oid_len
        );
        assert_eq!(b.author_times.len(), b.count);
        assert_eq!(b.author_names.len(), b.count);
        assert_eq!(b.author_emails.len(), b.count);
        assert_eq!(b.subjects.len(), b.count);
        assert_eq!(b.is_merge.len(), b.count);
        for i in 0..b.count {
            let from = usize::try_from(b.parent_offsets[i]).unwrap();
            let to = usize::try_from(b.parent_offsets[i + 1]).unwrap();
            let parents = (from..to)
                .map(|p| Oid::from_bytes(&b.parent_oids[p * oid_len..(p + 1) * oid_len]).unwrap())
                .collect();
            rows.push(Row {
                oid: Oid::from_bytes(&b.oids[i * oid_len..(i + 1) * oid_len]).unwrap(),
                parents,
                subject: b.subjects[i].clone(),
                author: format!("{} <{}>", b.author_names[i], b.author_emails[i]),
                time: b.author_times[i],
                merge: b.is_merge[i],
            });
        }
    }
    rows
}

fn rev(s: &str) -> Revspec {
    Revspec::parse(s).unwrap()
}

fn q(include: &[&str]) -> GraphQuery {
    GraphQuery {
        include: include.iter().map(|r| rev(r)).collect(),
        exclude: Vec::new(),
        order: GraphOrder::Topo,
        ..GraphQuery::default()
    }
}

async fn walk(s: &ReadSubject<dyn GraphSourcePort>, query: &GraphQuery) -> Vec<Row> {
    rows_of(
        &drain_ok(s.port.stream(&s.info, query, &o())).await,
        s.info.object_format,
    )
}

fn subjects(rows: &[Row]) -> Vec<&str> {
    rows.iter().map(|r| r.subject.as_str()).collect()
}

/// `walks HEAD of %s with consistent batches`.
pub(crate) async fn walks_head_with_consistent_batches(make: &Make, scenario: S) {
    let s = make.make(scenario).await;
    let stream = s.port.stream(&s.info, &q(&["HEAD"]), &o());
    if is_unborn(scenario) {
        let (items, done) = collect(stream).await;
        assert!(items.is_empty());
        assert_eq!(err_code(done), ErrorCode::UnknownRevision);
        return;
    }
    let rows = rows_of(&drain_ok(stream).await, s.info.object_format);
    assert!(!rows.is_empty());
    // Topological order: a commit comes before every parent that is in the walk.
    let index: HashMap<&Oid, usize> = rows.iter().enumerate().map(|(i, r)| (&r.oid, i)).collect();
    for (i, r) in rows.iter().enumerate() {
        assert_eq!(r.merge, r.parents.len() > 1);
        for p in &r.parents {
            if let Some(at) = index.get(p) {
                assert!(*at > i);
            }
        }
    }
    let unique: HashSet<&Oid> = rows.iter().map(|r| &r.oid).collect();
    assert_eq!(unique.len(), rows.len());
}

pub(crate) async fn basic_newest_first_with_parents_author_and_subject(make: &Make) {
    let s = make.make(S::Basic).await;
    let rows = walk(&s, &q(&["HEAD"])).await;
    let oid = |l: &str| s.repo.oid(l);
    assert_eq!(subjects(&rows), ["c", "b", "a"]);
    let oids: Vec<&Oid> = rows.iter().map(|r| &r.oid).collect();
    assert_eq!(oids, [&oid("c"), &oid("b"), &oid("a")]);
    let parents: Vec<Vec<Oid>> = rows.iter().map(|r| r.parents.clone()).collect();
    assert_eq!(parents, [vec![oid("b")], vec![oid("a")], vec![]]);
    assert_eq!(rows[0].author, "Fixture User <fixture@example.com>");
    assert!(rows.iter().all(|r| r.time > 0));
}

pub(crate) async fn excludes_the_ancestors_of_exclude_tips_in_both_orders(make: &Make) {
    let s = make.make(S::Basic).await;
    for order in [GraphOrder::Topo, GraphOrder::Date] {
        let query = GraphQuery {
            include: vec![rev("main")],
            exclude: vec![rev("feature")],
            order,
            ..GraphQuery::default()
        };
        assert_eq!(subjects(&walk(&s, &query).await), ["c"]);
    }
}

pub(crate) async fn limit_and_skip_page_through_the_walk(make: &Make) {
    let s = make.make(S::Basic).await;
    let page = |limit: u32, skip: Option<u32>| GraphQuery {
        limit: Some(limit),
        skip,
        ..q(&["HEAD"])
    };
    assert_eq!(subjects(&walk(&s, &page(2, None)).await), ["c", "b"]);
    assert_eq!(subjects(&walk(&s, &page(1, Some(1))).await), ["b"]);
    assert_eq!(subjects(&walk(&s, &page(5, Some(2))).await), ["a"]);
    assert!(walk(&s, &page(0, None)).await.is_empty());
}

pub(crate) async fn an_empty_include_walks_nothing(make: &Make) {
    let s = make.make(S::Basic).await;
    assert!(
        drain_ok(s.port.stream(&s.info, &q(&[]), &o()))
            .await
            .is_empty()
    );
}

pub(crate) async fn octopus_four_parents_in_a_merge_row_first_parent_keeps_one(make: &Make) {
    let s = make.make(S::Octopus).await;
    let oid = |l: &str| s.repo.oid(l);
    let all = walk(&s, &q(&["HEAD"])).await;
    assert_eq!(all.len(), 6);
    let merge = &all[0];
    assert_eq!(merge.oid, oid("octopus"));
    assert_eq!(merge.parents, [oid("m"), oid("b1"), oid("b2"), oid("b3")]);
    assert!(merge.merge);
    let first = walk(
        &s,
        &GraphQuery {
            first_parent: true,
            ..q(&["HEAD"])
        },
    )
    .await;
    let oids: Vec<Oid> = first.iter().map(|r| r.oid.clone()).collect();
    assert_eq!(oids, [oid("octopus"), oid("m"), oid("a")]);
    assert_eq!(first[0].parents, [oid("m")]);
    assert!(first[0].merge);
}

pub(crate) async fn orphan_two_roots_when_both_branches_are_walked(make: &Make) {
    let s = make.make(S::Orphan).await;
    let rows = walk(
        &s,
        &GraphQuery {
            order: GraphOrder::Date,
            ..q(&["main", "orphan-branch"])
        },
    )
    .await;
    let oids: HashSet<Oid> = rows.iter().map(|r| r.oid.clone()).collect();
    assert_eq!(oids, HashSet::from([s.repo.oid("a"), s.repo.oid("o1")]));
    assert!(rows.iter().all(|r| r.parents.is_empty()));
}

pub(crate) async fn sha256_repositories_use_32_byte_object_ids(make: &Make) {
    let s = make.make(S::Sha256).await;
    let rows = rows_of(
        &drain_ok(s.port.stream(&s.info, &q(&["HEAD"]), &o())).await,
        ObjectFormat::Sha256,
    );
    let oids: Vec<Oid> = rows.iter().map(|r| r.oid.clone()).collect();
    assert_eq!(oids, [s.repo.oid("b"), s.repo.oid("a")]);
}

pub(crate) async fn shallow_the_walk_stops_at_the_shallow_boundary(make: &Make) {
    let s = make.make(S::Shallow).await;
    assert_eq!(subjects(&walk(&s, &q(&["HEAD"])).await), ["s5", "s4"]);
}

pub(crate) async fn paths_limit_the_walk_also_with_spaces_and_non_ascii_names(make: &Make) {
    let with_path = |p: &str| GraphQuery {
        paths: vec![Pathspec::new(p)],
        ..q(&["HEAD"])
    };
    let basic = make.make(S::Basic).await;
    assert_eq!(
        subjects(&walk(&basic, &with_path("README.md")).await),
        ["b", "a"]
    );
    let unicode = make.make(S::UnicodePaths).await;
    assert_eq!(
        subjects(&walk(&unicode, &with_path("café.txt")).await),
        ["b", "a"]
    );
    assert_eq!(
        subjects(&walk(&unicode, &with_path("[glob]{set}.txt")).await),
        ["a"]
    );
}

pub(crate) async fn authors_and_dates_filter_the_walk(make: &Make) {
    let s = make.make(S::Basic).await;
    let all = walk(&s, &q(&["HEAD"])).await;
    let by = |a: &str| GraphQuery {
        authors: vec![a.to_owned()],
        ..q(&["HEAD"])
    };
    assert!(walk(&s, &by("^Nobody")).await.is_empty());
    assert_eq!(walk(&s, &by("^Fixture User")).await.len(), 3);
    let b = all[1].time;
    let since = GraphQuery {
        since: Some(b),
        ..q(&["HEAD"])
    };
    assert_eq!(subjects(&walk(&s, &since).await), ["c", "b"]);
    let until = GraphQuery {
        until: Some(b),
        ..q(&["HEAD"])
    };
    assert_eq!(subjects(&walk(&s, &until).await), ["b", "a"]);
}

pub(crate) async fn an_unknown_tip_completes_with_unknown_revision(make: &Make) {
    let s = make.make(S::Basic).await;
    let (items, done) = collect(s.port.stream(&s.info, &q(&["no-such-ref"]), &o())).await;
    assert!(items.is_empty());
    assert_eq!(err_code(done), ErrorCode::UnknownRevision);
}

pub(crate) async fn limits_are_unsigned_the_largest_limit_walks_everything(make: &Make) {
    let s = make.make(S::Basic).await;
    // `limit: -1` cannot be expressed (`u32`); the largest limit is valid and walks everything.
    let query = GraphQuery {
        limit: Some(u32::MAX),
        ..q(&["HEAD"])
    };
    assert_eq!(walk(&s, &query).await.len(), 3);
}

pub(crate) async fn cancellation_an_aborted_signal_or_cancel_completes_with_cancelled(make: &Make) {
    let s = make.make(S::Basic).await;
    let (_, done) = collect(s.port.stream(&s.info, &q(&["HEAD"]), &aborted())).await;
    assert_eq!(err_code(done), ErrorCode::Cancelled);
    let stream = s.port.stream(&s.info, &q(&["HEAD"]), &o());
    stream.cancel();
    assert_eq!(err_code(stream.completion().await), ErrorCode::Cancelled);
}
