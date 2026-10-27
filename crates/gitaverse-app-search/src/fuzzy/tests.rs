//! Port of `search/fuzzy.test.ts`.

use super::*;

fn m(text: &str, query: &str) -> Option<FuzzyMatch> {
    fuzzy_match(text, &query_tokens(query))
}

fn score(text: &str, query: &str) -> i32 {
    m(text, query).expect("a match").score
}

/// Slices `text` by UTF-16 offsets (JavaScript `slice`).
fn slice16(text: &[u16], s: usize, e: usize) -> String {
    String::from_utf16_lossy(&text[s..e])
}

fn highlighted(text: &str, query: &str) -> String {
    let Some(r) = m(text, query) else {
        return "<none>".to_owned();
    };
    let units: Vec<u16> = text.encode_utf16().collect();
    let mut out = String::new();
    let mut at = 0;
    for (s, e) in r.ranges {
        out.push_str(&slice16(&units, at, s));
        out.push('[');
        out.push_str(&slice16(&units, s, e));
        out.push(']');
        at = e;
    }
    out + &slice16(&units, at, units.len())
}

fn tok(raw: &str, folded: &str) -> (String, String) {
    (raw.to_owned(), folded.to_owned())
}

fn pairs(tokens: &[QueryToken]) -> Vec<(String, String)> {
    tokens
        .iter()
        .map(|t| (t.raw.clone(), t.folded.clone()))
        .collect()
}

// --- queryTokens ---------------------------------------------------------------------------------

#[test]
fn splits_on_white_space_folds_case_and_ignores_empties() {
    assert_eq!(
        pairs(&query_tokens("  Git   PUSH\t")),
        [tok("Git", "git"), tok("PUSH", "push")]
    );
    assert!(query_tokens("   ").is_empty());
    assert!(query_tokens("").is_empty());
}

#[test]
fn limits_token_length_and_count() {
    let long = query_tokens(&"x".repeat(500));
    assert_eq!(long[0].raw.len(), MAX_TOKEN_LENGTH);
    let many: Vec<String> = (0..20).map(|i| format!("t{i}")).collect();
    assert_eq!(query_tokens(&many.join(" ")).len(), MAX_TOKENS);
    // Rust addition: a surrogate pair is never split at the limit.
    let astral = format!("{}\u{1f600}", "x".repeat(63));
    assert_eq!(query_tokens(&astral)[0].raw, "x".repeat(63));
}

#[test]
fn normalises_to_nfc_so_composed_and_decomposed_forms_are_the_same_query() {
    assert_eq!(query_tokens("e\u{301}")[0].raw, "\u{e9}");
}

// --- foldText ------------------------------------------------------------------------------------

#[test]
fn lower_cases_without_changing_the_length() {
    assert_eq!(fold_text("ABC"), "abc");
    assert_eq!(fold_text("ÄÖÜ"), "äöü");
    // U+0130 lower-cases to two code units: it is kept so that offsets stay valid.
    let s = "İstanbul";
    assert_eq!(
        fold_text(s).encode_utf16().count(),
        s.encode_utf16().count()
    );
    // Astral characters keep their length.
    assert_eq!(fold_text("\u{10400}x").encode_utf16().count(), 3);
}

// --- isSubsequence -------------------------------------------------------------------------------

#[test]
fn checks_order_not_adjacency() {
    assert!(is_subsequence("abc", "a-b-c"));
    assert!(!is_subsequence("acb", "a-b-c"));
    assert!(is_subsequence("", "x"));
    assert!(!is_subsequence("aa", "a"));
    // Rust addition: a surrogate pair is one character (TS `indexOf` of the code point).
    assert!(!is_subsequence(
        "\u{1f600}",
        "\u{1f601}\u{1f200}" // D83D DE01 D83C DE00: the units of U+1F600 in order, not adjacent
    ));
}

// --- nameStartOf ---------------------------------------------------------------------------------

#[test]
fn finds_the_last_segment_with_either_separator() {
    let n = |s: &str| name_start_of(&s.encode_utf16().collect::<Vec<_>>());
    assert_eq!(n("a/b/c.ts"), 4);
    assert_eq!(n("a\\b"), 2);
    assert_eq!(n("plain"), 0);
    assert_eq!(n("dir/"), 4);
}

// --- rangesOf ------------------------------------------------------------------------------------

#[test]
fn merges_adjacent_positions_and_sorts_them() {
    assert_eq!(ranges_of(&[5, 1, 2, 3, 7, 6]), [(1, 4), (5, 8)]);
    assert_eq!(ranges_of(&[2, 2]), [(2, 3)]);
    assert!(ranges_of(&[]).is_empty());
}

// --- fuzzyMatch ----------------------------------------------------------------------------------

#[test]
fn matches_subsequences_case_insensitively_and_rejects_others() {
    assert!(m("Branch: Create", "brcr").is_some());
    assert!(m("Branch: Create", "BRCR").is_some());
    assert!(m("Branch: Create", "xyz").is_none());
    assert!(m("abc", "abcd").is_none());
}

