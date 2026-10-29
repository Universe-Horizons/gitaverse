//! Quick-resolve operations. Port of `conflicts/resolve.ts`.

use gitaverse_kernel::{AppError, ErrorCode, Result};

use super::markers::line_spans;
use super::types::{
    BothOrder, ChunkResolution, ChunkSelector, ConflictChunk, ConflictFile, ConflictSide, LinePick,
};
use crate::errors::{make_error, num, text};

/// The chunk indices a selector names, validated.
fn selected(f: &ConflictFile, selector: &ChunkSelector) -> Result<Vec<usize>> {
    let count = f.chunk_count();
    let list: Vec<usize> = match selector {
        ChunkSelector::All => return Ok((0..count).collect()),
        ChunkSelector::One(i) => vec![*i],
        ChunkSelector::Many(list) => list.clone(),
    };
    if let Some(&bad) = list.iter().find(|&&i| i >= count) {
        return Err(make_error(
            ErrorCode::InvalidArgument,
            "conflicts.resolve.chunkIndex",
            "There is no conflict number {index} in this file ({count} conflicts).",
            vec![num("index", bad), num("count", count)],
        ));
    }
    Ok(list)
}

/// Copies `f` with the selected chunks resolved by `apply` (which returns the resolution and
/// result, or `None` to reset). Nothing is applied when any selected chunk fails.
fn update<F>(f: &ConflictFile, selector: &ChunkSelector, apply: F) -> Result<ConflictFile>
where
    F: Fn(&ConflictChunk) -> Result<Option<(ChunkResolution, String)>>,
{
    let wanted = selected(f, selector)?;
    let mut changes: Vec<(usize, Option<(ChunkResolution, String)>)> = Vec::new();
    for c in f.chunks() {
        if wanted.contains(&c.index) {
            changes.push((c.index, apply(c)?));
        }
    }
    let mut out = f.clone();
    for (index, change) in changes {
        let Some(chunk) = out.chunk_mut(index) else {
            debug_assert!(false, "chunk {index} vanished from a clone");
            return Err(AppError::internal("resolve: chunk index out of sync"));
        };
        let (resolution, result) = change.unzip();
        chunk.resolution = resolution;
        chunk.result = result;
    }
    Ok(out)
}

fn side_text(c: &ConflictChunk, side: ConflictSide) -> Result<&str> {
    match side {
        ConflictSide::Ours => Ok(&c.ours),
        ConflictSide::Theirs => Ok(&c.theirs),
        ConflictSide::Base => c.base.as_deref().ok_or_else(|| {
            make_error(
                ErrorCode::InvalidArgument,
                "conflicts.resolve.noBase",
                "The conflict on line {line} has no base version (the file uses the merge style).",
                vec![num("chunk", c.index), num("line", c.start_line + 1)],
            )
        }),
    }
}

fn take_side(f: &ConflictFile, chunk: &ChunkSelector, side: ConflictSide) -> Result<ConflictFile> {
    let resolution = match side {
        ConflictSide::Ours => ChunkResolution::Ours,
        ConflictSide::Base => ChunkResolution::Base,
        ConflictSide::Theirs => ChunkResolution::Theirs,
    };
    update(f, chunk, |c| {
        Ok(Some((resolution, side_text(c, side)?.to_owned())))
    })
}

/// Line ending a chunk's close marker uses (empty when it ends the file without one).
fn close_eol(c: &ConflictChunk) -> &'static str {
    if c.markers.close.ends_with("\r\n") {
        "\r\n"
    } else if c.markers.close.ends_with('\n') {
        "\n"
    } else {
        ""
    }
}

/// `text` ending in whole lines: a non-empty text without a final LF gets the close marker's line
/// ending; a text that ends in a lone CR (a CRLF cut before its LF) only gets the missing LF.
fn with_final_eol(text: &str, c: &ConflictChunk) -> String {
    let mut out = text.to_owned();
    if text.is_empty() || text.ends_with('\n') {
        return out;
    }
    let eol = close_eol(c);
    if eol == "\r\n" && text.ends_with('\r') {
        out.push('\n');
    } else {
        out.push_str(eol);
    }
    out
}

/// The lines of a side text, each with its own line ending.
fn lines_of(text: &str) -> Vec<&str> {
    line_spans(text)
        .filter_map(|s| text.get(s.start..s.end))
        .collect()
}

