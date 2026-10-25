//! Patch reversal. Port of `patch/reverse.ts`.

use gitaverse_kernel::{AppError, ErrorCode, Result};

use super::parse_patch::{RawFileSection, RawHunk, parse_patch, render_raw_patch};
use crate::errors::make_error;

fn value<'a>(header: &'a [String], prefix: &str) -> Option<&'a str> {
    header.iter().find_map(|l| l.strip_prefix(prefix))
}

/// Puts `a/` or `b/` in front of a (possibly quoted) name token.
fn with_prefix(prefix: &str, token: &str) -> String {
    match token.strip_prefix('"') {
        Some(rest) => format!("\"{prefix}{rest}"),
        None => format!("{prefix}{token}"),
    }
}

/// Replaces a leading `from` prefix of a (possibly quoted) `---`/`+++` token with `to`.
fn swap_prefix(token: &str, from: &str, to: &str) -> String {
    if let Some(rest) = token.strip_prefix(from) {
        return format!("{to}{rest}");
    }
    if let Some(rest) = token.strip_prefix('"').and_then(|t| t.strip_prefix(from)) {
        return format!("\"{to}{rest}");
    }
    token.to_owned()
}

/// `index <a>..<b><rest>` (TS `/^index ([0-9a-f]+)\.\.([0-9a-f]+)(.*)$/`) rewritten as
/// `index <b>..<a><rest>`.
fn swap_index(line: &str) -> Option<String> {
    let rest = line.strip_prefix("index ")?;
    let hex = |s: &str| {
        s.bytes()
            .take_while(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(b))
            .count()
    };
    let a_len = hex(rest);
    let (a, rest) = rest.split_at_checked(a_len)?;
    let rest = rest.strip_prefix("..")?;
    let b_len = hex(rest);
    let (b, tail) = rest.split_at_checked(b_len)?;
    // JavaScript's `.` matches no line terminator, so `(.*)$` fails on a CR, U+2028 or U+2029.
    if a.is_empty() || b.is_empty() || tail.contains(['\r', '\u{2028}', '\u{2029}']) {
        return None;
    }
    Some(format!("index {b}..{a}{tail}"))
}

fn reverse_header(section: &RawFileSection) -> Result<Vec<String>> {
    let h = &section.header;
    if value(h, "copy from ").is_some() {
        return Err(make_error(
            ErrorCode::Unsupported,
            "patch.reverseCopy",
            "A copy cannot be reversed by a patch.",
            vec![],
        ));
    }
    let old_mode = value(h, "old mode ");
    let new_mode = value(h, "new mode ");
    let rename_from = value(h, "rename from ");
    let rename_to = value(h, "rename to ");
    let minus = value(h, "--- ");
    let plus = value(h, "+++ ");
    Ok(h.iter()
        .map(|line| {
            if line.starts_with("diff --git ") {
                return match (rename_from, rename_to) {
                    (Some(from), Some(to)) => format!(
                        "diff --git {} {}",
                        with_prefix("a/", to),
                        with_prefix("b/", from)
                    ),
                    _ => line.clone(),
                };
            }
            if line.starts_with("old mode ") {
                return format!("old mode {}", new_mode.unwrap_or_default());
            }
            if line.starts_with("new mode ") {
                return format!("new mode {}", old_mode.unwrap_or_default());
            }
            if let Some(mode) = line.strip_prefix("new file mode ") {
                return format!("deleted file mode {mode}");
            }
            if let Some(mode) = line.strip_prefix("deleted file mode ") {
                return format!("new file mode {mode}");
            }
            if line.starts_with("rename from ") {
                return format!("rename from {}", rename_to.unwrap_or_default());
            }
            if line.starts_with("rename to ") {
                return format!("rename to {}", rename_from.unwrap_or_default());
            }
            if line.starts_with("--- ") {
                return format!("--- {}", swap_prefix(plus.unwrap_or_default(), "b/", "a/"));
            }
            if line.starts_with("+++ ") {
                return format!("+++ {}", swap_prefix(minus.unwrap_or_default(), "a/", "b/"));
            }
            swap_index(line).unwrap_or_else(|| line.clone())
        })
        .collect())
}

/// Swaps the marker of a `+` or `-` line.
fn flip(line: &str) -> String {
    let marker = if line.starts_with('-') { '+' } else { '-' };
    let mut out = String::with_capacity(line.len());
    out.push(marker);
    out.push_str(line.get(1..).unwrap_or_default());
    out
}

/// Where a `\` marker line goes: after the line it belongs to.
#[derive(Clone, Copy)]
enum Current {
    Out,
    Dels,
    Adds,
}