#[test]
fn matches_everything_with_an_empty_query() {
    assert_eq!(
        fuzzy_match("anything", &[]),
        Some(FuzzyMatch {
            score: 0,
            ranges: vec![]
        })
    );
}

#[test]
fn requires_every_token_and_adds_their_scores() {
    assert!(m("Git: Push to remote", "git push").is_some());
    assert!(m("Git: Push to remote", "git zzz").is_none());
    assert!(score("Git: Push", "git push") > score("Git: Push", "git"));
}

#[test]
fn reports_ranges_for_highlighting() {
    assert_eq!(highlighted("src/app/main.ts", "main"), "src/app/[main].ts");
    assert_eq!(highlighted("Create Branch", "cb"), "[C]reate [B]ranch");
    assert_eq!(highlighted("abc", "ac"), "[a]b[c]");
}

#[test]
fn prefers_exact_then_prefix_then_word_boundary_then_scattered_matches() {
    let exact = score("main", "main");
    let prefix = score("main-menu", "main");
    let boundary = score("the-main", "main");
    let inside = score("domain", "main");
    assert!(exact > prefix);
    assert!(prefix > boundary);
    assert!(boundary > inside);
    assert!(score("a_x_i_o_m", "axiom") < score("axiom", "axiom"));
}

#[test]
fn prefers_consecutive_matches_over_scattered_ones() {
    assert!(score("foobar", "oba") > score("foxoxbxaxr", "oba"));
}

#[test]
fn prefers_camel_case_and_separator_boundaries() {
    assert!(score("fooBarBaz", "fbb") > score("foobarbaz", "fbb"));
    assert!(score("foo-bar-baz", "fbb") > score("foobarbaz", "fbb"));
}

#[test]
fn prefers_the_file_name_over_directories() {
    assert!(score("lib/util.ts", "util") > score("util/lib.ts", "util"));
    assert!(score("a/readme.md", "readme") > score("a/xreadmex.md", "readme"));
    assert_eq!(
        highlighted("docs/guide/readme.md", "readme"),
        "docs/guide/[readme].md"
    );
}

#[test]
fn gives_an_exact_case_match_a_small_edge() {
    assert!(score("Readme", "Readme") > score("readme", "Readme"));
}

#[test]
fn chooses_the_best_alignment_not_the_leftmost_one() {
    // Greedy would take the first "a" and "b" of "a_b"; the best alignment is "ab" at the end.
    assert_eq!(highlighted("a_b/ab", "ab"), "a_b/[ab]");
}

#[test]
fn handles_repeated_characters() {
    assert_eq!(highlighted("aaa", "aa"), "[aa]a");
    assert!(m("a", "aa").is_none());
}

#[test]
fn compares_unicode_per_code_unit_and_keeps_ranges_valid_for_astral_characters() {
    assert_eq!(highlighted("naïve café", "caf"), "naïve [caf]é");
    assert_eq!(m("x😀y", "😀").expect("match").ranges, [(1, 3)]);
    assert_eq!(
        m("日本語のファイル", "本語").expect("match").ranges,
        [(1, 3)]
    );
    // Accents are not folded.
    assert!(m("cafe", "café").is_none());
}

#[test]
fn is_not_confused_by_crlf_or_control_characters_in_the_text() {
    assert!(m("line1\r\nline2", "l2").is_some());
    assert!(m("a\u{0}b", "ab").is_some());
}

#[test]
fn scores_long_texts_greedily_and_still_reports_valid_ranges() {
    let text = format!("{}/needle.ts", "x".repeat(MAX_DP_LENGTH + 50));
    let r = m(&text, "needle").expect("match");
    let (s, e) = r.ranges[0];
    assert_eq!(&text[s..e], "needle");
    assert!(m(&"y".repeat(600), "z").is_none());
    // A scattered match in a long text.
    let scattered = fuzzy_match(
        &format!("{}-b-{}", "a".repeat(300), "c".repeat(300)),
        &query_tokens("abc"),
    )
    .expect("match");
    assert!(scattered.ranges.len() > 1);
}

#[test]
fn is_deterministic() {
    let a = m("src/application/search/search-index.ts", "sasi");
    let b = m("src/application/search/search-index.ts", "sasi");
    assert_eq!(a, b);
}

#[test]
fn handles_a_query_as_long_as_the_text() {
    assert_eq!(highlighted("abcdef", "abcdef"), "[abcdef]");
    assert!(m("abc", &"x".repeat(100)).is_none());
}

#[test]
fn scores_the_same_with_and_without_ranges() {
    let tokens = query_tokens("sa se");
    for text in [
        "src/application/search/search-index.ts".to_owned(),
        format!("{}/sa/se", "q".repeat(300)),
        "no".to_owned(),
    ] {
        let a = fuzzy_match(&text, &tokens);
        let b = fuzzy_match_with(&text, &tokens, false);
        assert_eq!(b.as_ref().map(|x| x.score), a.as_ref().map(|x| x.score));
        assert_eq!(b.map(|x| x.ranges), a.map(|_| Vec::<MatchRange>::new()));
    }
}
