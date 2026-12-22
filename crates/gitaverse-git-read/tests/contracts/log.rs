//! Contract of `CommitLogPort` (details, search, ancestry). Port of
//! `read/contracts/log.contract.ts`. The TS row `limit: -1` of the invalid queries has no Rust
//! input (`u32`).

use gitaverse_domain::{CommitSummary, Oid, RefName, Revspec};
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{
    CommitLogPort, CommitQuery, CommitRefs, CommitTextField, ContainingRefKind, Pathspec, Pickaxe,
};
use gitaverse_testing::contract::{ContractMake, ContractScenarioName as S};

use crate::support::{
    ReadSubject, aborted, collect, drain_ok, err, err_code, hex_length, is_unborn, o, ok,
};

/// The maker of every case.
pub(crate) type Make = ContractMake<ReadSubject<dyn CommitLogPort>>;

fn rev(s: &str) -> Revspec {
    Revspec::parse(s).unwrap()
}

async fn search(s: &ReadSubject<dyn CommitLogPort>, q: CommitQuery) -> Vec<CommitSummary> {
    drain_ok(s.port.search(&s.info, &q, &o())).await
}

async fn subjects(s: &ReadSubject<dyn CommitLogPort>, q: CommitQuery) -> Vec<String> {
    search(s, q).await.into_iter().map(|c| c.subject).collect()
}

async fn rev_parse(s: &ReadSubject<dyn CommitLogPort>, r: &str) -> gitaverse_kernel::Result<Oid> {
    s.port.rev_parse(&s.info, &rev(r), &o()).await
}

fn refs(names: &[&str]) -> Vec<RefName> {
    names.iter().map(|n| RefName::parse(n).unwrap()).collect()
}

/// `%s: HEAD resolves and its details load`.
pub(crate) async fn head_resolves_and_its_details_load(make: &Make, scenario: S) {
    let s = make.make(scenario).await;
    let head = s.port.rev_parse(&s.info, &rev("HEAD"), &o()).await;
    if is_unborn(scenario) {
        assert_eq!(err_code(head), ErrorCode::UnknownRevision);
        assert!(search(&s, CommitQuery::default()).await.is_empty());
        return;
    }
    let oid = ok(head);
    assert_eq!(oid.as_str().len(), hex_length(&s.info));
    let commit = ok(s.port.commit(&s.info, &oid, &o()).await);
    assert_eq!(commit.oid, oid);
    assert_eq!(commit.tree.as_str().len(), hex_length(&s.info));
    let listed = search(
        &s,
        CommitQuery {
            limit: Some(1),
            ..CommitQuery::default()
        },
    )
    .await;
    let oids: Vec<&Oid> = listed.iter().map(|c| &c.oid).collect();
    assert_eq!(oids, [&oid]);
    assert_eq!(listed[0].parents, commit.parents);
    assert_eq!(listed[0].author, commit.author);
    assert_eq!(listed[0].committed, Some(commit.committer.time));
}

pub(crate) async fn commit_details_identities_times_message_parts(make: &Make) {
    let s = make.make(S::Basic).await;
    let c = ok(s.port.commit(&s.info, &s.repo.oid("c"), &o()).await);
    assert_eq!(c.parents, [s.repo.oid("b")]);
    assert_eq!(c.subject, "c");
    assert_eq!(c.body, "");
    assert_eq!(
        (c.author.name.as_str(), c.author.email.as_str()),
        ("Fixture User", "fixture@example.com")
    );
    assert_eq!(
        (c.committer.name.as_str(), c.committer.email.as_str()),
        ("Fixture User", "fixture@example.com")
    );
    assert_eq!(c.author.offset_minutes, 0);
}

pub(crate) async fn commits_keeps_the_requested_order_duplicates_included_and_names_a_missing_id(
    make: &Make,
) {
    let s = make.make(S::Basic).await;
    let (a, b, c) = (s.repo.oid("a"), s.repo.oid("b"), s.repo.oid("c"));
    let listed = ok(s
        .port
        .commits(&s.info, &[a.clone(), c, b, a.clone()], &o())
        .await);
    let got: Vec<&str> = listed.iter().map(|x| x.subject.as_str()).collect();
    assert_eq!(got, ["a", "c", "b", "a"]);
    assert!(ok(s.port.commits(&s.info, &[], &o()).await).is_empty());
    let missing = Oid::parse("0123456789abcdef0123456789abcdef01234567").unwrap();
    let e = err(s.port.commits(&s.info, &[a, missing.clone()], &o()).await);
    assert_eq!(e.code(), ErrorCode::NotFound);
    assert!(
        serde_json::to_string(&e)
            .unwrap()
            .contains(missing.as_str())
    );
    assert_eq!(
        err_code(s.port.commit(&s.info, &missing, &o()).await),
        ErrorCode::NotFound
    );
}