/// Quick-resolve operations (port of the TypeScript `Resolve` object; the operations are
/// associated functions). Each returns a new [`ConflictFile`] (the input is not changed) with the
/// selected chunks resolved; a [`ChunkSelector`] selects one index, several, or all. Resolving
/// an already resolved chunk replaces its resolution.
///
/// Errors: `InvalidArgument` for an index outside the file's chunks, `take_base` on a chunk
/// without a base section, or a `pick` naming a line that does not exist. Nothing is applied
/// when any selected chunk fails.
#[derive(Debug, Clone, Copy)]
pub struct Resolve;

impl Resolve {
    /// Takes the current ("ours") side. Resolving every chunk gives the ours file.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`conflicts.resolve.chunkIndex`) for an index outside the file.
    pub fn take_ours(f: &ConflictFile, chunk: impl Into<ChunkSelector>) -> Result<ConflictFile> {
        take_side(f, &chunk.into(), ConflictSide::Ours)
    }

    /// Takes the incoming ("theirs") side. Resolving every chunk gives the theirs file.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`conflicts.resolve.chunkIndex`) for an index outside the file.
    pub fn take_theirs(f: &ConflictFile, chunk: impl Into<ChunkSelector>) -> Result<ConflictFile> {
        take_side(f, &chunk.into(), ConflictSide::Theirs)
    }

    /// Takes the common-ancestor side (diff3/zdiff3 only).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an index outside the file (`conflicts.resolve.chunkIndex`) or a
    /// selected chunk without a base section (`conflicts.resolve.noBase`).
    pub fn take_base(f: &ConflictFile, chunk: impl Into<ChunkSelector>) -> Result<ConflictFile> {
        take_side(f, &chunk.into(), ConflictSide::Base)
    }

    /// Keeps both sides, one after the other, in `order`.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`conflicts.resolve.chunkIndex`) for an index outside the file.
    pub fn take_both(
        f: &ConflictFile,
        order: BothOrder,
        chunk: impl Into<ChunkSelector>,
    ) -> Result<ConflictFile> {
        update(f, &chunk.into(), |c| {
            let result = match order {
                BothOrder::OursFirst => format!("{}{}", c.ours, c.theirs),
                BothOrder::TheirsFirst => format!("{}{}", c.theirs, c.ours),
            };
            Ok(Some((ChunkResolution::Both { order }, result)))
        })
    }

    /// Resolves one chunk with free text (the editable output pane). A non-empty text without a
    /// final LF gets the line ending of the chunk's close marker, so the region stays whole lines
    /// and the following content does not join its last line; nothing is added when the region
    /// ended the file without a line ending.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`conflicts.resolve.chunkIndex`) for an index outside the file.
    pub fn custom(f: &ConflictFile, chunk: usize, text: &str) -> Result<ConflictFile> {
        update(f, &ChunkSelector::One(chunk), |c| {
            Ok(Some((ChunkResolution::Custom, with_final_eol(text, c))))
        })
    }

    /// Resolves one chunk from individual lines of its sides, in the order given (the line
    /// checkboxes of a merge tool). An empty list resolves the chunk to nothing.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an index outside the file (`conflicts.resolve.chunkIndex`), a base
    /// pick on a chunk without a base (`conflicts.resolve.noBase`) or a line that does not exist
    /// (`conflicts.resolve.pickLine`).
    pub fn pick(f: &ConflictFile, chunk: usize, picks: &[LinePick]) -> Result<ConflictFile> {
        update(f, &ChunkSelector::One(chunk), |c| {
            let (mut ours, mut base, mut theirs): (Option<Vec<&str>>, _, _) = (None, None, None);
            let mut result = String::new();
            for p in picks {
                let side = side_text(c, p.side)?;
                let cache = match p.side {
                    ConflictSide::Ours => &mut ours,
                    ConflictSide::Base => &mut base,
                    ConflictSide::Theirs => &mut theirs,
                };
                let lines = cache.get_or_insert_with(|| lines_of(side));
                let Some(line) = lines.get(p.line) else {
                    return Err(make_error(
                        ErrorCode::InvalidArgument,
                        "conflicts.resolve.pickLine",
                        "Line {pick} of the {side} side does not exist in the conflict on line {line}.",
                        vec![
                            num("chunk", c.index),
                            text("side", p.side.as_str()),
                            num("pick", p.line),
                            num("line", c.start_line + 1),
                        ],
                    ));
                };
                result.push_str(line);
            }
            Ok(Some((ChunkResolution::Pick, result)))
        })
    }

