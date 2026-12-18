//! "Fairly new" (ui-spec.md section 15.4): the age of a part from the history, its step, its
//! text on the card and its words, at every boundary.

use std::collections::BTreeMap;
use std::sync::Arc;

use super::*;
use crate::architecture::tests::{ctr, model, view_of};
use crate::architecture::{
    ArchAges, ArchFirstSeen, ArchLayout, ArchView, Container, ContainerKind, Diagram, ElementId,
    Status, arch_layout_of, compare, legend,
};

const NOW: i64 = 1_800_000_000_000;
const HOUR: i64 = DAY_MS / 24;
const BY: &str = "9f1c2ab0000000000000000000000000000000ff";
const AFTER: &str = "c0ffee10000000000000000000000000000000ff";

fn ago(ms: i64) -> i64 {
    NOW - ms
}

fn exact(ms_ago: i64) -> Age {
    Age::Exact {
        ms: ago(ms_ago),
        oid: BY.to_owned(),
    }
}

fn between(newest_ago: i64, oldest_ago: i64) -> Age {
    Age::Between {
        newest_ms: ago(newest_ago),
        oldest_ms: ago(oldest_ago),
        newest_oid: BY.to_owned(),
        oldest_oid: AFTER.to_owned(),
    }
}

fn container(name: &str) -> Container {
    ctr(name, ContainerKind::Api)
}

fn id(name: &str) -> ElementId {
    ElementId::container(&format!("svc/{name}"), name)
}

fn seen(by_ago: i64, after_ago: Option<i64>, exact: bool) -> ArchFirstSeen {
    ArchFirstSeen {
        by_oid: BY.to_owned(),
        by_ms: ago(by_ago),
        after_oid: after_ago.map(|_| AFTER.to_owned()),
        after_ms: after_ago.map(ago),
        exact,
    }
}

/// A view of api, worker and redis on Containers, whose HEAD model lacks redis, with `ages`.
fn dated(ages: BTreeMap<ElementId, ArchFirstSeen>, cut: bool) -> ArchView {
    let m = model(|m| {
        m.containers = vec![container("api"), container("worker"), container("redis")];
    });
    let head = model(|m| {
        m.containers = vec![container("api"), container("worker")];
    });
    let mut v = view_of(m);
    v.head_model = Some(Arc::new(head));
    v.ages = Some(Arc::new(ArchAges {
        head: "head".to_owned(),
        parts: ages,
        cut,
    }));
    v.diagram = Diagram::Containers;
    v
}

fn laid(v: &ArchView) -> ArchLayout {
    arch_layout_of(v, NOW).unwrap()
}

#[test]
fn ages_come_from_the_head_model_and_the_history() {
    let v = dated(
        [
            (id("api"), seen(3 * DAY_MS, Some(4 * DAY_MS), true)),
            (id("worker"), seen(3 * DAY_MS, Some(9 * DAY_MS), false)),
        ]
        .into_iter()
        .collect(),
        false,
    );
    // HEAD's model lacks redis: it is not committed yet.
    assert_eq!(age_of(&v, &id("redis")), Some(Age::Uncommitted));
    assert_eq!(age_of(&v, &id("api")), Some(exact(3 * DAY_MS)));
    assert_eq!(
        age_of(&v, &id("worker")),
        Some(between(3 * DAY_MS, 9 * DAY_MS))
    );
    // Not in the shown model (a removed part): no age.
    assert_eq!(age_of(&v, &id("gone")), None);
    // Without the head model, redis is not dated at all.
    let mut no_head = v.clone();
    no_head.head_model = None;
    assert_eq!(age_of(&no_head, &id("redis")), None);
    // A part the history does not date (older than the window) has no age.
    let none = dated(BTreeMap::new(), false);
    assert_eq!(age_of(&none, &id("api")), None);
    // Not exact and no newer bound: nothing is proved.
    let open = dated(
        [(id("api"), seen(3 * DAY_MS, None, false))]
            .into_iter()
            .collect(),
        false,
    );
    assert_eq!(age_of(&open, &id("api")), None);
}

