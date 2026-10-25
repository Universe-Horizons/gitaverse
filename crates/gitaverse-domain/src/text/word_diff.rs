//! Token-level (word or character) diff built on Myers. Port of `text/word-diff.ts`.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};

use super::myers::{DEFAULT_MAX_EDITS, EditOp, myers_diff};
use crate::js;

/// Kind of a [`WordDiffSegment`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WordDiffSegmentKind {
    /// Text present on both sides.
    Equal,
    /// Text only in the second input.
    Add,
    /// Text only in the first input.
    Del,
}

/// One segment of a [`word_diff`].
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WordDiffSegment {
    /// Segment kind.
    pub kind: WordDiffSegmentKind,
    /// Segment text (never empty).
    pub text: String,
}

impl WordDiffSegment {
    /// A segment from its parts.
    pub fn new(kind: WordDiffSegmentKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
        }
    }
}

/// How [`word_diff`] splits text into tokens.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Tokenizer {
    /// Words (letters, numbers, marks and `_`), whitespace runs and single other characters.
    #[default]
    Word,
    /// Single code points.
    Char,
}

/// Options of [`word_diff`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct WordDiffOptions {
    /// The tokenizer (default: words).
    #[serde(default)]
    pub tokenizer: Tokenizer,
}

impl WordDiffOptions {
    /// Character-level options.
    pub const CHAR: Self = Self {
        tokenizer: Tokenizer::Char,
    };
}

/// Inputs at least this long (in UTF-16 code units) are first aligned line by line (cheap) so
/// tokenising only covers changed regions.
const LINE_ANCHOR_THRESHOLD: usize = 100_000;

/// `[\p{L}\p{N}\p{M}_]`
fn is_word_char(c: char) -> bool {
    c == '_'
        || matches!(
            c.general_category_group(),
            GeneralCategoryGroup::Letter
                | GeneralCategoryGroup::Number
                | GeneralCategoryGroup::Mark
        )
}

/// Splits like `/[\p{L}\p{N}\p{M}_]+|\s+|[^]/gu`.
fn word_tokens(text: &str) -> Vec<&str> {
    let mut tokens = Vec::new();
    let mut rest = text;
    while let Some(first) = rest.chars().next() {
        let len = if is_word_char(first) {
            rest.find(|c| !is_word_char(c)).unwrap_or(rest.len())
        } else if js::is_js_whitespace(first) {
            rest.find(|c| !js::is_js_whitespace(c))
                .unwrap_or(rest.len())
        } else {
            first.len_utf8()
        };
        let (token, tail) = rest.split_at(len);
        tokens.push(token);
        rest = tail;
    }
    tokens
}

/// Splits into single code points.
fn char_tokens(text: &str) -> Vec<&str> {
    text.char_indices()
        .map(|(i, c)| text.get(i..i + c.len_utf8()).unwrap_or_default())
        .collect()
}

fn tokenize(text: &str, tokenizer: Tokenizer) -> Vec<&str> {
    match tokenizer {
        Tokenizer::Word => word_tokens(text),
        Tokenizer::Char => char_tokens(text),
    }
}

/// Maps each token to a small integer id shared through `table`.
fn intern<'a>(tokens: &[&'a str], table: &mut HashMap<&'a str, u32>) -> Vec<u32> {
    tokens
        .iter()
        .map(|t| {
            let next = u32::try_from(table.len()).unwrap_or(u32::MAX);
            *table.entry(t).or_insert(next)
        })
        .collect()
}

/// Concatenates `tokens[start..start + len]`.
fn join(tokens: &[&str], start: usize, len: usize) -> String {
    tokens.get(start..start + len).unwrap_or_default().concat()
}

/// Diffs two strings token by token. Concatenating `Equal` and `Del` segments gives `a`;
/// `Equal` and `Add` gives `b`. Adjacent segments of one kind are merged; within a change,
/// deletions precede additions; in word mode, whitespace between two changes is folded into
/// them. Extremely divergent inputs (edit distance beyond an internal bound, or a changed region
/// of 100k+ UTF-16 code units in a line-anchored diff) degrade to one `Del` plus one `Add` for
/// the divergent middle, so the result is always valid and the cost stays bounded.
pub fn word_diff(a: &str, b: &str, options: WordDiffOptions) -> Vec<WordDiffSegment> {
    if a == b {
        return equal_or_empty(a);
    }
    if js::utf16_len(a) + js::utf16_len(b) < LINE_ANCHOR_THRESHOLD {
        return diff_tokens(a, b, options.tokenizer);
    }
    diff_anchored_by_lines(a, b, options.tokenizer)
}

