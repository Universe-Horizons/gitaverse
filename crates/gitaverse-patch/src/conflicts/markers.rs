//! Marker-line recognition, following git's own rules (`rerere.c` `is_cmarker`, xdiff output):
//! a marker is exactly `size` copies of its character at the start of a line, followed by the end
//! of the line or by whitespace and a label. `<` and `>` take a space before the label; `|` and
//! `=` also accept a tab. A longer or shorter run (a nested virtual-base conflict uses size + 2)
//! or a run followed by any other character is ordinary content. Port of `conflicts/markers.ts`.

/// Default marker length (git's `DEFAULT_CONFLICT_MARKER_SIZE`).
pub const DEFAULT_MARKER_SIZE: usize = 7;
/// Largest accepted marker length; git has no limit, this only bounds hostile input.
pub const MAX_MARKER_SIZE: usize = 64;

/// The kind of a marker line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MarkerKind {
    Open,
    Base,
    Separator,
    Close,
}

impl MarkerKind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Base => "base",
            Self::Separator => "separator",
            Self::Close => "close",
        }
    }
}

/// A recognised marker line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct MarkerMatch<'a> {
    pub(crate) kind: MarkerKind,
    /// Text after the marker and its whitespace; `None` for a bare marker.
    pub(crate) label: Option<&'a str>,
}

/// A line of `text`: `start..content_end` without its line ending, `start..end` with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LineSpan {
    pub(crate) start: usize,
    pub(crate) content_end: usize,
    pub(crate) end: usize,
}

/// The lines of `text` (split on LF; a CR directly before the LF belongs to the line ending). A
/// final line without LF is yielded when non-empty. Offsets are byte offsets.
pub(crate) fn line_spans(text: &str) -> impl Iterator<Item = LineSpan> + '_ {
    let bytes = text.as_bytes();
    let mut start = 0;
    std::iter::from_fn(move || {
        if start >= bytes.len() {
            return None;
        }
        let span = match bytes
            .get(start..)
            .and_then(|rest| memchr::memchr(b'\n', rest))
        {
            None => LineSpan {
                start,
                content_end: bytes.len(),
                end: bytes.len(),
            },
            Some(offset) => {
                let lf = start + offset;
                let content_end = if lf > start && bytes.get(lf - 1) == Some(&b'\r') {
                    lf - 1
                } else {
                    lf
                };
                LineSpan {
                    start,
                    content_end,
                    end: lf + 1,
                }
            }
        };
        start = span.end;
        Some(span)
    })
}

/// Classifies the line `text[start..content_end]` as a marker of exactly `size` characters.
pub(crate) fn match_marker(
    text: &str,
    start: usize,
    content_end: usize,
    size: usize,
) -> Option<MarkerMatch<'_>> {
    let line = text.as_bytes().get(start..content_end)?;
    let (&ch, _) = line.split_first()?;
    let kind = match ch {
        b'<' => MarkerKind::Open,
        b'|' => MarkerKind::Base,
        b'=' => MarkerKind::Separator,
        b'>' => MarkerKind::Close,
        _ => return None,
    };
    let run = line.get(..size)?;
    if run.iter().any(|&b| b != ch) {
        return None;
    }
    let Some(&sep) = line.get(size) else {
        return Some(MarkerMatch { kind, label: None });
    };
    let labelled =
        sep == b' ' || (sep == b'\t' && matches!(kind, MarkerKind::Base | MarkerKind::Separator));
    if !labelled {
        return None;
    }
    // The marker and its separator are ASCII, so `start + size + 1` is a char boundary.
    let label = text.get(start + size + 1..content_end)?;
    Some(MarkerMatch {
        kind,
        label: Some(label),
    })
}

