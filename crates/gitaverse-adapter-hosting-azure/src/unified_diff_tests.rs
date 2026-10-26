//! Port of `unified-diff.test.ts`.

use proptest::prelude::*;

use crate::unified_diff::{
    FileChange, FileChangeKind, MAX_EDIT_DISTANCE, Op, edit_script, format_file_diff, hunks,
    is_binary, quote_path, split_lines,
};

fn diff(a: &str, b: &str) -> Vec<String> {
    hunks(&split_lines(a), &split_lines(b))
}

fn change(kind: FileChangeKind, path: &str, old: Option<&[u8]>, new: Option<&[u8]>) -> FileChange {
    FileChange {
        kind,
        path: path.into(),
        old_path: None,
        old_content: old.map(<[u8]>::to_vec),
        new_content: new.map(<[u8]>::to_vec),
    }
}

/// `^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@$`: old start, old count, new start, new count.
fn header(line: &str) -> Option<(usize, usize, usize, usize)> {
    let inner = line.strip_prefix("@@ -")?.strip_suffix(" @@")?;
    let (old, new) = inner.split_once(" +")?;
    let range = |r: &str| -> Option<(usize, usize)> {
        match r.split_once(',') {
            Some((s, c)) => Some((s.parse().ok()?, c.parse().ok()?)),
            None => Some((r.parse().ok()?, 1)),
        }
    };
    let (os, oc) = range(old)?;
    let (ns, nc) = range(new)?;
    Some((os, oc, ns, nc))
}

/// Applies the hunks of a unified diff to `old_text` (the oracle of the property tests).
fn apply(old_text: &str, hunk_lines: &[String]) -> String {
    let old = split_lines(old_text);
    let mut out: Vec<String> = Vec::new();
    let mut pos = 0;
    let mut i = 0;
    while i < hunk_lines.len() {
        let (old_start, old_count, _, _) =
            header(&hunk_lines[i]).unwrap_or_else(|| panic!("bad hunk header {}", hunk_lines[i]));
        let start = if old_count == 0 {
            old_start
        } else {
            old_start - 1
        };
        while pos < start {
            out.push(old[pos].to_owned());
            pos += 1;
        }
        i += 1;
        let mut last_marker = ' ';
        while i < hunk_lines.len() && !hunk_lines[i].starts_with("@@") {
            let line = &hunk_lines[i];
            if line.starts_with('\\') {
                // "No newline at end of file" applies to the previous line.
                if last_marker != '-'
                    && let Some(prev) = out.last_mut()
                    && prev.ends_with('\n')
                {
                    prev.pop();
                }
            } else {
                last_marker = line.chars().next().unwrap_or(' ');
                let text = format!("{}\n", &line[1..]);
                match last_marker {
                    ' ' => {
                        out.push(text);
                        pos += 1;
                    }
                    '-' => pos += 1,
                    _ => out.push(text),
                }
            }
            i += 1;
        }
    }
    while pos < old.len() {
        out.push(old[pos].to_owned());
        pos += 1;
    }
    out.concat()
}

#[test]
fn keeps_terminators_and_a_final_unterminated_line() {
    assert_eq!(split_lines("a\nb\n"), ["a\n", "b\n"]);
    assert_eq!(split_lines("a\nb"), ["a\n", "b"]);
    assert!(split_lines("").is_empty());
    assert_eq!(split_lines("\n"), ["\n"]);
    assert_eq!(split_lines("a\r\nb\r\n"), ["a\r\n", "b\r\n"]);
}

#[test]
fn is_empty_for_identical_texts() {
    assert!(diff("a\nb\n", "a\nb\n").is_empty());
    assert!(diff("", "").is_empty());
}

#[test]
fn shows_a_one_line_change_with_context() {
    assert_eq!(
        diff("1\n2\n3\n4\n5\n6\n7\n", "1\n2\n3\nX\n5\n6\n7\n"),
        [
            "@@ -1,7 +1,7 @@",
            " 1",
            " 2",
            " 3",
            "-4",
            "+X",
            " 5",
            " 6",
            " 7"
        ]
    );
}

fn numbered(n: usize) -> String {
    (1..=n).map(|i| format!("l{i}\n")).collect()
}

#[test]
fn limits_context_to_3_lines_and_numbers_hunks_correctly() {
    let a = numbered(20);
    let b = a.replace("l10\n", "ten\n");
    assert_eq!(
        diff(&a, &b),
        [
            "@@ -7,7 +7,7 @@",
            " l7",
            " l8",
            " l9",
            "-l10",
            "+ten",
            " l11",
            " l12",
            " l13"
        ]
    );
}

