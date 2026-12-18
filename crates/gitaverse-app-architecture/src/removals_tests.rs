//! The commit that removed each part of a baseline, over scripted histories of a compose file:
//! exact pins within the model budget, ranges when it runs out, a part still there, a part not
//! asked about, a base off HEAD's first-parent chain, a base beyond the commit limit, the base
//! at HEAD, and cancellation.

use gitaverse_domain::Oid;
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_testing::read_model::{ScenarioBuilder, ScenarioData};

use super::super::ages::element_ids;
use crate::git_tests::{Rig, container, history, o, rig, step};
use crate::model::ElementId;
use crate::records::{Removals, RemovedBy};

/// The eight commits: `cache` goes at the third, `queue` at the sixth, `db` at the last; `api`
/// stays throughout.
const GOING: [(&str, &[&str]); 8] = [
    ("c1", &["cache", "queue", "db"]),
    ("c2", &["cache", "queue", "db"]),
    ("c3", &["queue", "db"]),
    ("c4", &["queue", "db"]),
    ("c5", &["queue", "db"]),
    ("c6", &["db"]),
    ("c7", &["db"]),
    ("c8", &[]),
];

fn labels() -> Vec<&'static str> {
    GOING.iter().map(|(l, _)| *l).collect()
}

fn oid(b: &ScenarioBuilder, label: &str) -> String {
    b.oid(label).as_str().to_owned()
}

fn label(b: &ScenarioBuilder, steps: &[&str], oid: &str) -> String {
    steps
        .iter()
        .find(|l| b.oid(l).as_str() == oid)
        .map_or_else(|| format!("?{oid}"), |l| (*l).to_owned())
}

/// An entry as (by, last, exact) labels.
fn seen(b: &ScenarioBuilder, steps: &[&str], s: &RemovedBy) -> (String, String, bool) {
    (
        label(b, steps, &s.by.oid),
        label(b, steps, &s.last.oid),
        s.exact,
    )
}

/// The ids of the containers named `names` in the model at the commit `at`.
fn ids(r: &Rig, b: &ScenarioBuilder, at: &str, names: &[&str]) -> Vec<ElementId> {
    let model = r.model(&oid(b, at));
    names.iter().map(|n| container(&model, n)).collect()
}

fn removals(r: &Rig, base: &str, ids: &[ElementId]) -> Removals {
    smol::block_on(r.service.removals(&r.id, base, ids, &o())).unwrap()
}

/// Every entry is true of the history: the model at `by` lacks the part, the one at `last`
/// holds it, and an exact entry's two commits are neighbours on the first-parent chain.
fn check_against_history(r: &Rig, data: &ScenarioData, out: &Removals) {
    for (id, s) in &out.parts {
        assert!(
            !element_ids(&r.model(&s.by.oid)).contains(id),
            "{id} is at its `by`"
        );
        assert!(
            element_ids(&r.model(&s.last.oid)).contains(id),
            "{id} is not at its `last`"
        );
        if s.exact {
            let by = data
                .commits
                .iter()
                .find(|c| c.oid.as_str() == s.by.oid)
                .unwrap();
            assert_eq!(
                by.parents.first().map(Oid::as_str),
                Some(s.last.oid.as_str())
            );
        }
    }
}

#[test]
fn parts_removed_at_the_third_sixth_and_last_commits_are_pinned_exactly() {
    let b = history(&GOING);
    let data = b.build();
    let r = rig(&data);
    let asked = ids(&r, &b, "c1", &["cache", "queue", "db", "api"]);
    let cached_before = r.cached_commits().len();
    let out = removals(&r, &oid(&b, "c1"), &asked);
    let steps = labels();
    let at = |by: &str, last: &str| (by.to_owned(), last.to_owned(), true);
    let got: Vec<(ElementId, (String, String, bool))> = out
        .parts
        .iter()
        .map(|(id, s)| (id.clone(), seen(&b, &steps, s)))
        .collect();
    let mut expected = vec![
        (asked[0].clone(), at("c3", "c2")),
        (asked[1].clone(), at("c6", "c5")),
        (asked[2].clone(), at("c8", "c7")),
    ];
    expected.sort();
    assert_eq!(got, expected);
    assert_eq!(out.head, oid(&b, "c8"));
    assert_eq!(out.base, oid(&b, "c1"));
    // The api is still there: no entry.
    assert!(!out.parts.contains_key(&asked[3]));
    // Each commit says what it is: its author time and its first line.
    let c3 = data.commits.iter().find(|c| c.oid == b.oid("c3")).unwrap();
    let cache = &out.parts[&asked[0]];
    assert_eq!(cache.by.time, c3.author.time);
    assert_eq!(cache.by.summary, "Commit c3");
    // HEAD, the base, and five more models: within the ten allowed (c1 was read above).
    assert_eq!(r.cached_commits().len() - cached_before, 6);
    check_against_history(&r, &data, &out);
}