    /// Marks the selected chunks unresolved again.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`conflicts.resolve.chunkIndex`) for an index outside the file.
    pub fn reset(f: &ConflictFile, chunk: impl Into<ChunkSelector>) -> Result<ConflictFile> {
        update(f, &chunk.into(), |_| Ok(None))
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::conflicts::fixtures::{Region, region, text as text_of};
    use crate::conflicts::parse::tests::params;
    use crate::{ParseConflictsOptions, assemble_result, parse_conflicts, render_conflicts};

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

    /// Two diff3 regions separated by context.
    fn t() -> String {
        "head\n".to_owned()
            + &region(&reg(&["o1", "o1b"], Some(&["b1"]), &["t1"]))
            + "middle\n"
            + &region(&reg(&["o2"], Some(&["b2"]), &["t2", "t2b"]))
            + "tail\n"
    }

    fn file_of(t: &str) -> ConflictFile {
        parse_conflicts(t, None, ParseConflictsOptions::default()).unwrap()
    }

    fn file() -> ConflictFile {
        file_of(&t())
    }

    fn out(r: Result<ConflictFile>) -> String {
        assemble_result(&r.unwrap()).unwrap()
    }

    fn kinds(f: &ConflictFile) -> Vec<Option<ChunkResolution>> {
        f.chunks().map(|c| c.resolution).collect()
    }

    fn result(f: &ConflictFile, i: usize) -> Option<&str> {
        f.chunk(i).unwrap().result.as_deref()
    }

    const ALL: ChunkSelector = ChunkSelector::All;

    // --- takeOurs / takeTheirs / takeBase

    #[test]
    fn resolving_every_chunk_to_ours_gives_the_ours_file() {
        assert_eq!(
            out(Resolve::take_ours(&file(), ALL)),
            "head\no1\no1b\nmiddle\no2\ntail\n"
        );
    }

    #[test]
    fn resolving_every_chunk_to_theirs_gives_the_theirs_file() {
        assert_eq!(
            out(Resolve::take_theirs(&file(), ALL)),
            "head\nt1\nmiddle\nt2\nt2b\ntail\n"
        );
    }

    #[test]
    fn takes_the_base_side() {
        assert_eq!(
            out(Resolve::take_base(&file(), ALL)),
            "head\nb1\nmiddle\nb2\ntail\n"
        );
    }

    #[test]
    fn resolves_one_chunk_by_index_and_leaves_the_others_unresolved() {
        let f = Resolve::take_theirs(&file(), 1).unwrap();
        assert_eq!(f.chunk(0).unwrap().resolution, None);
        assert_eq!(
            f.chunk(1).unwrap().resolution,
            Some(ChunkResolution::Theirs)
        );
        assert_eq!(result(&f, 1), Some("t2\nt2b\n"));
        assert_eq!(
            f.segments()[3],
            crate::ConflictSegment::Conflict(f.chunk(1).unwrap().clone())
        );
        assert_eq!(
            render_conflicts(&f),
            "head\n".to_owned()
                + &region(&reg(&["o1", "o1b"], Some(&["b1"]), &["t1"]))
                + "middle\nt2\nt2b\ntail\n"
        );
        let e = assemble_result(&f).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Conflict);
        assert_eq!(params(&e), json!({ "unresolved": 1, "line": 2 }));
    }

    #[test]
    fn resolves_a_list_of_chunks_duplicates_are_harmless() {
        let f = Resolve::take_ours(&file(), [1, 0, 1]).unwrap();
        assert_eq!(
            kinds(&f),
            [Some(ChunkResolution::Ours), Some(ChunkResolution::Ours)]
        );
        let none = Resolve::take_ours(&file(), Vec::new()).unwrap();
        assert!(none.chunks().all(|c| c.resolution.is_none()));
    }

    #[test]
    fn re_resolving_replaces_the_earlier_resolution() {
        let f = Resolve::take_theirs(&Resolve::take_ours(&file(), ALL).unwrap(), 0).unwrap();
        assert_eq!(
            kinds(&f),
            [Some(ChunkResolution::Theirs), Some(ChunkResolution::Ours)]
        );
        assert_eq!(
            out(Resolve::take_ours(&f, ALL)),
            out(Resolve::take_ours(&file(), ALL))
        );
    }