/// Swaps the sides of a hunk body. Within each run of changed lines the (new) deletions are
/// written before the (new) additions, as git orders them, each with its `\` marker.
fn reverse_body(body: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::with_capacity(body.len());
    let mut dels: Vec<String> = Vec::new();
    let mut adds: Vec<String> = Vec::new();
    let mut current = Current::Out;
    let flush = |out: &mut Vec<String>, dels: &mut Vec<String>, adds: &mut Vec<String>| {
        out.append(dels);
        out.append(adds);
    };
    for line in body {
        match line.as_bytes().first() {
            Some(b'\\') => match current {
                Current::Out => out.push(line.clone()),
                Current::Dels => dels.push(line.clone()),
                Current::Adds => adds.push(line.clone()),
            },
            Some(b'+') => {
                dels.push(flip(line));
                current = Current::Dels;
            }
            Some(b'-') => {
                adds.push(flip(line));
                current = Current::Adds;
            }
            _ => {
                flush(&mut out, &mut dels, &mut adds);
                out.push(line.clone());
                current = Current::Out;
            }
        }
    }
    flush(&mut out, &mut dels, &mut adds);
    out
}

fn reverse_hunk(h: &RawHunk) -> RawHunk {
    RawHunk {
        old_range: h.new_range.clone(),
        new_range: h.old_range.clone(),
        rest: h.rest.clone(),
        old_count: h.new_count,
        new_count: h.old_count,
        body: reverse_body(&h.body),
    }
}

/// The reverse of a patch: applying it undoes the original. Old and new sides are swapped in
/// every header (names, modes, new/deleted file, rename, `index`) and hunk; lines before the
/// first file and after the last hunk of a file are kept. For patches written with git's line
/// order, `reverse(reverse(p)) == p`. Lines are split on LF only, so CRLF content survives.
///
/// # Errors
///
/// `ParseError` for malformed hunks; `Unsupported` for binary patches and copies (the reverse of
/// a copy is a deletion whose content the patch does not carry).
pub(crate) fn reverse(patch: &str) -> Result<String> {
    let mut parsed = parse_patch(patch)?;
    for f in &mut parsed.files {
        if f.binary {
            return Err(binary_error());
        }
        f.header = reverse_header(f)?;
        f.hunks = f.hunks.iter().map(reverse_hunk).collect();
    }
    Ok(render_raw_patch(&parsed))
}

