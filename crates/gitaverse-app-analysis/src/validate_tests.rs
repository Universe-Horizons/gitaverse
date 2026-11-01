//! The kind rules, tolerant parsing and the deterministic lists, over a small hand-built
//! catalogue.

#![allow(
    clippy::assert_is_empty,
    reason = "plain emptiness assertions read best in tests"
)]

use std::sync::Arc;

use gitaverse_change_map::PathKind;
use gitaverse_code_evidence::{
    Dependent, FileEv, HunkEv, Language, LineRange, LinkKind, Location, MatchStrength, QueryKind,
    Symbol, SymbolKind,
};
use serde_json::{Value, json};

use super::*;

fn id(kind: EvKind, n: u32) -> EvId {
    EvId::new(kind, n)
}

fn f(n: u32, path: &str, status: DiffStatus) -> FileEv {
    FileEv {
        id: id(EvKind::File, n),
        path: Arc::from(path),
        orig_path: None,
        status,
        layer: Arc::from("Core"),
        package: None,
        kind: PathKind::Code,
        language: Language::Rust,
        add: 1,
        del: 1,
        tests_of: None,
    }
}

fn h(n: u32, file: u32, old: (u32, u32), new: (u32, u32), pure: bool) -> HunkEv {
    HunkEv {
        id: id(EvKind::Hunk, n),
        file: id(EvKind::File, file),
        index: 0,
        old: LineRange {
            start: old.0,
            lines: old.1,
        },
        new: LineRange {
            start: new.0,
            lines: new.1,
        },
        section: None,
        symbols: Vec::new(),
        pure_deletion: pure,
    }
}

fn s(n: u32, file: u32, name: &str, change: Change, vis: Visibility, conf: Confidence) -> Symbol {
    Symbol {
        id: id(EvKind::Symbol, n),
        file: id(EvKind::File, file),
        kind: SymbolKind::Fn,
        name: Arc::from(name),
        container: None,
        change,
        visibility: vis,
        sig_old: None,
        sig_new: None,
        old: None,
        new: None,
        hunks: Vec::new(),
        confidence: conf,
    }
}

fn e(n: u32, from: u32, to: u32, file: u32) -> Link {
    Link {
        id: id(EvKind::Link, n),
        from: id(EvKind::Symbol, from),
        to: id(EvKind::Symbol, to),
        kind: LinkKind::Calls,
        at: Location {
            file: id(EvKind::File, file),
            line: 12,
        },
        confidence: Confidence::Exact,
    }
}

/// F1 modified, F2 added, F3 deleted; S1 added (F2), S2 removed pub (F3), S3 modified (F1),
/// S4 renamed pub (F1, heuristic); E1 S3→S1, E2 S1→S4; D1 depends on S3.
fn catalogue() -> (Evidence, Vec<Dependent>) {
    let ev = Evidence {
        files: vec![
            f(1, "src/a.rs", DiffStatus::Modified),
            f(2, "src/new.rs", DiffStatus::Added),
            f(3, "src/old.rs", DiffStatus::Deleted),
        ],
        hunks: vec![
            h(1, 1, (10, 3), (10, 5), false),
            h(2, 3, (1, 4), (0, 0), true),
            h(3, 2, (0, 0), (1, 6), false),
        ],
        symbols: vec![
            s(
                1,
                2,
                "fresh",
                Change::Added,
                Visibility::Public,
                Confidence::Exact,
            ),
            s(
                2,
                3,
                "gone",
                Change::Removed,
                Visibility::Public,
                Confidence::Exact,
            ),
            s(
                3,
                1,
                "tweak",
                Change::Modified {
                    signature: true,
                    body: true,
                },
                Visibility::Private,
                Confidence::Exact,
            ),
            s(
                4,
                1,
                "renamed",
                Change::Renamed {
                    from: Arc::from("old_name"),
                },
                Visibility::Public,
                Confidence::Heuristic,
            ),
        ],
        links: vec![e(1, 3, 1, 1), e(2, 1, 4, 2)],
        queries: Vec::new(),
        stats: gitaverse_code_evidence::EvidenceStats::default(),
    };
    let deps = vec![Dependent {
        id: id(EvKind::Dependent, 1),
        symbol: id(EvKind::Symbol, 3),
        path: Arc::from("src/user.rs"),
        line: 7,
        label: Arc::from("tweak(1)"),
        kind: QueryKind::Callers,
        strength: MatchStrength::Qualified,
    }];
    (ev, deps)
}

fn answer(v: &Value) -> Validated {
    let (ev, deps) = catalogue();
    validate(&v.to_string(), &ev, &deps).expect("an object")
}

