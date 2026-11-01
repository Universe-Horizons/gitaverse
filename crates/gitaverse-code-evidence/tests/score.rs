//! Symbol precision and recall over the Rust golden cases, against the changed symbols a person
//! listed in each case's `truth.txt` (`kind|container|name|change`); and the fallback's promise
//! of at least one symbol per hunk.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::cast_precision_loss,
    reason = "test assertions and golden files"
)]

mod support;

use std::collections::BTreeSet;
use std::fs;

use gitaverse_change_map::LayerMap;
use gitaverse_code_evidence::{Budget, Change, Evidence, Language, extract};

/// The minimum precision and recall (plan §S2.4).
const THRESHOLD: f64 = 0.98;

fn change_word(c: &Change) -> &'static str {
    match c {
        Change::Added => "added",
        Change::Removed => "removed",
        Change::Renamed { .. } => "renamed",
        Change::Modified { .. } => "modified",
    }
}

/// The extracted symbols of the case's Rust files, as truth lines.
fn found(e: &Evidence) -> BTreeSet<String> {
    let rust: BTreeSet<_> = e
        .files
        .iter()
        .filter(|f| f.language == Language::Rust)
        .map(|f| f.id.clone())
        .collect();
    e.symbols
        .iter()
        .filter(|s| rust.contains(&s.file))
        .map(|s| {
            let kind = serde_json::to_value(s.kind).unwrap();
            let container = s
                .container
                .as_deref()
                .map_or("-", |c| c.rsplit("::").next().unwrap_or(c));
            format!(
                "{}|{container}|{}|{}",
                kind.as_str().unwrap(),
                s.name,
                change_word(&s.change)
            )
        })
        .collect()
}

#[test]
fn rust_symbols_reach_the_precision_and_recall_thresholds() {
    let layers = LayerMap::default_rules();
    let (mut tp, mut found_n, mut truth_n) = (0usize, 0usize, 0usize);
    let mut scored = 0;
    for case in support::cases() {
        let Ok(text) = fs::read_to_string(case.path("truth.txt")) else {
            continue;
        };
        scored += 1;
        let truth: BTreeSet<String> = text
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#'))
            .map(str::to_owned)
            .collect();
        let got = found(&extract(&case.files(), &layers, &Budget::default()));
        let hits = got.intersection(&truth).count();
        for missing in truth.difference(&got) {
            eprintln!("{}: missed {missing}", case.name);
        }
        for extra in got.difference(&truth) {
            eprintln!("{}: extra {extra}", case.name);
        }
        tp += hits;
        found_n += got.len();
        truth_n += truth.len();
    }
    assert!(scored >= 9, "only {scored} cases have a truth.txt");
    let precision = tp as f64 / found_n.max(1) as f64;
    let recall = tp as f64 / truth_n.max(1) as f64;
    assert!(
        precision >= THRESHOLD,
        "precision {precision:.3} over {found_n} symbols"
    );
    assert!(
        recall >= THRESHOLD,
        "recall {recall:.3} over {truth_n} symbols"
    );
}

#[test]
fn the_fallback_gives_every_hunk_a_symbol() {
    let layers = LayerMap::default_rules();
    for case in support::cases() {
        let e = extract(&case.files(), &layers, &Budget::default());
        for f in e.files.iter().filter(|f| f.language != Language::Rust) {
            for h in e.hunks.iter().filter(|h| h.file == f.id) {
                assert!(
                    !h.symbols.is_empty(),
                    "{}: {} of {} has no symbol",
                    case.name,
                    h.id,
                    f.path
                );
            }
        }
    }
}
