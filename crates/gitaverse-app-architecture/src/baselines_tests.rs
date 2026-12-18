//! The revisions the Since control offers, over scripted histories.

use gitaverse_domain::RepoId;
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_testing::read_model::{SCENARIO_EPOCH_SECONDS, ScenarioBuilder};

use crate::git_tests::{DAY, history, o, rig, set_times, step};
use crate::records::Baselines;

/// `n` commits, the `i`-th (from 0) dated `i` days after the scenario's epoch.
fn days(n: usize) -> (ScenarioBuilder, gitaverse_testing::read_model::ScenarioData) {
    let labels: Vec<String> = (0..n).map(|i| format!("c{i}")).collect();
    let b = labels
        .iter()
        .fold(ScenarioBuilder::new(), |b, l| b.commit(l, step(&[], l)));
    let mut data = b.build();
    for (i, l) in labels.iter().enumerate() {
        let t = SCENARIO_EPOCH_SECONDS + i64::try_from(i).unwrap() * DAY;
        set_times(&mut data, &b.oid(l), t, t);
    }
    (b, data)
}

fn baselines(data: &gitaverse_testing::read_model::ScenarioData) -> Baselines {
    let r = rig(data);
    smol::block_on(r.service.baselines(&r.id, &o())).unwrap()
}

#[test]
fn a_long_history_offers_head_commits_ago_and_days_ago() {
    let (b, data) = days(60);
    let out = baselines(&data);
    let head = out.head.clone().unwrap();
    assert_eq!(head.oid, b.oid("c59").as_str());
    assert_eq!(head.time, SCENARIO_EPOCH_SECONDS + 59 * DAY);
    assert_eq!(head.summary, "Commit c59");
    let ago: Vec<(u32, String)> = out
        .commits_ago
        .iter()
        .map(|(n, r)| (*n, r.summary.clone()))
        .collect();
    assert_eq!(
        ago,
        [(10, "Commit c49".to_owned()), (50, "Commit c9".to_owned())]
    );
    // 7 and 30 days before HEAD's date; 90 days is older than the history.
    let days: Vec<(u32, String, i64)> = out
        .days_ago
        .iter()
        .map(|(n, r)| (*n, r.summary.clone(), r.time))
        .collect();
    assert_eq!(
        days,
        [
            (
                7,
                "Commit c52".to_owned(),
                SCENARIO_EPOCH_SECONDS + 52 * DAY
            ),
            (
                30,
                "Commit c29".to_owned(),
                SCENARIO_EPOCH_SECONDS + 29 * DAY
            ),
        ]
    );
    assert_eq!(out.tags, []);
}

#[test]
fn a_short_history_leaves_the_missing_entries_out() {
    let b = history(&[("c1", &[]), ("c2", &["cache"])]);
    let out = baselines(&b.build());
    assert_eq!(out.head.unwrap().oid, b.oid("c2").as_str());
    assert_eq!(out.commits_ago, []);
    assert_eq!(out.days_ago, []);
    assert_eq!(out.tags, []);
}

#[test]
fn a_repository_without_a_commit_offers_nothing() {
    let out = baselines(&ScenarioBuilder::new().build());
    assert_eq!(out, Baselines::default());
}

#[test]
fn the_five_newest_tags_by_their_commits_date_lightweight_or_annotated() {
    let (b, _) = days(7);
    // Names out of date order; an annotated tag; two tags on one commit.
    let b = b
        .tag("zeta", Some("c0"), None)
        .tag("alpha", Some("c6"), None)
        .tag("mid", Some("c3"), Some("Release mid"))
        .tag("beta", Some("c5"), None)
        .tag("also-five", Some("c5"), None)
        .tag("old", Some("c1"), None)
        .tag("gamma", Some("c4"), None);
    let mut data = b.build();
    for i in 0..7 {
        let t = SCENARIO_EPOCH_SECONDS + i * DAY;
        set_times(&mut data, &b.oid(&format!("c{i}")), t, t);
    }
    let out = baselines(&data);
    let tags: Vec<(&str, &str)> = out
        .tags
        .iter()
        .map(|(n, r)| (n.as_str(), r.summary.as_str()))
        .collect();
    assert_eq!(
        tags,
        [
            ("alpha", "Commit c6"),
            ("also-five", "Commit c5"),
            ("beta", "Commit c5"),
            ("gamma", "Commit c4"),
            ("mid", "Commit c3"),
        ]
    );
    let mid = &out.tags[4].1;
    assert_eq!(mid.oid, b.oid("c3").as_str());
    assert_eq!(mid.time, SCENARIO_EPOCH_SECONDS + 3 * DAY);
}

