//! Port of `journal-fixtures.test.ts` and `journal-fixtures.prop.test.ts`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::assert_is_empty,
    reason = "tests fail loudly; plain emptiness assertions as in TS"
)]

use gitaverse_application_testing::{
    JOURNAL_SCHEMA_VERSION, JournalLine, journal_fixtures, parse_journal_lines,
};
use gitaverse_kernel::ErrorCode;
use proptest::prelude::*;
use serde_json::json;

fn fixture(name: &str) -> Vec<String> {
    journal_fixtures().get(name).cloned().unwrap()
}

fn kinds(lines: &[String]) -> Vec<&'static str> {
    parse_journal_lines(lines)
        .unwrap()
        .iter()
        .map(JournalLine::kind)
        .collect()
}

// --- journalFixtures ---------------------------------------------------------------------------

fn parses_under_the_current_schema(name: &str) {
    let r = parse_journal_lines(&fixture(name)).unwrap();
    assert_eq!(r[0].kind(), "header");
    assert!(r.iter().all(|l| l.v() == JOURNAL_SCHEMA_VERSION));
}

#[test]
fn fixture_empty_parses_under_the_current_schema() {
    parses_under_the_current_schema("empty");
}

#[test]
fn fixture_single_parses_under_the_current_schema() {
    parses_under_the_current_schema("single");
}

#[test]
fn fixture_undo_redo_parses_under_the_current_schema() {
    parses_under_the_current_schema("undo-redo");
}

#[test]
fn fixture_unicode_and_spaces_parses_under_the_current_schema() {
    parses_under_the_current_schema("unicode-and-spaces");
}

#[test]
fn fixture_torn_last_line_parses_under_the_current_schema() {
    parses_under_the_current_schema("torn-last-line");
}

#[test]
fn has_the_documented_scenarios() {
    let names: Vec<&str> = journal_fixtures().keys().copied().collect();
    assert_eq!(
        names,
        [
            "empty",
            "single",
            "torn-last-line",
            "undo-redo",
            "unicode-and-spaces"
        ]
    );
}

#[test]
fn keeps_unicode_quotes_and_newlines_of_parameters_intact() {
    let r = parse_journal_lines(&fixture("unicode-and-spaces")).unwrap();
    match &r[1] {
        JournalLine::Entry { params, .. } => assert_eq!(
            params.as_ref().unwrap(),
            &json!({ "message": "Änderung \u{1F600} \"quoted\"\nsecond line" })
        ),
        other => panic!("not an entry: {other:?}"),
    }
    match &r[0] {
        JournalLine::Header { worktree, .. } => assert_eq!(worktree, "wt with space"),
        other => panic!("not a header: {other:?}"),
    }
}

#[test]
fn drops_a_torn_last_line_as_read_lines_does() {
    assert_eq!(kinds(&fixture("torn-last-line")), ["header", "entry"]);
}

#[test]
fn drops_a_torn_last_line_even_when_blank_lines_follow_it() {
    let mut torn = fixture("torn-last-line");
    torn.extend([String::new(), "  ".to_owned()]);
    assert_eq!(kinds(&torn), ["header", "entry"]);
}

#[test]
fn every_line_of_every_fixture_is_one_physical_line_of_json() {
    for lines in journal_fixtures().values() {
        for l in lines {
            assert!(!l.contains('\n'));
        }
    }
}

#[test]
fn records_undone_and_redone_markers_in_order() {
    assert_eq!(
        kinds(&fixture("undo-redo")),
        ["header", "entry", "entry", "undone", "redone"]
    );
}

// --- parseJournalLines errors ------------------------------------------------------------------

fn header() -> String {
    fixture("empty")[0].clone()
}

fn entry() -> String {
    fixture("single")[1].clone()
}

fn code(lines: &[String]) -> Option<ErrorCode> {
    parse_journal_lines(lines).err().map(|e| e.code())
}

#[test]
fn accepts_an_empty_file_and_blank_lines() {
    assert_eq!(parse_journal_lines::<String>(&[]).unwrap(), Vec::new());
    assert_eq!(
        code(&[header(), String::new(), "  ".to_owned(), entry()]),
        None
    );
}

fn rejects(lines: &[String]) {
    assert_eq!(code(lines), Some(ErrorCode::ParseError), "{lines:?}");
}

fn s(text: &str) -> String {
    text.to_owned()
}

#[test]
fn rejects_entry_before_header_with_parse_error() {
    rejects(&[entry()]);
}

#[test]
fn rejects_second_header_with_parse_error() {
    rejects(&[header(), header()]);
}

