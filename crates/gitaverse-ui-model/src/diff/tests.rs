//! `apps/desktop/src/model/model.test.ts`, `describe('diff view-models')`.

use super::*;

fn line(kind: LineKind, old: Option<u32>, new: Option<u32>, text: &str) -> DiffLine {
    DiffLine {
        kind,
        old,
        new,
        text: text.to_owned(),
    }
}

fn lines() -> Vec<DiffLine> {
    vec![
        line(LineKind::Context, Some(1), Some(1), "ctx"),
        line(LineKind::Del, Some(2), None, "threshold: 0.2,"),
        line(LineKind::Add, None, Some(2), "threshold: 0.35,"),
        line(LineKind::Add, None, Some(3), "boostRecent: true,"),
        line(LineKind::Context, Some(3), Some(4), "end"),
    ]
}

#[test]
fn pairs_deletions_with_following_additions_for_word_highlights() {
    let hl = word_highlights(&lines());
    assert_eq!(hl.get(&1), Some(&(13, 14)));
    assert_eq!(hl.get(&2), Some(&(13, 15)));
    assert!(!hl.contains_key(&3));
    assert!(!hl.contains_key(&0));
}

#[test]
fn builds_segments_with_the_highlight_colour_for_the_line_kind() {
    let lines = lines();
    let add = line_segments(&lines[2], Some((13, 15)));
    assert_eq!(
        add.iter()
            .find(|s| s.bg == "var(--addHl)")
            .map(|s| s.t.as_str()),
        Some("35")
    );
    let del = line_segments(&lines[1], Some((13, 14)));
    assert_eq!(
        del.iter()
            .find(|s| s.bg == "var(--delHl)")
            .map(|s| s.t.as_str()),
        Some("2")
    );
    assert_eq!(css_var_name("var(--addHl)"), Some("addHl"));
    assert_eq!(css_var_name("transparent"), None);
}

#[test]
fn builds_split_rows() {
    let row = |left, right| SplitRow { left, right };
    assert_eq!(
        split_rows(&lines()),
        [
            row(Some(0), Some(0)),
            row(Some(1), Some(2)),
            row(None, Some(3)),
            row(Some(4), Some(4)),
        ]
    );
    assert_eq!(
        split_rows(&[line(LineKind::Del, Some(1), None, "x")]),
        [row(Some(0), None)]
    );
}
