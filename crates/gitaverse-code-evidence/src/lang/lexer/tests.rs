use proptest::prelude::*;

use super::*;

/// The masked text, with every blanked run shown as `_` (line breaks kept).
fn shown(text: &str, what: Mask) -> String {
    let masked = mask(text, what);
    masked
        .chars()
        .zip(text.chars())
        .map(|(m, t)| if m == ' ' && t != ' ' { '_' } else { m })
        .collect()
}

#[test]
fn comments_are_blanked_and_line_breaks_kept() {
    let text = "let a = 1; // note\n/* block /* nested */ still */ let b = 2;\n/// doc\nfn f() {}";
    let m = mask(text, Mask::Comments);
    assert_eq!(m.len(), text.len());
    assert_eq!(
        m,
        "let a = 1;        \n                               let b = 2;\n       \nfn f() {}"
    );
    assert_eq!(m.matches('\n').count(), text.matches('\n').count());
}

#[test]
fn strings_are_kept_or_blanked_by_mode() {
    let text = r#"f("a // not a comment", 'x', "esc \" q")"#;
    assert_eq!(mask(text, Mask::Comments), text);
    assert_eq!(
        shown(text, Mask::CommentsAndStrings),
        r#"f("_ __ ___ _ _______", '_', "___ __ _")"#
    );
}

#[test]
fn raw_byte_and_c_strings_are_blanked() {
    let text =
        r###"a(r#"x "quoted" y"#, b"bytes", br"raw", c"cstr", b'q', r##"two ## "# hashes"##)"###;
    let m = mask(text, Mask::CommentsAndStrings);
    assert_eq!(m.len(), text.len());
    for word in ["quoted", "bytes", "raw", "cstr", "hashes"] {
        assert!(!m.contains(word), "{word} in {m}");
    }
    assert!(m.starts_with("a(r#\""));
    assert!(m.ends_with("\"##)"));
}

#[test]
fn lifetimes_are_not_character_literals() {
    let text = "fn f<'a>(x: &'a str) -> char { let q = '\\''; let u = '\\u{1F600}'; 'z' }";
    let m = mask(text, Mask::CommentsAndStrings);
    assert!(m.contains("<'a>"), "{m}");
    assert!(m.contains("&'a str"), "{m}");
    assert!(!m.contains('z'), "{m}");
    assert_eq!(m.len(), text.len());
}

#[test]
fn raw_identifiers_and_identifiers_starting_with_r_b_c_stay() {
    let text = "let r#type = brace + count + r + b + c;";
    assert_eq!(mask(text, Mask::CommentsAndStrings), text);
    let names: Vec<&str> = tokens(text).iter().filter_map(Token::ident).collect();
    assert_eq!(names, ["let", "type", "brace", "count", "r", "b", "c"]);
}

#[test]
fn multibyte_text_stays_utf8() {
    let text = "let s = \"héllo wörld\"; // ünïcode ✓\nlet t = 'é';";
    for what in [Mask::Comments, Mask::CommentsAndStrings] {
        let m = mask(text, what);
        assert_eq!(m.len(), text.len());
        assert!(m.is_char_boundary(m.len()));
    }
}

#[test]
fn unterminated_literals_and_comments_run_to_the_end() {
    for text in ["a \"open", "a /* open", "a r#\"open", "a 'b"] {
        let m = mask(text, Mask::CommentsAndStrings);
        assert_eq!(m.len(), text.len(), "{text}");
    }
}

#[test]
fn tokens_give_identifiers_and_punctuation_with_offsets() {
    let toks = tokens("a::b(1.5, x.y)");
    let shown: Vec<String> = toks
        .iter()
        .map(|t| match t.tok {
            Tok::Ident(s) => format!("{s}@{}", t.at),
            Tok::Punct(c) => format!("{}@{}", c as char, t.at),
        })
        .collect();
    assert_eq!(
        shown,
        [
            "a@0", ":@1", ":@2", "b@3", "(@4", ",@8", "x@10", ".@11", "y@12", ")@13"
        ]
    );
}

#[test]
fn line_index_maps_offsets_and_lines() {
    let text = "one\ntwo\n\nfour";
    let idx = LineIndex::new(text);
    assert_eq!(idx.line_of(0), 1);
    assert_eq!(idx.line_of(3), 1);
    assert_eq!(idx.line_of(4), 2);
    assert_eq!(idx.line_of(9), 4);
    assert_eq!(idx.line_span(2, text.len()), (4, 7));
    assert_eq!(idx.line_span(3, text.len()), (8, 8));
    assert_eq!(idx.line_span(4, text.len()), (9, 13));
    assert_eq!(idx.line_span(9, text.len()), (13, 13));
}

#[test]
fn hash_form_ignores_layout_and_trailing_commas() {
    let a = "pub fn f(\n    a: u32,\n    b: u32,\n) -> u32";
    let b = "pub fn f(a: u32, b: u32) -> u32";
    assert_eq!(hash_form(a), hash_form(b));
    assert_ne!(hash_form("fn f(a: u32)"), hash_form("fn f(a: u64)"));
    assert_ne!(hash_form("pub fn f()"), hash_form("pubfn f()"));
    assert_eq!(fnv1a(&hash_form(a)), fnv1a(&hash_form(b)));
}

#[test]
fn display_form_reads_like_one_line_of_code() {
    assert_eq!(
        display_form("pub fn f(\n    a: u32,\n    b: Vec<u8>,\n) -> u32"),
        "pub fn f(a: u32, b: Vec<u8>) -> u32"
    );
    assert_eq!(display_form("  struct   A  "), "struct A");
}

#[test]
fn truncation_marks_the_cut() {
    assert_eq!(truncate_chars("abc", 3), "abc");
    assert_eq!(truncate_chars("abcdef", 4), "abc…");
    assert_eq!(truncate_chars("ééééé", 3).chars().count(), 3);
}

proptest! {
    #[test]
    fn masking_keeps_length_and_line_breaks(text in "\\PC{0,200}") {
        for what in [Mask::Comments, Mask::CommentsAndStrings] {
            let m = mask(&text, what);
            prop_assert_eq!(m.len(), text.len());
            let breaks = |s: &str| s.match_indices('\n').map(|(i, _)| i).collect::<Vec<_>>();
            prop_assert_eq!(breaks(&m), breaks(&text));
        }
    }

    #[test]
    fn masking_rust_like_text_never_panics(text in "[a-z\"'#/*\\\\rbc{}()\\n ]{0,120}") {
        let m = mask(&text, Mask::CommentsAndStrings);
        prop_assert_eq!(m.len(), text.len());
        let _ = tokens(&m);
    }
}
