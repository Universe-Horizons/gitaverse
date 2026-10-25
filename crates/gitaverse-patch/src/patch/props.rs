//! Port of `patch/patch-algebra.prop.test.ts`.

use gitaverse_domain::{DiffLineKind, FileDiff, Hunk};
use proptest::prelude::*;
use proptest::sample::select;

use super::fixtures::arb::{
    DiffCase, arb_create_delete_case, arb_diff_case, arb_disjoint_pair, arb_modify_case,
    arb_plain_modify_case, arb_selection, change_indices, whole_selection,
};
use super::fixtures::content::{Content, apply_patch, expected_after};
use super::hunk_ops::{make_hunk, positions_of, select_tracked};
use super::{HunkSelection, PATCH_MODES, PatchAlgebra, PatchMode, SelectedHunk, parse_patch};

const REVERSE_MODES: [PatchMode; 3] = [PatchMode::Unstage, PatchMode::Discard, PatchMode::Revert];

/// At least `n` cases (rare shapes such as a missing final newline need many), more when
/// `PROPTEST_CASES` asks for more.
fn runs(n: u32) -> ProptestConfig {
    ProptestConfig::with_cases(n.max(ProptestConfig::default().cases))
}

fn changes_selected(file: &FileDiff, sel: &HunkSelection) -> bool {
    sel.hunks.iter().any(|e| {
        let Some(h) = file.hunks.get(e.index) else {
            return false;
        };
        let changes = change_indices(h);
        match &e.lines {
            None => !changes.is_empty(),
            Some(ls) => ls.iter().any(|i| changes.contains(i)),
        }
    })
}

fn case_with_selection(
    arb: impl Strategy<Value = DiffCase>,
) -> impl Strategy<Value = (DiffCase, HunkSelection)> {
    arb.prop_flat_map(|c| {
        let sel = arb_selection(&c.file);
        (Just(c), sel)
    })
}

fn modes() -> impl Strategy<Value = PatchMode> {
    select(&PATCH_MODES[..])
}

fn body_counts(h: &Hunk) -> (u32, u32) {
    let c = |k| u32::try_from(h.lines.iter().filter(|l| l.kind != k).count()).unwrap();
    (c(DiffLineKind::Add), c(DiffLineKind::Del))
}

fn rev(p: &str) -> String {
    PatchAlgebra::reverse(p).unwrap()
}

/// The rest of the diff after applying `s1`, from the intermediate content to the new content,
/// with whether every line came from `s2`.
fn residual_of(
    file: &FileDiff,
    s1: &HunkSelection,
    s2: &HunkSelection,
) -> (FileDiff, Vec<Vec<bool>>) {
    let mut hunks: Vec<Hunk> = Vec::new();
    let mut origins: Vec<Vec<bool>> = Vec::new();
    let mut delta: i64 = 0;
    for (hi, h) in file.hunks.iter().enumerate() {
        let lines_of = |s: &HunkSelection| -> Vec<usize> {
            s.hunks
                .iter()
                .find(|e| e.index == hi)
                .and_then(|e| e.lines.clone())
                .unwrap_or_default()
        };
        let s1_lines = lines_of(s1);
        let s2_lines = lines_of(s2);
        let complement: Vec<bool> = (0..h.lines.len()).map(|i| !s1_lines.contains(&i)).collect();
        let tracked = select_tracked(h, &complement, false);
        let new_pos = positions_of(&h.header).new_pos;
        let old_pos = u32::try_from(i64::from(new_pos) + delta).unwrap();
        origins.push(
            tracked
                .iter()
                .map(|t| s2_lines.contains(&t.origin))
                .collect(),
        );
        let placed = make_hunk(
            tracked.into_iter().map(|t| t.line),
            old_pos,
            new_pos,
            h.header.section.clone(),
        );
        delta += i64::from(placed.header.old_lines) - i64::from(placed.header.new_lines);
        hunks.push(placed);
    }
    let mut residual = file.clone();
    residual.hunks = hunks;
    (residual, origins)
}