#[test]
fn merges_nearby_changes_and_splits_distant_ones() {
    let a = numbered(30);
    let headers = |b: &str| diff(&a, b).iter().filter(|l| l.starts_with("@@")).count();
    let near = a.replace("l5\n", "A\n").replace("l9\n", "B\n");
    assert_eq!(headers(&near), 1);
    let far = a.replace("l3\n", "A\n").replace("l25\n", "B\n");
    assert_eq!(headers(&far), 2);
}

#[test]
fn uses_git_range_notation_for_single_and_empty_ranges() {
    assert_eq!(diff("", "x\n"), ["@@ -0,0 +1 @@", "+x"]);
    assert_eq!(diff("x\n", ""), ["@@ -1 +0,0 @@", "-x"]);
}

#[test]
fn marks_a_missing_final_newline_on_either_side() {
    assert_eq!(
        diff("a\nb", "a\nb\n"),
        [
            "@@ -1,2 +1,2 @@",
            " a",
            "-b",
            "\\ No newline at end of file",
            "+b"
        ]
    );
    assert_eq!(
        diff("a\nb\n", "a\nb"),
        [
            "@@ -1,2 +1,2 @@",
            " a",
            "-b",
            "+b",
            "\\ No newline at end of file"
        ]
    );
}

#[test]
fn treats_crlf_versus_lf_as_a_change() {
    assert_eq!(
        diff("a\r\nb\r\n", "a\nb\n"),
        ["@@ -1,2 +1,2 @@", "-a\r", "-b\r", "+a", "+b"]
    );
}

#[test]
fn keeps_unicode_lines_intact() {
    assert_eq!(
        diff("héllo\n日本語\n", "héllo\n日本\n"),
        ["@@ -1,2 +1,2 @@", " héllo", "-日本語", "+日本"]
    );
}

#[test]
fn falls_back_to_one_replacement_beyond_the_edit_budget_but_stays_valid() {
    let a: String = (0..4000).map(|i| format!("a{i}\n")).collect();
    let b: String = (0..4000).map(|i| format!("b{i}\n")).collect();
    assert_eq!(apply(&a, &diff(&a, &b)), b);
}

#[test]
fn handles_very_large_near_identical_inputs_quickly() {
    let lines: Vec<String> = (0..200_000).map(|i| format!("row {i}\n")).collect();
    let a = lines.concat();
    let mut changed = lines.clone();
    changed[100_000] = "changed\n".into();
    let b = changed.concat();
    // TS also bounds the time; gating tests make no timing assertions (ADR-0003).
    assert_eq!(diff(&a, &b)[0], "@@ -99998,7 +99998,7 @@");
}

fn line() -> impl Strategy<Value = &'static str> {
    prop_oneof![
        Just("a\n"),
        Just("b\n"),
        Just("c\n"),
        Just("d\n"),
        Just("\n"),
        Just("e"),
        Just("a\r\n")
    ]
}

fn xyz() -> impl Strategy<Value = &'static str> {
    prop_oneof![Just("x\n"), Just("y\n"), Just("z\n")]
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(300))]

    #[test]
    fn reproduces_the_new_text_from_the_old_one_for_random_edits(
        xs in proptest::collection::vec(line(), 0..=40),
        ys in proptest::collection::vec(line(), 0..=40),
    ) {
        let a = xs.concat();
        let b = ys.concat();
        prop_assert_eq!(apply(&a, &diff(&a, &b)), b);
    }
}

proptest! {
    #[test]
    fn counts_match_the_body_of_every_hunk(
        xs in proptest::collection::vec(xyz(), 0..=30),
        ys in proptest::collection::vec(xyz(), 0..=30),
    ) {
        let out = diff(&xs.concat(), &ys.concat());
        let mut i = 0;
        while i < out.len() {
            let (_, old_n, _, new_n) = header(&out[i]).expect("a hunk header");
            let (mut o, mut n) = (0, 0);
            i += 1;
            while i < out.len() && !out[i].starts_with("@@") {
                match out[i].chars().next() {
                    Some(' ') => {
                        o += 1;
                        n += 1;
                    }
                    Some('-') => o += 1,
                    Some('+') => n += 1,
                    _ => {}
                }
                i += 1;
            }
            prop_assert_eq!((o, n), (old_n, new_n));
        }
    }
}

