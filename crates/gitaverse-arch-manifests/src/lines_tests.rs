use super::*;

#[test]
fn offsets_map_to_one_based_lines() {
    let text = "ab\ncd\n\nef";
    let index = LineIndex::new(text);
    assert_eq!(index.line_of(0), 1);
    assert_eq!(index.line_of(2), 1);
    assert_eq!(index.line_of(3), 2);
    assert_eq!(index.line_of(6), 3);
    assert_eq!(index.line_of(7), 4);
    assert_eq!(index.line_of(999), 4);
}

#[test]
fn spans_count_lines_inclusively() {
    assert_eq!(span(3, 5), Some(LineSpan { start: 3, lines: 3 }));
    assert_eq!(span(3, 1), Some(LineSpan { start: 3, lines: 1 }));
    assert_eq!(span(0, 4), None);
}

#[test]
fn the_last_line_with_text() {
    assert_eq!(last_line(""), 1);
    assert_eq!(last_line("a\nb\n"), 2);
    assert_eq!(last_line("a\nb"), 2);
}
