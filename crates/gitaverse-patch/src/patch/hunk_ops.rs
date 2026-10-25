//! Hunk positions, recounting, splitting and line selection. Port of `patch/hunk-ops.ts`.

use gitaverse_domain::{DiffLine, DiffLineKind, Hunk, HunkHeader};
use gitaverse_kernel::{ErrorCode, Result};

use super::types::PatchMode;
use crate::errors::{make_error, num};

/// Zero-based positions of a hunk: the number of lines of each side that precede it.
///
/// Unified diff headers name the first line of a side (1-based), except for an empty side, whose
/// start is the line after which it sits (`@@ -5,0 +6,2 @@` inserts after old line 5; `-0,0` is
/// the start of the file). Working with positions makes both cases one formula.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HunkPositions {
    pub(crate) old_pos: u32,
    pub(crate) new_pos: u32,
}

/// The positions a header describes (a malformed start of 0 for a non-empty side is clamped).
pub(crate) fn positions_of(header: &HunkHeader) -> HunkPositions {
    let pos = |start: u32, lines: u32| {
        if lines == 0 {
            start
        } else {
            start.saturating_sub(1)
        }
    };
    HunkPositions {
        old_pos: pos(header.old_start, header.old_lines),
        new_pos: pos(header.new_start, header.new_lines),
    }
}

fn start_for(pos: u32, count: u32) -> u32 {
    if count == 0 {
        pos
    } else {
        pos.saturating_add(1)
    }
}

/// A hunk with the given body placed at the given positions: counts, starts and the
/// `old_no`/`new_no` of every line are derived from the body.
pub(crate) fn make_hunk<I>(lines: I, old_pos: u32, new_pos: u32, section: Option<String>) -> Hunk
where
    I: IntoIterator<Item = DiffLine>,
{
    let lines = lines.into_iter();
    let mut out: Vec<DiffLine> = Vec::with_capacity(lines.size_hint().0);
    let mut o = old_pos;
    let mut n = new_pos;
    for mut line in lines {
        match line.kind {
            DiffLineKind::Context => {
                o = o.saturating_add(1);
                n = n.saturating_add(1);
                line.old_no = Some(o);
                line.new_no = Some(n);
            }
            DiffLineKind::Del => {
                o = o.saturating_add(1);
                line.old_no = Some(o);
                line.new_no = None;
            }
            DiffLineKind::Add => {
                n = n.saturating_add(1);
                line.old_no = None;
                line.new_no = Some(n);
            }
        }
        out.push(line);
    }
    let old_lines = o - old_pos;
    let new_lines = n - new_pos;
    Hunk {
        header: HunkHeader {
            old_start: start_for(old_pos, old_lines),
            old_lines,
            new_start: start_for(new_pos, new_lines),
            new_lines,
            section,
        },
        lines: out,
    }
}

/// `h` with `old_lines`/`new_lines` and the line numbers recomputed from its body; the positions
/// of its header are kept (an empty side keeps the "line before" convention).
pub(crate) fn recount(h: &Hunk) -> Hunk {
    let p = positions_of(&h.header);
    make_hunk(
        h.lines.iter().cloned(),
        p.old_pos,
        p.new_pos,
        h.header.section.clone(),
    )
}

/// Splits `h` before line `at` into two consecutive hunks: `lines[..at]` and `lines[at..]`.
/// The second starts where the first ends on both sides, so together they describe exactly `h`.
/// `at` is clamped to `lines.len()` (the end gives an empty second hunk). The section text stays
/// on the first hunk.
pub(crate) fn split_hunk(h: &Hunk, at: usize) -> (Hunk, Hunk) {
    let k = at.min(h.lines.len());
    let p = positions_of(&h.header);
    let (head, tail) = h.lines.split_at(k);
    let first = make_hunk(
        head.iter().cloned(),
        p.old_pos,
        p.new_pos,
        h.header.section.clone(),
    );
    let second = make_hunk(
        tail.iter().cloned(),
        p.old_pos.saturating_add(first.header.old_lines),
        p.new_pos.saturating_add(first.header.new_lines),
        None,
    );
    (first, second)
}