#[test]
fn with_one_model_left_the_parts_come_back_as_ranges_never_as_a_wrong_commit() {
    let b = history(&GOING);
    let data = b.build();
    let mut r = rig(&data);
    r.service.age_limits.models = 1;
    let asked = ids(&r, &b, "c1", &["cache", "queue", "db"]);
    let out = removals(&r, &oid(&b, "c1"), &asked);
    let steps = labels();
    let range = |by: &str, last: &str| (by.to_owned(), last.to_owned(), false);
    // The one model left is c5's: the cache went before it, the queue and the db after it.
    assert_eq!(seen(&b, &steps, &out.parts[&asked[0]]), range("c5", "c1"));
    assert_eq!(seen(&b, &steps, &out.parts[&asked[1]]), range("c8", "c5"));
    assert_eq!(seen(&b, &steps, &out.parts[&asked[2]]), range("c8", "c5"));
    check_against_history(&r, &data, &out);
}

#[test]
fn only_the_parts_asked_about_are_searched() {
    let b = history(&GOING);
    let data = b.build();
    let r = rig(&data);
    let asked = ids(&r, &b, "c1", &["queue"]);
    let out = removals(&r, &oid(&b, "c1"), &asked);
    assert_eq!(out.parts.keys().cloned().collect::<Vec<_>>(), asked);
    assert!(removals(&r, &oid(&b, "c1"), &[]).parts.is_empty());
}

#[test]
fn a_base_off_the_first_parent_chain_or_beyond_the_limit_gives_nothing_and_no_error() {
    let b = history(&[("c1", &["cache"]), ("c2", &["cache"])])
        .branch("feature", Some("c2"), true)
        .commit("f1", step(&["cache", "search"], "f1"))
        .checkout("main")
        .commit("c3", step(&[], "c3"));
    let data = b.build();
    let r = rig(&data);
    let feature = r.model(&oid(&b, "f1"));
    let search = container(&feature, "search");
    let cache = container(&feature, "cache");
    // The feature's commit holds the search and the cache, and HEAD (c3) lacks both, but f1 is
    // not on HEAD's first-parent chain.
    let off = removals(&r, &oid(&b, "f1"), &[search.clone(), cache.clone()]);
    assert!(off.parts.is_empty(), "{off:?}");
    assert_eq!(off.base, oid(&b, "f1"));
    // On the chain, the cache is found, removed by c3.
    let on = removals(&r, &oid(&b, "c2"), std::slice::from_ref(&cache));
    assert_eq!(on.parts[&cache].by.oid, oid(&b, "c3"));
    assert!(on.parts[&cache].exact);
    // Beyond the commit limit: nothing either.
    let mut r = rig(&data);
    r.service.age_limits.commits = 2;
    assert!(removals(&r, &oid(&b, "c1"), &[cache]).parts.is_empty());
}

#[test]
fn a_base_at_head_gives_nothing_and_reads_no_model() {
    let b = history(&GOING);
    let data = b.build();
    let r = rig(&data);
    let asked = vec![ElementId::container("compose", "db")];
    let out = removals(&r, "HEAD", &asked);
    assert!(out.parts.is_empty());
    assert_eq!(out.base, out.head);
    assert_eq!(r.cached_commits(), Vec::<String>::new());
}

#[test]
fn a_revision_that_does_not_resolve_is_an_unknown_revision() {
    let b = history(&GOING);
    let r = rig(&b.build());
    let e = smol::block_on(r.service.removals(&r.id, "no-such-tag", &[], &o())).unwrap_err();
    assert_eq!(e.code(), ErrorCode::UnknownRevision);
}

#[test]
fn a_cancelled_call_reads_no_model() {
    let b = history(&GOING);
    let data = b.build();
    let r = rig(&data);
    let asked = vec![ElementId::container("compose", "db")];
    let token = CancellationToken::new();
    token.cancel();
    let e = smol::block_on(r.service.removals(
        &r.id,
        &oid(&b, "c1"),
        &asked,
        &CallOptions::with_cancel(token),
    ))
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
    assert_eq!(r.cached_commits(), Vec::<String>::new());
}