fn equal_or_empty(a: &str) -> Vec<WordDiffSegment> {
    if a.is_empty() {
        Vec::new()
    } else {
        vec![WordDiffSegment::new(WordDiffSegmentKind::Equal, a)]
    }
}

fn append_segment(out: &mut Vec<WordDiffSegment>, kind: WordDiffSegmentKind, text: &str) {
    match out.last_mut() {
        Some(last) if last.kind == kind => last.text.push_str(text),
        _ => out.push(WordDiffSegment::new(kind, text)),
    }
}

fn diff_anchored_by_lines(a: &str, b: &str, tokenizer: Tokenizer) -> Vec<WordDiffSegment> {
    let la: Vec<&str> = a.split_inclusive('\n').collect();
    let lb: Vec<&str> = b.split_inclusive('\n').collect();
    let mut table = HashMap::new();
    let ids_a = intern(&la, &mut table);
    let ids_b = intern(&lb, &mut table);
    let runs = myers_diff(&ids_a, &ids_b, DEFAULT_MAX_EDITS);
    let mut out: Vec<WordDiffSegment> = Vec::new();
    let mut pending_a = String::new();
    let mut pending_b = String::new();
    let flush = |out: &mut Vec<WordDiffSegment>, pending_a: &mut String, pending_b: &mut String| {
        if pending_a.is_empty() && pending_b.is_empty() {
            return;
        }
        if js::utf16_len(pending_a) + js::utf16_len(pending_b) < LINE_ANCHOR_THRESHOLD {
            for seg in diff_tokens(pending_a, pending_b, tokenizer) {
                append_segment(out, seg.kind, &seg.text);
            }
        } else {
            // A region this large (typically the whole middle after the line pass hit its edit
            // bound) would take long to tokenise only to exceed the bound again; report it
            // coarsely right away.
            if !pending_a.is_empty() {
                append_segment(out, WordDiffSegmentKind::Del, pending_a);
            }
            if !pending_b.is_empty() {
                append_segment(out, WordDiffSegmentKind::Add, pending_b);
            }
        }
        pending_a.clear();
        pending_b.clear();
    };
    for run in runs {
        match run.op {
            EditOp::Equal => {
                flush(&mut out, &mut pending_a, &mut pending_b);
                append_segment(
                    &mut out,
                    WordDiffSegmentKind::Equal,
                    &join(&la, run.a_start, run.length),
                );
            }
            EditOp::Del => pending_a.push_str(&join(&la, run.a_start, run.length)),
            EditOp::Add => pending_b.push_str(&join(&lb, run.b_start, run.length)),
        }
    }
    flush(&mut out, &mut pending_a, &mut pending_b);
    out
}

/// An unchanged stretch (`equal` non-empty) or a change holding its deleted and added text.
#[derive(Debug, Default)]
struct Block {
    equal: String,
    del: String,
    add: String,
}