#[test]
fn a_closed_repository_and_a_cancelled_call_fail() {
    let b = history(&[("c1", &[])]);
    let r = rig(&b.build());
    let closed = RepoId::parse("closed-repo").unwrap();
    assert_eq!(
        smol::block_on(r.service.baselines(&closed, &o()))
            .unwrap_err()
            .code(),
        ErrorCode::NotFound
    );
    let token = CancellationToken::new();
    token.cancel();
    assert_eq!(
        smol::block_on(r.service.baselines(&r.id, &CallOptions::with_cancel(token)))
            .unwrap_err()
            .code(),
        ErrorCode::Cancelled
    );
}

/// The days-ago entries of `out` as (days, oid, time).
fn days_ago(out: &Baselines) -> Vec<(u32, String, i64)> {
    out.days_ago
        .iter()
        .map(|(n, r)| (*n, r.oid.clone(), r.time))
        .collect()
}

#[test]
fn a_day_based_baseline_stays_on_the_first_parent_chain() {
    // main: c0 (day 0), c1 (day 10), m (day 40, the merge of `side`), c3 (day 45, HEAD).
    // `side` left main at c0 and holds s1 (day 12), the newest commit before day 15 anywhere
    // in HEAD's history; on day 15 the branch itself was at c1.
    let b = history(&[("c0", &[])])
        .branch("side", Some("c0"), true)
        .commit("s1", step(&["search"], "s1"))
        .checkout("main")
        .commit("c1", step(&["cache"], "c1"))
        .merge("m", &["side"], Some("Merge side"))
        .commit("c3", step(&["cache", "search", "queue"], "c3"));
    let mut data = b.build();
    for (label, day) in [("c0", 0), ("s1", 12), ("c1", 10), ("m", 40), ("c3", 45)] {
        let t = SCENARIO_EPOCH_SECONDS + day * DAY;
        set_times(&mut data, &b.oid(label), t, t);
    }
    let out = baselines(&data);
    assert_eq!(out.head.clone().unwrap().oid, b.oid("c3").as_str());
    let c1 = (
        b.oid("c1").as_str().to_owned(),
        SCENARIO_EPOCH_SECONDS + 10 * DAY,
    );
    // 7 days before HEAD is day 38 and 30 days is day 15: c1 both times; 90 days is older than
    // the history.
    assert_eq!(
        days_ago(&out),
        [(7, c1.0.clone(), c1.1), (30, c1.0.clone(), c1.1)]
    );
    let s1 = b.oid("s1");
    // `Baselines` is not serialisable: its debug text names every id it holds.
    let text = format!("{out:?}");
    assert!(text.contains(&c1.0), "the debug text names the ids");
    assert!(
        !text.contains(s1.as_str()),
        "the side branch's commit is named"
    );
}

/// c0 (author and committer day 0), c1 (author day 1, committed on `c1_committed`: a rebased
/// commit) and c2 = HEAD (author day 38, committer day 40).
fn rebased(c1_committed: i64) -> (ScenarioBuilder, gitaverse_testing::read_model::ScenarioData) {
    let b = history(&[("c0", &[]), ("c1", &["cache"]), ("c2", &["cache", "queue"])]);
    let mut data = b.build();
    let day = |d: i64| SCENARIO_EPOCH_SECONDS + d * DAY;
    set_times(&mut data, &b.oid("c0"), day(0), day(0));
    set_times(&mut data, &b.oid("c1"), day(1), day(c1_committed));
    set_times(&mut data, &b.oid("c2"), day(38), day(40));
    (b, data)
}

#[test]
fn a_day_based_baseline_compares_commit_dates_and_answers_author_dates() {
    let (b, data) = rebased(20);
    let out = baselines(&data);
    let head = out.head.clone().unwrap();
    assert_eq!(
        (head.oid.as_str(), head.time),
        (b.oid("c2").as_str(), SCENARIO_EPOCH_SECONDS + 38 * DAY)
    );
    // 7 days before HEAD's commit date is day 33: c1 (committed day 20), with its author time.
    // 30 days before is day 10: c1 was committed after it, so c0.
    assert_eq!(
        days_ago(&out),
        [
            (
                7,
                b.oid("c1").as_str().to_owned(),
                SCENARIO_EPOCH_SECONDS + DAY
            ),
            (30, b.oid("c0").as_str().to_owned(), SCENARIO_EPOCH_SECONDS),
        ]
    );
}

#[test]
fn a_day_based_cutoff_starts_from_heads_commit_date() {
    // c1 committed on day 32: at or before HEAD's commit date minus 7 days (day 33), but after
    // HEAD's author date minus 7 days (day 31).
    let (b, data) = rebased(32);
    let out = baselines(&data);
    let (days, week) = out.days_ago.first().unwrap();
    assert_eq!(
        (*days, week.oid.as_str(), week.time),
        (7, b.oid("c1").as_str(), SCENARIO_EPOCH_SECONDS + DAY)
    );
}