fn base() -> Value {
    json!({
        "verdict": {"summary": "Adds fresh, removes gone.", "risk": "medium", "evidence": ["S1", "S2"]},
        "impact": {"dependents": [], "chains": []},
        "ledger": {"gained": [], "lost": [], "changed": [], "needs_review": []},
        "tour": {"chapters": []}
    })
}

#[test]
fn a_valid_answer_keeps_everything_and_lists_the_deterministic_extras() {
    let mut v = base();
    v["ledger"]["gained"] = json!([{"title": "fresh", "detail": "new", "evidence": ["S1"]}]);
    v["ledger"]["lost"] =
        json!([{"title": "gone", "detail": "removed", "replaced_by": "S1", "evidence": ["S2"]}]);
    v["ledger"]["changed"] =
        json!([{"title": "tweak", "before": "a", "after": "b", "evidence": ["S3"]}]);
    v["ledger"]["needs_review"] = json!([{"title": "check", "reason": "why", "evidence": ["H1"]}]);
    v["impact"]["dependents"] =
        json!([{"id": "D1", "why": "calls tweak", "evidence": ["D1", "S3"]}]);
    v["impact"]["chains"] = json!([{"title": "flow", "steps": [
        {"text": "tweak calls fresh", "evidence": ["E1"]},
        {"text": "fresh calls renamed", "evidence": ["E2"]}
    ]}]);
    v["tour"]["chapters"] = json!([{"kind": "core", "title": "Core", "mode": "read", "steps": [
        {"hunk": "H1", "line_start": 11, "line_end": 14, "note": "n", "question": "q?", "evidence": ["S3"]},
        {"hunk": "H2", "line_start": 1, "line_end": 4, "note": "deleted", "question": "q?", "evidence": []}
    ]}]);
    let out = answer(&v);
    assert_eq!(out.dropped, Dropped::default());
    assert_eq!(out.ledger.gained.len(), 1);
    assert_eq!(out.ledger.lost[0].extra, "S1");
    assert_eq!(out.impact.chains[0].steps.len(), 2);
    assert_eq!(out.impact.dependents[0].id, "D1");
    assert_eq!(out.tour.uncovered, ["H3"]);
    assert_eq!(out.verdict.ai_risk, AiRisk::Medium);
    let removed: Vec<(&str, bool)> = out
        .ledger
        .removed_public
        .iter()
        .map(|r| (r.symbol.as_str(), r.mentioned))
        .collect();
    assert_eq!(removed, [("S2", true), ("S4", false)]);
    assert_eq!(out.verdict.signals.removed_public, 2);
    assert_eq!(out.verdict.signals.uncovered_hunks, 1);
    assert_eq!(out.verdict.signals.candidates, 1);
    // 1 heuristic of 4 symbols + 2 links.
    assert_eq!(out.verdict.signals.approximate_permille, 166);
    assert_eq!(out.ledger.gained[0].claim_id.len(), 16);
}

#[test]
fn claims_citing_unknown_or_unsuitable_evidence_are_dropped_and_counted() {
    let mut v = base();
    v["ledger"]["gained"] = json!([
        {"title": "cites a removed symbol", "detail": "", "evidence": ["S2"]},
        {"title": "unknown id", "detail": "", "evidence": ["S1", "S99"]},
        {"title": "no evidence", "detail": "", "evidence": []},
        {"title": "added file", "detail": "", "evidence": ["F2"]}
    ]);
    v["ledger"]["lost"] = json!([
        {"title": "cites an added symbol", "detail": "", "replaced_by": "", "evidence": ["S1"]},
        {"title": "bad replacement", "detail": "", "replaced_by": "S2", "evidence": ["S2"]},
        {"title": "pure deletion hunk", "detail": "", "replaced_by": "", "evidence": ["H2"]}
    ]);
    v["ledger"]["changed"] = json!([
        {"title": "added symbol", "before": "", "after": "", "evidence": ["S1"]},
        {"title": "hunk of a modified file", "before": "", "after": "", "evidence": ["H1"]}
    ]);
    let out = answer(&v);
    assert_eq!(out.ledger.gained.len(), 1);
    assert_eq!(out.ledger.lost.len(), 1);
    assert_eq!(out.ledger.changed.len(), 1);
    assert_eq!(out.dropped.ledger, 3 + 2 + 1);
}