/// A line of a selected hunk with the position of the source line it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrackedLine {
    pub(crate) line: DiffLine,
    pub(crate) origin: usize,
}

/// The body of `h` restricted to the `selected` change lines, with source positions.
///
/// Forward (`stage`, old side real): unselected deletions become context, unselected additions
/// are dropped. Reverse (new side real): unselected additions become context, unselected
/// deletions are dropped. The real side is never altered.
///
/// `\ No newline at end of file` stays valid: only the last line of a side may lack its newline.
/// When a line without newline would be followed by more lines of the virtual side, a line that
/// exists only on the virtual side gets its newline back, and a context line is split into a
/// real-side line that keeps the missing newline plus a virtual-side copy that has one.
pub(crate) fn select_tracked(h: &Hunk, selected: &[bool], forward: bool) -> Vec<TrackedLine> {
    fix_no_newline(classify(h, selected, forward), forward)
}

/// Step one of [`select_tracked`]: keeps, converts or drops each line. `selected[i]` marks line
/// `i` of `h` (missing entries are unselected).
pub(crate) fn classify(h: &Hunk, selected: &[bool], forward: bool) -> Vec<TrackedLine> {
    let mut kept = Vec::with_capacity(h.lines.len());
    for (origin, line) in h.lines.iter().enumerate() {
        if line.kind == DiffLineKind::Context || selected.get(origin).copied().unwrap_or(false) {
            kept.push(TrackedLine {
                line: line.clone(),
                origin,
            });
            continue;
        }
        let becomes_context = if forward {
            line.kind == DiffLineKind::Del
        } else {
            line.kind == DiffLineKind::Add
        };
        if becomes_context {
            let mut line = line.clone();
            line.kind = DiffLineKind::Context;
            kept.push(TrackedLine { line, origin });
        }
    }
    kept
}

/// Step two of [`select_tracked`]: repairs `\ No newline at end of file` markers that are no
/// longer on the last line of the virtual side. It runs on a whole run of touching hunks, since
/// a line is only "last" relative to everything that follows it.
pub(crate) fn fix_no_newline(kept: Vec<TrackedLine>, forward: bool) -> Vec<TrackedLine> {
    let (virtual_only, real_only) = if forward {
        (DiffLineKind::Add, DiffLineKind::Del)
    } else {
        (DiffLineKind::Del, DiffLineKind::Add)
    };
    let mut out: Vec<TrackedLine> = Vec::with_capacity(kept.len() + 1);
    let mut virtual_follows = false;
    for entry in kept.into_iter().rev() {
        let on_virtual = entry.line.kind != real_only;
        if entry.line.no_newline == Some(true) && virtual_follows && on_virtual {
            let origin = entry.origin;
            if entry.line.kind == DiffLineKind::Context {
                let mut real_line = entry.line.clone();
                real_line.kind = real_only;
                let mut virtual_line = entry.line;
                virtual_line.kind = virtual_only;
                virtual_line.no_newline = None;
                // Built back to front: the deletion must come out first.
                let (later, earlier) = if forward {
                    (virtual_line, real_line)
                } else {
                    (real_line, virtual_line)
                };
                out.push(TrackedLine {
                    line: later,
                    origin,
                });
                out.push(TrackedLine {
                    line: earlier,
                    origin,
                });
            } else {
                let mut line = entry.line;
                line.no_newline = None;
                out.push(TrackedLine { line, origin });
            }
        } else {
            out.push(entry);
        }
        if on_virtual {
            virtual_follows = true;
        }
    }
    out.reverse();
    out
}

