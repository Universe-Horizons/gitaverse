//! Port of `apps/desktop/electron/repo/service.test.ts`, plus the pure helpers of the service.

#![allow(
    clippy::assert_is_empty,
    reason = "tests: the assertions read as the TS ones"
)]

use std::collections::BTreeMap;

use gitaverse_api::MessageDto;
use gitaverse_ui_model::{DiffLine, Hunk, LineKind};

use super::*;

fn added(n: u32, text: &str) -> DiffLine {
    DiffLine {
        kind: LineKind::Add,
        old: None,
        new: Some(n),
        text: text.to_owned(),
    }
}

// --- bodyWithoutTrailers ------------------------------------------------------------------------

#[test]
fn drops_a_final_block_of_trailers() {
    assert_eq!(
        body_without_trailers(
            "Explains the change.\n\nMore detail.\n\nCo-Authored-By: Claude <noreply@anthropic.com>\nClaude-Session: https://claude.ai/x\n",
        ),
        "Explains the change.\n\nMore detail."
    );
}

#[test]
fn keeps_a_body_without_trailers_and_a_paragraph_that_only_looks_like_one_line_of_prose() {
    assert_eq!(
        body_without_trailers("Just text.\n\nSecond paragraph."),
        "Just text.\n\nSecond paragraph."
    );
    assert_eq!(
        body_without_trailers("Note: this is prose,\nnot a trailer block"),
        "Note: this is prose,\nnot a trailer block"
    );
}

#[test]
fn a_body_made_only_of_trailers_becomes_empty() {
    assert_eq!(
        body_without_trailers("Signed-off-by: Ana <ana@example.dev>"),
        ""
    );
    assert_eq!(body_without_trailers(""), "");
}

// --- addedFileHunk ------------------------------------------------------------------------------

#[test]
fn turns_a_text_file_into_one_all_added_hunk() {
    assert_eq!(
        added_file_hunk("a\r\nb\n"),
        vec![Hunk {
            h: "@@ -0,0 +1,2 @@".to_owned(),
            lines: vec![added(1, "a"), added(2, "b")],
        }]
    );
    assert_eq!(added_file_hunk(""), Vec::<Hunk>::new());
}

// --- Rust additions -----------------------------------------------------------------------------

#[test]
fn splits_paragraphs_on_blank_lines_like_the_regex() {
    assert_eq!(paragraphs("a\n\nb"), ["a", "b"]);
    // Whitespace-only lines are blank; the separator runs to the last newline of the run.
    assert_eq!(paragraphs("a\n  \n \n  b"), ["a", "  b"]);
    assert_eq!(paragraphs("a\nb"), ["a\nb"]);
    assert_eq!(paragraphs(""), [""]);
    assert!(is_trailer("Signed-off-by: Ana"));
    assert!(!is_trailer("Note:prose"));
    assert!(!is_trailer("1x: y"));
    assert!(!is_trailer("Has space: y"));
}

#[test]
fn renders_message_placeholders_like_render_message() {
    let mut params = BTreeMap::new();
    params.insert("name".to_owned(), "main".into());
    params.insert("count".to_owned(), 3.into());
    params.insert("ratio".to_owned(), 1.5.into());
    let m = MessageDto {
        key: "k".to_owned(),
        fallback: "Branch {name}: {count} of {ratio}, {missing} and {not closed".to_owned(),
        params: Some(params),
    };
    assert_eq!(
        render_message(&m),
        "Branch main: 3 of 1.5, {missing} and {not closed"
    );
    let plain = MessageDto {
        key: "k".to_owned(),
        fallback: "No {params}".to_owned(),
        params: None,
    };
    assert_eq!(render_message(&plain), "No {params}");
}