    #[test]
    fn refuses_take_base_on_a_merge_style_chunk_and_applies_nothing() {
        let t = region(&reg(&["o"], Some(&["b"]), &["t"])) + &region(&reg(&["o"], None, &["t"]));
        let e = Resolve::take_base(&file_of(&t), ALL).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        assert_eq!(e.message().key, "conflicts.resolve.noBase");
        assert_eq!(params(&e), json!({ "chunk": 1, "line": 8 }));
        assert_eq!(
            result(&Resolve::take_base(&file_of(&t), 0).unwrap(), 0),
            Some("b\n")
        );
    }

    #[test]
    fn rejects_chunk_index_2() {
        // The TS rows -1, 1.5, NaN and Infinity cannot be expressed as `usize`.
        let e = Resolve::take_ours(&file(), 2).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        assert_eq!(e.message().key, "conflicts.resolve.chunkIndex");
        assert_eq!(params(&e)["count"], 2);
    }

    #[test]
    fn rejects_a_list_with_one_bad_index_without_applying_the_good_ones() {
        let e = Resolve::take_theirs(&file(), [0, 7]).unwrap_err();
        assert_eq!(params(&e), json!({ "index": 7, "count": 2 }));
    }

    #[test]
    fn rejects_any_index_on_a_file_without_chunks_and_resolving_all_of_them_is_a_no_op() {
        let f = file_of("plain\n");
        assert_eq!(
            Resolve::take_ours(&f, 0).unwrap_err().code(),
            ErrorCode::InvalidArgument
        );
        assert_eq!(Resolve::take_ours(&f, ALL).unwrap(), f);
        assert_eq!(assemble_result(&f).unwrap(), "plain\n");
    }

    #[test]
    fn never_mutates_the_input_file() {
        let f = file();
        let before = f.clone();
        Resolve::take_ours(&f, ALL).unwrap();
        Resolve::custom(&f, 0, "x").unwrap();
        Resolve::reset(&Resolve::take_ours(&f, ALL).unwrap(), ALL).unwrap();
        assert_eq!(f, before);
    }

    // --- takeBoth

    #[test]
    fn keeps_both_sides_in_the_given_order() {
        assert_eq!(
            out(Resolve::take_both(&file(), BothOrder::OursFirst, ALL)),
            "head\no1\no1b\nt1\nmiddle\no2\nt2\nt2b\ntail\n"
        );
        assert_eq!(
            out(Resolve::take_both(&file(), BothOrder::TheirsFirst, ALL)),
            "head\nt1\no1\no1b\nmiddle\nt2\nt2b\no2\ntail\n"
        );
    }

    #[test]
    fn records_the_order_and_resolves_only_the_selected_chunk() {
        let f = Resolve::take_both(&file(), BothOrder::TheirsFirst, 0).unwrap();
        assert_eq!(
            f.chunk(0).unwrap().resolution,
            Some(ChunkResolution::Both {
                order: BothOrder::TheirsFirst
            })
        );
        assert_eq!(
            serde_json::to_value(f.chunk(0).unwrap().resolution).unwrap(),
            json!({ "kind": "both", "order": "theirs-first" })
        );
        assert_eq!(f.chunk(1).unwrap().resolution, None);
    }

    #[test]
    fn keeps_crlf_line_endings_of_both_sides() {
        let t = region(&Region {
            ours: &["a"],
            theirs: &["b"],
            eol: "\r\n",
            ..Region::default()
        });
        assert_eq!(
            out(Resolve::take_both(&file_of(&t), BothOrder::OursFirst, ALL)),
            "a\r\nb\r\n"
        );
    }

    // --- custom

    fn crlf_file() -> ConflictFile {
        file_of(
            &(region(&Region {
                ours: &["a"],
                theirs: &["b"],
                eol: "\r\n",
                ..Region::default()
            }) + "z\r\n"),
        )
    }

    #[test]
    fn uses_the_text_as_the_chunk_result() {
        let f = Resolve::custom(&file(), 1, "merged\nby hand\n").unwrap();
        assert_eq!(
            f.chunk(1).unwrap().resolution,
            Some(ChunkResolution::Custom)
        );
        assert_eq!(
            out(Resolve::take_ours(&f, 0)),
            "head\no1\no1b\nmiddle\nmerged\nby hand\ntail\n"
        );
    }

    #[test]
    fn adds_the_close_marker_line_ending_to_text_without_a_final_lf() {
        assert_eq!(
            result(&Resolve::custom(&file(), 0, "x").unwrap(), 0),
            Some("x\n")
        );
        assert_eq!(
            result(&Resolve::custom(&crlf_file(), 0, "x\r\ny").unwrap(), 0),
            Some("x\r\ny\r\n")
        );
    }