/// Checks that every position is inside `0..length`; returns the selection as a mask.
///
/// # Errors
///
/// `InvalidArgument` (`patch.lineOutOfRange`, details `hunk`, `line`, `lines`) otherwise.
pub(crate) fn check_line_indices(
    indices: &[usize],
    length: usize,
    hunk_index: usize,
) -> Result<Vec<bool>> {
    let mut mask = vec![false; length];
    for &i in indices {
        let Some(slot) = mask.get_mut(i) else {
            return Err(make_error(
                ErrorCode::InvalidArgument,
                "patch.lineOutOfRange",
                "The selection names a line that is not in the hunk.",
                vec![
                    num("hunk", hunk_index),
                    num("line", i),
                    num("lines", length),
                ],
            ));
        };
        *slot = true;
    }
    Ok(mask)
}

/// The hunk that results from selecting `lines` (positions in `h.lines`) of `h` for `mode`;
/// see [`select_tracked`]. Both positions of the header are kept, as if `h` were the only hunk of
/// its file; counts and line numbers are recomputed.
///
/// # Errors
///
/// `InvalidArgument` when a position is not a line of `h`.
pub(crate) fn select_lines(h: &Hunk, lines: &[usize], mode: PatchMode) -> Result<Hunk> {
    let mask = check_line_indices(lines, h.lines.len(), 0)?;
    let tracked = select_tracked(h, &mask, mode.is_forward());
    let p = positions_of(&h.header);
    Ok(make_hunk(
        tracked.into_iter().map(|t| t.line),
        p.old_pos,
        p.new_pos,
        h.header.section.clone(),
    ))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::patch::types::PATCH_MODES;

    pub(crate) fn header(
        old_start: u32,
        old_lines: u32,
        new_start: u32,
        new_lines: u32,
    ) -> HunkHeader {
        HunkHeader {
            old_start,
            old_lines,
            new_start,
            new_lines,
            section: None,
        }
    }

    fn line(kind: DiffLineKind, text: &str, old_no: Option<u32>, new_no: Option<u32>) -> DiffLine {
        DiffLine {
            kind,
            text: text.to_owned(),
            old_no,
            new_no,
            no_newline: None,
        }
    }

    fn ctx(text: &str, old_no: u32, new_no: u32) -> DiffLine {
        line(DiffLineKind::Context, text, Some(old_no), Some(new_no))
    }

    fn del(text: &str, old_no: u32) -> DiffLine {
        line(DiffLineKind::Del, text, Some(old_no), None)
    }

    fn add(text: &str, new_no: u32) -> DiffLine {
        line(DiffLineKind::Add, text, None, Some(new_no))
    }

    fn nl(mut l: DiffLine) -> DiffLine {
        l.no_newline = Some(true);
        l
    }

    /// `@@ -5,4 +5,5 @@ fn`: c, -d, +D, +X, e, -f, +F.
    fn hunk() -> Hunk {
        Hunk {
            header: HunkHeader {
                section: Some("fn".to_owned()),
                ..header(5, 4, 5, 5)
            },
            lines: vec![
                ctx("c", 5, 5),
                del("d", 6),
                add("D", 6),
                add("X", 7),
                ctx("e", 7, 8),
                del("f", 8),
                add("F", 9),
            ],
        }
    }

    fn counts(h: &Hunk) -> (u32, u32) {
        let c = |k| u32::try_from(h.lines.iter().filter(|l| l.kind != k).count()).unwrap();
        (c(DiffLineKind::Add), c(DiffLineKind::Del))
    }

    #[test]
    fn uses_start_minus_1_for_a_non_empty_side_and_start_for_an_empty_one() {
        assert_eq!(
            positions_of(&header(5, 2, 7, 0)),
            HunkPositions {
                old_pos: 4,
                new_pos: 7
            }
        );
        assert_eq!(
            positions_of(&header(0, 0, 1, 3)),
            HunkPositions {
                old_pos: 0,
                new_pos: 0
            }
        );
        // A malformed start of 0 for a non-empty side is clamped instead of going negative.
        assert_eq!(
            positions_of(&header(0, 1, 0, 1)),
            HunkPositions {
                old_pos: 0,
                new_pos: 0
            }
        );
    }

    #[test]
    fn is_the_identity_on_a_consistent_hunk() {
        assert_eq!(recount(&hunk()), hunk());
    }

    #[test]
    fn fixes_wrong_counts_and_line_numbers_from_the_body() {
        let broken = Hunk {
            header: HunkHeader {
                section: Some("fn".to_owned()),
                ..header(5, 99, 5, 1)
            },
            lines: hunk()
                .lines
                .iter()
                .map(|l| line(l.kind, &l.text, Some(1), Some(1)))
                .collect(),
        };
        assert_eq!(recount(&broken), hunk());
    }

    #[test]
    fn turns_a_side_that_becomes_empty_into_the_line_before_convention() {
        let r = recount(&Hunk {
            header: header(3, 1, 3, 2),
            lines: vec![add("x", 3), add("y", 4)],
        });
        assert_eq!(r.header, header(2, 0, 3, 2));
        assert_eq!(r.lines, [add("x", 3), add("y", 4)]);
    }

    #[test]
    fn keeps_an_empty_side_start_and_gives_an_empty_body_empty_counts() {
        let r = recount(&Hunk {
            header: header(0, 0, 1, 1),
            lines: vec![add("a", 1)],
        });
        assert_eq!(r.header, header(0, 0, 1, 1));
        let r = recount(&Hunk {
            header: header(4, 2, 4, 2),
            lines: vec![],
        });
        assert_eq!(r.header, header(3, 0, 3, 0));
    }

    #[test]
    fn keeps_no_newline_flags_and_drops_an_empty_section() {
        let r = recount(&Hunk {
            header: header(1, 1, 1, 1),
            lines: vec![nl(DiffLine::new(DiffLineKind::Context, "a"))],
        });
        assert_eq!(
            r,
            Hunk {
                header: header(1, 1, 1, 1),
                lines: vec![nl(ctx("a", 1, 1))],
            }
        );
    }

    #[test]
    fn splits_at_every_boundary_into_two_consecutive_consistent_hunks() {
        let h = hunk();
        for at in 0..=h.lines.len() {
            let (a, b) = split_hunk(&h, at);
            let joined: Vec<DiffLine> = a.lines.iter().chain(&b.lines).cloned().collect();
            assert_eq!(joined, h.lines);
            assert_eq!(a.lines.len(), at);
            assert_eq!((a.header.old_lines, a.header.new_lines), counts(&a));
            assert_eq!((b.header.old_lines, b.header.new_lines), counts(&b));
            assert_eq!(a.header.old_lines + b.header.old_lines, h.header.old_lines);
            assert_eq!(a.header.new_lines + b.header.new_lines, h.header.new_lines);
            let pa = positions_of(&a.header);
            let pb = positions_of(&b.header);
            assert_eq!(pa, positions_of(&h.header));
            assert_eq!(
                pb,
                HunkPositions {
                    old_pos: pa.old_pos + a.header.old_lines,
                    new_pos: pa.new_pos + a.header.new_lines,
                }
            );
            assert_eq!(a.header.section.as_deref(), Some("fn"));
            assert_eq!(b.header.section, None);
            assert_eq!(recount(&a), a);
            assert_eq!(recount(&b), b);
        }
    }

    #[test]
    fn gives_exact_headers_at_an_inner_boundary() {
        let (a, b) = split_hunk(&hunk(), 4);
        assert_eq!(
            a.header,
            HunkHeader {
                section: Some("fn".to_owned()),
                ..header(5, 2, 5, 3)
            }
        );
        assert_eq!(b.header, header(7, 2, 8, 2));
    }

    #[test]
    fn clamps_out_of_range_positions() {
        let h = hunk();
        assert_eq!(split_hunk(&h, 1000), split_hunk(&h, h.lines.len()));
        let (_, empty) = split_hunk(&h, 1000);
        assert_eq!(empty.lines, []);
        assert_eq!(empty.header, header(8, 0, 9, 0));
    }

    #[test]
    fn stage_keeps_unselected_deletions_as_context_and_drops_unselected_additions() {
        let r = select_lines(&hunk(), &[2], PatchMode::Stage).unwrap();
        assert_eq!(
            r,
            Hunk {
                header: HunkHeader {
                    section: Some("fn".to_owned()),
                    ..header(5, 4, 5, 5)
                },
                lines: vec![
                    ctx("c", 5, 5),
                    ctx("d", 6, 6),
                    add("D", 7),
                    ctx("e", 7, 8),
                    ctx("f", 8, 9)
                ],
            }
        );
    }

    #[test]
    fn unstage_discard_revert_keep_unselected_additions_as_context_and_drop_unselected_deletions() {
        for mode in [PatchMode::Unstage, PatchMode::Discard, PatchMode::Revert] {
            let r = select_lines(&hunk(), &[5], mode).unwrap();
            assert_eq!(
                r,
                Hunk {
                    header: HunkHeader {
                        section: Some("fn".to_owned()),
                        ..header(5, 6, 5, 5)
                    },
                    lines: vec![
                        ctx("c", 5, 5),
                        ctx("D", 6, 6),
                        ctx("X", 7, 7),
                        ctx("e", 8, 8),
                        del("f", 9),
                        ctx("F", 10, 9),
                    ],
                },
                "{mode:?}"
            );
        }
    }

    #[test]
    fn selecting_nothing_leaves_a_hunk_without_changes() {
        for mode in PATCH_MODES {
            let r = select_lines(&hunk(), &[], mode).unwrap();
            assert!(r.lines.iter().all(|l| l.kind == DiffLineKind::Context));
        }
    }

    #[test]
    fn selecting_every_line_gives_the_hunk_back() {
        for mode in PATCH_MODES {
            assert_eq!(
                select_lines(&hunk(), &[0, 1, 2, 3, 4, 5, 6], mode).unwrap(),
                hunk()
            );
        }
    }

    #[test]
    fn rejects_position_7() {
        // The TS rows -1, 0.5 and Infinity cannot be expressed as `usize`.
        let e = select_lines(&hunk(), &[1, 7], PatchMode::Stage).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        assert_eq!(e.message().key, "patch.lineOutOfRange");
        let details = serde_json::to_value(e.details()).unwrap();
        assert_eq!(details["line"], 7);
        assert_eq!(details["lines"], 7);
    }

    #[test]
    fn repairs_a_no_newline_context_line_that_is_no_longer_last_on_the_virtual_side() {
        let h = Hunk {
            header: header(1, 1, 1, 1),
            lines: vec![nl(del("a", 1)), nl(add("b", 1))],
        };
        // Stage only the addition: old "a" (no newline) becomes "a\nb" (no newline).
        assert_eq!(
            select_lines(&h, &[1], PatchMode::Stage).unwrap(),
            Hunk {
                header: header(1, 1, 1, 2),
                lines: vec![nl(del("a", 1)), add("a", 1), nl(add("b", 2))],
            }
        );
        // Discard only the deletion: new "b" (no newline) becomes "a\nb" (no newline).
        assert_eq!(
            select_lines(&h, &[0], PatchMode::Discard).unwrap(),
            Hunk {
                header: header(1, 2, 1, 1),
                lines: vec![del("a", 1), nl(ctx("b", 2, 1))],
            }
        );
    }

    #[test]
    fn splits_a_no_newline_context_line_followed_by_selected_deletions_discard() {
        let h = Hunk {
            header: header(1, 2, 1, 1),
            lines: vec![del("x", 1), nl(add("y", 1)), nl(del("z", 2))],
        };
        // Real side is new = "y" (no newline). Unselected addition y becomes context, but the
        // selected deletions follow it on the old (virtual) side: y needs a newline there.
        let r = select_lines(&h, &[0, 2], PatchMode::Discard).unwrap();
        assert_eq!(
            r.lines,
            [del("x", 1), del("y", 2), nl(add("y", 1)), nl(del("z", 3))]
        );
    }
}
