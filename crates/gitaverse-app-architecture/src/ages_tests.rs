//! The age of the young parts of HEAD's model, over scripted histories of a compose file: exact
//! pins within the model budget, ranges when it runs out, the root of a short history, a cut
//! window, a part that comes and goes, the stored answer and the next commit, a merge, and
//! cancellation; and one time per commit by every route.

use std::collections::BTreeSet;

use gitaverse_domain::Oid;
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_testing::read_model::{
    ReadModelMethod, SCENARIO_EPOCH_SECONDS, ScenarioBuilder, ScenarioData,
};

use super::element_ids;
use crate::git_tests::{DAY, Rig, container, history, o, rig, set_times, step};
use crate::model::ElementId;
use crate::records::{Ages, FirstSeen};

/// The eight commits: `cache` appears at the second, `queue` at the fifth, `db` at the last.
const EIGHT: [(&str, &[&str]); 8] = [
    ("c1", &[]),
    ("c2", &["cache"]),
    ("c3", &["cache"]),
    ("c4", &["cache"]),
    ("c5", &["cache", "queue"]),
    ("c6", &["cache", "queue"]),
    ("c7", &["cache", "queue"]),
    ("c8", &["cache", "queue", "db"]),
];

/// `steps` with the first commit dated 100 days before the others, so that the window (90 days
/// before HEAD's date) ends at it and its parts are older than the window.
fn old_root(steps: &[(&str, &[&str])]) -> (ScenarioBuilder, ScenarioData) {
    let b = history(steps);
    let mut data = b.build();
    let first = steps.first().unwrap().0;
    let t = SCENARIO_EPOCH_SECONDS - 100 * DAY;
    set_times(&mut data, &b.oid(first), t, t);
    (b, data)
}

fn ages(r: &Rig) -> Ages {
    smol::block_on(r.service.ages(&r.id, &o())).unwrap()
}

fn oid(b: &ScenarioBuilder, label: &str) -> String {
    b.oid(label).as_str().to_owned()
}

/// The label of the commit `oid`.
fn label(b: &ScenarioBuilder, steps: &[&str], oid: &str) -> String {
    steps
        .iter()
        .find(|l| b.oid(l).as_str() == oid)
        .map_or_else(|| format!("?{oid}"), |l| (*l).to_owned())
}

/// An entry as (by, after, exact) labels.
type Seen = (String, Option<String>, bool);

/// Each entry as (by, after, exact) labels.
fn seen(b: &ScenarioBuilder, steps: &[&str], s: &FirstSeen) -> Seen {
    (
        label(b, steps, &s.by.oid),
        s.after.as_ref().map(|a| label(b, steps, &a.oid)),
        s.exact,
    )
}

/// Every entry is true of the history: the model at `by` holds the part, the one at `after`
/// lacks it, and an exact entry's two commits are neighbours on the first-parent chain.
fn check_against_history(r: &Rig, data: &ScenarioData, ages: &Ages) {
    for (id, s) in &ages.parts {
        assert!(
            element_ids(&r.model(&s.by.oid)).contains(id),
            "{id} is not at its `by`"
        );
        if let Some(after) = &s.after {
            assert!(
                !element_ids(&r.model(&after.oid)).contains(id),
                "{id} is at its `after`"
            );
            if s.exact {
                let by = data
                    .commits
                    .iter()
                    .find(|c| c.oid.as_str() == s.by.oid)
                    .unwrap();
                assert_eq!(
                    by.parents.first().map(Oid::as_str),
                    Some(after.oid.as_str())
                );
            }
        }
    }
}

/// The labels of [`EIGHT`] and of the ninth commit some tests add.
fn labels() -> Vec<&'static str> {
    EIGHT.iter().map(|(l, _)| *l).chain(["c9"]).collect()
}