#[test]
fn produces_equal_ops_for_identical_sequences_and_a_minimal_script_otherwise() {
    assert_eq!(
        edit_script(&[1, 2, 3], &[1, 2, 3], MAX_EDIT_DISTANCE),
        [Op::Equal, Op::Equal, Op::Equal]
    );
    let ops = edit_script(&[1, 2, 3, 4], &[1, 3, 4, 5], MAX_EDIT_DISTANCE);
    assert_eq!(ops.iter().filter(|o| **o != Op::Equal).count(), 2);
}

#[test]
fn formats_an_edit() {
    assert_eq!(
        format_file_diff(&change(
            FileChangeKind::Edit,
            "a.txt",
            Some(b"1\n2\n"),
            Some(b"1\nX\n")
        )),
        "diff --git a/a.txt b/a.txt\n--- a/a.txt\n+++ b/a.txt\n@@ -1,2 +1,2 @@\n 1\n-2\n+X\n"
    );
}

#[test]
fn formats_additions_and_deletions_with_dev_null() {
    assert_eq!(
        format_file_diff(&change(FileChangeKind::Add, "n.txt", None, Some(b"x\n"))),
        "diff --git a/n.txt b/n.txt\nnew file mode 100644\n--- /dev/null\n+++ b/n.txt\n@@ -0,0 +1 @@\n+x\n"
    );
    assert_eq!(
        format_file_diff(&change(FileChangeKind::Delete, "g.txt", Some(b"x\n"), None)),
        "diff --git a/g.txt b/g.txt\ndeleted file mode 100644\n--- a/g.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-x\n"
    );
}

#[test]
fn formats_an_empty_new_file_without_hunks() {
    assert_eq!(
        format_file_diff(&change(FileChangeKind::Add, "e", None, Some(b""))),
        "diff --git a/e b/e\nnew file mode 100644\n"
    );
}

#[test]
fn formats_renames_with_and_without_content_changes() {
    let rename = |old: &[u8], new: &[u8]| {
        format_file_diff(&FileChange {
            old_path: Some("a".into()),
            ..change(FileChangeKind::Rename, "b", Some(old), Some(new))
        })
    };
    assert_eq!(
        rename(b"x\n", b"x\n"),
        "diff --git a/a b/b\nsimilarity index 100%\nrename from a\nrename to b\n"
    );
    assert!(rename(b"x\n", b"y\n").contains("rename from a\nrename to b\n--- a/a\n+++ b/b\n"));
}

#[test]
fn reports_binary_files_without_content() {
    assert_eq!(
        format_file_diff(&change(
            FileChangeKind::Edit,
            "i.bin",
            Some(&[0, 1]),
            Some(&[0, 2])
        )),
        "diff --git a/i.bin b/i.bin\nBinary files a/i.bin and b/i.bin differ\n"
    );
    assert!(
        format_file_diff(&change(FileChangeKind::Add, "i.bin", None, Some(&[0])))
            .contains("Binary files /dev/null and b/i.bin differ")
    );
    assert_eq!(
        format_file_diff(&change(
            FileChangeKind::Edit,
            "i.bin",
            Some(&[0]),
            Some(&[0])
        )),
        "diff --git a/i.bin b/i.bin\n"
    );
}

#[test]
fn terminates_names_with_spaces_by_a_tab_and_quotes_unusual_characters() {
    let out = format_file_diff(&change(
        FileChangeKind::Edit,
        "my file.txt",
        Some(b"a\n"),
        Some(b"b\n"),
    ));
    assert!(out.contains("--- a/my file.txt\t\n+++ b/my file.txt\t\n"));
    assert_eq!(quote_path("plain/ü.txt"), "plain/ü.txt");
    assert_eq!(
        quote_path("we\"ird\\n\tx\u{1}"),
        "\"we\\\"ird\\\\n\\tx\\001\""
    );
}

#[test]
fn decodes_invalid_utf8_without_panicking() {
    let _ = format_file_diff(&change(
        FileChangeKind::Edit,
        "x",
        Some(&[0xff, 0x0a]),
        Some(&[0xfe, 0x0a]),
    ));
}

#[test]
fn looks_for_a_nul_in_the_first_8000_bytes_only() {
    assert!(!is_binary(None));
    assert!(is_binary(Some(&[65, 0])));
    let mut late = vec![65_u8; 9000];
    late[8500] = 0;
    assert!(!is_binary(Some(&late)));
}