#[test]
fn dependents_need_their_d_id_and_its_symbol() {
    let mut v = base();
    v["impact"]["dependents"] = json!([
        {"id": "D9", "why": "", "evidence": ["D9", "S3"]},
        {"id": "D1", "why": "", "evidence": ["D1"]},
        {"id": "D1", "why": "", "evidence": ["D1", "S1"]},
        {"id": "S3", "why": "", "evidence": ["S3"]}
    ]);
    let out = answer(&v);
    assert!(out.impact.dependents.is_empty());
    assert_eq!(out.dropped.impact, 4);
}

#[test]
fn chains_must_continue_and_keep_two_steps() {
    let mut v = base();
    v["impact"]["chains"] = json!([
        {"title": "does not continue", "steps": [
            {"text": "a", "evidence": ["E1"]},
            {"text": "b", "evidence": ["E1"]}
        ]},
        {"title": "no link", "steps": [
            {"text": "a", "evidence": ["S1"]},
            {"text": "b", "evidence": ["S3"]}
        ]}
    ]);
    let out = answer(&v);
    assert!(out.impact.chains.is_empty());
    // E1 ends at S1 (F2) and E1 starts at S3 (F1): step 2 breaks and the chain is too short;
    // no link: two steps and the chain.
    assert_eq!(out.dropped.impact, 2 + 3);
}

#[test]
fn tour_steps_must_name_a_hunk_and_lines_inside_it() {
    let mut v = base();
    v["tour"]["chapters"] = json!([
        {"kind": "core", "title": "C", "mode": "read", "steps": [
            {"hunk": "H1", "line_start": 9, "line_end": 12, "note": "", "question": "", "evidence": []},
            {"hunk": "H1", "line_start": 14, "line_end": 15, "note": "", "question": "", "evidence": []},
            {"hunk": "H2", "line_start": 0, "line_end": 0, "note": "", "question": "", "evidence": []},
            {"hunk": "H9", "line_start": 1, "line_end": 1, "note": "", "question": "", "evidence": []},
            {"hunk": "H3", "line_start": 3, "line_end": 2, "note": "", "question": "", "evidence": []},
            {"hunk": "H3", "line_start": 1, "line_end": 6, "note": "", "question": "", "evidence": []}
        ]},
        {"kind": "frontend", "title": "?", "mode": "read", "steps": []},
        {"kind": "ui", "title": "?", "mode": "glance", "steps": []}
    ]);
    let out = answer(&v);
    assert_eq!(out.tour.chapters.len(), 1);
    assert_eq!(out.tour.chapters[0].steps.len(), 1);
    assert_eq!(out.tour.uncovered, ["H1", "H2"]);
    assert_eq!(out.dropped.tour, 5 + 2);
}

#[test]
fn a_malformed_item_drops_only_itself_and_a_bad_board_becomes_empty() {
    let mut v = base();
    v["ledger"]["gained"] = json!([
        {"title": "ok", "detail": "", "evidence": ["S1"]},
        {"title": "extra field", "detail": "", "evidence": ["S1"], "url": "x"},
        "not an object"
    ]);
    v["impact"] = json!("nonsense");
    let out = answer(&v);
    assert_eq!(out.ledger.gained.len(), 1);
    assert_eq!(out.dropped.ledger, 2);
    assert_eq!(out.dropped.impact, 1);
}

#[test]
fn the_verdict_falls_back_when_it_cites_unknown_ids_and_risk_is_checked() {
    let mut v = base();
    v["verdict"] = json!({"summary": "x", "risk": "medium", "evidence": ["S77"]});
    let out = answer(&v);
    assert_eq!(out.verdict.summary, NO_VERDICT);
    assert_eq!(out.dropped.verdict, 1);
    let mut v = base();
    v["verdict"]["risk"] = json!("catastrophic");
    assert_eq!(answer(&v).verdict.ai_risk, AiRisk::Unknown);
}

#[test]
fn long_texts_are_shortened_with_an_ellipsis_and_control_characters_removed() {
    let mut v = base();
    v["ledger"]["gained"] = json!([{"title": "t".repeat(300), "detail": format!("a\u{7}b{}", "d".repeat(2000)), "evidence": ["S1"]}]);
    let out = answer(&v);
    let claim = &out.ledger.gained[0];
    assert_eq!(claim.title.chars().count(), MAX_TITLE);
    assert!(claim.title.ends_with('…'));
    assert!(claim.detail.starts_with("ab"));
    assert_eq!(out.truncated_text, 2);
}

#[test]
fn text_that_is_not_a_json_object_is_unusable() {
    let (ev, deps) = catalogue();
    assert!(validate("not json", &ev, &deps).is_none());
    assert!(validate("[1, 2]", &ev, &deps).is_none());
    assert_eq!(id_kind("H12"), Some(EvKind::Hunk));
    assert_eq!(id_kind("Q1"), None);
}
