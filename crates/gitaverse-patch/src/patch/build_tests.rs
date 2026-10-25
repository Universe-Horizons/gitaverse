//! Port of `patch/build.test.ts`.

use gitaverse_domain::{DiffLine, DiffLineKind, DiffStatus, FileDiff, RepoRelativePath};
use gitaverse_kernel::{ErrorCode, Result};

use super::fixtures::content::{Content, apply_patch, content_of, text_of};
use super::fixtures::from_git::fd;
use super::render::tests::lines;
use super::{HunkSelection, PATCH_MODES, PatchAlgebra, PatchMode, SelectedHunk};

fn sel(file: &FileDiff, hunks: Vec<SelectedHunk>) -> HunkSelection {
    HunkSelection {
        path: file.summary.path.clone(),
        hunks,
    }
}

fn whole(i: usize) -> SelectedHunk {
    SelectedHunk::whole(i)
}

fn at(i: usize, ls: &[usize]) -> SelectedHunk {
    SelectedHunk::with_lines(i, ls)
}

fn ok_of(r: Result<String>) -> String {
    match r {
        Ok(v) => v,
        Err(e) => panic!("expected Ok, got {} {}", e.code(), e.message().key),
    }
}

fn err_of<T: std::fmt::Debug>(r: Result<T>) -> (ErrorCode, &'static str) {
    let e = r.unwrap_err();
    (e.code(), e.message().key)
}

fn build(file: &FileDiff, hunks: Vec<SelectedHunk>, mode: PatchMode) -> Result<String> {
    PatchAlgebra::build(file, &sel(file, hunks), mode)
}

fn apply(c: &Content, patch: &str) -> String {
    text_of(&apply_patch(c, patch, false))
}

fn apply_rev(c: &Content, patch: &str) -> String {
    text_of(&apply_patch(c, patch, true))
}

const REVERSE_MODES: [PatchMode; 3] = [PatchMode::Unstage, PatchMode::Discard, PatchMode::Revert];

fn simple() -> FileDiff {
    fd(&lines(&[
        "diff --git a/f.txt b/f.txt",
        "index 1111111..2222222 100644",
        "--- a/f.txt",
        "+++ b/f.txt",
        "@@ -1,4 +1,5 @@ section",
        " one",
        "-two",
        "-three",
        "+TWO",
        "+THREE",
        "+extra",
        " four",
    ]))
}

fn simple_old() -> Content {
    content_of(&lines(&["one", "two", "three", "four"]))
}

fn simple_new() -> Content {
    content_of(&lines(&["one", "TWO", "THREE", "extra", "four"]))
}

// --- build: partial selections and context recomputation

#[test]
fn stage_unselected_deletions_become_context_unselected_additions_are_dropped() {
    let s = simple();
    let patch = ok_of(build(&s, vec![at(0, &[1, 3])], PatchMode::Stage));
    assert_eq!(
        patch,
        lines(&[
            "diff --git a/f.txt b/f.txt",
            "--- a/f.txt",
            "+++ b/f.txt",
            "@@ -1,4 +1,4 @@ section",
            " one",
            "-two",
            " three",
            "+TWO",
            " four",
        ])
    );
    assert_eq!(
        apply(&simple_old(), &patch),
        lines(&["one", "three", "TWO", "four"])
    );
}

#[test]
fn unstage_discard_revert_unselected_additions_become_context_unselected_deletions_are_dropped() {
    let s = simple();
    for mode in REVERSE_MODES {
        let patch = ok_of(build(&s, vec![at(0, &[1, 3])], mode));
        assert_eq!(
            patch,
            lines(&[
                "diff --git a/f.txt b/f.txt",
                "--- a/f.txt",
                "+++ b/f.txt",
                "@@ -1,5 +1,5 @@ section",
                " one",
                "-two",
                "+TWO",
                " THREE",
                " extra",
                " four",
            ])
        );
        assert_eq!(
            apply_rev(&simple_new(), &patch),
            lines(&["one", "two", "THREE", "extra", "four"])
        );
    }
}

#[test]
fn add_only_selection_stage_keeps_every_deletion_as_context() {
    let s = simple();
    let patch = ok_of(build(&s, vec![at(0, &[4])], PatchMode::Stage));
    assert!(patch.contains(&lines(&[
        "@@ -1,4 +1,5 @@ section",
        " one",
        " two",
        " three",
        "+THREE",
        " four"
    ])));
}

#[test]
fn del_only_selection_stage_drops_every_addition() {
    let s = simple();
    let patch = ok_of(build(&s, vec![at(0, &[1, 2])], PatchMode::Stage));
    assert!(patch.contains(&lines(&[
        "@@ -1,4 +1,2 @@ section",
        " one",
        "-two",
        "-three",
        " four"
    ])));
}

#[test]
fn add_only_selection_discard_drops_every_deletion() {
    let s = simple();
    let patch = ok_of(build(&s, vec![at(0, &[5])], PatchMode::Discard));
    assert!(patch.contains(&lines(&[
        "@@ -1,4 +1,5 @@ section",
        " one",
        " TWO",
        " THREE",
        "+extra",
        " four"
    ])));
}