    #[test]
    fn completes_a_crlf_cut_before_its_lf_instead_of_doubling_the_cr() {
        assert_eq!(
            result(&Resolve::custom(&crlf_file(), 0, "x\r").unwrap(), 0),
            Some("x\r\n")
        );
        assert_eq!(
            result(&Resolve::custom(&file(), 0, "x\r").unwrap(), 0),
            Some("x\r\n")
        );
    }

    #[test]
    fn adds_nothing_when_the_text_is_empty_already_ends_with_lf_or_the_region_ends_the_file_without_eol()
     {
        assert_eq!(
            result(&Resolve::custom(&file(), 0, "").unwrap(), 0),
            Some("")
        );
        assert_eq!(
            result(&Resolve::custom(&file(), 0, "x\r\n").unwrap(), 0),
            Some("x\r\n")
        );
        let at_eof = file_of("<<<<<<< a\no\n=======\nt\n>>>>>>> b");
        assert_eq!(
            result(&Resolve::custom(&at_eof, 0, "x").unwrap(), 0),
            Some("x")
        );
        assert_eq!(out(Resolve::custom(&at_eof, 0, "x")), "x");
    }

    #[test]
    fn rejects_an_invalid_chunk() {
        assert_eq!(
            Resolve::custom(&file(), 5, "x").unwrap_err().code(),
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn lets_assemble_result_refuse_text_that_still_holds_markers() {
        let f = Resolve::custom(
            &Resolve::take_ours(&file(), ALL).unwrap(),
            1,
            "<<<<<<< HEAD\nx\n",
        )
        .unwrap();
        let e = assemble_result(&f).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Conflict);
        assert_eq!(e.message().key, "conflicts.assemble.markersLeft");
        assert_eq!(params(&e), json!({ "chunk": 1, "line": 11 }));
        let both = Resolve::custom(&f, 0, ">>>>>>>\n").unwrap();
        assert_eq!(
            params(&assemble_result(&both).unwrap_err()),
            json!({ "chunk": 0, "line": 2 })
        );
        let close = Resolve::custom(
            &Resolve::take_ours(&file(), ALL).unwrap(),
            0,
            "x\n>>>>>>> feature\n",
        )
        .unwrap();
        assert_eq!(
            params(&assemble_result(&close).unwrap_err()),
            json!({ "chunk": 0, "line": 2 })
        );
    }

    #[test]
    fn accepts_marker_look_alikes_and_lone_separators_in_custom_text() {
        let f = Resolve::custom(
            &Resolve::take_ours(&file(), ALL).unwrap(),
            0,
            "Title\n=======\n<<<<<<<< 8\n",
        )
        .unwrap();
        assert!(
            assemble_result(&f)
                .unwrap()
                .contains("Title\n=======\n<<<<<<<< 8\n")
        );
    }

    // --- pick

    fn pick(side: ConflictSide, line: usize) -> LinePick {
        LinePick { side, line }
    }

    #[test]
    fn builds_the_result_from_chosen_lines_in_the_given_order() {
        let f = Resolve::pick(
            &file(),
            0,
            &[
                pick(ConflictSide::Theirs, 0),
                pick(ConflictSide::Ours, 1),
                pick(ConflictSide::Base, 0),
                pick(ConflictSide::Ours, 1),
            ],
        )
        .unwrap();
        assert_eq!(f.chunk(0).unwrap().resolution, Some(ChunkResolution::Pick));
        assert_eq!(result(&f, 0), Some("t1\no1b\nb1\no1b\n"));
    }

    #[test]
    fn resolves_to_nothing_with_an_empty_pick_list() {
        assert_eq!(
            result(&Resolve::pick(&file(), 1, &[]).unwrap(), 1),
            Some("")
        );
    }

    #[test]
    fn keeps_each_picked_line_ending_crlf() {
        let t = region(&Region {
            ours: &["a", "b"],
            theirs: &["c"],
            eol: "\r\n",
            ..Region::default()
        });
        let f = Resolve::pick(
            &file_of(&t),
            0,
            &[pick(ConflictSide::Ours, 1), pick(ConflictSide::Theirs, 0)],
        )
        .unwrap();
        assert_eq!(result(&f, 0), Some("b\r\nc\r\n"));
    }

    #[test]
    fn rejects_a_pick_of_a_line_that_does_not_exist() {
        // The TS rows with lines -1, 0.5 and NaN cannot be expressed as `usize`.
        let e = Resolve::pick(&file(), 0, &[pick(ConflictSide::Ours, 2)]).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        assert_eq!(e.message().key, "conflicts.resolve.pickLine");
        assert_eq!(params(&e)["side"], "ours");
    }

    #[test]
    fn rejects_picking_base_lines_of_a_merge_style_chunk() {
        let t = region(&reg(&["o"], None, &["t"]));
        assert_eq!(
            Resolve::pick(&file_of(&t), 0, &[pick(ConflictSide::Base, 0)])
                .unwrap_err()
                .message()
                .key,
            "conflicts.resolve.noBase"
        );
    }

    #[test]
    fn rejects_any_line_of_an_empty_side() {
        let t = region(&reg(&[], Some(&["b"]), &["t"]));
        assert_eq!(
            Resolve::pick(&file_of(&t), 0, &[pick(ConflictSide::Ours, 0)])
                .unwrap_err()
                .code(),
            ErrorCode::InvalidArgument
        );
    }

    // --- reset

    #[test]
    fn makes_resolved_chunks_unresolved_again_and_restores_the_conflicted_text() {
        let resolved = Resolve::take_theirs(&file(), ALL).unwrap();
        let back = Resolve::reset(&resolved, ALL).unwrap();
        assert_eq!(back, file());
        assert_eq!(render_conflicts(&back), t());
    }

    #[test]
    fn resets_only_the_selected_chunk() {
        let f = Resolve::reset(&Resolve::take_theirs(&file(), ALL).unwrap(), 0).unwrap();
        assert_eq!(kinds(&f), [None, Some(ChunkResolution::Theirs)]);
        let json = serde_json::to_value(f.chunk(0).unwrap()).unwrap();
        assert!(json.get("result").is_none());
    }

    #[test]
    fn keeps_merge_style_chunks_without_a_base_key() {
        let t = region(&reg(&["o"], None, &["t"]));
        let f = Resolve::reset(&Resolve::take_ours(&file_of(&t), ALL).unwrap(), ALL).unwrap();
        let json = serde_json::to_value(f.chunk(0).unwrap()).unwrap();
        assert!(json.get("base").is_none());
        assert_eq!(render_conflicts(&f), t);
    }

    // --- assembleResult

    #[test]
    fn reports_every_unresolved_chunk_count_and_the_first_line() {
        let e = assemble_result(&file()).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Conflict);
        assert_eq!(e.message().key, "conflicts.assemble.unresolved");
        assert_eq!(params(&e), json!({ "unresolved": 2, "line": 2 }));
        assert_eq!(
            serde_json::to_value(e.details()).unwrap(),
            json!({ "unresolved": 2, "line": 2 })
        );
    }

