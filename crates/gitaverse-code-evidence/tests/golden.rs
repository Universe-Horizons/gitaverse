//! Golden tests (G): the evidence of every case in `tests/golden/` against its
//! `evidence.expected.json`. `GOLDEN_RECORD=1` rewrites the expected files; review the diff
//! before committing.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    reason = "test assertions and golden files"
)]

mod support;

use std::fs;

use gitaverse_change_map::LayerMap;
use gitaverse_code_evidence::{Budget, extract, extract_file, link};
use gitaverse_test_support::golden::{assert_json_matches, read_json};

#[test]
fn every_case_matches_its_expected_evidence() {
    let layers = LayerMap::default_rules();
    let cases = support::cases();
    assert!(cases.len() >= 10, "the corpus has {} cases", cases.len());
    for case in &cases {
        let evidence = extract(&case.files(), &layers, &Budget::default());
        let expected = case.path("evidence.expected.json");
        if support::recording() {
            let mut text = serde_json::to_string_pretty(&evidence).unwrap();
            text.push('\n');
            fs::write(&expected, text).unwrap();
            continue;
        }
        assert_json_matches(&case.name, &evidence, &read_json(&expected));
    }
}

#[test]
fn the_two_phases_give_the_same_evidence_as_extract() {
    let layers = LayerMap::default_rules();
    let budget = Budget::default();
    for case in support::cases() {
        let files = case.files();
        let whole = extract(&files, &layers, &budget);
        let phased = link(
            files
                .iter()
                .map(|f| extract_file(f, &layers, &budget))
                .collect(),
            &budget,
        );
        assert_eq!(whole, phased, "{}", case.name);
    }
}

#[test]
fn shuffled_input_gives_the_same_ids() {
    let layers = LayerMap::default_rules();
    let budget = Budget::default();
    for case in support::cases() {
        let files = case.files();
        let mut reversed = files.clone();
        reversed.reverse();
        let a = extract(&files, &layers, &budget);
        let b = extract(&reversed, &layers, &budget);
        assert_eq!(a, b, "{}", case.name);
        assert_eq!(
            a,
            extract(&files, &layers, &budget),
            "{}: not deterministic",
            case.name
        );
    }
}