/// True when `text` still contains an open (`<<<<<<<`) or close (`>>>>>>>`) conflict marker
/// line of exactly `marker_size` characters, recognised as the parser does. An invalid size
/// (outside 1..=64) falls back to [`DEFAULT_MARKER_SIZE`]. Lone `=======` and `|||||||` lines are
/// not reported: they are common in ordinary content (reStructuredText underlines, ASCII tables)
/// and git never leaves them without an open marker. Runs of other lengths are content (nested
/// virtual-base markers use the size + 2; check them with that size).
pub fn has_markers(text: &str, marker_size: usize) -> bool {
    let size = if (1..=MAX_MARKER_SIZE).contains(&marker_size) {
        marker_size
    } else {
        DEFAULT_MARKER_SIZE
    };
    line_spans(text).any(|span| {
        match_marker(text, span.start, span.content_end, size)
            .is_some_and(|m| matches!(m.kind, MarkerKind::Open | MarkerKind::Close))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conflicts::fixtures::{Region, region};

    #[test]
    fn finds_open_and_close_markers_git_leaves_behind() {
        let r = region(&Region {
            ours: &["a"],
            theirs: &["b"],
            ..Region::default()
        });
        assert!(has_markers(&r, DEFAULT_MARKER_SIZE));
        assert!(has_markers("x\n<<<<<<< HEAD\n", 7));
        assert!(has_markers("x\n>>>>>>> feature", 7));
        assert!(has_markers("<<<<<<<\r\n", 7));
        assert!(has_markers(">>>>>>>", 7));
    }

    #[test]
    fn ignores_separators_base_markers_other_lengths_and_look_alikes() {
        for t in [
            "",
            "plain\n",
            "Title\n=======\n",
            "|||||||\n",
            "<<<<<<<< eight\n",
            "<<<<<< six\n",
            "<<<<<<<x\n",
            " <<<<<<< indented\n",
            "<<<<<<<\tHEAD\n",
            "a <<<<<<< b\n",
        ] {
            assert!(!has_markers(t, 7), "{t:?}");
        }
    }

    #[test]
    fn uses_the_given_marker_size() {
        assert!(has_markers("<<<<<<<<< nested\n", 9));
        assert!(!has_markers("<<<<<<< HEAD\n", 9));
        assert!(has_markers("<< x\n", 2));
    }

    #[test]
    fn falls_back_to_the_default_size_for_an_invalid_size() {
        // The TS rows -3, 2.5 and NaN cannot be expressed as `usize`.
        for size in [0, 65] {
            assert!(has_markers("<<<<<<< HEAD\n", size));
            assert!(!has_markers("<< x\n", size));
        }
    }

    #[test]
    fn splits_on_lf_keeps_cr_in_the_line_ending_and_yields_a_last_line_without_lf() {
        let t = "a\r\nb\n\nc\rd";
        let got: Vec<(&str, &str)> = line_spans(t)
            .map(|s| (&t[s.start..s.content_end], &t[s.start..s.end]))
            .collect();
        assert_eq!(
            got,
            [("a", "a\r\n"), ("b", "b\n"), ("", "\n"), ("c\rd", "c\rd")]
        );
        assert_eq!(line_spans("").count(), 0);
        assert_eq!(
            line_spans("\r\n").collect::<Vec<_>>(),
            [LineSpan {
                start: 0,
                content_end: 0,
                end: 2
            }]
        );
    }

    fn m(line: &str) -> Option<MarkerMatch<'_>> {
        match_marker(line, 0, line.len(), 7)
    }

    #[test]
    fn classifies_the_four_markers_with_and_without_labels() {
        assert_eq!(
            m("<<<<<<< HEAD"),
            Some(MarkerMatch {
                kind: MarkerKind::Open,
                label: Some("HEAD")
            })
        );
        assert_eq!(
            m("|||||||"),
            Some(MarkerMatch {
                kind: MarkerKind::Base,
                label: None
            })
        );
        assert_eq!(
            m("======="),
            Some(MarkerMatch {
                kind: MarkerKind::Separator,
                label: None
            })
        );
        assert_eq!(
            m(">>>>>>> a b"),
            Some(MarkerMatch {
                kind: MarkerKind::Close,
                label: Some("a b")
            })
        );
        assert_eq!(
            m("|||||||\tx"),
            Some(MarkerMatch {
                kind: MarkerKind::Base,
                label: Some("x")
            })
        );
    }

    #[test]
    fn rejects_other_characters_short_lines_and_broken_runs() {
        assert_eq!(m("+++++++"), None);
        assert_eq!(m("<<<"), None);
        assert_eq!(m("<<<=<<< x"), None);
        assert_eq!(m(">>>>>>>\tx"), None);
    }
}