proptest! {
    #![proptest_config(runs(500))]

    #[test]
    fn reverse_reverse_p_is_p_for_rendered_diffs_and_built_patches(
        (c, sel) in case_with_selection(arb_diff_case()),
        m in modes(),
    ) {
        let rendered = PatchAlgebra::render_file_diff(&c.file);
        prop_assert_eq!(rev(&rev(&rendered)), rendered);
        if let Ok(built) = PatchAlgebra::build(&c.file, &sel, m) {
            prop_assert_eq!(rev(&rev(&built)), built);
        }
    }

    #[test]
    fn selecting_every_line_of_a_hunk_gives_the_hunk_back_in_every_mode(
        c in arb_diff_case(),
        m in modes(),
    ) {
        for h in &c.file.hunks {
            let all: Vec<usize> = (0..h.lines.len()).collect();
            prop_assert_eq!(&PatchAlgebra::select_lines(h, &all, m).unwrap(), h);
        }
    }

    #[test]
    fn a_whole_file_selection_renders_the_diff_itself_copies_aside(
        c in arb_diff_case(),
        m in modes(),
    ) {
        prop_assert_eq!(
            PatchAlgebra::build(&c.file, &whole_selection(&c.file), m).unwrap(),
            PatchAlgebra::render_file_diff(&c.file)
        );
    }

    #[test]
    fn header_counts_match_the_body_recount_select_lines_and_every_built_hunk(
        (c, sel) in case_with_selection(arb_diff_case()),
        m in modes(),
    ) {
        for (i, h) in c.file.hunks.iter().enumerate() {
            prop_assert_eq!(&PatchAlgebra::recount(h), h);
            let picked = sel
                .hunks
                .iter()
                .find(|e| e.index == i)
                .and_then(|e| e.lines.clone())
                .unwrap_or_default();
            let s = PatchAlgebra::select_lines(h, &picked, m).unwrap();
            prop_assert_eq!((s.header.old_lines, s.header.new_lines), body_counts(&s));
        }
        if let Ok(built) = PatchAlgebra::build(&c.file, &sel, m) {
            // parse_patch rejects any hunk whose body does not match its counts.
            let parsed = parse_patch(&built).unwrap();
            prop_assert_eq!(parsed.files.len(), 1);
        }
    }

    #[test]
    fn a_stage_patch_turns_the_old_content_into_the_old_content_plus_exactly_the_selection(
        (c, sel) in case_with_selection(arb_diff_case()),
    ) {
        let built = PatchAlgebra::build(&c.file, &sel, PatchMode::Stage);
        if !changes_selected(&c.file, &sel) {
            prop_assert!(built.is_err());
            return Ok(());
        }
        let patch = built.unwrap();
        let after = apply_patch(&c.old, &patch, false);
        prop_assert_eq!(&after, &expected_after(&c.file, &c.old, &sel, true));
        // The applied patch reverses cleanly on the result (what `--check --reverse` verifies).
        prop_assert_eq!(&apply_patch(&after, &patch, true), &c.old);
        prop_assert_eq!(&apply_patch(&after, &rev(&patch), false), &c.old);
    }

    #[test]
    fn unstage_discard_revert_patches_applied_in_reverse_undo_exactly_the_selection(
        (c, sel) in case_with_selection(arb_diff_case()),
        m in select(&REVERSE_MODES[..]),
    ) {
        let built = PatchAlgebra::build(&c.file, &sel, m);
        if !changes_selected(&c.file, &sel) {
            prop_assert!(built.is_err());
            return Ok(());
        }
        let patch = built.unwrap();
        let after = apply_patch(&c.new, &patch, true);
        prop_assert_eq!(&after, &expected_after(&c.file, &c.new, &sel, false));
        prop_assert_eq!(&apply_patch(&c.new, &rev(&patch), false), &after);
        prop_assert_eq!(&apply_patch(&after, &patch, false), &c.new);
    }

    #[test]
    fn applying_two_disjoint_selections_one_after_the_other_equals_applying_their_union(
        (c, (s1, s2)) in arb_plain_modify_case().prop_flat_map(|c| {
            let pair = arb_disjoint_pair(&c.file);
            (Just(c), pair)
        }),
    ) {
        let union = HunkSelection {
            path: c.file.summary.path.clone(),
            hunks: s1
                .hunks
                .iter()
                .enumerate()
                .map(|(i, e)| {
                    let mut ls = e.lines.clone().unwrap_or_default();
                    ls.extend(s2.hunks.get(i).and_then(|x| x.lines.clone()).unwrap_or_default());
                    SelectedHunk::with_lines(e.index, ls)
                })
                .collect(),
        };
        let apply = |sel: &HunkSelection, base: &Content| match PatchAlgebra::build(&c.file, sel, PatchMode::Stage) {
            Ok(p) => apply_patch(base, &p, false),
            Err(_) => base.clone(),
        };
        let i1 = apply(&s1, &c.old);
        // The rest of the diff, from i1 to the new content, with the origin of every line.
        let (residual, origins) = residual_of(&c.file, &s1, &s2);
        prop_assert_eq!(
            &apply_patch(&i1, &PatchAlgebra::render_file_diff(&residual), false),
            &c.new
        );
        let s2r = HunkSelection {
            path: c.file.summary.path.clone(),
            hunks: origins
                .iter()
                .enumerate()
                .map(|(index, o)| {
                    let lines: Vec<usize> = o
                        .iter()
                        .enumerate()
                        .filter(|&(li, &in_s2)| {
                            in_s2 && residual.hunks[index].lines[li].kind != DiffLineKind::Context
                        })
                        .map(|(li, _)| li)
                        .collect();
                    SelectedHunk::with_lines(index, lines)
                })
                .collect(),
        };
        let i2 = match PatchAlgebra::build(&residual, &s2r, PatchMode::Stage) {
            Ok(p) => apply_patch(&i1, &p, false),
            Err(_) => i1.clone(),
        };
        prop_assert_eq!(i2, apply(&union, &c.old));
    }

    #[test]
    fn splitting_a_hunk_anywhere_changes_no_built_patch(
        (c, sel, hi, raw_at, m) in case_with_selection(arb_modify_case()).prop_flat_map(|(c, sel)| {
            let n = c.file.hunks.len();
            (Just(c), Just(sel), 0..n, 0..=40_usize, select(&PATCH_MODES[..]))
        }),
    ) {
        let h = &c.file.hunks[hi];
        let at = raw_at % (h.lines.len() + 1);
        let (a, b) = PatchAlgebra::split_hunk(h, at);
        let joined: Vec<_> = a.lines.iter().chain(&b.lines).cloned().collect();
        prop_assert_eq!(&joined, &h.lines);
        let mut split_file = c.file.clone();
        split_file.hunks.splice(hi..=hi, [a, b]);
        let shift = |i: usize| if i > hi { i + 1 } else { i };
        let mapped = HunkSelection {
            path: sel.path.clone(),
            hunks: sel
                .hunks
                .iter()
                .flat_map(|e| {
                    if e.index != hi {
                        return vec![SelectedHunk { index: shift(e.index), lines: e.lines.clone() }];
                    }
                    let ls = e.lines.clone().unwrap_or_else(|| (0..h.lines.len()).collect());
                    vec![
                        SelectedHunk::with_lines(hi, ls.iter().copied().filter(|&i| i < at).collect::<Vec<_>>()),
                        SelectedHunk::with_lines(
                            hi + 1,
                            ls.iter().copied().filter(|&i| i >= at).map(|i| i - at).collect::<Vec<_>>(),
                        ),
                    ]
                })
                .collect(),
        };
        let original = PatchAlgebra::build(&c.file, &sel, m);
        let split = PatchAlgebra::build(&split_file, &mapped, m);
        prop_assert_eq!(split, original);
    }

    #[test]
    fn new_and_deleted_files_partial_selections_keep_or_drop_the_file_level_header_correctly(
        (c, sel) in case_with_selection(arb_create_delete_case()),
        m in modes(),
    ) {
        if let Ok(built) = PatchAlgebra::build(&c.file, &sel, m) {
            let whole = c.file.hunks.iter().flat_map(change_indices).all(|i| {
                sel.hunks
                    .iter()
                    .any(|e| e.lines.as_ref().is_none_or(|ls| ls.contains(&i)))
            });
            let creates = c.file.summary.status == gitaverse_domain::DiffStatus::Added;
            let keeps_header = whole || if m.is_forward() { creates } else { !creates };
            prop_assert_eq!(
                built.contains("new file mode") || built.contains("deleted file mode"),
                keeps_header
            );
        }
    }
}