    #[test]
    fn accepts_a_base_with_nested_virtual_base_markers_other_size_as_content() {
        let t = region(&reg(
            &["BA"],
            Some(&[
                "<<<<<<<<< Temporary merge branch 1",
                "A",
                "=========",
                "B",
                ">>>>>>>>> Temporary merge branch 2",
            ]),
            &["AB"],
        ));
        assert!(out(Resolve::take_base(&file_of(&t), ALL)).contains("<<<<<<<<< Temporary"));
    }

    #[test]
    fn keeps_context_verbatim_including_crlf_and_a_missing_final_newline() {
        let t = "a\r\n".to_owned()
            + &region(&Region {
                ours: &["o"],
                theirs: &["t"],
                eol: "\r\n",
                ..Region::default()
            })
            + "z";
        assert_eq!(out(Resolve::take_theirs(&file_of(&t), ALL)), "a\r\nt\r\nz");
    }

    #[test]
    fn keeps_the_text_of_a_fully_resolved_large_file() {
        let lines: Vec<String> = (0..5000).map(|i| format!("l{i}")).collect();
        let t: String = lines
            .iter()
            .map(|l| region(&reg(&[l], None, &["x"])))
            .collect();
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        assert_eq!(out(Resolve::take_ours(&file_of(&t), ALL)), text_of(&refs));
    }

    #[test]
    fn chunk_selectors_convert_from_indices() {
        assert_eq!(ChunkSelector::from(2), ChunkSelector::One(2));
        assert_eq!(
            ChunkSelector::from(vec![0, 2]),
            ChunkSelector::Many(vec![0, 2])
        );
        assert_eq!(
            ChunkSelector::from(&[0, 2][..]),
            ChunkSelector::Many(vec![0, 2])
        );
        assert_eq!(ChunkSelector::from([1]), ChunkSelector::Many(vec![1]));
    }
}