fn binary_error() -> AppError {
    make_error(
        ErrorCode::Unsupported,
        "patch.reverseBinary",
        "A binary patch cannot be reversed here.",
        vec![],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::patch::render::tests::lines;

    fn rev(p: &str) -> String {
        reverse(p).unwrap()
    }

    fn err_of(p: &str) -> (ErrorCode, &'static str) {
        let e = reverse(p).unwrap_err();
        (e.code(), e.message().key)
    }

    #[test]
    fn swaps_sides_of_hunks_names_and_index() {
        let p = lines(&[
            "diff --git a/f b/f",
            "index 1111111..2222222 100644",
            "--- a/f",
            "+++ b/f",
            "@@ -1,3 +1,4 @@ sec",
            " a",
            "-b",
            "+B",
            "+C",
            " c",
        ]);
        assert_eq!(
            rev(&p),
            lines(&[
                "diff --git a/f b/f",
                "index 2222222..1111111 100644",
                "--- a/f",
                "+++ b/f",
                "@@ -1,4 +1,3 @@ sec",
                " a",
                "-B",
                "-C",
                "+b",
                " c",
            ])
        );
        assert_eq!(rev(&rev(&p)), p);
    }

    #[test]
    fn swaps_modes_and_new_deleted_file_headers() {
        assert_eq!(
            rev(&lines(&[
                "diff --git a/f b/f",
                "old mode 100644",
                "new mode 100755"
            ])),
            lines(&["diff --git a/f b/f", "old mode 100755", "new mode 100644"])
        );
        let created = lines(&[
            "diff --git a/n b/n",
            "new file mode 100644",
            "index 0000000..1111111",
            "--- /dev/null",
            "+++ b/n",
            "@@ -0,0 +1,2 @@",
            "+x",
            "+y",
        ]);
        let deleted = lines(&[
            "diff --git a/n b/n",
            "deleted file mode 100644",
            "index 1111111..0000000",
            "--- a/n",
            "+++ /dev/null",
            "@@ -1,2 +0,0 @@",
            "-x",
            "-y",
        ]);
        assert_eq!(rev(&created), deleted);
        assert_eq!(rev(&deleted), created);
    }

    #[test]
    fn swaps_rename_headers_including_quoted_and_tab_terminated_names() {
        let p = lines(&[
            "diff --git \"a/o\\tld\" b/new name",
            "similarity index 90%",
            "rename from \"o\\tld\"",
            "rename to new name",
            "--- \"a/o\\tld\"",
            "+++ b/new name\t",
            "@@ -1 +1 @@",
            "-a",
            "+b",
        ]);
        assert_eq!(
            rev(&p),
            lines(&[
                "diff --git a/new name \"b/o\\tld\"",
                "similarity index 90%",
                "rename from new name",
                "rename to \"o\\tld\"",
                "--- a/new name\t",
                "+++ \"b/o\\tld\"",
                "@@ -1 +1 @@",
                "-b",
                "+a",
            ])
        );
        assert_eq!(rev(&rev(&p)), p);
    }

    #[test]
    fn moves_no_newline_markers_with_their_lines() {
        let p = lines(&[
            "diff --git a/f b/f",
            "--- a/f",
            "+++ b/f",
            "@@ -1,2 +1,2 @@",
            " a",
            "-b",
            "\\ No newline at end of file",
            "+c",
        ]);
        assert_eq!(
            rev(&p),
            lines(&[
                "diff --git a/f b/f",
                "--- a/f",
                "+++ b/f",
                "@@ -1,2 +1,2 @@",
                " a",
                "-c",
                "+b",
                "\\ No newline at end of file",
            ])
        );
        let ctx_marker = lines(&[
            "--- a/f",
            "+++ b/f",
            "@@ -1,2 +1 @@",
            "-x",
            " y",
            "\\ No newline at end of file",
        ]);
        assert_eq!(
            rev(&ctx_marker),
            lines(&[
                "--- a/f",
                "+++ b/f",
                "@@ -1 +1,2 @@",
                "+x",
                " y",
                "\\ No newline at end of file"
            ])
        );
    }

    #[test]
    fn keeps_crlf_content_preamble_trailer_and_a_missing_final_newline() {
        let p = "From: x\r\n\nsubject\ndiff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-a\r\n+b\r\n-- \n2.43.0";
        assert_eq!(
            rev(p),
            "From: x\r\n\nsubject\ndiff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-b\r\n+a\r\n-- \n2.43.0"
        );
    }

    #[test]
    fn reverses_every_file_of_a_multi_file_patch() {
        let p = lines(&[
            "diff --git a/x b/x",
            "--- a/x",
            "+++ b/x",
            "@@ -1 +1 @@",
            "-1",
            "+2",
            "diff --git a/y b/y",
            "old mode 100755",
            "new mode 100644",
        ]);
        assert_eq!(
            rev(&p),
            lines(&[
                "diff --git a/x b/x",
                "--- a/x",
                "+++ b/x",
                "@@ -1 +1 @@",
                "-2",
                "+1",
                "diff --git a/y b/y",
                "old mode 100644",
                "new mode 100755",
            ])
        );
    }

    #[test]
    fn reads_body_lines_that_look_like_headers_by_the_hunk_counts() {
        let p = lines(&[
            "--- a/f",
            "+++ b/f",
            "@@ -1,2 +1,2 @@",
            "--- a/f",
            "-diff --git a/x b/x",
            "+++ b/f",
            "+@@ -1 +1 @@",
        ]);
        assert_eq!(rev(&rev(&p)), p);
        assert!(rev(&p).contains(&lines(&[
            "-++ b/f",
            "-@@ -1 +1 @@",
            "+-- a/f",
            "+diff --git a/x b/x"
        ])));
    }

    #[test]
    fn returns_the_empty_patch_unchanged() {
        assert_eq!(rev(""), "");
        assert_eq!(rev("just text\n"), "just text\n");
    }

    #[test]
    fn refuses_binary_patches_and_copies() {
        assert_eq!(
            err_of(&lines(&[
                "diff --git a/b b/b",
                "Binary files a/b and b/b differ"
            ])),
            (ErrorCode::Unsupported, "patch.reverseBinary")
        );
        assert_eq!(
            err_of(&lines(&[
                "diff --git a/b b/b",
                "index 1..2",
                "GIT binary patch",
                "literal 0"
            ])),
            (ErrorCode::Unsupported, "patch.reverseBinary")
        );
        assert_eq!(
            err_of(&lines(&["diff --git a/a b/b", "copy from a", "copy to b"])),
            (ErrorCode::Unsupported, "patch.reverseCopy")
        );
    }

    #[test]
    fn reports_malformed_hunks_as_parse_error() {
        assert_eq!(
            err_of(&lines(&["--- a/f", "+++ b/f", "@@ -1,2 +1,2 @@", " a"])),
            (ErrorCode::ParseError, "patch.truncatedHunk")
        );
    }

    #[test]
    fn swaps_index_lines_like_the_typescript_regex() {
        assert_eq!(
            swap_index("index 1a..2b 100644").as_deref(),
            Some("index 2b..1a 100644")
        );
        assert_eq!(swap_index("index ..2b"), None);
        assert_eq!(swap_index("index 1A..2b"), None);
        assert_eq!(swap_index("index 1a..2b\r"), None);
    }
}
