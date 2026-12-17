//! Unit tests of `text`: labels, cells, evidence links and node ids.

use std::sync::Arc;

use gitaverse_arch_model::{ArchModel, Confidence, ElementId, Evidence, LineSpan};

use super::*;

fn ev(path: &str, lines: Option<(u32, u32)>) -> Evidence {
    Evidence {
        path: Arc::from(path),
        lines: lines.map(|(start, lines)| LineSpan { start, lines }),
        matched: Arc::from("x"),
        detector: Arc::from("test"),
        confidence: Confidence::Exact,
    }
}

#[test]
fn a_label_is_one_line_of_at_most_sixty_characters() {
    assert_eq!(one_line("a\nb\r\nc"), "a b  c");
    let long = "x".repeat(80);
    let cut = one_line(&long);
    assert_eq!(cut.chars().count(), LABEL_CHARS);
    assert!(cut.ends_with('…'));
    assert_eq!(one_line(&"y".repeat(60)), "y".repeat(60));
}

#[test]
fn a_label_holds_no_quote_and_no_tag() {
    assert_eq!(
        mermaid_text("say \"hi\" <b> #1"),
        "say #quot;hi#quot; #lt;b#gt; #35;1"
    );
    assert_eq!(sequence_text("a; b # \"c\""), "a#59; b #35; 'c'");
}

#[test]
fn a_sequence_text_holds_no_tag() {
    // A flow's message written by a language model stays plain text in the export.
    assert_eq!(
        sequence_text("send <b>201</b><br/>then <img src=x>"),
        "send #lt;b#gt;201#lt;/b#gt;#lt;br/#gt;then #lt;img src=x#gt;"
    );
    assert_eq!(sequence_text("a -> b"), "a -#gt; b");
}

#[test]
fn a_label_never_starts_like_a_markdown_list_item() {
    assert_eq!(mermaid_text("+ takes jobs"), "#43; takes jobs");
    assert_eq!(mermaid_text("+"), "#43;");
    assert_eq!(mermaid_text("- old"), "#45; old");
    assert_eq!(mermaid_text("* x"), "#42; x");
    assert_eq!(mermaid_text("12. step"), "12#46; step");
    assert_eq!(mermaid_text("3) step"), "3#41; step");
    // Not a marker: no space after the sign, a sign that is not ASCII, a number without one.
    for text in [
        "+1 more",
        "-x",
        "− removed",
        "~ changed",
        "2026 plan",
        "v1. x",
        "a + b",
    ] {
        assert_eq!(mermaid_text(text), text, "{text}");
    }
}

#[test]
fn entity_words_are_identifiers() {
    assert_eq!(er_word("String?", "unknown"), "String");
    assert_eq!(er_word("varchar(255)", "unknown"), "varchar_255_");
    assert_eq!(er_word("1st", "f"), "_1st");
    assert_eq!(er_word("?", "unknown"), "unknown");
    assert!(is_node_id("ctr_api_2"));
    assert!(is_node_id("_x"));
    assert!(!is_node_id("2x"));
    assert!(!is_node_id("a-b"));
    assert!(!is_node_id(""));
}

#[test]
fn cells_escape_what_tables_and_html_read() {
    assert_eq!(cell("a|b"), "a\\|b");
    assert_eq!(cell("[x]`y`*"), "\\[x\\]\\`y\\`\\*");
    assert_eq!(cell("<tag>\nnext"), "&lt;tag&gt; next");
}

#[test]
fn prose_escapes_what_markdown_reads_and_keeps_the_pipe_and_the_underscore() {
    assert_eq!(
        prose("754 files (tests.rs, *.test.*) were not read"),
        "754 files (tests.rs, \\*.test.\\*) were not read"
    );
    assert_eq!(
        prose("[click](https://example.invalid) `code` a\\b"),
        "\\[click\\](https://example.invalid) \\`code\\` a\\\\b"
    );
    assert_eq!(prose("<b>x</b>"), "&lt;b&gt;x&lt;/b&gt;");
    assert_eq!(prose("REDIS_URL | snake_case"), "REDIS_URL | snake_case");
    assert_eq!(prose("  two\nlines "), "two lines");
}

#[test]
fn evidence_links_are_relative_with_line_fragments() {
    let one = ev("services/api/src/app.ts", Some((7, 1)));
    assert_eq!(
        evidence_link("", &one),
        "[services/api/src/app.ts:7](services/api/src/app.ts#L7)"
    );
    assert_eq!(
        evidence_link("docs", &one),
        "[services/api/src/app.ts:7](../services/api/src/app.ts#L7)"
    );
    assert_eq!(
        evidence_link("docs/arch", &ev("Dockerfile", Some((1, 6)))),
        "[Dockerfile:1-6](../../Dockerfile#L1-L6)"
    );
    assert_eq!(
        evidence_link("", &ev("package.json", None)),
        "[package.json](package.json)"
    );
}

#[test]
fn a_markdown_target_has_no_fragment_and_spaces_are_encoded() {
    assert_eq!(
        evidence_link("docs", &ev("docs/run book.md", Some((3, 2)))),
        "[docs/run book.md:3-4](../docs/run%20book.md)"
    );
    assert_eq!(
        evidence_link("", &ev("my dir/a (1).ts", Some((2, 1)))),
        "[my dir/a (1).ts:2](my%20dir/a%20%281%29.ts#L2)"
    );
}

#[test]
fn colliding_node_ids_get_a_suffix_in_sorted_order() {
    let mut model = ArchModel::default();
    // `ext:a.b` and `ext:a/b` both give `ext_a_b`.
    for key in ["a/b", "a.b"] {
        model.externals.push(gitaverse_arch_model::External {
            id: ElementId::external_product(key),
            name: Arc::from(key),
            category: ExternalCategory::Other,
            product: None,
            evidence: Vec::new(),
            confidence: Confidence::Exact,
            note: None,
        });
    }
    let ids = NodeIds::new(&[&model]);
    assert_eq!(ids.get(&ElementId::external_product("a.b")), "ext_a_b");
    assert_eq!(ids.get(&ElementId::external_product("a/b")), "ext_a_b_2");
}

#[test]
fn kind_lines_join_their_detail() {
    assert_eq!(
        kind_line("Worker", &["Node.js", "BullMQ"]),
        "Worker · Node.js, BullMQ"
    );
    assert_eq!(kind_line("Worker", &[" "]), "Worker");
    assert_eq!(marked_name("db", Confidence::Heuristic), "db (approximate)");
    assert_eq!(marked_name("db", Confidence::Guess), "db (guess)");
    assert_eq!(marked_name("db", Confidence::Exact), "db");
}