#[test]
fn del_only_selection_discard_keeps_every_addition_as_context() {
    let s = simple();
    let patch = ok_of(build(&s, vec![at(0, &[2])], PatchMode::Discard));
    assert!(patch.contains(&lines(&[
        "@@ -1,6 +1,5 @@ section",
        " one",
        "-three",
        " TWO",
        " THREE",
        " extra",
        " four"
    ])));
}

#[test]
fn selected_context_positions_are_ignored() {
    let s = simple();
    assert_eq!(
        build(&s, vec![at(0, &[0, 1, 6])], PatchMode::Stage),
        build(&s, vec![at(0, &[1])], PatchMode::Stage)
    );
}

#[test]
fn duplicate_line_positions_are_harmless() {
    let s = simple();
    assert_eq!(
        build(&s, vec![at(0, &[3, 3, 1, 1])], PatchMode::Stage),
        build(&s, vec![at(0, &[1, 3])], PatchMode::Stage)
    );
}

fn two_hunks() -> FileDiff {
    fd(&lines(&[
        "diff --git a/g.txt b/g.txt",
        "--- a/g.txt",
        "+++ b/g.txt",
        "@@ -1,3 +1,5 @@",
        " a",
        "+new1",
        "+new2",
        " b",
        " c",
        "@@ -10,3 +12,2 @@ fn()",
        " j",
        "-k",
        " l",
    ]))
}

#[test]
fn later_hunks_are_shifted_by_the_net_change_of_the_selected_earlier_lines() {
    let t = two_hunks();
    let stage1 = ok_of(build(&t, vec![at(0, &[1]), whole(1)], PatchMode::Stage));
    assert_eq!(
        stage1,
        lines(&[
            "diff --git a/g.txt b/g.txt",
            "--- a/g.txt",
            "+++ b/g.txt",
            "@@ -1,3 +1,4 @@",
            " a",
            "+new1",
            " b",
            " c",
            "@@ -10,3 +11,2 @@ fn()",
            " j",
            "-k",
            " l",
        ])
    );
    let only_second = ok_of(build(&t, vec![whole(1)], PatchMode::Stage));
    assert!(only_second.contains("@@ -10,3 +10,2 @@ fn()\n"));
    assert!(!only_second.contains("new1"));
}

#[test]
fn reverse_modes_place_hunks_on_the_new_side_and_shift_the_old_side() {
    let t = two_hunks();
    let discard2 = ok_of(build(&t, vec![whole(1)], PatchMode::Discard));
    assert!(discard2.contains("@@ -12,3 +12,2 @@ fn()\n"));
    let discard_both = ok_of(build(&t, vec![at(0, &[2]), whole(1)], PatchMode::Discard));
    assert!(discard_both.contains(&lines(&[
        "@@ -1,4 +1,5 @@",
        " a",
        " new1",
        "+new2",
        " b",
        " c"
    ])));
    assert!(discard_both.contains("@@ -11,3 +12,2 @@ fn()\n"));
}

#[test]
fn an_empty_selection_or_one_with_only_context_lines_is_invalid_argument() {
    let s = simple();
    assert_eq!(
        err_of(build(&s, vec![], PatchMode::Stage)),
        (ErrorCode::InvalidArgument, "patch.emptySelection")
    );
    assert_eq!(
        err_of(build(&s, vec![at(0, &[0, 6])], PatchMode::Discard)).1,
        "patch.emptySelection"
    );
    assert_eq!(
        err_of(build(&s, vec![at(0, &[])], PatchMode::Stage)).1,
        "patch.emptySelection"
    );
}

// --- build: selection validation

#[test]
fn bad_selection_entries_are_rejected() {
    // The TS rows with index -1 or 0.5 and lines -1, 1.5 or NaN cannot be expressed as `usize`.
    let s = simple();
    let cases = [
        (whole(1), "patch.hunkOutOfRange"),
        (at(0, &[7]), "patch.lineOutOfRange"),
    ];
    for (entry, key) in cases {
        for mode in PATCH_MODES {
            assert_eq!(
                err_of(build(&s, vec![entry.clone()], mode)),
                (ErrorCode::InvalidArgument, key)
            );
        }
    }
}

#[test]
fn a_hunk_selected_twice_is_rejected() {
    let s = simple();
    assert_eq!(
        err_of(build(&s, vec![whole(0), at(0, &[1])], PatchMode::Stage)).1,
        "patch.duplicateHunk"
    );
}

#[test]
fn a_selection_of_another_path_is_rejected() {
    let s = simple();
    let other = HunkSelection {
        path: RepoRelativePath::parse("other.txt").unwrap(),
        hunks: vec![whole(0)],
    };
    let e = PatchAlgebra::build(&s, &other, PatchMode::Stage).unwrap_err();
    assert_eq!(
        (e.code(), e.message().key),
        (ErrorCode::InvalidArgument, "patch.pathMismatch")
    );
    assert_eq!(
        serde_json::to_value(e.details()).unwrap(),
        serde_json::json!({ "path": "f.txt", "selected": "other.txt" })
    );
}

