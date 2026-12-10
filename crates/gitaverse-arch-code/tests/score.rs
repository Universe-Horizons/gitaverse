//! External-system precision and recall over the `externals` golden cases, against the products
//! a person listed in each case's `truth.txt`: one catalogue id (or `host:<name>` for an unknown
//! API) per line that the case uses, and `!<id>` for what it must not find (named only in
//! comments, test code, development dependencies or documentation links).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    clippy::cast_precision_loss,
    reason = "tests read fixture files"
)]

mod support;

use std::collections::BTreeSet;
use std::fs;

use gitaverse_arch_model::Facts;

/// The minimum precision and recall.
const THRESHOLD: f64 = 0.9;

/// The systems the facts name: catalogue ids, and `host:<name>` for unknown APIs.
fn found(facts: &Facts) -> BTreeSet<String> {
    facts
        .uses
        .iter()
        .map(|u| match (&u.product, &u.host) {
            (Some(p), _) => p.to_string(),
            (None, Some(h)) => format!("host:{h}"),
            (None, None) => format!("name:{}", u.name),
        })
        .collect()
}

#[test]
fn external_systems_reach_the_precision_and_recall_thresholds() {
    let (mut tp, mut found_n, mut truth_n) = (0usize, 0usize, 0usize);
    let mut scored = 0;
    for case in support::cases("externals") {
        let text = fs::read_to_string(case.path(support::TRUTH))
            .unwrap_or_else(|e| panic!("{}: every externals case has a truth.txt: {e}", case.name));
        scored += 1;
        let lines: Vec<&str> = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .collect();
        let must: BTreeSet<String> = lines
            .iter()
            .filter(|l| !l.starts_with('!'))
            .map(|l| (*l).to_owned())
            .collect();
        let must_not: BTreeSet<String> = lines
            .iter()
            .filter_map(|l| l.strip_prefix('!'))
            .map(str::to_owned)
            .collect();
        let got = found(&case.facts());
        for missing in must.difference(&got) {
            eprintln!("{}: missed {missing}", case.name);
        }
        for extra in got.difference(&must) {
            eprintln!("{}: extra {extra}", case.name);
        }
        let forbidden: Vec<&String> = got.intersection(&must_not).collect();
        assert!(
            forbidden.is_empty(),
            "{}: found what it must not: {forbidden:?}",
            case.name
        );
        tp += got.intersection(&must).count();
        found_n += got.len();
        truth_n += must.len();
    }
    assert!(scored >= 3, "only {scored} externals cases");
    let precision = tp as f64 / found_n.max(1) as f64;
    let recall = tp as f64 / truth_n.max(1) as f64;
    assert!(
        precision >= THRESHOLD,
        "precision {precision:.3} over {found_n} systems"
    );
    assert!(
        recall >= THRESHOLD,
        "recall {recall:.3} over {truth_n} systems"
    );
}