pub(crate) async fn octopus_and_root_commits_have_4_and_0_parents(make: &Make) {
    let s = make.make(S::Octopus).await;
    let m = ok(s.port.commit(&s.info, &s.repo.oid("octopus"), &o()).await);
    assert_eq!(
        m.parents,
        [
            s.repo.oid("m"),
            s.repo.oid("b1"),
            s.repo.oid("b2"),
            s.repo.oid("b3")
        ]
    );
    assert!(
        ok(s.port.commit(&s.info, &s.repo.oid("a"), &o()).await)
            .parents
            .is_empty()
    );
}

pub(crate) async fn search_newest_first_limit_skip_refs_and_all(make: &Make) {
    let s = make.make(S::Basic).await;
    assert_eq!(subjects(&s, CommitQuery::default()).await, ["c", "b", "a"]);
    let q = |f: fn(&mut CommitQuery)| {
        let mut q = CommitQuery::default();
        f(&mut q);
        q
    };
    assert_eq!(subjects(&s, q(|q| q.limit = Some(2))).await, ["c", "b"]);
    assert_eq!(
        subjects(
            &s,
            q(|q| {
                q.skip = Some(1);
                q.limit = Some(1);
            })
        )
        .await,
        ["b"]
    );
    assert_eq!(
        subjects(
            &s,
            q(|q| q.refs = Some(CommitRefs::Revs(vec![Revspec::parse("feature").unwrap()])))
        )
        .await,
        ["b", "a"]
    );
    assert_eq!(
        subjects(&s, q(|q| q.refs = Some(CommitRefs::All))).await,
        ["c", "b", "a"]
    );
}

fn text(t: &str) -> CommitQuery {
    CommitQuery {
        text: Some(t.to_owned()),
        ..CommitQuery::default()
    }
}

pub(crate) async fn search_message_text_fixed_and_regex_authors_paths(make: &Make) {
    let s = make.make(S::Renames).await;
    assert_eq!(
        subjects(&s, text("rename")).await,
        ["rename directory", "rename file"]
    );
    assert!(subjects(&s, text("rename d.r")).await.is_empty());
    assert_eq!(
        subjects(
            &s,
            CommitQuery {
                grep_regex: true,
                ..text("rename d.r")
            }
        )
        .await,
        ["rename directory"]
    );
    let within = |t: &str, fields: Vec<CommitTextField>| CommitQuery {
        text_in: Some(fields),
        ..text(t)
    };
    assert_eq!(
        subjects(&s, within("file", vec![CommitTextField::Message])).await,
        ["rename file"]
    );
    assert_eq!(
        subjects(&s, within("Fixture", vec![CommitTextField::Author]))
            .await
            .len(),
        3
    );
    assert!(
        subjects(&s, within("Fixture", vec![CommitTextField::Message]))
            .await
            .is_empty()
    );
    assert!(
        subjects(
            &s,
            within(
                "nobody",
                vec![CommitTextField::Author, CommitTextField::Committer]
            )
        )
        .await
        .is_empty()
    );
    let authors = |a: &str| CommitQuery {
        authors: vec![a.to_owned()],
        ..CommitQuery::default()
    };
    assert_eq!(subjects(&s, authors("^Fixture")).await.len(), 3);
    assert!(subjects(&s, authors("^Nobody")).await.is_empty());
    assert_eq!(
        subjects(
            &s,
            CommitQuery {
                paths: vec![Pathspec::new("new-name.txt")],
                ..CommitQuery::default()
            }
        )
        .await,
        ["rename file"]
    );
}

pub(crate) async fn search_pickaxe_s_counts_occurrences_g_matches_changed_lines(make: &Make) {
    let s = make.make(S::Basic).await;
    let pickaxe = |t: &str, regex: bool| CommitQuery {
        pickaxe: Some(Pickaxe {
            text: t.to_owned(),
            regex,
        }),
        ..CommitQuery::default()
    };
    assert_eq!(subjects(&s, pickaxe("world", false)).await, ["b"]);
    assert_eq!(subjects(&s, pickaxe("^# Gui", true)).await, ["c"]);
    assert_eq!(subjects(&s, pickaxe("hello", false)).await, ["a"]);
}

pub(crate) async fn search_id_prefix_and_date_range(make: &Make) {
    let s = make.make(S::Basic).await;
    let b = s.repo.oid("b");
    let prefix = |p: String| CommitQuery {
        sha_prefix: Some(p),
        ..CommitQuery::default()
    };
    let by_prefix = search(&s, prefix(b.as_str()[..7].to_owned())).await;
    let oids: Vec<&Oid> = by_prefix.iter().map(|c| &c.oid).collect();
    assert_eq!(oids, [&b]);
    let upper = search(&s, prefix(b.as_str()[..7].to_uppercase())).await;
    let oids: Vec<&Oid> = upper.iter().map(|c| &c.oid).collect();
    assert_eq!(oids, [&b]);
    let b_time = ok(s.port.commit(&s.info, &b, &o()).await).committer.time;
    let range = |since: Option<i64>, until: Option<i64>| CommitQuery {
        since,
        until,
        ..CommitQuery::default()
    };
    assert_eq!(subjects(&s, range(Some(b_time), None)).await, ["c", "b"]);
    assert_eq!(subjects(&s, range(None, Some(b_time))).await, ["b", "a"]);
    assert_eq!(subjects(&s, range(Some(b_time), Some(b_time))).await, ["b"]);
}

