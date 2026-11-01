//! Budgets: every limit is reported in `EvidenceStats`, never silently, and the evidence stays
//! consistent (no id refers to a record that was left out).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

mod support;

use std::collections::BTreeSet;

use gitaverse_change_map::LayerMap;
use gitaverse_code_evidence::{Budget, Confidence, EvId, Evidence, SymbolKind, extract};

/// Every id a record cites exists (panics otherwise).
fn assert_consistent(e: &Evidence) {
    let ids: BTreeSet<&EvId> = e
        .files
        .iter()
        .map(|f| &f.id)
        .chain(e.hunks.iter().map(|h| &h.id))
        .chain(e.symbols.iter().map(|s| &s.id))
        .collect();
    for h in &e.hunks {
        assert!(ids.contains(&h.file));
        assert!(h.symbols.iter().all(|s| ids.contains(s)), "{h:?}");
    }
    for s in &e.symbols {
        assert!(ids.contains(&s.file));
        assert!(s.hunks.iter().all(|h| ids.contains(h)), "{s:?}");
    }
    for l in &e.links {
        assert!(
            ids.contains(&l.from) && ids.contains(&l.to) && ids.contains(&l.at.file),
            "{l:?}"
        );
    }
    for q in &e.queries {
        assert!(ids.contains(&q.symbol));
    }
    for f in &e.files {
        assert!(f.tests_of.as_ref().is_none_or(|t| ids.contains(t)));
    }
}

#[test]
fn the_golden_evidence_is_consistent() {
    for case in support::cases() {
        assert_consistent(&extract(
            &case.files(),
            &LayerMap::default_rules(),
            &Budget::default(),
        ));
    }
}

#[test]
fn a_file_over_the_file_limit_gets_fallback_symbols() {
    let case = support::load("repo-bridge");
    let budget = Budget {
        max_file_bytes: 10_000,
        ..Budget::default()
    };
    let e = extract(&case.files(), &LayerMap::default_rules(), &budget);
    assert_eq!(e.stats.skipped_too_large.len(), 1);
    assert_eq!(e.stats.parsed, 0);
    assert_eq!(e.stats.fallback, 1);
    assert_eq!(e.symbols.len(), e.hunks.len());
    assert!(
        e.symbols
            .iter()
            .all(|s| s.kind == SymbolKind::Other && s.confidence == Confidence::Guess)
    );
    assert_eq!(e.queries.len(), 0);
    assert_consistent(&e);
}

#[test]
fn a_file_over_the_parse_limit_is_read_by_the_scanner() {
    let case = support::load("repo-bridge");
    let budget = Budget {
        max_parse_bytes: 10_000,
        ..Budget::default()
    };
    let e = extract(&case.files(), &LayerMap::default_rules(), &budget);
    assert_eq!((e.stats.parsed, e.stats.heuristic), (0, 1));
    assert_eq!(e.stats.skipped_too_large.len(), 0);
    assert!(
        e.symbols
            .iter()
            .all(|s| s.confidence == Confidence::Heuristic)
    );
    // The scanner finds the same top-level items and methods; fields and variants are syn's.
    let full = extract(
        &case.files(),
        &LayerMap::default_rules(),
        &Budget::default(),
    );
    let names = |e: &Evidence| -> BTreeSet<String> {
        e.symbols
            .iter()
            .filter(|s| !matches!(s.kind, SymbolKind::Field | SymbolKind::Variant))
            .map(|s| format!("{:?} {:?} {}", s.kind, s.container, s.name))
            .collect()
    };
    assert_eq!(names(&e), names(&full));
    assert_consistent(&e);
}

#[test]
fn files_past_the_total_limit_fall_back_in_path_order() {
    let case = support::load("trait-signature");
    let budget = Budget {
        max_total_bytes: 600,
        ..Budget::default()
    };
    let e = extract(&case.files(), &LayerMap::default_rules(), &budget);
    assert!(e.stats.total_bytes_truncated);
    assert!(e.stats.fallback >= 1, "{:?}", e.stats);
    assert!(e.stats.parsed >= 1, "{:?}", e.stats);
    // The last file by path is the one that fell back.
    let last = e.files.last().unwrap();
    assert!(
        e.symbols
            .iter()
            .filter(|s| s.file == last.id)
            .all(|s| s.confidence == Confidence::Guess)
    );
    assert_consistent(&e);
}

#[test]
fn symbols_past_the_limit_are_left_out_and_reported() {
    let case = support::load("repo-bridge");
    let budget = Budget {
        max_symbols: 5,
        ..Budget::default()
    };
    let e = extract(&case.files(), &LayerMap::default_rules(), &budget);
    assert!(e.stats.symbols_truncated);
    assert_eq!(e.symbols.len(), 5);
    let full = extract(
        &case.files(),
        &LayerMap::default_rules(),
        &Budget::default(),
    );
    assert_eq!(
        e.symbols[..],
        full.symbols[..5],
        "the first ids are kept as they were"
    );
    assert_consistent(&e);
}

#[test]
fn links_past_the_limit_are_left_out_and_reported() {
    let case = support::load("repo-bridge");
    let budget = Budget {
        max_links: 3,
        ..Budget::default()
    };
    let e = extract(&case.files(), &LayerMap::default_rules(), &budget);
    assert!(e.stats.links_truncated);
    assert_eq!(e.links.len(), 3);
    assert_consistent(&e);
}

#[test]
fn zero_budgets_never_panic() {
    let zero = Budget {
        max_file_bytes: 0,
        max_parse_bytes: 0,
        max_total_bytes: 0,
        max_symbols: 0,
        max_links: 0,
    };
    for case in support::cases() {
        let e = extract(&case.files(), &LayerMap::default_rules(), &zero);
        assert!(e.symbols.is_empty() && e.links.is_empty());
        assert_consistent(&e);
    }
}