#[test]
fn parts_of_the_second_fifth_and_last_commits_are_pinned_exactly() {
    let (b, data) = old_root(&EIGHT);
    let r = rig(&data);
    let out = ages(&r);
    let head = r.model(&oid(&b, "c8"));
    let steps = labels();
    let pinned: Vec<(String, Seen)> = out
        .parts
        .iter()
        .map(|(id, s)| (id.to_string(), seen(&b, &steps, s)))
        .collect();
    let at = |by: &str, after: &str| (by.to_owned(), Some(after.to_owned()), true);
    let mut expected = vec![
        (container(&head, "cache").to_string(), at("c2", "c1")),
        (container(&head, "queue").to_string(), at("c5", "c4")),
        (container(&head, "db").to_string(), at("c8", "c7")),
    ];
    expected.sort();
    assert_eq!(pinned, expected);
    // HEAD, the oldest, and five more: within the ten allowed.
    assert_eq!(out.probes, 7);
    assert_eq!(out.head, oid(&b, "c8"));
    assert_eq!(out.window_days, 90);
    assert!(!out.cut);
    // The api was there at the window's oldest commit: no entry.
    assert!(!out.parts.contains_key(&container(&head, "api")));
    // Every time is the commit's author time.
    let c5 = data.commits.iter().find(|c| c.oid == b.oid("c5")).unwrap();
    let queue = &out.parts[&container(&head, "queue")];
    assert_eq!(queue.by.time, c5.author.time);
    assert_eq!(queue.by.summary, "Commit c5");
    check_against_history(&r, &data, &out);
}

#[test]
fn with_one_model_left_the_parts_come_back_as_ranges_never_as_a_wrong_commit() {
    let (b, data) = old_root(&EIGHT);
    let mut r = rig(&data);
    r.service.age_limits.models = 1;
    let out = ages(&r);
    assert_eq!(out.probes, 3);
    let head = r.model(&oid(&b, "c8"));
    let steps = labels();
    let range = |by: &str, after: &str| (by.to_owned(), Some(after.to_owned()), false);
    assert_eq!(
        seen(&b, &steps, &out.parts[&container(&head, "cache")]),
        range("c5", "c1")
    );
    assert_eq!(
        seen(&b, &steps, &out.parts[&container(&head, "queue")]),
        range("c5", "c1")
    );
    assert_eq!(
        seen(&b, &steps, &out.parts[&container(&head, "db")]),
        range("c8", "c5")
    );
    check_against_history(&r, &data, &out);
}

#[test]
fn a_history_shorter_than_the_window_dates_what_the_root_holds_by_the_root() {
    let b = history(&EIGHT);
    let data = b.build();
    let r = rig(&data);
    let out = ages(&r);
    let head = r.model(&oid(&b, "c8"));
    let steps = labels();
    let root = ("c1".to_owned(), None, true);
    let api = container(&head, "api");
    assert_eq!(seen(&b, &steps, &out.parts[&api]), root);
    assert_eq!(seen(&b, &steps, &out.parts[&head.system.id]), root);
    // Everything the root holds is dated by it, everything else by the commit that added it.
    let root_ids = element_ids(&r.model(&oid(&b, "c1")));
    for (id, s) in &out.parts {
        assert_eq!(s.after.is_none(), root_ids.contains(id), "{id}");
    }
    assert_eq!(
        seen(&b, &steps, &out.parts[&container(&head, "queue")]),
        ("c5".to_owned(), Some("c4".to_owned()), true)
    );
    assert_eq!(
        out.parts.keys().cloned().collect::<BTreeSet<ElementId>>(),
        element_ids(&head)
    );
    assert!(!out.cut);
    check_against_history(&r, &data, &out);
}

#[test]
fn more_commits_than_the_limit_cut_the_window_to_the_newest() {
    let b = history(&EIGHT);
    let data = b.build();
    let mut r = rig(&data);
    r.service.age_limits.commits = 3;
    let out = ages(&r);
    assert!(out.cut);
    let head = r.model(&oid(&b, "c8"));
    let steps = labels();
    // The window is c8, c7 and c6: only the db is younger than its oldest commit.
    assert_eq!(out.parts.len(), 1);
    assert_eq!(
        seen(&b, &steps, &out.parts[&container(&head, "db")]),
        ("c8".to_owned(), Some("c7".to_owned()), true)
    );
    let mut r = rig(&data);
    r.service.age_limits.commits = 8;
    assert!(!ages(&r).cut, "eight commits fit a limit of eight");
}

