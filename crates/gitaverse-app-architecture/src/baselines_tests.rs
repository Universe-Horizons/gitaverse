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