#[test]
fn every_boundary_of_the_steps() {
    assert_eq!(age_step(&Age::Uncommitted, NOW), Some(AgeStep::Fresh));
    for (ms, step) in [
        (0, Some(AgeStep::Fresh)),
        (DAY_MS, Some(AgeStep::Fresh)),
        (DAY_MS + 1, Some(AgeStep::Week)),
        (7 * DAY_MS, Some(AgeStep::Week)),
        (7 * DAY_MS + 1, Some(AgeStep::Month)),
        (30 * DAY_MS, Some(AgeStep::Month)),
        (30 * DAY_MS + 1, Some(AgeStep::Quarter)),
        (90 * DAY_MS, Some(AgeStep::Quarter)),
        (90 * DAY_MS + 1, None),
    ] {
        assert_eq!(age_step(&exact(ms), NOW), step, "{ms}");
    }
    // A commit dated after now (a clock behind) is fresh.
    assert_eq!(age_step(&exact(-HOUR), NOW), Some(AgeStep::Fresh));
    assert_eq!(AgeStep::ALL.map(AgeStep::glow), [0.60, 0.46, 0.30, 0.15]);
    assert_eq!(AgeStep::ALL.map(AgeStep::dot), [1.0, 0.87, 0.57, 0.35]);
    assert_eq!(
        AgeStep::ALL.map(AgeStep::label),
        ["≤ 1 d", "≤ 7 d", "≤ 30 d", "≤ 90 d"]
    );
    assert_eq!(
        AgeStep::ALL.map(AgeStep::word),
        ["fresh", "week", "month", "quarter"]
    );
}

#[test]
fn a_range_takes_the_step_of_its_older_end() {
    // 3 to 9 days: the older end is 9 days, a month's step, not the week's.
    assert_eq!(
        age_step(&between(3 * DAY_MS, 9 * DAY_MS), NOW),
        Some(AgeStep::Month)
    );
    assert_eq!(
        age_step(&between(HOUR, 20 * HOUR), NOW),
        Some(AgeStep::Fresh)
    );
    // The older end one millisecond beyond 90 days: no step, the text alone.
    let open = between(3 * DAY_MS, 90 * DAY_MS + 1);
    assert_eq!(age_step(&open, NOW), None);
    assert_eq!(age_chip(&open, NOW), "3 d+");
    assert_eq!(age_sentence(&open, NOW), "added at least 3 days ago");
    let view = age_view(&open, NOW).unwrap();
    assert_eq!(view.step, None);
    assert_eq!(view.chip, "3 d+");
    assert_eq!(
        age_step(&between(3 * DAY_MS, 90 * DAY_MS), NOW),
        Some(AgeStep::Quarter)
    );
}

#[test]
fn every_form_of_the_chip_and_the_sentence() {
    for (ms, chip, sentence) in [
        (0, "today", "added today"),
        (23 * HOUR, "today", "added today"),
        (DAY_MS, "1 d", "added yesterday"),
        (3 * DAY_MS + HOUR, "3 d", "added 3 days ago"),
        (13 * DAY_MS, "13 d", "added 13 days ago"),
        (14 * DAY_MS, "2 w", "added 2 weeks ago"),
        (35 * DAY_MS, "5 w", "added 5 weeks ago"),
        (59 * DAY_MS, "8 w", "added 8 weeks ago"),
        (60 * DAY_MS, "2 mo", "added 2 months ago"),
        (75 * DAY_MS, "3 mo", "added 3 months ago"),
        (90 * DAY_MS, "3 mo", "added 3 months ago"),
    ] {
        assert_eq!(age_chip(&exact(ms), NOW), chip, "{ms}");
        assert_eq!(age_sentence(&exact(ms), NOW), sentence, "{ms}");
    }
    assert_eq!(age_chip(&Age::Uncommitted, NOW), "not committed");
    assert_eq!(age_sentence(&Age::Uncommitted, NOW), "not committed yet");
    // Ranges: both ends in the unit of the older end.
    for (newest, oldest, chip, sentence) in [
        (3, 9, "3–9 d", "added 3 to 9 days ago"),
        (10, 20, "1–3 w", "added 1 to 3 weeks ago"),
        (40, 80, "1–3 mo", "added 1 to 3 months ago"),
        // Ends that round alike read as one age.
        (15, 16, "2 w", "added 2 weeks ago"),
    ] {
        let r = between(newest * DAY_MS, oldest * DAY_MS);
        assert_eq!(age_chip(&r, NOW), chip);
        assert_eq!(age_sentence(&r, NOW), sentence);
    }
    let open = between(20 * DAY_MS, 100 * DAY_MS);
    assert_eq!(age_chip(&open, NOW), "3 w+");
    assert_eq!(age_sentence(&open, NOW), "added at least 3 weeks ago");
}

#[test]
fn details_name_the_commits() {
    assert_eq!(
        age_detail(&exact(3 * DAY_MS), NOW),
        "Fairly new: added 3 days ago, in 9f1c2ab."
    );
    assert_eq!(
        age_detail(&between(3 * DAY_MS, 9 * DAY_MS), NOW),
        "Fairly new: added 3 to 9 days ago, between c0ffee1 and 9f1c2ab."
    );
    assert_eq!(age_detail(&Age::Uncommitted, NOW), "Not committed yet.");
    assert_eq!(
        link_age_detail(&exact(3 * DAY_MS), NOW),
        "This link was added 3 days ago."
    );
    assert_eq!(
        link_age_detail(&Age::Uncommitted, NOW),
        "This link is not committed yet."
    );
}