#[test]
fn a_part_that_goes_and_comes_back_is_dated_by_a_commit_that_really_added_it() {
    let steps: [(&str, &[&str]); 8] = [
        ("c1", &[]),
        ("c2", &["cache"]),
        ("c3", &["cache", "search"]),
        ("c4", &["cache"]),
        ("c5", &["cache"]),
        ("c6", &["cache", "search"]),
        ("c7", &["cache", "search"]),
        ("c8", &["cache", "search", "db"]),
    ];
    let (b, data) = old_root(&steps);
    let r = rig(&data);
    let out = ages(&r);
    let head = r.model(&oid(&b, "c8"));
    let search = container(&head, "search");
    let s = &out.parts[&search];
    // Both c3 and c6 added it; this history's bisection looks at c5 first, which lacks it, so it
    // is dated by c6.
    assert_eq!(s.by.oid, oid(&b, "c6"));
    assert_eq!(s.after.as_ref().unwrap().oid, oid(&b, "c5"));
    assert!(s.exact);
    assert!(!element_ids(&r.model(&oid(&b, "c5"))).contains(&search));
    check_against_history(&r, &data, &out);
}

#[test]
fn a_second_call_reads_no_model_and_the_next_commit_dates_only_its_own_parts() {
    let (b, data) = old_root(&EIGHT);
    let r = rig(&data);
    let first = ages(&r);
    let calls = |r: &Rig| {
        [
            ReadModelMethod::GraphStream,
            ReadModelMethod::BlobRead,
            ReadModelMethod::BlobLsTree,
            ReadModelMethod::LogCommit,
        ]
        .map(|m| r.count(m))
    };
    let before = calls(&r);
    assert_eq!(ages(&r), first);
    assert_eq!(calls(&r), before, "the stored answer reads nothing");

    // One more commit adds the mail service.
    let mut nine: Vec<(&str, &[&str])> = EIGHT.to_vec();
    nine.push(("c9", &["cache", "queue", "db", "mail"]));
    let (b9, data9) = old_root(&nine);
    assert_eq!(b9.oid("c8"), b.oid("c8"));
    r.git.mutate(|d| *d = data9.clone());
    let cached_before = r.cached_commits();
    let next = ages(&r);
    assert_eq!(next.head, oid(&b9, "c9"));
    // HEAD's model and the stored head's (from the cache): nothing to bisect.
    assert_eq!(next.probes, 2);
    let mut new_models = r.cached_commits();
    new_models.retain(|c| !cached_before.contains(c));
    assert_eq!(new_models, [oid(&b9, "c9")]);
    let head = r.model(&oid(&b9, "c9"));
    let mail = container(&head, "mail");
    assert_eq!(next.parts[&mail].by.oid, oid(&b9, "c9"));
    assert_eq!(
        next.parts[&mail].after.as_ref().unwrap().oid,
        oid(&b9, "c8")
    );
    assert!(next.parts[&mail].exact);
    let mut rest = next.parts.clone();
    rest.remove(&mail);
    assert_eq!(rest, first.parts);
}

#[test]
fn the_models_left_narrow_the_stored_ranges_on_the_next_commit() {
    let mut nine: Vec<(&str, &[&str])> = EIGHT.to_vec();
    nine.push(("c9", &["cache", "queue", "db", "mail"]));
    let (_, data8) = old_root(&EIGHT);
    let (b9, data9) = old_root(&nine);
    let mut r = rig(&data8);
    r.service.age_limits.models = 1;
    let rough = ages(&r);
    assert!(rough.parts.values().any(|s| !s.exact));
    r.service.age_limits.models = 10;
    r.git.mutate(|d| *d = data9.clone());
    let next = ages(&r);
    assert!(next.parts.values().all(|s| s.exact), "{next:?}");
    let head = r.model(&oid(&b9, "c9"));
    assert_eq!(
        next.parts[&container(&head, "cache")].by.oid,
        oid(&b9, "c2")
    );
    assert_eq!(
        next.parts[&container(&head, "queue")].by.oid,
        oid(&b9, "c5")
    );
    assert_eq!(next.parts[&container(&head, "db")].by.oid, oid(&b9, "c8"));
    assert_eq!(next.parts[&container(&head, "mail")].by.oid, oid(&b9, "c9"));
    check_against_history(&r, &data9, &next);
}

