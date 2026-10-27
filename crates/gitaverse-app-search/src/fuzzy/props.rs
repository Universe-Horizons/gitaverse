//! Port of `search/fuzzy.prop.test.ts`.

use proptest::prelude::*;

use super::*;
use crate::text::is_js_whitespace;

fn text() -> impl Strategy<Value = String> {
    // TS `fc.string({ unit: 'binary' })`: any code points (Rust strings hold no lone surrogates).
    proptest::collection::vec(any::<char>(), 0..=80).prop_map(|v| v.into_iter().collect())
}

fn word() -> impl Strategy<Value = String> {
    "[a-zA-Z0-9_./-]{1,6}"
}

fn path() -> impl Strategy<Value = String> {
    proptest::collection::vec(word(), 1..=6).prop_map(|p| p.join("/"))
}

fn slice16(text: &str, s: usize, e: usize) -> String {
    let units: Vec<u16> = text.encode_utf16().collect();
    String::from_utf16_lossy(&units[s..e])
}

proptest! {
    #[test]
    fn fold_text_preserves_length_and_is_idempotent(s in text()) {
        let f = fold_text(&s);
        prop_assert_eq!(f.encode_utf16().count(), s.encode_utf16().count());
        prop_assert_eq!(fold_text(&f), f);
    }

    #[test]
    fn a_match_exists_exactly_when_the_query_is_a_subsequence_and_ranges_spell_the_query(
        t in path(),
        q in word(),
    ) {
        let tokens = query_tokens(&q);
        let r = fuzzy_match(&t, &tokens);
        let expected = tokens
            .iter()
            .all(|tok| is_subsequence(&tok.folded, &fold_text(&t)));
        prop_assert_eq!(r.is_some(), expected);
        if let Some(r) = r {
            // Each token is a subsequence of the highlighted characters (tokens may share them).
            let covered: String = r
                .ranges
                .iter()
                .map(|&(s, e)| fold_text(&slice16(&t, s, e)))
                .collect();
            for tok in &tokens {
                prop_assert!(is_subsequence(&tok.folded, &covered));
            }
            let len = t.encode_utf16().count();
            for &(s, e) in &r.ranges {
                prop_assert!(e <= len);
                prop_assert!(s < e);
            }
            // Sorted and not touching.
            for w in r.ranges.windows(2) {
                prop_assert!(w[0].1 < w[1].0);
            }
        }
    }

    #[test]
    fn is_case_insensitive(t in path(), q in word()) {
        let a = fuzzy_match(&t, &query_tokens(&q.to_lowercase()));
        let b = fuzzy_match(&t, &query_tokens(&q.to_uppercase()));
        prop_assert_eq!(a.is_some(), b.is_some());
    }

    #[test]
    fn a_text_always_matches_itself_and_a_prefix_of_itself(t in path(), cut in 0usize..=10) {
        let prefix: String = t.chars().take(cut.max(1)).collect();
        if !prefix.chars().any(is_js_whitespace) {
            prop_assert!(fuzzy_match(&t, &query_tokens(&t)).is_some());
            prop_assert!(fuzzy_match(&t, &query_tokens(&prefix)).is_some());
        }
    }

    #[test]
    fn an_exact_match_outscores_the_same_query_matching_a_longer_text_with_a_prefix(
        a in word(),
        b in word(),
    ) {
        let exact = fuzzy_match(&a, &query_tokens(&a)).map_or(0, |m| m.score);
        let longer = fuzzy_match(&format!("{a}{b}"), &query_tokens(&a)).map_or(0, |m| m.score);
        prop_assert!(exact >= longer);
    }

    #[test]
    fn never_throws_on_arbitrary_text_and_queries(t in text(), q in text()) {
        let r = fuzzy_match(&t, &query_tokens(&q));
        let len = t.encode_utf16().count();
        for (s, e) in r.map(|m| m.ranges).unwrap_or_default() {
            prop_assert!(s < e);
            prop_assert!(e <= len);
        }
    }
}
