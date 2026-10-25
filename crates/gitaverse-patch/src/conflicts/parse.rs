//! Conflict-marker parsing. Port of `conflicts/parse.ts`.

use gitaverse_domain::detect_eol;
use gitaverse_kernel::{AppError, ErrorCode, Result};

use super::markers::{DEFAULT_MARKER_SIZE, MAX_MARKER_SIZE, MarkerKind, line_spans, match_marker};
use super::types::{
    ConflictChunk, ConflictFile, ConflictLabels, ConflictMarkers, ConflictSegment, ConflictStyle,
    ContextSegment, ParseConflictsOptions,
};
use crate::errors::{make_error, num, text as text_param};

/// The section of a region being read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Ours,
    Base,
    Theirs,
}

/// Offsets and labels of the region being read.
struct OpenRegion<'a> {
    state: State,
    start_line: usize,
    open_start: usize,
    ours_start: usize,
    ours_end: usize,
    /// `(marker start, base start, base end)` once a base marker was read.
    base: Option<(usize, usize, usize)>,
    base_label: Option<&'a str>,
    sep_start: usize,
    theirs_start: usize,
    open_label: Option<&'a str>,
}

fn marker_error(kind: MarkerKind, line: usize, start_line: usize) -> AppError {
    make_error(
        ErrorCode::ParseError,
        "conflicts.parse.unexpectedMarker",
        "Unexpected conflict marker {marker} on line {line} in the region opened on line {start}.",
        vec![
            text_param("marker", kind.as_str()),
            num("line", line + 1),
            num("start", start_line + 1),
        ],
    )
}

fn slice(text: &str, from: usize, to: usize) -> String {
    // Offsets are line boundaries (after an LF or at a marker start), so always char boundaries.
    text.get(from..to).unwrap_or_default().to_owned()
}