#[test]
fn a_merge_keeps_the_window_on_the_first_parent_chain() {
    let b = history(&[("c1", &[]), ("c2", &["cache"])])
        .branch("feature", Some("c2"), true)
        .commit("f1", step(&["cache", "search"], "f1"))
        .checkout("main")
        .commit("c3", step(&["cache", "queue"], "c3"))
        .merge("m", &["feature"], Some("Merge feature"));
    let data = b.build();
    let r = rig(&data);
    let out = ages(&r);
    let head = r.model(&oid(&b, "m"));
    let steps = ["c1", "c2", "c3", "f1", "m"];
    let search = container(&head, "search");
    assert_eq!(
        seen(&b, &steps, &out.parts[&search]),
        ("m".to_owned(), Some("c3".to_owned()), true)
    );
    assert_eq!(
        seen(&b, &steps, &out.parts[&container(&head, "cache")]),
        ("c2".to_owned(), Some("c1".to_owned()), true)
    );
    let f1 = oid(&b, "f1");
    assert!(
        !r.cached_commits().contains(&f1),
        "the feature commit was read"
    );
    let json = serde_json::to_string(&out).unwrap();
    assert!(!json.contains(&f1), "the feature commit is named");
}

#[test]
fn a_cancelled_call_stores_nothing() {
    let (_, data) = old_root(&EIGHT);
    let r = rig(&data);
    let token = CancellationToken::new();
    token.cancel();
    let e = smol::block_on(r.service.ages(&r.id, &CallOptions::with_cancel(token))).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Cancelled);
    assert!(
        !r.store
            .names()
            .iter()
            .any(|n| n.starts_with("architecture/ages/")),
    );
}

#[test]
fn a_commit_whose_author_and_committer_times_differ_answers_its_author_time_everywhere() {
    let b = history(&[("c1", &[]), ("c2", &["cache"]), ("c3", &["cache", "queue"])]).tag(
        "v2",
        Some("c2"),
        None,
    );
    let mut data = b.build();
    let t = SCENARIO_EPOCH_SECONDS + 200 * DAY;
    set_times(&mut data, &b.oid("c1"), t - 20 * DAY, t - 20 * DAY);
    // Written ten days before HEAD, committed two days later.
    let (author, committer) = (t - 10 * DAY, t - 8 * DAY);
    set_times(&mut data, &b.oid("c2"), author, committer);
    set_times(&mut data, &b.oid("c3"), t, t);
    let r = rig(&data);
    let c2 = oid(&b, "c2");

    let at = smol::block_on(r.service.discover_at(&r.id, "v2", &o())).unwrap();
    assert_eq!((at.oid.as_str(), at.time), (c2.as_str(), author));

    let baselines = smol::block_on(r.service.baselines(&r.id, &o())).unwrap();
    let (days, week) = baselines.days_ago.first().unwrap();
    assert_eq!(
        (*days, week.oid.as_str(), week.time),
        (7, c2.as_str(), author)
    );
    let (name, tag) = baselines.tags.first().unwrap();
    assert_eq!((name.as_str(), tag.time), ("v2", author));

    let ages = ages(&r);
    let head = r.model(&oid(&b, "c3"));
    let cache = &ages.parts[&container(&head, "cache")];
    assert_eq!(
        (cache.by.oid.as_str(), cache.by.time),
        (c2.as_str(), author)
    );
    let queue = &ages.parts[&container(&head, "queue")];
    assert_eq!(queue.after.as_ref().map(|a| a.time), Some(author));
}
