//! Pairs deleted and added lines inside a change block and word-diffs each pair. Port of
//! `text/intraline.ts`.

use serde::Serialize;

use super::word_diff::{WordDiffOptions, WordDiffSegment, WordDiffSegmentKind, word_diff};
use crate::js;
use crate::model::{DiffLine, DiffLineKind};

/// A deleted line paired with an added line, with the word diff between them.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IntralinePair {
    /// Index of the deleted line in the input slice.
    pub del_index: usize,
    /// Index of the added line in the input slice.
    pub add_index: usize,
    /// Word diff from the deleted text to the added text.
    pub segments: Vec<WordDiffSegment>,
    /// Share (0..=1) of the combined text that is unchanged; callers may skip low-similarity
    /// pairs. Lengths are counted in UTF-16 code units, as in TypeScript.
    pub similarity: f64,
}

#[expect(
    clippy::cast_precision_loss,
    reason = "line lengths are far below 2^52, where f64 stops being exact"
)]
fn similarity_of(segments: &[WordDiffSegment]) -> f64 {
    let mut equal = 0_usize;
    let mut total = 0_usize;
    for s in segments {
        let len = js::utf16_len(&s.text);
        if s.kind == WordDiffSegmentKind::Equal {
            total += len * 2;
            equal += len * 2;
        } else {
            total += len;
        }
    }
    if total == 0 {
        1.0
    } else {
        equal as f64 / total as f64
    }
}

fn kind_at(lines: &[DiffLine], i: usize) -> Option<DiffLineKind> {
    lines.get(i).map(|l| l.kind)
}

/// For every maximal run of `Del` lines immediately followed by a run of `Add` lines, pairs the
/// i-th deletion with the i-th addition (surplus lines stay unpaired). Context lines and
/// add-before-del orderings end a block.
pub fn intraline_diff(lines: &[DiffLine]) -> Vec<IntralinePair> {
    let mut pairs = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        if kind_at(lines, i) != Some(DiffLineKind::Del) {
            i += 1;
            continue;
        }
        let del_start = i;
        while kind_at(lines, i) == Some(DiffLineKind::Del) {
            i += 1;
        }
        let add_start = i;
        while kind_at(lines, i) == Some(DiffLineKind::Add) {
            i += 1;
        }
        let count = (add_start - del_start).min(i - add_start);
        for j in 0..count {
            let (Some(del), Some(add)) = (lines.get(del_start + j), lines.get(add_start + j))
            else {
                continue;
            };
            let segments = word_diff(&del.text, &add.text, WordDiffOptions::default());
            let similarity = similarity_of(&segments);
            pairs.push(IntralinePair {
                del_index: del_start + j,
                add_index: add_start + j,
                segments,
                similarity,
            });
        }
    }
    pairs
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(t: &str) -> DiffLine {
        DiffLine::new(DiffLineKind::Context, t)
    }

    fn add(t: &str) -> DiffLine {
        DiffLine::new(DiffLineKind::Add, t)
    }

    fn del(t: &str) -> DiffLine {
        DiffLine::new(DiffLineKind::Del, t)
    }

    fn indexes(pairs: &[IntralinePair]) -> Vec<(usize, usize)> {
        pairs.iter().map(|p| (p.del_index, p.add_index)).collect()
    }

    #[test]
    fn returns_nothing_without_changes() {
        assert_eq!(intraline_diff(&[]).len(), 0);
        assert_eq!(intraline_diff(&[ctx("a"), ctx("b")]).len(), 0);
    }

    #[test]
    fn pairs_a_single_del_with_the_following_add() {
        let pairs = intraline_diff(&[ctx("x"), del("let a = 1;"), add("let a = 2;"), ctx("y")]);
        assert_eq!(indexes(&pairs), [(1, 2)]);
        let seg = |kind, text: &str| WordDiffSegment::new(kind, text);
        assert_eq!(
            pairs[0].segments,
            [
                seg(WordDiffSegmentKind::Equal, "let a = "),
                seg(WordDiffSegmentKind::Del, "1"),
                seg(WordDiffSegmentKind::Add, "2"),
                seg(WordDiffSegmentKind::Equal, ";"),
            ]
        );
    }

    #[test]
    fn pairs_the_i_th_del_with_the_i_th_add_and_leaves_surplus_lines_unpaired() {
        let lines = [del("one"), del("two"), del("three"), add("uno"), add("dos")];
        assert_eq!(indexes(&intraline_diff(&lines)), [(0, 3), (1, 4)]);
        let more = [del("one"), add("uno"), add("dos")];
        assert_eq!(indexes(&intraline_diff(&more)), [(0, 1)]);
    }

    #[test]
    fn does_not_pair_adds_that_precede_dels_pure_adds_pure_dels_or_runs_split_by_context() {
        assert_eq!(intraline_diff(&[add("a"), del("b")]).len(), 0);
        assert_eq!(intraline_diff(&[add("a"), add("b")]).len(), 0);
        assert_eq!(intraline_diff(&[del("a"), del("b")]).len(), 0);
        assert_eq!(intraline_diff(&[del("a"), ctx("c"), add("b")]).len(), 0);
    }

    #[test]
    fn handles_multiple_blocks_independently() {
        let lines = [del("a1"), add("a2"), ctx("m"), del("b1"), add("b2")];
        assert_eq!(indexes(&intraline_diff(&lines)), [(0, 1), (3, 4)]);
    }

    #[test]
    fn reports_similarity_between_0_and_1() {
        let pairs = intraline_diff(&[
            del("abc def"),
            add("abc deg"),
            ctx("-"),
            del("aaaa"),
            add("zzzz"),
            ctx("-"),
            del(""),
            add(""),
        ]);
        assert!(pairs[0].similarity > 0.5);
        assert_eq!(pairs[1].similarity, 0.0);
        assert_eq!(pairs[2].similarity, 1.0);
    }

    #[test]
    fn accepts_full_diff_line_records_with_line_numbers_and_the_no_newline_marker() {
        let line = DiffLine {
            old_no: Some(1),
            no_newline: Some(true),
            ..del("a")
        };
        let other = DiffLine {
            new_no: Some(1),
            ..add("b")
        };
        assert_eq!(intraline_diff(&[line, other]).len(), 1);
    }

    #[test]
    fn serialises_with_camel_case_keys() {
        let pairs = intraline_diff(&[del("a"), add("a")]);
        assert_eq!(
            serde_json::to_value(&pairs).unwrap(),
            serde_json::json!([{
                "delIndex": 0,
                "addIndex": 1,
                "segments": [{ "kind": "equal", "text": "a" }],
                "similarity": 1.0
            }])
        );
    }
}