#[test]
fn overlapping_or_unordered_hunks_are_rejected() {
    let mut bad = simple();
    bad.hunks.push(bad.hunks[0].clone());
    assert_eq!(
        err_of(build(&bad, vec![whole(0)], PatchMode::Stage)).1,
        "patch.overlappingHunks"
    );
    assert_eq!(
        err_of(build(&bad, vec![whole(0)], PatchMode::Discard)).1,
        "patch.overlappingHunks"
    );
}

#[test]
fn a_line_text_containing_lf_is_rejected() {
    let mut bad = simple();
    bad.hunks[0]
        .lines
        .push(DiffLine::new(DiffLineKind::Context, "a\nb"));
    assert_eq!(
        err_of(build(&bad, vec![whole(0)], PatchMode::Stage)),
        (ErrorCode::InvalidArgument, "patch.lineBreakInLine")
    );
}

/// A change to a file diff and the error key it causes.
type Variant = (fn(&mut FileDiff), &'static str);

#[test]
fn binary_truncated_and_status_t_u_x_are_unsupported() {
    let variants: [Variant; 5] = [
        (|f| f.summary.binary = true, "patch.binary"),
        (|f| f.truncated = true, "patch.truncated"),
        (
            |f| f.summary.status = DiffStatus::TypeChanged,
            "patch.status",
        ),
        (|f| f.summary.status = DiffStatus::Unmerged, "patch.status"),
        (|f| f.summary.status = DiffStatus::Unknown, "patch.status"),
    ];
    for (change, key) in variants {
        let mut f = simple();
        change(&mut f);
        for mode in PATCH_MODES {
            assert_eq!(
                err_of(build(&f, vec![whole(0)], mode)),
                (ErrorCode::Unsupported, key)
            );
        }
    }
}

#[test]
fn a_submodule_can_only_be_selected_whole() {
    let mut f = fd(&lines(&[
        "diff --git a/sub b/sub",
        "index 1111111..2222222 160000",
        "--- a/sub",
        "+++ b/sub",
        "@@ -1 +1 @@",
        "-Subproject commit 1111111111111111111111111111111111111111",
        "+Subproject commit 2222222222222222222222222222222222222222",
    ]));
    f.summary.submodule = Some(true);
    assert_eq!(
        err_of(build(&f, vec![at(0, &[1])], PatchMode::Stage)),
        (ErrorCode::Unsupported, "patch.submodulePartial")
    );
    assert_eq!(
        ok_of(build(&f, vec![whole(0)], PatchMode::Stage)),
        PatchAlgebra::render_file_diff(&f)
    );
}

// --- build: \ No newline at end of file

fn both() -> FileDiff {
    fd(&lines(&[
        "diff --git a/n.txt b/n.txt",
        "--- a/n.txt",
        "+++ b/n.txt",
        "@@ -1,2 +1,2 @@",
        " a",
        "-b",
        "\\ No newline at end of file",
        "+c",
        "\\ No newline at end of file",
    ]))
}

#[test]
fn both_sides_staging_only_the_addition_splits_the_old_last_line_in_two() {
    let b = both();
    let patch = ok_of(build(&b, vec![at(0, &[2])], PatchMode::Stage));
    assert!(patch.contains(&lines(&[
        "@@ -1,2 +1,3 @@",
        " a",
        "-b",
        "\\ No newline at end of file",
        "+b",
        "+c",
        "\\ No newline at end of file",
    ])));
    assert_eq!(apply(&content_of("a\nb"), &patch), "a\nb\nc");
}

#[test]
fn both_sides_staging_only_the_deletion_keeps_the_marker_on_the_deletion() {
    let b = both();
    let patch = ok_of(build(&b, vec![at(0, &[1])], PatchMode::Stage));
    assert!(patch.contains(&lines(&[
        "@@ -1,2 +1 @@",
        " a",
        "-b",
        "\\ No newline at end of file"
    ])));
    assert_eq!(apply(&content_of("a\nb"), &patch), "a\n");
}

#[test]
fn both_sides_discarding_only_the_deletion_splits_the_new_last_line_in_two() {
    let b = both();
    let patch = ok_of(build(&b, vec![at(0, &[1])], PatchMode::Discard));
    assert!(patch.contains(&lines(&[
        "@@ -1,3 +1,2 @@",
        " a",
        "-b",
        " c",
        "\\ No newline at end of file"
    ])));
    assert_eq!(apply_rev(&content_of("a\nc"), &patch), "a\nb\nc");
}

#[test]
fn both_sides_whole_selection_is_the_diff_itself() {
    let b = both();
    for mode in PATCH_MODES {
        assert_eq!(
            ok_of(build(&b, vec![whole(0)], mode)),
            PatchAlgebra::render_file_diff(&b)
        );
    }
}

fn old_only() -> FileDiff {
    fd(&lines(&[
        "diff --git a/n.txt b/n.txt",
        "--- a/n.txt",
        "+++ b/n.txt",
        "@@ -1,2 +1,3 @@",
        " a",
        "-b",
        "\\ No newline at end of file",
        "+b",
        "+c",
    ]))
}

#[test]
fn old_side_only_discarding_the_trailing_addition_keeps_the_old_line_as_context() {
    let f = old_only();
    let patch = ok_of(build(&f, vec![at(0, &[3])], PatchMode::Discard));
    assert!(patch.contains(&lines(&["@@ -1,2 +1,3 @@", " a", " b", "+c"])));
    assert_eq!(apply_rev(&content_of("a\nb\nc\n"), &patch), "a\nb\n");
}

#[test]
fn old_side_only_staging_only_the_newline_fix() {
    let f = old_only();
    let patch = ok_of(build(&f, vec![at(0, &[1, 2])], PatchMode::Stage));
    assert!(patch.contains(&lines(&[
        "@@ -1,2 +1,2 @@",
        " a",
        "-b",
        "\\ No newline at end of file",
        "+b"
    ])));
    assert_eq!(apply(&content_of("a\nb"), &patch), "a\nb\n");
}

#[test]
fn old_side_only_staging_only_the_extra_line_repairs_the_context_marker() {
    let f = old_only();
    let patch = ok_of(build(&f, vec![at(0, &[3])], PatchMode::Stage));
    assert_eq!(apply(&content_of("a\nb"), &patch), "a\nb\nc\n");
}

fn new_only() -> FileDiff {
    fd(&lines(&[
        "diff --git a/n.txt b/n.txt",
        "--- a/n.txt",
        "+++ b/n.txt",
        "@@ -1,2 +1,2 @@",
        " a",
        "-b",
        "+b",
        "\\ No newline at end of file",
    ]))
}

#[test]
fn new_side_only_whole_and_reverse_selections_stay_valid() {
    let f = new_only();
    let stage = ok_of(build(&f, vec![whole(0)], PatchMode::Stage));
    assert_eq!(apply(&content_of("a\nb\n"), &stage), "a\nb");
    let discard = ok_of(build(&f, vec![whole(0)], PatchMode::Discard));
    assert_eq!(apply_rev(&content_of("a\nb"), &discard), "a\nb\n");
}

#[test]
fn new_side_only_discarding_only_the_deletion_keeps_the_addition_as_context() {
    let f = new_only();
    let patch = ok_of(build(&f, vec![at(0, &[1])], PatchMode::Discard));
    assert_eq!(apply_rev(&content_of("a\nb"), &patch), "a\nb\nb");
}

// --- build: CRLF

fn crlf() -> FileDiff {
    fd(&lines(&[
        "diff --git a/w.txt b/w.txt",
        "--- a/w.txt",
        "+++ b/w.txt",
        "@@ -1,3 +1,4 @@",
        " one\r",
        "-two\r",
        "+TWO\r",
        "+lf only",
        " three\r",
    ]))
}

#[test]
fn keeps_every_cr_byte_exact() {
    let f = crlf();
    assert_eq!(f.eol, gitaverse_domain::FileEol::Mixed);
    let stage = ok_of(build(&f, vec![at(0, &[1, 3])], PatchMode::Stage));
    assert!(stage.contains(" one\r\n-two\r\n+lf only\n three\r\n"));
    let discard = ok_of(build(&f, vec![at(0, &[2])], PatchMode::Discard));
    assert!(discard.contains(" one\r\n+TWO\r\n lf only\n three\r\n"));
    assert_eq!(
        apply(&content_of("one\r\ntwo\r\nthree\r\n"), &stage),
        "one\r\nlf only\nthree\r\n"
    );
}

#[test]
fn a_lone_cr_line_and_a_cr_without_newline_survive() {
    let f = fd(&lines(&[
        "diff --git a/c b/c",
        "--- a/c",
        "+++ b/c",
        "@@ -1 +1,2 @@",
        " \r",
        "+x\r",
        "\\ No newline at end of file",
    ]));
    let patch = ok_of(build(&f, vec![whole(0)], PatchMode::Stage));
    assert!(patch.ends_with(" \r\n+x\r\n\\ No newline at end of file\n"));
    assert_eq!(apply(&content_of("\r\n"), &patch), "\r\nx\r");
}

// --- build: file-level changes

fn mode_change() -> FileDiff {
    fd(&lines(&[
        "diff --git a/run.sh b/run.sh",
        "old mode 100644",
        "new mode 100755",
        "index 1111111..2222222",
        "--- a/run.sh",
        "+++ b/run.sh",
        "@@ -1,2 +1,4 @@",
        " #!/bin/sh",
        "+set -e",
        "+echo hi",
        " exit 0",
    ]))
}

#[test]
fn a_whole_selection_carries_the_mode_change_a_partial_one_does_not() {
    let m = mode_change();
    for mode in PATCH_MODES {
        let whole_patch = ok_of(build(&m, vec![whole(0)], mode));
        assert!(whole_patch.contains("old mode 100644\nnew mode 100755\n"));
        let partial = ok_of(build(&m, vec![at(0, &[1])], mode));
        assert!(!partial.contains("mode"));
        assert!(partial.starts_with("diff --git a/run.sh b/run.sh\n--- a/run.sh\n"));
    }
}

#[test]
fn a_pure_mode_change_is_selected_with_no_hunks() {
    let f = fd(&lines(&[
        "diff --git a/x y/z b/x y/z",
        "old mode 100644",
        "new mode 100755",
    ]));
    assert_eq!(f.summary.path.as_str(), "x y/z");
    for mode in PATCH_MODES {
        assert_eq!(
            ok_of(build(&f, vec![], mode)),
            lines(&[
                "diff --git a/x y/z b/x y/z",
                "old mode 100644",
                "new mode 100755"
            ])
        );
    }
}

fn created() -> FileDiff {
    fd(&lines(&[
        "diff --git a/n.txt b/n.txt",
        "new file mode 100644",
        "index 0000000..1111111",
        "--- /dev/null",
        "+++ b/n.txt",
        "@@ -0,0 +1,3 @@",
        "+x",
        "+y",
        "+z",
    ]))
}

#[test]
fn new_file_whole_selection_creates_it_in_every_mode() {
    let c = created();
    for mode in PATCH_MODES {
        assert_eq!(
            ok_of(build(&c, vec![whole(0)], mode)),
            lines(&[
                "diff --git a/n.txt b/n.txt",
                "new file mode 100644",
                "--- /dev/null",
                "+++ b/n.txt",
                "@@ -0,0 +1,3 @@",
                "+x",
                "+y",
                "+z",
            ])
        );
    }
}

#[test]
fn new_file_partial_stage_still_creates_it_with_the_selected_lines_only() {
    let c = created();
    assert_eq!(
        ok_of(build(&c, vec![at(0, &[0, 2])], PatchMode::Stage)),
        lines(&[
            "diff --git a/n.txt b/n.txt",
            "new file mode 100644",
            "--- /dev/null",
            "+++ b/n.txt",
            "@@ -0,0 +1,2 @@",
            "+x",
            "+z",
        ])
    );
}

#[test]
fn new_file_partial_discard_unstage_is_a_modification_of_the_existing_file() {
    let c = created();
    for mode in REVERSE_MODES {
        assert_eq!(
            ok_of(build(&c, vec![at(0, &[1])], mode)),
            lines(&[
                "diff --git a/n.txt b/n.txt",
                "--- a/n.txt",
                "+++ b/n.txt",
                "@@ -1,2 +1,3 @@",
                " x",
                "+y",
                " z",
            ])
        );
    }
}

#[test]
fn new_empty_file_whole_selection_with_no_hunks() {
    let empty = fd(&lines(&[
        "diff --git a/e b/e",
        "new file mode 100644",
        "index 0000000..e69de29",
    ]));
    assert_eq!(empty.summary.status, DiffStatus::Added);
    assert_eq!(
        ok_of(build(&empty, vec![], PatchMode::Stage)),
        lines(&["diff --git a/e b/e", "new file mode 100644"])
    );
}

fn deleted() -> FileDiff {
    fd(&lines(&[
        "diff --git a/d.txt b/d.txt",
        "deleted file mode 100755",
        "index 1111111..0000000",
        "--- a/d.txt",
        "+++ /dev/null",
        "@@ -1,3 +0,0 @@",
        "-x",
        "-y",
        "-z",
    ]))
}

#[test]
fn deleted_file_whole_selection_deletes_it() {
    let d = deleted();
    assert_eq!(
        ok_of(build(&d, vec![whole(0)], PatchMode::Stage)),
        lines(&[
            "diff --git a/d.txt b/d.txt",
            "deleted file mode 100755",
            "--- a/d.txt",
            "+++ /dev/null",
            "@@ -1,3 +0,0 @@",
            "-x",
            "-y",
            "-z",
        ])
    );
}

#[test]
fn deleted_file_partial_stage_is_a_modification() {
    let d = deleted();
    assert_eq!(
        ok_of(build(&d, vec![at(0, &[0])], PatchMode::Stage)),
        lines(&[
            "diff --git a/d.txt b/d.txt",
            "--- a/d.txt",
            "+++ b/d.txt",
            "@@ -1,3 +1,2 @@",
            "-x",
            " y",
            " z",
        ])
    );
}

#[test]
fn deleted_file_partial_unstage_discard_keeps_the_deletion_header() {
    let d = deleted();
    for mode in REVERSE_MODES {
        let patch = ok_of(build(&d, vec![at(0, &[1])], mode));
        assert_eq!(
            patch,
            lines(&[
                "diff --git a/d.txt b/d.txt",
                "deleted file mode 100755",
                "--- a/d.txt",
                "+++ /dev/null",
                "@@ -1 +0,0 @@",
                "-y",
            ])
        );
        assert_eq!(apply_rev(&content_of(""), &patch), "y\n");
    }
}

fn renamed() -> FileDiff {
    fd(&lines(&[
        "diff --git a/old name.txt b/new name.txt",
        "similarity index 80%",
        "rename from old name.txt",
        "rename to new name.txt",
        "index 1111111..2222222 100644",
        "--- a/old name.txt\t",
        "+++ b/new name.txt\t",
        "@@ -1,3 +1,3 @@",
        " a",
        "-b",
        "+B",
        " c",
    ]))
}

#[test]
fn rename_whole_selection_keeps_the_rename_headers_and_tab_terminated_names() {
    let r = renamed();
    assert_eq!(r.summary.status, DiffStatus::Renamed);
    assert_eq!(
        r.summary.orig_path.as_ref().map(RepoRelativePath::as_str),
        Some("old name.txt")
    );
    let expected = lines(&[
        "diff --git a/old name.txt b/new name.txt",
        "similarity index 80%",
        "rename from old name.txt",
        "rename to new name.txt",
        "--- a/old name.txt\t",
        "+++ b/new name.txt\t",
        "@@ -1,3 +1,3 @@",
        " a",
        "-b",
        "+B",
        " c",
    ]);
    for mode in PATCH_MODES {
        assert_eq!(ok_of(build(&r, vec![whole(0)], mode)), expected);
    }
}

#[test]
fn rename_partial_stage_still_renames_partial_discard_modifies_the_new_name() {
    let r = renamed();
    let stage = ok_of(build(&r, vec![at(0, &[2])], PatchMode::Stage));
    assert!(stage.contains("rename from old name.txt\nrename to new name.txt\n"));
    assert!(stage.contains(&lines(&["@@ -1,3 +1,4 @@", " a", " b", "+B", " c"])));
    let discard = ok_of(build(&r, vec![at(0, &[2])], PatchMode::Discard));
    assert_eq!(
        discard,
        lines(&[
            "diff --git a/new name.txt b/new name.txt",
            "--- a/new name.txt\t",
            "+++ b/new name.txt\t",
            "@@ -1,2 +1,3 @@",
            " a",
            "+B",
            " c",
        ])
    );
}

#[test]
fn pure_rename_selected_with_no_hunks() {
    let pure = fd(&lines(&[
        "diff --git a/a b/b",
        "similarity index 100%",
        "rename from a",
        "rename to b",
    ]));
    let expected = lines(&[
        "diff --git a/a b/b",
        "similarity index 100%",
        "rename from a",
        "rename to b",
    ]);
    assert_eq!(ok_of(build(&pure, vec![], PatchMode::Stage)), expected);
    assert_eq!(ok_of(build(&pure, vec![], PatchMode::Unstage)), expected);
}

fn copied() -> FileDiff {
    fd(&lines(&[
        "diff --git a/src.txt b/dst.txt",
        "similarity index 90%",
        "copy from src.txt",
        "copy to dst.txt",
        "--- a/src.txt",
        "+++ b/dst.txt",
        "@@ -1,2 +1,2 @@",
        " a",
        "-b",
        "+c",
    ]))
}

#[test]
fn copy_whole_stage_is_a_copy_whole_revert_unstage_discard_is_unsupported() {
    let c = copied();
    assert!(
        ok_of(build(&c, vec![whole(0)], PatchMode::Stage))
            .contains("copy from src.txt\ncopy to dst.txt\n")
    );
    for mode in REVERSE_MODES {
        assert_eq!(
            err_of(build(&c, vec![whole(0)], mode)),
            (ErrorCode::Unsupported, "patch.reverseCopy")
        );
    }
}

#[test]
fn copy_partial_revert_modifies_the_copy() {
    let c = copied();
    assert_eq!(
        ok_of(build(&c, vec![at(0, &[1])], PatchMode::Revert)),
        lines(&[
            "diff --git a/dst.txt b/dst.txt",
            "--- a/dst.txt",
            "+++ b/dst.txt",
            "@@ -1,3 +1,2 @@",
            " a",
            "-b",
            " c",
        ])
    );
}

#[test]
fn a_file_with_a_mode_change_but_no_other_change_selected_with_no_hunks_works_in_every_mode() {
    let mut f = mode_change();
    f.hunks.clear();
    for mode in PATCH_MODES {
        assert_eq!(
            ok_of(build(&f, vec![], mode)),
            lines(&[
                "diff --git a/run.sh b/run.sh",
                "old mode 100644",
                "new mode 100755"
            ])
        );
    }
}

#[test]
fn a_rename_or_copy_record_without_orig_path_and_without_hunks_has_no_change_to_apply() {
    // `git apply` rejects a bare `diff --git` header ("No valid patches in input").
    for status in [DiffStatus::Renamed, DiffStatus::Copied] {
        let mut f = simple();
        f.summary.status = status;
        f.hunks.clear();
        assert_eq!(
            err_of(build(&f, vec![], PatchMode::Stage)),
            (ErrorCode::InvalidArgument, "patch.emptySelection")
        );
        let mut with_modes = f.clone();
        with_modes.summary.mode_old = Some("100644".into());
        with_modes.summary.mode_new = Some("100755".into());
        assert_eq!(
            ok_of(build(&with_modes, vec![], PatchMode::Stage)),
            lines(&[
                "diff --git a/f.txt b/f.txt",
                "old mode 100644",
                "new mode 100755"
            ])
        );
    }
}

#[test]
fn deleted_empty_file_whole_selection_with_no_hunks_in_every_mode() {
    let empty = fd(&lines(&[
        "diff --git a/e b/e",
        "deleted file mode 100644",
        "index e69de29..0000000",
    ]));
    assert_eq!(empty.summary.status, DiffStatus::Deleted);
    for mode in PATCH_MODES {
        assert_eq!(
            ok_of(build(&empty, vec![], mode)),
            lines(&["diff --git a/e b/e", "deleted file mode 100644"])
        );
    }
}

#[test]
fn a_modification_without_hunks_and_without_a_mode_change_is_an_empty_selection() {
    let mut no_hunks = simple();
    no_hunks.hunks.clear();
    assert_eq!(no_hunks.summary.mode_old, no_hunks.summary.mode_new);
    assert_eq!(
        err_of(build(&no_hunks, vec![], PatchMode::Stage)).1,
        "patch.emptySelection"
    );
    // A mode is a change only when both sides are known and differ.
    let old_only = fd(&lines(&["diff --git a/m b/m", "old mode 100644"]));
    assert_eq!(old_only.summary.mode_new, None);
    assert_eq!(
        err_of(build(&old_only, vec![], PatchMode::Discard)).1,
        "patch.emptySelection"
    );
    let new_only = fd(&lines(&["diff --git a/m b/m", "new mode 100755"]));
    assert_eq!(new_only.summary.mode_old, None);
    assert_eq!(
        err_of(build(&new_only, vec![], PatchMode::Stage)).1,
        "patch.emptySelection"
    );
}

#[test]
fn copy_partial_stage_keeps_the_copy_header_and_patches_the_source_content() {
    let c = copied();
    assert_eq!(
        ok_of(build(&c, vec![at(0, &[2])], PatchMode::Stage)),
        lines(&[
            "diff --git a/src.txt b/dst.txt",
            "similarity index 90%",
            "copy from src.txt",
            "copy to dst.txt",
            "--- a/src.txt",
            "+++ b/dst.txt",
            "@@ -1,2 +1,3 @@",
            " a",
            " b",
            "+c",
        ])
    );
    let pure = fd(&lines(&[
        "diff --git a/a b/b",
        "similarity index 100%",
        "copy from a",
        "copy to b",
    ]));
    assert_eq!(
        ok_of(build(&pure, vec![], PatchMode::Stage)),
        lines(&[
            "diff --git a/a b/b",
            "similarity index 100%",
            "copy from a",
            "copy to b"
        ])
    );
    assert_eq!(
        err_of(build(&pure, vec![], PatchMode::Unstage)).1,
        "patch.reverseCopy"
    );
}

#[test]
fn copy_record_without_orig_path_a_whole_selection_renders_as_a_modification() {
    let mut f = simple();
    f.summary.status = DiffStatus::Copied;
    for mode in PATCH_MODES {
        assert_eq!(
            ok_of(build(&f, vec![whole(0)], mode)),
            PatchAlgebra::render_file_diff(&f)
        );
    }
}

#[test]
fn rename_with_a_mode_change_only_a_whole_selection_carries_the_modes() {
    let f = fd(&lines(&[
        "diff --git a/old.sh b/new.sh",
        "old mode 100644",
        "new mode 100755",
        "similarity index 80%",
        "rename from old.sh",
        "rename to new.sh",
        "--- a/old.sh",
        "+++ b/new.sh",
        "@@ -1,2 +1,2 @@",
        " a",
        "-b",
        "+B",
    ]));
    let whole_patch = ok_of(build(&f, vec![whole(0)], PatchMode::Stage));
    assert!(whole_patch.contains("old mode 100644\nnew mode 100755\nsimilarity index 80%\n"));
    assert_eq!(
        ok_of(build(&f, vec![at(0, &[2])], PatchMode::Stage)),
        lines(&[
            "diff --git a/old.sh b/new.sh",
            "similarity index 80%",
            "rename from old.sh",
            "rename to new.sh",
            "--- a/old.sh",
            "+++ b/new.sh",
            "@@ -1,2 +1,3 @@",
            " a",
            " b",
            "+B",
        ])
    );
    assert_eq!(
        ok_of(build(&f, vec![at(0, &[1])], PatchMode::Unstage)),
        lines(&[
            "diff --git a/new.sh b/new.sh",
            "--- a/new.sh",
            "+++ b/new.sh",
            "@@ -1,3 +1,2 @@",
            " a",
            "-b",
            " B",
        ])
    );
}

#[test]
fn listing_every_change_line_explicitly_is_the_same_as_selecting_the_hunk_whole() {
    let m = mode_change();
    for mode in PATCH_MODES {
        let explicit = build(&m, vec![at(0, &[1, 2])], mode);
        assert_eq!(explicit, build(&m, vec![whole(0)], mode));
        assert!(ok_of(explicit).contains("old mode 100644\nnew mode 100755\n"));
    }
}

#[test]
fn unsupported_errors_name_the_file_in_their_details() {
    let mut binary = simple();
    binary.summary.binary = true;
    let e = build(&binary, vec![whole(0)], PatchMode::Stage).unwrap_err();
    assert_eq!(
        serde_json::to_value(e.details()).unwrap(),
        serde_json::json!({ "path": "f.txt" })
    );
    let mut type_change = simple();
    type_change.summary.status = DiffStatus::TypeChanged;
    let e = build(&type_change, vec![whole(0)], PatchMode::Stage).unwrap_err();
    assert_eq!(
        serde_json::to_value(e.details()).unwrap(),
        serde_json::json!({ "path": "f.txt", "status": "T" })
    );
}

// --- build: huge input

/// One hunk replacing 150 000 lines by 150 000 others (git order: the deletions, then the
/// additions). The TS test guards against call-stack overflows from spreading huge arrays; here
/// it checks that build, reverse and the parser stay linear and exact on a 300 000-line hunk.
const HALF: usize = 150_000;

fn huge_text() -> (String, Vec<String>, Vec<String>) {
    let dels: Vec<String> = (0..HALF).map(|i| format!("-old {i}")).collect();
    let adds: Vec<String> = (0..HALF).map(|i| format!("+new {i}")).collect();
    let header = format!("@@ -1,{HALF} +1,{HALF} @@");
    let mut text = String::new();
    for l in ["diff --git a/big b/big", "--- a/big", "+++ b/big", &header]
        .into_iter()
        .chain(dels.iter().map(String::as_str))
        .chain(adds.iter().map(String::as_str))
    {
        text.push_str(l);
        text.push('\n');
    }
    (text, dels, adds)
}

/// Multi-megabyte values are compared by length, then as a boolean: a failing `assert_eq!` would
/// print them whole.
fn same(a: &str, b: &str) {
    assert_eq!(a.len(), b.len());
    assert!(a == b, "multi-megabyte values differ");
}

fn side_content(ls: &[String]) -> Content {
    content_of(&ls.iter().flat_map(|l| [&l[1..], "\n"]).collect::<String>())
}

#[test]
fn builds_applies_and_reverses_a_300_000_line_selection() {
    let (text, dels, _) = huge_text();
    let old_content = side_content(&dels);
    let f = fd(&text);
    // Every other deletion (positions 0, 2, 4, ...); no addition.
    let picks: Vec<usize> = (0..HALF / 2).map(|i| i * 2).collect();
    let patch = ok_of(build(&f, vec![at(0, &picks)], PatchMode::Stage));
    let patch_lines: Vec<&str> = patch.split('\n').collect();
    assert_eq!(patch_lines[3], format!("@@ -1,{HALF} +1,{} @@", HALF / 2));
    assert_eq!(
        patch_lines.iter().filter(|l| l.starts_with("-old")).count(),
        HALF / 2
    );
    assert_eq!(patch_lines.iter().filter(|l| l.starts_with('+')).count(), 1); // the +++ line only
    let after = apply_patch(&old_content, &patch, false);
    assert_eq!(after.lines.len(), HALF / 2);
    assert_eq!(after.lines[0], "old 1");
    assert_eq!(
        after.lines[after.lines.len() - 1],
        format!("old {}", HALF - 1)
    );
    let reversed = ok_of(PatchAlgebra::reverse(&patch));
    assert_eq!(
        reversed.split('\n').nth(3),
        Some(format!("@@ -1,{} +1,{HALF} @@", HALF / 2).as_str())
    );
    same(&apply(&after, &reversed), &text_of(&old_content));
}

#[test]
fn renders_and_reverses_the_whole_300_000_line_diff() {
    let (text, dels, adds) = huge_text();
    let old_content = side_content(&dels);
    let f = fd(&text);
    let whole_patch = ok_of(build(&f, vec![whole(0)], PatchMode::Discard));
    same(&whole_patch, &PatchAlgebra::render_file_diff(&f));
    same(&whole_patch, &text);
    let reversed = ok_of(PatchAlgebra::reverse(&whole_patch));
    let reversed_lines: Vec<&str> = reversed.split('\n').collect();
    assert_eq!(reversed_lines[3], format!("@@ -1,{HALF} +1,{HALF} @@"));
    assert_eq!(reversed_lines[4], "-new 0");
    assert_eq!(reversed_lines[4 + HALF], "+old 0");
    same(&ok_of(PatchAlgebra::reverse(&reversed)), &whole_patch);
    same(
        &apply(&side_content(&adds), &reversed),
        &text_of(&old_content),
    );
}