#[test]
fn a_part_older_than_the_window_has_no_age_view() {
    assert_eq!(age_view(&exact(90 * DAY_MS + 1), NOW), None);
    assert_eq!(age_view(&between(91 * DAY_MS, 120 * DAY_MS), NOW), None);
    assert_eq!(
        age_view(&exact(3 * DAY_MS), NOW),
        Some(AgeView {
            step: Some(AgeStep::Week),
            chip: "3 d".to_owned(),
            sentence: "added 3 days ago".to_owned(),
        })
    );
    assert_eq!(
        age_view(&Age::Uncommitted, NOW).unwrap().step,
        Some(AgeStep::Fresh)
    );
}

#[test]
fn the_layout_carries_ages_and_a_removed_part_has_none() {
    let mut v = dated(BTreeMap::new(), false);
    // The baseline held a part the shown model lacks, which the history once dated.
    let base = model(|m| {
        m.containers = vec![container("api"), container("worker"), container("old")];
    });
    let (d, merged) = compare(&base, &BTreeMap::new(), v.model.as_deref().unwrap());
    v.ages = Some(Arc::new(ArchAges {
        head: "head".to_owned(),
        parts: [
            (id("api"), seen(3 * DAY_MS, Some(4 * DAY_MS), true)),
            (id("worker"), seen(100 * DAY_MS, Some(101 * DAY_MS), true)),
            (id("old"), seen(2 * DAY_MS, Some(3 * DAY_MS), true)),
        ]
        .into_iter()
        .collect(),
        cut: false,
    }));
    v.diff = Some(Arc::new(d));
    v.merged = Some(Arc::new(merged));
    v.diff_label = Some("7 days ago".to_owned());
    let l = laid(&v);
    let node = |name: &str| l.nodes.iter().find(|n| n.title == name).unwrap();
    assert_eq!(node("api").age.as_ref().unwrap().chip, "3 d");
    assert_eq!(node("redis").age.as_ref().unwrap().chip, "not committed");
    assert_eq!(node("worker").age, None);
    assert_eq!(node("old").status, Some(Status::Removed));
    assert_eq!(node("old").age, None);
    assert_eq!(node("api").name, "api, service, added 3 days ago");
    assert_eq!(
        node("redis").name,
        "redis, service, new since 7 days ago, not committed yet"
    );
    assert_eq!(node("old").name, "old, service, removed since 7 days ago");
}

#[test]
fn the_legend_says_when_the_ages_were_cut() {
    let ages: BTreeMap<ElementId, ArchFirstSeen> =
        [(id("api"), seen(3 * DAY_MS, Some(4 * DAY_MS), true))]
            .into_iter()
            .collect();
    let v = dated(ages.clone(), true);
    let model = v.model.clone().unwrap();
    let l = laid(&v);
    assert!(l.ages_cut);
    let lg = legend(&model, &l, true);
    let age = lg
        .groups
        .iter()
        .find(|g| g.title == "Fairly new")
        .expect("the age group");
    let labels: Vec<&str> = age.entries.iter().map(|e| e.label.as_str()).collect();
    assert_eq!(labels, ["≤ 1 d", "≤ 7 d", "≤ 30 d", "≤ 90 d"]);
    assert_eq!(
        age.entries.iter().map(|e| e.step).collect::<Vec<_>>(),
        AgeStep::ALL.map(Some).to_vec()
    );
    // The steps are labels, not buttons (ui-spec.md section 15.9).
    assert!(age.entries.iter().all(|e| e.key.is_none()));
    assert_eq!(age.note, Some(AGES_CUT_TEXT));
    assert_eq!(
        AGES_CUT_TEXT,
        "Only the last 512 commits were searched for ages."
    );
    // Not cut: no line.
    let l = laid(&dated(ages, false));
    let lg = legend(&model, &l, true);
    let age = lg.groups.iter().find(|g| g.title == "Fairly new").unwrap();
    assert_eq!(age.note, None);
    // No part with an age: no group, and no line even when cut.
    let mut none = dated(BTreeMap::new(), true);
    none.head_model = None;
    let l = laid(&none);
    assert!(!l.ages_cut);
    let lg = legend(&model, &l, true);
    assert!(lg.groups.iter().all(|g| g.title != "Fairly new"));
}