/// Parses text that may contain git conflict regions into a [`ConflictFile`].
///
/// Grammar (per region, markers of exactly `marker_size` characters):
/// `<<<<<<< [ours]` ours-lines [`||||||| [base]` base-lines] `=======` theirs-lines
/// `>>>>>>> [theirs]`. Outside a region only an open marker is significant; stray `|`, `=` and
/// `>` runs are content, as in git's rerere. Inside a region a marker that cannot start the next
/// section is content when only one marker kind may follow (a `|||||||` line in the base, a
/// `|||||||` or `=======` line in theirs: reStructuredText underlines, tables), and an error
/// otherwise (a nested open marker, a close marker before the separator). A side line that is
/// exactly the next expected marker (an ours or base line `=======`) cannot be told apart from
/// it; git's own rerere has the same limit.
///
/// `style` selects the dialect: `Merge` treats `|||||||` lines as content; `Diff3` and `Zdiff3`
/// require a base section in every region; `None` makes a base section optional per region and
/// the file's style is `Diff3` when any region has one, else `Merge`.
///
/// Linear in the size of the text. The parse is lossless:
/// `render_conflicts(&parse_conflicts(t, ..)?) == t`.
///
/// # Errors
///
/// `ParseError` for an unterminated region, a nested open marker, a close marker before the
/// separator, or (diff3/zdiff3) a region without a base section; `InvalidArgument` for a
/// `marker_size` outside 1..=64. Error details carry line numbers only, never file content.
pub fn parse_conflicts(
    text: &str,
    style: Option<ConflictStyle>,
    opts: ParseConflictsOptions,
) -> Result<ConflictFile> {
    let size = opts.marker_size.unwrap_or(DEFAULT_MARKER_SIZE);
    if !(1..=MAX_MARKER_SIZE).contains(&size) {
        return Err(make_error(
            ErrorCode::InvalidArgument,
            "conflicts.parse.markerSize",
            "The conflict marker size must be an integer from 1 to {max}.",
            vec![num("max", MAX_MARKER_SIZE)],
        ));
    }
    let allow_base = style != Some(ConflictStyle::Merge);
    let require_base = style.filter(|s| matches!(s, ConflictStyle::Diff3 | ConflictStyle::Zdiff3));

    let mut segments: Vec<ConflictSegment> = Vec::new();
    let mut chunk_at: Vec<usize> = Vec::new();
    let mut context_start = 0;
    let mut context_line = 0;
    let mut region: Option<OpenRegion<'_>> = None;
    let mut any_base = false;

    let flush_context = |segments: &mut Vec<ConflictSegment>, start: usize, line: usize, end| {
        if end > start {
            segments.push(ConflictSegment::Context(ContextSegment {
                start_line: line,
                text: slice(text, start, end),
            }));
        }
    };

    for (line, span) in line_spans(text).enumerate() {
        let Some(m) = match_marker(text, span.start, span.content_end, size) else {
            continue;
        };
        let Some(r) = region.as_mut() else {
            if m.kind != MarkerKind::Open {
                continue;
            }
            flush_context(&mut segments, context_start, context_line, span.start);
            region = Some(OpenRegion {
                state: State::Ours,
                start_line: line,
                open_start: span.start,
                ours_start: span.end,
                ours_end: span.end,
                base: None,
                base_label: None,
                sep_start: 0,
                theirs_start: 0,
                open_label: m.label,
            });
            continue;
        };
        if m.kind == MarkerKind::Base && !allow_base {
            continue;
        }
        match r.state {
            State::Ours => match m.kind {
                MarkerKind::Base => {
                    r.ours_end = span.start;
                    r.base = Some((span.start, span.end, span.end));
                    r.base_label = m.label;
                    r.state = State::Base;
                }
                MarkerKind::Separator => {
                    if let Some(required) = require_base {
                        return Err(make_error(
                            ErrorCode::ParseError,
                            "conflicts.parse.missingBase",
                            "The conflict region opened on line {start} has no base section ({style} style).",
                            vec![
                                num("start", r.start_line + 1),
                                text_param("style", required.as_str()),
                            ],
                        ));
                    }
                    r.ours_end = span.start;
                    r.sep_start = span.start;
                    r.theirs_start = span.end;
                    r.state = State::Theirs;
                }
                MarkerKind::Open | MarkerKind::Close => {
                    return Err(marker_error(m.kind, line, r.start_line));
                }
            },
            State::Base => match m.kind {
                // Only the separator can follow: content.
                MarkerKind::Base => {}
                MarkerKind::Separator => {
                    if let Some(base) = r.base.as_mut() {
                        base.2 = span.start;
                    }
                    r.sep_start = span.start;
                    r.theirs_start = span.end;
                    r.state = State::Theirs;
                }
                MarkerKind::Open | MarkerKind::Close => {
                    return Err(marker_error(m.kind, line, r.start_line));
                }
            },
            State::Theirs => match m.kind {
                MarkerKind::Open => return Err(marker_error(m.kind, line, r.start_line)),
                // Only the close marker can follow: content.
                MarkerKind::Base | MarkerKind::Separator => {}
                MarkerKind::Close => {
                    any_base |= r.base.is_some();
                    let index = chunk_at.len();
                    let chunk = ConflictChunk {
                        index,
                        start_line: r.start_line,
                        end_line: line + 1,
                        ours: slice(text, r.ours_start, r.ours_end),
                        base: r.base.map(|(_, from, to)| slice(text, from, to)),
                        theirs: slice(text, r.theirs_start, span.start),
                        labels: ConflictLabels {
                            ours: r.open_label.map(str::to_owned),
                            base: r.base.and(r.base_label).map(str::to_owned),
                            theirs: m.label.map(str::to_owned),
                        },
                        markers: ConflictMarkers {
                            open: slice(text, r.open_start, r.ours_start),
                            base: r.base.map(|(marker, from, _)| slice(text, marker, from)),
                            separator: slice(text, r.sep_start, r.theirs_start),
                            close: slice(text, span.start, span.end),
                        },
                        resolution: None,
                        result: None,
                    };
                    chunk_at.push(segments.len());
                    segments.push(ConflictSegment::Conflict(chunk));
                    region = None;
                    context_start = span.end;
                    context_line = line + 1;
                }
            },
        }
    }
    if let Some(r) = region {
        return Err(make_error(
            ErrorCode::ParseError,
            "conflicts.parse.unterminated",
            "The conflict region opened on line {start} has no closing marker.",
            vec![num("start", r.start_line + 1)],
        ));
    }
    flush_context(&mut segments, context_start, context_line, text.len());
    Ok(ConflictFile {
        style: style.unwrap_or(if any_base {
            ConflictStyle::Diff3
        } else {
            ConflictStyle::Merge
        }),
        marker_size: size,
        eol: detect_eol(text),
        segments,
        chunk_at,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use gitaverse_domain::EolStyle;

    use super::*;
    use crate::conflicts::fixtures::{Region, region, text as text_of};
    use crate::conflicts::render::render_conflicts;

    fn parse(t: &str) -> ConflictFile {
        parse_conflicts(t, None, ParseConflictsOptions::default()).unwrap()
    }

    fn parse_style(t: &str, style: ConflictStyle) -> ConflictFile {
        parse_conflicts(t, Some(style), ParseConflictsOptions::default()).unwrap()
    }

    fn parse_size(t: &str, style: Option<ConflictStyle>, size: usize) -> Result<ConflictFile> {
        parse_conflicts(
            t,
            style,
            ParseConflictsOptions {
                marker_size: Some(size),
            },
        )
    }

    fn parse_err(t: &str) -> AppError {
        parse_conflicts(t, None, ParseConflictsOptions::default()).unwrap_err()
    }

    fn only(f: &ConflictFile) -> ConflictChunk {
        assert_eq!(f.chunk_count(), 1);
        f.chunk(0).unwrap().clone()
    }

    pub(crate) fn params(e: &AppError) -> serde_json::Value {
        serde_json::to_value(e.message()).unwrap()["params"].clone()
    }

    fn reg<'a>(
        ours: &'a [&'a str],
        base: Option<&'a [&'a str]>,
        theirs: &'a [&'a str],
    ) -> Region<'a> {
        Region {
            ours,
            base,
            theirs,
            ..Region::default()
        }
    }

    fn base_of(f: &ConflictFile) -> Vec<Option<String>> {
        f.chunks().map(|c| c.base.clone()).collect()
    }

    // --- marker styles

    #[test]
    fn parses_a_merge_style_region_as_git_writes_it() {
        let t = "a\nX\n<<<<<<< HEAD\nZ\n=======\nY\n>>>>>>> feat\nd\ne";
        let f = parse(t);
        assert_eq!(f.style(), ConflictStyle::Merge);
        assert_eq!(f.marker_size(), 7);
        assert_eq!(f.eol(), EolStyle::Lf);
        let c = only(&f);
        assert_eq!(
            c,
            ConflictChunk {
                index: 0,
                start_line: 2,
                end_line: 7,
                ours: "Z\n".into(),
                base: None,
                theirs: "Y\n".into(),
                labels: ConflictLabels {
                    ours: Some("HEAD".into()),
                    base: None,
                    theirs: Some("feat".into())
                },
                markers: ConflictMarkers {
                    open: "<<<<<<< HEAD\n".into(),
                    base: None,
                    separator: "=======\n".into(),
                    close: ">>>>>>> feat\n".into(),
                },
                resolution: None,
                result: None,
            }
        );
        assert_eq!(
            f.segments(),
            [
                ConflictSegment::Context(ContextSegment {
                    start_line: 0,
                    text: "a\nX\n".into()
                }),
                ConflictSegment::Conflict(c),
                ConflictSegment::Context(ContextSegment {
                    start_line: 7,
                    text: "d\ne".into()
                }),
            ]
        );
        assert_eq!(render_conflicts(&f), t);
    }

    #[test]
    fn parses_a_diff3_style_region_with_its_base_and_base_label() {
        let t = "a\n<<<<<<< HEAD\nX\nZ\n||||||| 44ba70e\nb\nc\n=======\nX\nY\n>>>>>>> feat\nd\n";
        let f = parse(t);
        assert_eq!(f.style(), ConflictStyle::Diff3);
        let c = only(&f);
        assert_eq!(c.base.as_deref(), Some("b\nc\n"));
        assert_eq!(c.ours, "X\nZ\n");
        assert_eq!(c.theirs, "X\nY\n");
        assert_eq!(
            c.labels,
            ConflictLabels {
                ours: Some("HEAD".into()),
                base: Some("44ba70e".into()),
                theirs: Some("feat".into())
            }
        );
        assert_eq!(c.markers.base.as_deref(), Some("||||||| 44ba70e\n"));
        assert_eq!(c.start_line, 1);
        assert_eq!(c.end_line, 11);
    }

    #[test]
    fn accepts_zdiff3_text_with_the_diff3_grammar_and_reports_the_style_it_was_given() {
        let t = "a\nX\n<<<<<<< HEAD\nZ\n||||||| 44ba70e\nb\nc\n=======\nY\n>>>>>>> feat\nd\n";
        assert_eq!(
            parse_style(t, ConflictStyle::Zdiff3).style(),
            ConflictStyle::Zdiff3
        );
        assert_eq!(
            parse_style(t, ConflictStyle::Diff3).style(),
            ConflictStyle::Diff3
        );
        assert_eq!(parse(t).style(), ConflictStyle::Diff3);
    }

    #[test]
    fn accepts_regions_with_and_without_base_in_auto_mode() {
        let t = region(&reg(&["o1"], None, &["t1"]))
            + "mid\n"
            + &region(&reg(&["o2"], Some(&["b2"]), &["t2"]));
        let f = parse(&t);
        assert_eq!(f.style(), ConflictStyle::Diff3);
        assert_eq!(base_of(&f), [None, Some("b2\n".to_owned())]);
        let json = serde_json::to_value(f.chunk(0).unwrap()).unwrap();
        assert!(json.get("base").is_none());
        assert_eq!(f.chunk(0).unwrap().markers.base, None);
    }

    #[test]
    fn requires_a_base_section_for_diff3_and_zdiff3() {
        let t = "x\n".to_owned() + &region(&reg(&["o"], None, &["t"]));
        for style in [ConflictStyle::Diff3, ConflictStyle::Zdiff3] {
            let e = parse_conflicts(&t, Some(style), ParseConflictsOptions::default()).unwrap_err();
            assert_eq!(e.code(), ErrorCode::ParseError);
            assert_eq!(e.message().key, "conflicts.parse.missingBase");
            assert_eq!(
                params(&e),
                serde_json::json!({ "start": 2, "style": style.as_str() })
            );
        }
        assert_eq!(parse_style(&t, ConflictStyle::Merge).chunk_count(), 1);
    }

    #[test]
    fn reads_base_lines_as_content_in_merge_style() {
        let t = "<<<<<<< HEAD\nours\n||||||| not a base\n=======\ntheirs\n|||||||\n>>>>>>> x\n";
        let c = only(&parse_style(t, ConflictStyle::Merge));
        assert_eq!(c.ours, "ours\n||||||| not a base\n");
        assert_eq!(c.base, None);
        assert_eq!(c.theirs, "theirs\n|||||||\n");
        assert_eq!(render_conflicts(&parse_style(t, ConflictStyle::Merge)), t);
    }

    #[test]
    fn parses_adjacent_regions_without_context_between_them() {
        let t = region(&reg(&["a"], None, &["b"])) + &region(&reg(&["c"], None, &["d"]));
        let f = parse(&t);
        assert!(
            f.segments()
                .iter()
                .all(|s| matches!(s, ConflictSegment::Conflict(_)))
        );
        assert_eq!(f.segments().len(), 2);
        let pos: Vec<_> = f
            .chunks()
            .map(|c| (c.index, c.start_line, c.end_line))
            .collect();
        assert_eq!(pos, [(0, 0, 5), (1, 5, 10)]);
    }

    #[test]
    fn parses_empty_sides_deletion_against_modification() {
        let c = only(&parse(&region(&reg(&[], Some(&["old"]), &["new"]))));
        assert_eq!(c.ours, "");
        assert_eq!(c.base.as_deref(), Some("old\n"));
        assert_eq!(c.theirs, "new\n");
        let empty = only(&parse(&region(&reg(&[], Some(&[]), &[]))));
        assert_eq!(
            (
                empty.ours.as_str(),
                empty.base.as_deref(),
                empty.theirs.as_str()
            ),
            ("", Some(""), "")
        );
    }

    #[test]
    fn returns_a_file_without_chunks_for_text_without_conflicts() {
        assert_eq!(
            serde_json::to_value(parse("")).unwrap(),
            serde_json::json!({
                "style": "merge",
                "markerSize": 7,
                "eol": "none",
                "segments": [],
                "chunks": [],
            })
        );
        let f = parse("just\ntext\n");
        assert_eq!(f.chunk_count(), 0);
        assert_eq!(
            f.segments(),
            [ConflictSegment::Context(ContextSegment {
                start_line: 0,
                text: "just\ntext\n".into()
            })]
        );
    }

    // --- marker recognition

    #[test]
    fn accepts_bare_markers_without_labels() {
        let c = only(&parse("<<<<<<<\na\n|||||||\nb\n=======\nc\n>>>>>>>\n"));
        assert_eq!(c.labels, ConflictLabels::default());
        assert_eq!(c.base.as_deref(), Some("b\n"));
    }

    #[test]
    fn accepts_a_tab_before_the_label_of_base_and_separator_markers_only() {
        let c = only(&parse(
            "<<<<<<< o\na\n|||||||\tbase label\nb\n=======\tx\nc\n>>>>>>> t\n",
        ));
        assert_eq!(c.labels.base.as_deref(), Some("base label"));
        assert_eq!(c.base.as_deref(), Some("b\n"));
        // `<<<<<<<\t` and `>>>>>>>\t` are content, so this region never closes.
        assert_eq!(
            parse_err("<<<<<<< o\na\n=======\nc\n>>>>>>>\tt\n")
                .message()
                .key,
            "conflicts.parse.unterminated"
        );
        assert_eq!(parse("<<<<<<<\tnot a marker\n").chunk_count(), 0);
    }

    #[test]
    fn keeps_labels_verbatim_including_spaces_colons_parentheses_and_unicode() {
        let c = only(&parse(&region(&Region {
            ours: &["x"],
            base: Some(&["y"]),
            theirs: &["z"],
            ours_label: Some("HEAD:dir/a file.txt"),
            base_label: Some("parent of 181d28f (fix: thing)"),
            theirs_label: Some("181d28f (fix: thing):b ünï 日本.txt"),
            ..Region::default()
        })));
        assert_eq!(
            c.labels,
            ConflictLabels {
                ours: Some("HEAD:dir/a file.txt".into()),
                base: Some("parent of 181d28f (fix: thing)".into()),
                theirs: Some("181d28f (fix: thing):b ünï 日本.txt".into()),
            }
        );
    }

    #[test]
    fn keeps_an_empty_label_marker_followed_by_one_space() {
        let c = only(&parse("<<<<<<< \na\n=======\nb\n>>>>>>> \n"));
        assert_eq!(
            c.labels,
            ConflictLabels {
                ours: Some(String::new()),
                base: None,
                theirs: Some(String::new())
            }
        );
    }

    #[test]
    fn treats_runs_of_other_lengths_and_other_trailing_characters_as_content() {
        let lookalikes = [
            "<<<<<<<<< nine",
            "<<<<<< six",
            "<<<<<<<x",
            ">>>>>>>x",
            ">>>>>>>>",
            "======== eight",
            "|||||||| eight",
            "======",
            " <<<<<<< indented",
        ];
        assert_eq!(parse(&text_of(&lookalikes)).chunk_count(), 0);
        let inside = only(&parse(&region(&reg(&lookalikes, None, &lookalikes))));
        assert_eq!(inside.ours, text_of(&lookalikes));
        assert_eq!(inside.theirs, text_of(&lookalikes));
    }

    #[test]
    fn treats_stray_separator_base_and_close_markers_outside_regions_as_content_rerere() {
        let t = "Title\n=======\n\n|||||||\n>>>>>>> quoted\n".to_owned()
            + &region(&reg(&["a"], None, &["b"]));
        let f = parse(&t);
        assert_eq!(f.chunk_count(), 1);
        assert_eq!(
            f.segments()[0],
            ConflictSegment::Context(ContextSegment {
                start_line: 0,
                text: "Title\n=======\n\n|||||||\n>>>>>>> quoted\n".into()
            })
        );
        assert_eq!(render_conflicts(&f), t);
    }

    #[test]
    fn reads_nested_virtual_base_markers_size_9_in_a_diff3_base_as_content() {
        let t = [
            "1",
            "<<<<<<< HEAD",
            "BA",
            "||||||| merged common ancestors",
            "<<<<<<<<< Temporary merge branch 1",
            "A",
            "||||||||| ea2070f",
            "2",
            "=========",
            "B",
            ">>>>>>>>> Temporary merge branch 2",
            "=======",
            "AB",
            ">>>>>>> A1",
            "3",
            "",
        ]
        .join("\n");
        let c = only(&parse_style(&t, ConflictStyle::Diff3));
        assert_eq!(
            c.base.as_deref(),
            Some(
                "<<<<<<<<< Temporary merge branch 1\nA\n||||||||| ea2070f\n2\n=========\nB\n>>>>>>>>> Temporary merge branch 2\n"
            )
        );
        assert_eq!(c.labels.base.as_deref(), Some("merged common ancestors"));
        assert_eq!(c.theirs, "AB\n");
    }

    #[test]
    fn honours_a_custom_marker_size_and_ignores_default_size_runs_then() {
        let t = region(&Region {
            ours: &["<<<<<<< x", "======="],
            theirs: &[">>>>>>> y"],
            size: 11,
            ..Region::default()
        });
        let f = parse_size(&t, None, 11).unwrap();
        let c = only(&f);
        assert_eq!(c.ours, "<<<<<<< x\n=======\n");
        assert_eq!(c.theirs, ">>>>>>> y\n");
        assert_eq!(f.marker_size(), 11);
        // With the default size the 11-character markers are content but the inner ones are not.
        let wrong = only(&parse(&t));
        assert_eq!(
            wrong.labels,
            ConflictLabels {
                ours: Some("x".into()),
                base: None,
                theirs: Some("y".into())
            }
        );
        assert_eq!(wrong.theirs, "===========\n");
        let one = region(&Region {
            ours: &["a"],
            theirs: &["b"],
            size: 1,
            ..Region::default()
        });
        assert_eq!(
            only(&parse_size(&one, Some(ConflictStyle::Merge), 1).unwrap()).ours,
            "a\n"
        );
    }

    #[test]
    fn rejects_invalid_marker_sizes() {
        // The TS rows -1, 1.5, NaN and Infinity cannot be expressed as `usize`.
        for size in [0, 65] {
            let e = parse_size("x", None, size).unwrap_err();
            assert_eq!(e.code(), ErrorCode::InvalidArgument);
            assert_eq!(e.message().key, "conflicts.parse.markerSize");
        }
        assert_eq!(parse_size("x", None, 64).unwrap().marker_size(), 64);
    }

    // --- line endings and edge bytes

    #[test]
    fn keeps_crlf_in_sides_and_markers_but_not_in_labels() {
        let t = "a\r\n".to_owned()
            + &region(&Region {
                ours: &["B"],
                base: Some(&["b"]),
                theirs: &["C"],
                eol: "\r\n",
                ours_label: Some("mine"),
                base_label: Some("orig"),
                theirs_label: Some("yours"),
                ..Region::default()
            });
        let f = parse(&t);
        assert_eq!(f.eol(), EolStyle::Crlf);
        let c = only(&f);
        assert_eq!(
            c.labels,
            ConflictLabels {
                ours: Some("mine".into()),
                base: Some("orig".into()),
                theirs: Some("yours".into())
            }
        );
        assert_eq!(c.ours, "B\r\n");
        assert_eq!(c.markers.separator, "=======\r\n");
        assert_eq!(c.markers.close, ">>>>>>> yours\r\n");
        assert_eq!(render_conflicts(&f), t);
    }

    #[test]
    fn recognises_bare_crlf_markers() {
        let c = only(&parse("<<<<<<<\r\na\r\n=======\r\nb\r\n>>>>>>>\r\n"));
        assert_eq!(c.labels, ConflictLabels::default());
        assert_eq!(c.ours, "a\r\n");
    }

    #[test]
    fn handles_mixed_line_endings_and_reports_them() {
        let t = "lf\n".to_owned()
            + &region(&Region {
                ours: &["o"],
                theirs: &["t"],
                eol: "\r\n",
                ..Region::default()
            });
        let f = parse(&t);
        assert_eq!(f.eol(), EolStyle::Mixed);
        assert_eq!(render_conflicts(&f), t);
    }

    #[test]
    fn keeps_a_lone_cr_inside_a_line_as_content() {
        let c = only(&parse("<<<<<<< a\rb\nx\r\n=======\ny\n>>>>>>> t\n"));
        assert_eq!(c.labels.ours.as_deref(), Some("a\rb"));
        assert_eq!(c.ours, "x\r\n");
    }

    #[test]
    fn accepts_a_close_marker_on_the_last_line_without_a_line_ending() {
        let t = "a\n<<<<<<< HEAD\nB\n=======\nC\n>>>>>>> theirs";
        let c = only(&parse(t));
        assert_eq!(c.markers.close, ">>>>>>> theirs");
        assert_eq!(c.labels.theirs.as_deref(), Some("theirs"));
        assert_eq!(c.end_line, 6);
        assert_eq!(render_conflicts(&parse(t)), t);
    }

    #[test]
    fn keeps_context_without_a_final_newline_after_the_last_region() {
        let t = region(&reg(&["o"], None, &["t"])) + "tail";
        let f = parse(&t);
        assert_eq!(
            f.segments().last(),
            Some(&ConflictSegment::Context(ContextSegment {
                start_line: 5,
                text: "tail".into()
            }))
        );
    }

    #[test]
    fn keeps_unicode_bom_and_nul_content_intact() {
        let t = "\u{feff}前\n".to_owned()
            + &region(&reg(&["🙂 ours", "\u{0}nul"], None, &["é theirs"]))
            + "ñ\n";
        let f = parse(&t);
        assert_eq!(only(&f).ours, "🙂 ours\n\u{0}nul\n");
        assert_eq!(render_conflicts(&f), t);
    }

    #[test]
    fn keeps_a_bom_before_an_open_marker_as_content_the_marker_is_then_not_recognised() {
        assert_eq!(
            parse("\u{feff}<<<<<<< HEAD\na\n=======\nb\n>>>>>>> x\n").chunk_count(),
            0
        );
    }

    // --- malformed regions

    #[test]
    fn malformed_regions() {
        let cases: [(&str, &str, &str, serde_json::Value); 8] = [
            (
                "EOF in ours",
                "x\n<<<<<<< HEAD\na\n",
                "conflicts.parse.unterminated",
                serde_json::json!({ "start": 2 }),
            ),
            (
                "EOF in base",
                "<<<<<<< HEAD\na\n|||||||\nb\n",
                "conflicts.parse.unterminated",
                serde_json::json!({ "start": 1 }),
            ),
            (
                "EOF in theirs",
                "<<<<<<< HEAD\na\n=======\nb",
                "conflicts.parse.unterminated",
                serde_json::json!({ "start": 1 }),
            ),
            (
                "nested open in ours",
                "<<<<<<< a\n<<<<<<< b\n",
                "conflicts.parse.unexpectedMarker",
                serde_json::json!({ "marker": "open", "line": 2, "start": 1 }),
            ),
            (
                "nested open in base",
                "<<<<<<< a\n|||||||\n<<<<<<< b\n",
                "conflicts.parse.unexpectedMarker",
                serde_json::json!({ "marker": "open", "line": 3, "start": 1 }),
            ),
            (
                "nested open in theirs",
                "<<<<<<< a\n=======\n<<<<<<< b\n",
                "conflicts.parse.unexpectedMarker",
                serde_json::json!({ "marker": "open", "line": 3, "start": 1 }),
            ),
            (
                "close in ours",
                "c\nc\n<<<<<<< a\nx\n>>>>>>> b\n",
                "conflicts.parse.unexpectedMarker",
                serde_json::json!({ "marker": "close", "line": 5, "start": 3 }),
            ),
            (
                "close in base",
                "<<<<<<< a\n|||||||\n>>>>>>> b\n",
                "conflicts.parse.unexpectedMarker",
                serde_json::json!({ "marker": "close", "line": 3, "start": 1 }),
            ),
        ];
        for (name, t, key, expected) in cases {
            let e = parse_err(t);
            assert_eq!(e.code(), ErrorCode::ParseError, "{name}");
            assert_eq!(e.message().key, key, "{name}");
            assert_eq!(params(&e), expected, "{name}");
            assert_eq!(
                serde_json::to_value(e.details()).unwrap(),
                expected,
                "{name}"
            );
        }
    }

    #[test]
    fn reads_a_second_base_marker_inside_the_base_and_base_separator_lines_in_theirs_as_content() {
        let c = only(&parse(
            "<<<<<<< a\no\n|||||||\nb\n||||||| again\n=======\nt\n=======\n||||||| x\n>>>>>>> z\n",
        ));
        assert_eq!(c.base.as_deref(), Some("b\n||||||| again\n"));
        assert_eq!(c.theirs, "t\n=======\n||||||| x\n");
    }

    #[test]
    fn takes_the_first_separator_in_ours_an_ours_line_equal_to_the_separator_is_ambiguous() {
        let c = only(&parse(
            "<<<<<<< a\n=======\nreal ours?\n=======\nt\n>>>>>>> z\n",
        ));
        assert_eq!(c.ours, "");
        assert_eq!(c.theirs, "real ours?\n=======\nt\n");
    }

    #[test]
    fn never_puts_file_content_into_error_messages_or_details() {
        let secret_line = "token=ghp_FAKEFAKEFAKEFAKE";
        let e = parse_err(&format!("<<<<<<< {secret_line}\n{secret_line}\n"));
        assert!(!serde_json::to_string(&e).unwrap().contains("ghp_"));
    }

    // --- size

    #[test]
    fn parses_a_large_file_with_many_regions_in_linear_time() {
        // The TS wall-clock bound (< 5 s) is not asserted: gating tests carry no timing
        // assertions (ADR-0003); the parser is a single pass over the lines.
        let mut t = String::new();
        for i in 0..20_000 {
            t.push_str("context ");
            t.push_str(&i.to_string());
            t.push('\n');
            let (o, th) = (format!("o{i}"), format!("t{i}"));
            t.push_str(&region(&reg(&[&o, "x"], Some(&["b"]), &[&th])));
        }
        let f = parse_style(&t, ConflictStyle::Diff3);
        assert_eq!(f.chunk_count(), 20_000);
        assert_eq!(f.chunk(19_999).unwrap().start_line, 19_999 * 9 + 1);
        assert_eq!(render_conflicts(&f), t);
    }

    #[test]
    fn parses_a_single_very_long_line() {
        let long = "x".repeat(2_000_000);
        let c = only(&parse(&region(&reg(&[&long], None, &["y"]))));
        assert_eq!(c.ours.len(), 2_000_001);
    }
}