pub(crate) async fn search_invalid_queries_are_invalid_argument_an_unknown_ref_is_unknown_revision(
    make: &Make,
) {
    let s = make.make(S::Basic).await;
    for q in [
        CommitQuery {
            sha_prefix: Some("xyz".to_owned()),
            ..CommitQuery::default()
        },
        CommitQuery {
            grep_regex: true,
            ..text("(")
        },
    ] {
        let (_, done) = collect(s.port.search(&s.info, &q, &o())).await;
        assert_eq!(err_code(done), ErrorCode::InvalidArgument, "{q:?}");
    }
    let unknown = CommitQuery {
        refs: Some(CommitRefs::Revs(vec![rev("no-such-ref")])),
        ..CommitQuery::default()
    };
    let (_, done) = collect(s.port.search(&s.info, &unknown, &o())).await;
    assert_eq!(err_code(done), ErrorCode::UnknownRevision);
}

pub(crate) async fn rev_parse_names_relative_revisions_tags_unknown_is_unknown_revision(
    make: &Make,
) {
    let s = make.make(S::Basic).await;
    assert_eq!(ok(rev_parse(&s, "main").await), s.repo.oid("c"));
    assert_eq!(ok(rev_parse(&s, "HEAD~2").await), s.repo.oid("a"));
    assert_eq!(
        ok(rev_parse(&s, "refs/heads/feature").await),
        s.repo.oid("b")
    );
    assert_eq!(
        err_code(rev_parse(&s, "no-such-branch").await),
        ErrorCode::UnknownRevision
    );
    assert_eq!(
        err_code(rev_parse(&s, "HEAD~10").await),
        ErrorCode::UnknownRevision
    );
    let tags = make.make(S::Bare).await;
    assert_eq!(
        ok(tags.port.rev_parse(&tags.info, &rev("v1.0.0"), &o()).await),
        tags.repo.oid("b")
    );
}

pub(crate) async fn merge_base_and_is_ancestor_unrelated_histories_have_no_merge_base(make: &Make) {
    let s = make.make(S::Basic).await;
    let (main, feature) = (rev("main"), rev("feature"));
    assert_eq!(
        ok(s.port.merge_base(&s.info, &main, &feature, &o()).await),
        Some(s.repo.oid("b"))
    );
    assert!(ok(s.port.is_ancestor(&s.info, &feature, &main, &o()).await));
    assert!(!ok(s
        .port
        .is_ancestor(&s.info, &main, &feature, &o())
        .await));
    assert!(ok(s.port.is_ancestor(&s.info, &main, &main, &o()).await));
    assert_eq!(
        err_code(s.port.merge_base(&s.info, &main, &rev("nope"), &o()).await),
        ErrorCode::UnknownRevision
    );
    let orphan = make.make(S::Orphan).await;
    let other = rev("orphan-branch");
    assert_eq!(
        ok(orphan
            .port
            .merge_base(&orphan.info, &main, &other, &o())
            .await),
        None
    );
    assert!(!ok(orphan
        .port
        .is_ancestor(&orphan.info, &main, &other, &o())
        .await));
}

pub(crate) async fn containing_refs_per_kind_sorted_full_names(make: &Make) {
    let s = make.make(S::Basic).await;
    let containing = |label: &str, kind| {
        let oid = s.repo.oid(label);
        let (port, info) = (&s.port, &s.info);
        async move { ok(port.containing_refs(info, &oid, kind, &o()).await) }
    };
    assert_eq!(
        containing("a", ContainingRefKind::Branch).await,
        refs(&["refs/heads/feature", "refs/heads/main"])
    );
    assert_eq!(
        containing("c", ContainingRefKind::Branch).await,
        refs(&["refs/heads/main"])
    );
    assert!(containing("a", ContainingRefKind::Tag).await.is_empty());
    let t = make.make(S::TrackedBranch).await;
    assert_eq!(
        ok(t.port
            .containing_refs(&t.info, &t.repo.oid("b"), ContainingRefKind::Remote, &o())
            .await),
        refs(&["refs/remotes/origin/main"])
    );
    let tags = make.make(S::Bare).await;
    assert_eq!(
        ok(tags
            .port
            .containing_refs(
                &tags.info,
                &tags.repo.oid("a"),
                ContainingRefKind::Tag,
                &o()
            )
            .await),
        refs(&["refs/tags/v1.0.0"])
    );
}

pub(crate) async fn an_aborted_signal_is_cancelled(make: &Make) {
    let s = make.make(S::Basic).await;
    let c = aborted();
    assert_eq!(
        err_code(s.port.commit(&s.info, &s.repo.oid("a"), &c).await),
        ErrorCode::Cancelled
    );
    assert_eq!(
        err_code(s.port.rev_parse(&s.info, &rev("HEAD"), &c).await),
        ErrorCode::Cancelled
    );
    let (_, done) = collect(s.port.search(&s.info, &CommitQuery::default(), &c)).await;
    assert_eq!(err_code(done), ErrorCode::Cancelled);
}