#[test]
fn rejects_garbage_in_the_middle_with_parse_error() {
    rejects(&[header(), s("not json"), entry()]);
}

#[test]
fn rejects_array_line_with_parse_error() {
    rejects(&[header(), s("[1]")]);
}

#[test]
fn rejects_null_line_with_parse_error() {
    rejects(&[header(), s("null")]);
}

#[test]
fn rejects_wrong_version_with_parse_error() {
    rejects(&[header(), s(r#"{"v":2,"kind":"undone","id":"a","at":1}"#)]);
}

#[test]
fn rejects_unknown_kind_with_parse_error() {
    rejects(&[header(), s(r#"{"v":1,"kind":"weird"}"#)]);
}

#[test]
fn rejects_header_without_repo_with_parse_error() {
    rejects(&[s(r#"{"v":1,"kind":"header","worktree":"m"}"#)]);
}

#[test]
fn rejects_entry_without_snapshot_with_parse_error() {
    rejects(&[
        header(),
        s(r#"{"v":1,"kind":"entry","id":"a","at":1,"type":"t"}"#),
    ]);
}

#[test]
fn rejects_entry_with_bad_touches_with_parse_error() {
    rejects(&[
        header(),
        s(
            r#"{"v":1,"kind":"entry","id":"a","at":1,"type":"t","snapshot":"s","touches":[1],"description":{"key":"k","fallback":"f"}}"#,
        ),
    ]);
}

#[test]
fn rejects_entry_without_description_with_parse_error() {
    rejects(&[
        header(),
        s(r#"{"v":1,"kind":"entry","id":"a","at":1,"type":"t","snapshot":"s","touches":[]}"#),
    ]);
}

#[test]
fn rejects_marker_without_id_with_parse_error() {
    rejects(&[header(), s(r#"{"v":1,"kind":"undone","at":1}"#)]);
}

#[test]
fn rejects_marker_with_nan_like_at_with_parse_error() {
    rejects(&[header(), s(r#"{"v":1,"kind":"redone","id":"a","at":"1"}"#)]);
}

#[test]
fn reports_the_1_based_line_number() {
    let e = parse_journal_lines(&[header(), s("garbage"), entry()]).unwrap_err();
    assert_eq!(
        e.message().param("line"),
        Some(&gitaverse_kernel::MessageParam::Number(2))
    );
    assert!(e.message().fallback.contains("Journal line 2 is invalid"));
}

// --- parseJournalLines round trip --------------------------------------------------------------

#[test]
fn is_stable_under_re_serialisation_of_every_parsed_fixture() {
    for lines in journal_fixtures().values() {
        let r = parse_journal_lines(lines).expect("fixture must parse");
        let again: Vec<String> = r.iter().map(JournalLine::to_json_line).collect();
        assert_eq!(parse_journal_lines(&again).unwrap(), r);
    }
}

// --- properties --------------------------------------------------------------------------------

fn undo_redo() -> (Vec<String>, String) {
    let mut full = fixture("undo-redo");
    let last = full.pop().unwrap();
    (full, last)
}

proptest! {
    #[test]
    fn truncating_the_last_line_anywhere_never_fails_and_keeps_the_earlier_lines(
        cut in 0usize..1000,
    ) {
        let (head, last) = undo_redo();
        let cut = cut % last.len();
        let mut lines = head.clone();
        lines.push(last[..cut].to_owned());
        let r = parse_journal_lines(&lines);
        prop_assert!(r.is_ok());
        prop_assert_eq!(r.unwrap().len(), head.len());
    }

    #[test]
    fn a_torn_last_line_is_dropped_whatever_blank_lines_follow_it(
        cut in 0usize..1000,
        blanks in proptest::collection::vec(prop_oneof![Just(""), Just(" "), Just("\t")], 0..=3),
    ) {
        let (head, last) = undo_redo();
        let cut = cut % last.len();
        let mut lines = head.clone();
        lines.push(last[..cut].to_owned());
        lines.extend(blanks.iter().map(|b| (*b).to_owned()));
        prop_assert_eq!(parse_journal_lines(&lines).unwrap().len(), head.len());
    }

    #[test]
    fn arbitrary_text_lines_never_panic_and_a_success_starts_with_the_header(
        lines in proptest::collection::vec(any::<String>(), 0..8),
    ) {
        if let Ok(parsed) = parse_journal_lines(&lines)
            && let Some(first) = parsed.first()
        {
            prop_assert_eq!(first.kind(), "header");
        }
    }
}