fn diff_tokens(a: &str, b: &str, tokenizer: Tokenizer) -> Vec<WordDiffSegment> {
    if a == b {
        return equal_or_empty(a);
    }
    let ta = tokenize(a, tokenizer);
    let tb = tokenize(b, tokenizer);
    let mut table = HashMap::new();
    let ids_a = intern(&ta, &mut table);
    let ids_b = intern(&tb, &mut table);
    let runs = myers_diff(&ids_a, &ids_b, DEFAULT_MAX_EDITS);
    // Group runs into blocks. Runs alternate between equal stretches and change regions (dels
    // then adds), so the resulting blocks alternate too.
    let mut blocks: Vec<Block> = Vec::new();
    for run in runs {
        let text = match run.op {
            EditOp::Add => join(&tb, run.b_start, run.length),
            EditOp::Equal | EditOp::Del => join(&ta, run.a_start, run.length),
        };
        match (run.op, blocks.last_mut()) {
            (EditOp::Equal, _) => blocks.push(Block {
                equal: text,
                ..Block::default()
            }),
            (EditOp::Del, Some(last)) if last.equal.is_empty() => last.del.push_str(&text),
            (EditOp::Add, Some(last)) if last.equal.is_empty() => last.add.push_str(&text),
            (EditOp::Del, _) => blocks.push(Block {
                del: text,
                ..Block::default()
            }),
            (EditOp::Add, _) => blocks.push(Block {
                add: text,
                ..Block::default()
            }),
        }
    }
    // Semantic cleanup (word mode): whitespace-only unchanged text between two changes is
    // folded into the change, so `del "b" add "x" eq " " del "c" add "y"` reads as one
    // replacement rather than a fragmented diff.
    let mut merged: Vec<Block> = Vec::new();
    let mut iter = blocks.into_iter().peekable();
    while let Some(block) = iter.next() {
        let prev_is_change = merged.last().is_some_and(|p| p.equal.is_empty());
        let next_is_change = iter.peek().is_some_and(|n| n.equal.is_empty());
        if tokenizer == Tokenizer::Word
            && !block.equal.is_empty()
            && js::trim(&block.equal).is_empty()
            && prev_is_change
            && next_is_change
            && let (Some(prev), Some(next)) = (merged.last_mut(), iter.next())
        {
            prev.del.push_str(&block.equal);
            prev.del.push_str(&next.del);
            prev.add.push_str(&block.equal);
            prev.add.push_str(&next.add);
        } else {
            merged.push(block);
        }
    }
    let mut out = Vec::new();
    for block in merged {
        if !block.equal.is_empty() {
            out.push(WordDiffSegment::new(
                WordDiffSegmentKind::Equal,
                block.equal,
            ));
        }
        if !block.del.is_empty() {
            out.push(WordDiffSegment::new(WordDiffSegmentKind::Del, block.del));
        }
        if !block.add.is_empty() {
            out.push(WordDiffSegment::new(WordDiffSegmentKind::Add, block.add));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn eq(t: &str) -> WordDiffSegment {
        WordDiffSegment::new(WordDiffSegmentKind::Equal, t)
    }

    fn add(t: &str) -> WordDiffSegment {
        WordDiffSegment::new(WordDiffSegmentKind::Add, t)
    }

    fn del(t: &str) -> WordDiffSegment {
        WordDiffSegment::new(WordDiffSegmentKind::Del, t)
    }

    fn wd(a: &str, b: &str) -> Vec<WordDiffSegment> {
        word_diff(a, b, WordDiffOptions::default())
    }

    fn wdc(a: &str, b: &str) -> Vec<WordDiffSegment> {
        word_diff(a, b, WordDiffOptions::CHAR)
    }

    fn side(segs: &[WordDiffSegment], skip: WordDiffSegmentKind) -> String {
        segs.iter()
            .filter(|s| s.kind != skip)
            .map(|s| s.text.as_str())
            .collect()
    }

    /// Asserts that the segments reassemble both inputs and returns them.
    fn reassemble(a: &str, b: &str) -> Vec<WordDiffSegment> {
        let segs = wd(a, b);
        assert!(side(&segs, WordDiffSegmentKind::Add) == a, "old side");
        assert!(side(&segs, WordDiffSegmentKind::Del) == b, "new side");
        segs
    }

    fn count(segs: &[WordDiffSegment], kind: WordDiffSegmentKind) -> usize {
        segs.iter().filter(|s| s.kind == kind).count()
    }

    #[test]
    fn returns_nothing_for_two_empty_strings_and_one_equal_segment_for_identical_text() {
        assert_eq!(wd("", ""), []);
        assert_eq!(wd("same text", "same text"), [eq("same text")]);
    }

    #[test]
    fn replaces_one_word() {
        assert_eq!(
            wd("the quick fox", "the slow fox"),
            [eq("the "), del("quick"), add("slow"), eq(" fox")]
        );
    }

    #[test]
    fn handles_pure_insertion_and_pure_deletion() {
        assert_eq!(wd("a c", "a b c"), [eq("a "), add("b "), eq("c")]);
        assert_eq!(wd("a b c", "a c"), [eq("a "), del("b "), eq("c")]);
        assert_eq!(wd("", "new"), [add("new")]);
        assert_eq!(wd("old", ""), [del("old")]);
    }

    #[test]
    fn treats_punctuation_as_separate_tokens() {
        assert_eq!(
            wd("foo(bar)", "foo(baz)"),
            [eq("foo("), del("bar"), add("baz"), eq(")")]
        );
    }

    #[test]
    fn treats_identifiers_with_underscores_and_digits_as_one_word() {
        assert_eq!(
            wd("my_var1 = 2", "my_var2 = 2"),
            [del("my_var1"), add("my_var2"), eq(" = 2")]
        );
    }

    #[test]
    fn keeps_combining_marks_and_non_latin_letters_inside_words() {
        assert_eq!(
            wd("héllo wörld", "héllo wörlds"),
            [eq("héllo "), del("wörld"), add("wörlds")]
        );
        assert_eq!(
            wd("привет мир", "привет всем"),
            [eq("привет "), del("мир"), add("всем")]
        );
        // Decomposed marks (\p{M}) stay inside the word too.
        assert_eq!(
            wd("he\u{301}llo x", "he\u{301}llo y"),
            [eq("he\u{301}llo "), del("x"), add("y")]
        );
    }

    #[test]
    fn diffs_by_character_with_the_char_tokenizer() {
        assert_eq!(
            wdc("kitten", "sitting"),
            [
                del("k"),
                add("s"),
                eq("itt"),
                del("e"),
                add("i"),
                eq("n"),
                add("g")
            ]
        );
        assert_eq!(wdc("abc", "abd"), [eq("ab"), del("c"), add("d")]);
    }

    #[test]
    fn does_not_fold_whitespace_between_changes_in_char_mode() {
        assert_eq!(
            wdc("a b", "x y"),
            [del("a"), add("x"), eq(" "), del("b"), add("y")]
        );
        assert_eq!(wd("a b", "x y"), [del("a b"), add("x y")]);
    }

    #[test]
    fn never_splits_astral_characters() {
        assert_eq!(
            wdc("a😀b", "a😁b"),
            [eq("a"), del("😀"), add("😁"), eq("b")]
        );
    }

    #[test]
    fn preserves_crlf_and_tabs_verbatim() {
        reassemble("one\r\n\ttwo", "one\r\n\tthree");
    }

    #[test]
    fn places_deletions_before_additions_within_a_change_and_merges_adjacent_segments() {
        assert_eq!(
            wd("a b c d", "a x y d"),
            [eq("a "), del("b c"), add("x y"), eq(" d")]
        );
    }

    #[test]
    fn is_minimal_for_the_classic_myers_example_d_5() {
        // From "An O(ND) Difference Algorithm and Its Variations" (Myers, 1986).
        let segs = wdc("abcabba", "cbabac");
        assert_eq!(
            segs,
            [
                del("ab"),
                eq("c"),
                add("b"),
                eq("ab"),
                del("b"),
                eq("a"),
                add("c")
            ]
        );
        let edits: usize = segs
            .iter()
            .filter(|s| s.kind != WordDiffSegmentKind::Equal)
            .map(|s| s.text.len())
            .sum();
        assert_eq!(edits, 5);
    }

    #[test]
    fn handles_completely_different_inputs() {
        assert_eq!(wdc("abc", "xyz"), [del("abc"), add("xyz")]);
    }

    #[test]
    fn degrades_gracefully_but_stays_correct_when_the_edit_distance_is_enormous() {
        let a: Vec<String> = (0..6000).map(|i| format!("a{i}")).collect();
        let b: Vec<String> = (0..6000).map(|i| format!("b{i}")).collect();
        reassemble(&a.join(" "), &b.join(" "));
    }

    #[test]
    fn diffs_large_files_with_a_few_scattered_edits_correctly() {
        let lines: Vec<String> = (0..5000).map(|i| format!("line {i} value")).collect();
        let mut edited = lines.clone();
        for i in [3, 1000, 2500, 4999] {
            edited[i] = format!("changed {i}");
        }
        let segs = reassemble(&lines.join("\n"), &edited.join("\n"));
        assert!(count(&segs, WordDiffSegmentKind::Del) <= 8);
        assert!(count(&segs, WordDiffSegmentKind::Equal) <= 9);
    }

    fn make(n: usize) -> Vec<String> {
        (0..n)
            .map(|i| format!("row {i}: alpha beta gamma"))
            .collect()
    }

    #[test]
    fn produces_word_level_changes_inside_changed_lines() {
        let rows = make(8000);
        let mut edited = rows.clone();
        edited[4000] = "row 4000: alpha DELTA gamma".to_owned();
        let segs = reassemble(&rows.join("\n"), &edited.join("\n"));
        let dels: Vec<_> = segs
            .iter()
            .filter(|s| s.kind == WordDiffSegmentKind::Del)
            .collect();
        let adds: Vec<_> = segs
            .iter()
            .filter(|s| s.kind == WordDiffSegmentKind::Add)
            .collect();
        assert_eq!(dels, [&del("beta")]);
        assert_eq!(adds, [&add("DELTA")]);
    }

    #[test]
    fn handles_inserted_and_removed_lines_crlf_and_a_missing_final_newline() {
        let rows: Vec<String> = make(8000).into_iter().map(|r| r + "\r\n").collect();
        let mut edited: Vec<String> = rows[..100].to_vec();
        edited.push("inserted line\r\n".to_owned());
        edited.extend_from_slice(&rows[100..7000]);
        edited.extend_from_slice(&rows[7001..]);
        let last = edited.len() - 1;
        edited[last] = edited[last].replacen("\r\n", "", 1);
        let segs = reassemble(&rows.concat(), &edited.concat());
        assert!(
            segs.iter()
                .any(|s| s.kind == WordDiffSegmentKind::Add && s.text.contains("inserted line"))
        );
    }

    #[test]
    fn handles_one_side_empty_and_no_newlines_at_all() {
        reassemble("", &make(8000).join("\n"));
        reassemble(&make(8000).join("\n"), "");
        reassemble(&"x".repeat(60_000), &"y".repeat(60_000));
    }

    #[test]
    fn reports_a_changed_region_of_100k_plus_characters_coarsely_instead_of_tokenising_it() {
        // Every fifth line touched: the line pass exceeds its edit bound, so the whole middle is
        // one region.
        let rows = make(8000);
        let edited: Vec<String> = rows
            .iter()
            .enumerate()
            .map(|(i, r)| {
                if i % 5 == 0 {
                    format!("{r} touched")
                } else {
                    r.clone()
                }
            })
            .collect();
        let segs = reassemble(&rows.join("\n"), &edited.join("\n"));
        let kinds: Vec<_> = segs.iter().map(|s| s.kind).collect();
        assert_eq!(
            kinds,
            [
                WordDiffSegmentKind::Del,
                WordDiffSegmentKind::Add,
                WordDiffSegmentKind::Equal
            ]
        );
    }

    #[test]
    fn tokenizes_like_the_ts_regex() {
        assert_eq!(
            word_tokens("ab_1 \t(é)\u{3000}x"),
            ["ab_1", " \t", "(", "é", ")", "\u{3000}", "x"]
        );
        assert_eq!(char_tokens("a😀"), ["a", "😀"]);
    }

    // Properties (word-diff.prop.test.ts).

    fn alphabet() -> impl Strategy<Value = String> {
        prop::collection::vec(
            prop::sample::select(vec![
                "a", "b", "c", " ", "\n", "\r", "_", "(", ")", "é", "😀", "1",
            ]),
            0..20,
        )
        .prop_map(|parts| parts.concat())
    }

    fn tokenizer() -> impl Strategy<Value = Tokenizer> {
        prop::sample::select(vec![Tokenizer::Word, Tokenizer::Char])
    }

    fn abc(max: usize) -> impl Strategy<Value = String> {
        prop::collection::vec(prop::sample::select(vec!['a', 'b', 'c']), 0..=max)
            .prop_map(|cs| cs.into_iter().collect())
    }

    fn lcs(x: &[char], y: &[char]) -> usize {
        let mut row = vec![0_usize; y.len() + 1];
        for cx in x {
            let mut diag = 0;
            for j in 1..=y.len() {
                let up = row[j];
                row[j] = if *cx == y[j - 1] {
                    diag + 1
                } else {
                    up.max(row[j - 1])
                };
                diag = up;
            }
        }
        row[y.len()]
    }

    fn total(segs: &[WordDiffSegment], kind: WordDiffSegmentKind) -> i64 {
        segs.iter()
            .filter(|s| s.kind == kind)
            .map(|s| i64::try_from(js::utf16_len(&s.text)).unwrap())
            .sum()
    }

    fn len16(s: &str) -> i64 {
        i64::try_from(js::utf16_len(s)).unwrap()
    }

    proptest! {
        #[test]
        fn segments_reassemble_both_inputs_exactly(a in alphabet(), b in alphabet(), t in tokenizer()) {
            let segs = word_diff(&a, &b, WordDiffOptions { tokenizer: t });
            prop_assert_eq!(side(&segs, WordDiffSegmentKind::Add), a);
            prop_assert_eq!(side(&segs, WordDiffSegmentKind::Del), b);
        }

        #[test]
        fn word_diff_a_a_has_only_equal_segments(a in any::<String>(), t in tokenizer()) {
            let segs = word_diff(&a, &a, WordDiffOptions { tokenizer: t });
            prop_assert!(segs.iter().all(|s| s.kind == WordDiffSegmentKind::Equal));
        }

        #[test]
        fn never_emits_empty_or_adjacent_same_kind_segments(a in alphabet(), b in alphabet()) {
            let segs = wd(&a, &b);
            for (i, s) in segs.iter().enumerate() {
                prop_assert!(!s.text.is_empty());
                if i > 0 {
                    prop_assert_ne!(segs[i - 1].kind, s.kind);
                }
            }
        }

        #[test]
        fn char_diff_is_minimal_edit_size_equals_a_plus_b_minus_2_lcs(a in abc(30), b in abc(30)) {
            let segs = wdc(&a, &b);
            let equal: usize = segs
                .iter()
                .filter(|s| s.kind == WordDiffSegmentKind::Equal)
                .map(|s| s.text.chars().count())
                .sum();
            let ac: Vec<char> = a.chars().collect();
            let bc: Vec<char> = b.chars().collect();
            prop_assert_eq!(equal, lcs(&ac, &bc));
        }

        #[test]
        fn is_symmetric_swapping_inputs_swaps_add_and_del_lengths(a in alphabet(), b in alphabet()) {
            let ab = wd(&a, &b);
            let ba = wd(&b, &a);
            prop_assert_eq!(
                total(&ab, WordDiffSegmentKind::Add) - total(&ab, WordDiffSegmentKind::Del),
                len16(&b) - len16(&a)
            );
            prop_assert_eq!(
                total(&ba, WordDiffSegmentKind::Add) - total(&ba, WordDiffSegmentKind::Del),
                len16(&a) - len16(&b)
            );
        }
    }

    #[derive(Debug, Clone, Copy)]
    enum LineEdit {
        Edit,
        Drop,
        Dup,
    }

    // Every line carries a fixed tail so that 1200 lines per side exceed the 100k threshold
    // above which word_diff aligns by lines first; the property asserts that so the test cannot
    // silently fall back to the plain path.
    fn line() -> impl Strategy<Value = String> {
        prop::collection::vec(prop::sample::select(vec!["a", "b", " ", "_", "é"]), 0..=12).prop_map(
            |parts| {
                format!(
                    "{} the quick brown fox jumps over the lazy dog",
                    parts.concat()
                )
            },
        )
    }

    proptest! {
        #![proptest_config(ProptestConfig { max_shrink_iters: 64, ..ProptestConfig::default() })]

        #[test]
        fn reassembles_both_inputs_for_large_multi_line_inputs(
            lines in prop::collection::vec(line(), 1200..=1300),
            edits in prop::collection::vec(
                (
                    0..1200_usize,
                    prop::sample::select(vec![LineEdit::Edit, LineEdit::Drop, LineEdit::Dup]),
                    line(),
                ),
                0..=30,
            ),
        ) {
            let mut out = lines.clone();
            for (i, op, text) in edits {
                // JS `splice`/assignment beyond the end act on the end of the array.
                match op {
                    LineEdit::Edit => {
                        if i < out.len() {
                            out[i] = text;
                        } else {
                            out.resize(i, String::new());
                            out.push(text);
                        }
                    }
                    LineEdit::Drop => {
                        if i < out.len() {
                            out.remove(i);
                        }
                    }
                    LineEdit::Dup => out.insert(i.min(out.len()), text),
                }
            }
            let a = lines.join("\n");
            let b = out.join("\n");
            prop_assert!(js::utf16_len(&a) + js::utf16_len(&b) >= 100_000);
            let segs = wd(&a, &b);
            prop_assert!(side(&segs, WordDiffSegmentKind::Add) == a);
            prop_assert!(side(&segs, WordDiffSegmentKind::Del) == b);
            if a == b {
                prop_assert!(segs.iter().all(|s| s.kind == WordDiffSegmentKind::Equal));
            }
        }
    }
}
