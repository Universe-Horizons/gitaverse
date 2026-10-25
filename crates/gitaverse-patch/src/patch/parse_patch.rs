//! Splitting patch text into file sections and hunks without interpreting names. Port of
//! `patch/parse-patch.ts`.

use gitaverse_kernel::{ErrorCode, Result};

use crate::errors::{make_error, num};

/// One hunk of patch text, kept as raw lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawHunk {
    /// Range text after `-`, e.g. `12,3` or `7`.
    pub old_range: String,
    /// Range text after `+`.
    pub new_range: String,
    /// Everything after the closing `@@` (usually ` section`).
    pub rest: String,
    /// Old line count (1 when the range has no count).
    pub old_count: u64,
    /// New line count (1 when the range has no count).
    pub new_count: u64,
    /// Body lines including their marker; `\` lines follow the line they belong to.
    pub body: Vec<String>,
}

/// One file of a patch: header lines (from `diff --git` or `---` on), hunks, trailing lines.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawFileSection {
    /// Header lines.
    pub header: Vec<String>,
    /// Hunks.
    pub hunks: Vec<RawHunk>,
    /// Lines after the last hunk that start no new file (e.g. a mail signature).
    pub trailer: Vec<String>,
    /// The header announces a binary patch (`GIT binary patch` or `Binary files ...`).
    pub binary: bool,
}

/// A patch split into its file sections.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawPatch {
    /// Lines before the first file section (e.g. a commit message).
    pub preamble: Vec<String>,
    /// File sections.
    pub files: Vec<RawFileSection>,
    /// The text ended with LF.
    pub final_newline: bool,
}

/// The parts of a hunk header line `@@ -<old> +<new> @@<rest>`
/// (TS `/^@@ -(\d+(?:,\d+)?) \+(\d+(?:,\d+)?) @@(.*)$/`).
struct HunkHeaderMatch<'a> {
    old_range: &'a str,
    new_range: &'a str,
    rest: &'a str,
}

/// Splits `\d+(?:,\d+)?` off the front of `s`.
fn take_range(s: &str) -> Option<(&str, &str)> {
    let digits = |t: &str| t.bytes().take_while(u8::is_ascii_digit).count();
    let first = digits(s);
    if first == 0 {
        return None;
    }
    let mut end = first;
    if let Some(after) = s.get(first..).and_then(|t| t.strip_prefix(',')) {
        let second = digits(after);
        if second > 0 {
            end = first + 1 + second;
        }
    }
    Some((s.get(..end)?, s.get(end..)?))
}

fn match_hunk_header(line: &str) -> Option<HunkHeaderMatch<'_>> {
    let rest = line.strip_prefix("@@ -")?;
    let (old_range, rest) = take_range(rest)?;
    let rest = rest.strip_prefix(" +")?;
    let (new_range, rest) = take_range(rest)?;
    let rest = rest.strip_prefix(" @@")?;
    // JavaScript's `.` matches no line terminator, so `(.*)$` fails on a CR, U+2028 or U+2029.
    if rest.contains(['\r', '\u{2028}', '\u{2029}']) {
        return None;
    }
    Some(HunkHeaderMatch {
        old_range,
        new_range,
        rest,
    })
}

/// The line count of a range (`7` is one line, `7,3` three). Saturates on absurd values.
pub(crate) fn range_count(range: &str) -> u64 {
    match range.split_once(',') {
        None => 1,
        Some((_, count)) => count.bytes().fold(0_u64, |acc, b| {
            acc.saturating_mul(10)
                .saturating_add(u64::from(b.wrapping_sub(b'0')))
        }),
    }
}

fn is_git_start(line: Option<&str>) -> bool {
    line.is_some_and(|l| l.starts_with("diff --git "))
}

fn is_binary_line(line: &str) -> bool {
    line.starts_with("GIT binary patch") || line.starts_with("Binary files ")
}

struct Cursor<'a> {
    lines: Vec<&'a str>,
    i: usize,
}

impl<'a> Cursor<'a> {
    fn peek(&self) -> Option<&'a str> {
        self.lines.get(self.i).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<&'a str> {
        self.lines.get(self.i + offset).copied()
    }

    fn done(&self) -> bool {
        self.i >= self.lines.len()
    }

    fn is_traditional_start(&self) -> bool {
        self.peek().is_some_and(|l| l.starts_with("--- "))
            && self.peek_at(1).is_some_and(|l| l.starts_with("+++ "))
    }

    fn section_start(&self) -> bool {
        is_git_start(self.peek()) || self.is_traditional_start()
    }
}

fn parse_hunk(c: &mut Cursor<'_>, header: &HunkHeaderMatch<'_>) -> Result<RawHunk> {
    let old_count = range_count(header.old_range);
    let new_count = range_count(header.new_range);
    let at = c.i;
    c.i += 1;
    let mut body: Vec<String> = Vec::new();
    let mut o = old_count;
    let mut n = new_count;
    let fail = |key: &'static str, fallback: &'static str, i: usize| {
        make_error(
            ErrorCode::ParseError,
            key,
            fallback,
            vec![num("line", i + 1), num("hunkLine", at + 1)],
        )
    };
    let too_many = |i: usize| fail("patch.hunkCounts", "A hunk has more lines than counted.", i);
    while o > 0 || n > 0 {
        let Some(line) = c.peek() else {
            return Err(fail(
                "patch.truncatedHunk",
                "A hunk ends before its counts.",
                c.i,
            ));
        };
        match line.as_bytes().first() {
            None | Some(b' ') => {
                if o == 0 || n == 0 {
                    return Err(too_many(c.i));
                }
                o -= 1;
                n -= 1;
            }
            Some(b'-') => {
                if o == 0 {
                    return Err(too_many(c.i));
                }
                o -= 1;
            }
            Some(b'+') => {
                if n == 0 {
                    return Err(too_many(c.i));
                }
                n -= 1;
            }
            Some(b'\\') if !body.is_empty() => {}
            Some(_) => {
                return Err(fail(
                    "patch.hunkLine",
                    "A hunk contains a line that is not part of a diff.",
                    c.i,
                ));
            }
        }
        body.push(line.to_owned());
        c.i += 1;
    }
    if let Some(after) = c.peek()
        && after.starts_with('\\')
        && !body.is_empty()
    {
        body.push(after.to_owned());
        c.i += 1;
    }
    Ok(RawHunk {
        old_range: header.old_range.to_owned(),
        new_range: header.new_range.to_owned(),
        rest: header.rest.to_owned(),
        old_count,
        new_count,
        body,
    })
}

fn parse_section(c: &mut Cursor<'_>) -> Result<RawFileSection> {
    let mut header: Vec<String> = Vec::new();
    if is_git_start(c.peek()) {
        header.push(c.peek().unwrap_or_default().to_owned());
        c.i += 1;
        while let Some(line) = c.peek() {
            if match_hunk_header(line).is_some() || is_git_start(Some(line)) {
                break;
            }
            header.push(line.to_owned());
            c.i += 1;
        }
    } else {
        header.push(c.peek().unwrap_or_default().to_owned());
        header.push(c.peek_at(1).unwrap_or_default().to_owned());
        c.i += 2;
    }
    let mut hunks: Vec<RawHunk> = Vec::new();
    while let Some(m) = c.peek().and_then(match_hunk_header) {
        hunks.push(parse_hunk(c, &m)?);
    }
    let mut trailer: Vec<String> = Vec::new();
    while !c.done() && !c.section_start() {
        trailer.push(c.peek().unwrap_or_default().to_owned());
        c.i += 1;
    }
    let binary = header.iter().any(|l| is_binary_line(l));
    Ok(RawFileSection {
        header,
        hunks,
        trailer,
        binary,
    })
}

/// Splits patch text into file sections and hunks without interpreting names. Hunk bodies are
/// delimited by their header counts, so body lines that look like headers (`--- x` deleted
/// from a file) are read correctly. Lines are split on LF only; a CR stays in its line.
///
/// # Errors
///
/// `ParseError` when a hunk is shorter or longer than its counts, or contains a line that is not
/// context, deletion, addition or `\` marker (details: 1-based `line` and `hunkLine`).
pub fn parse_patch(text: &str) -> Result<RawPatch> {
    let final_newline = text.ends_with('\n');
    let mut lines: Vec<&str> = if text.is_empty() {
        Vec::new()
    } else {
        text.split('\n').collect()
    };
    if final_newline {
        lines.pop();
    }
    let mut c = Cursor { lines, i: 0 };
    let mut preamble: Vec<String> = Vec::new();
    while !c.done() && !c.section_start() {
        preamble.push(c.peek().unwrap_or_default().to_owned());
        c.i += 1;
    }
    let mut files: Vec<RawFileSection> = Vec::new();
    while !c.done() {
        files.push(parse_section(&mut c)?);
    }
    Ok(RawPatch {
        preamble,
        files,
        final_newline,
    })
}

/// Patch text of a parsed patch; `render_raw_patch(&parse_patch(t)?) == t` for every parsed `t`.
pub fn render_raw_patch(p: &RawPatch) -> String {
    let mut out = String::new();
    let mut any = false;
    let mut push = |parts: &[&str]| {
        if any {
            out.push('\n');
        }
        any = true;
        for part in parts {
            out.push_str(part);
        }
    };
    for l in &p.preamble {
        push(&[l]);
    }
    for f in &p.files {
        for l in &f.header {
            push(&[l]);
        }
        for h in &f.hunks {
            push(&["@@ -", &h.old_range, " +", &h.new_range, " @@", &h.rest]);
            for l in &h.body {
                push(&[l]);
            }
        }
        for l in &f.trailer {
            push(&[l]);
        }
    }
    if any && p.final_newline {
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lines(ls: &[&str]) -> String {
        ls.iter().flat_map(|l| [*l, "\n"]).collect()
    }

    fn parse_err(p: &str) -> &'static str {
        let e = parse_patch(p).unwrap_err();
        assert_eq!(e.code(), ErrorCode::ParseError);
        e.message().key
    }

    #[test]
    fn rejects_malformed_hunks() {
        let cases: [(&[&str], &str); 8] = [
            (
                &["--- a/f", "+++ b/f", "@@ -1,2 +1 @@", "+a", " b"],
                "patch.hunkCounts",
            ),
            (
                &["--- a/f", "+++ b/f", "@@ -1 +1,2 @@", "-a", " b"],
                "patch.hunkCounts",
            ),
            (
                &["--- a/f", "+++ b/f", "@@ -1 +1,2 @@", "-a", "-b"],
                "patch.hunkCounts",
            ),
            (
                &["--- a/f", "+++ b/f", "@@ -1,2 +1 @@", "+a", "+b"],
                "patch.hunkCounts",
            ),
            (
                &["--- a/f", "+++ b/f", "@@ -1,2 +1,2 @@", " a", "?b", " c"],
                "patch.hunkLine",
            ),
            (
                &[
                    "--- a/f",
                    "+++ b/f",
                    "@@ -1 +1 @@",
                    "\\ No newline at end of file",
                    " a",
                ],
                "patch.hunkLine",
            ),
            (
                &["--- a/f", "+++ b/f", "@@ -1 +1 @@", "?a"],
                "patch.hunkLine",
            ),
            (
                &["--- a/f", "+++ b/f", "@@ -1,3 +1,3 @@", " a"],
                "patch.truncatedHunk",
            ),
        ];
        for (p, key) in cases {
            assert_eq!(parse_err(&lines(p)), key, "{p:?}");
        }
    }

    #[test]
    fn reports_the_line_of_the_error() {
        let e = parse_patch(&lines(&["--- a/f", "+++ b/f", "@@ -1 +1 @@", "?a"])).unwrap_err();
        let details = serde_json::to_value(e.details()).unwrap();
        assert_eq!(details, serde_json::json!({ "line": 4, "hunkLine": 3 }));
    }

    #[test]
    fn accepts_an_empty_line_as_empty_context_as_git_does() {
        let r = parse_patch("--- a/f\n+++ b/f\n@@ -1,2 +1,2 @@\n\n-a\n+b\n").unwrap();
        assert_eq!(r.files[0].hunks[0].body, ["", "-a", "+b"]);
    }

    #[test]
    fn parses_the_empty_patch_as_nothing_at_all() {
        assert_eq!(
            parse_patch("").unwrap(),
            RawPatch {
                preamble: vec![],
                files: vec![],
                final_newline: false
            }
        );
    }

    #[test]
    fn round_trips_through_render_raw_patch() {
        for p in [
            String::new(),
            "text only".to_owned(),
            lines(&["diff --git a/f b/f", "old mode 1", "new mode 2"]),
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-a\n\\ No newline at end of file\n+b"
                .to_owned(),
            lines(&[
                "--- a/f",
                "+++ b/f",
                "@@ -0,0 +1 @@",
                "+x",
                "trailing junk",
                "--- a/g",
                "+++ b/g",
            ]),
        ] {
            let r = parse_patch(&p).unwrap();
            assert_eq!(render_raw_patch(&r), p);
        }
    }

    #[test]
    fn starts_a_traditional_section_only_at_a_minus_line_followed_by_a_plus_line() {
        let r = parse_patch(&lines(&[
            "preamble",
            "--- lone minus line",
            "still preamble",
            "+++ lone plus line",
            "--- a/f",
            "+++ b/f",
            "@@ -1 +1 @@",
            "-a",
            "+b",
            "--- trailer",
        ]))
        .unwrap();
        assert_eq!(
            r.preamble,
            [
                "preamble",
                "--- lone minus line",
                "still preamble",
                "+++ lone plus line"
            ]
        );
        assert_eq!(r.files.len(), 1);
        assert_eq!(r.files[0].header, ["--- a/f", "+++ b/f"]);
        let bodies: Vec<_> = r.files[0].hunks.iter().map(|h| h.body.clone()).collect();
        assert_eq!(bodies, [["-a", "+b"]]);
        assert_eq!(r.files[0].trailer, ["--- trailer"]);
    }

    #[test]
    fn splits_sections_and_flags_binary_ones() {
        let r = parse_patch(&lines(&[
            "preamble",
            "diff --git a/a b/a",
            "Binary files a/a and b/a differ",
            "diff --git a/b b/b",
            "new file mode 100644",
        ]))
        .unwrap();
        assert_eq!(r.preamble, ["preamble"]);
        let binary: Vec<bool> = r.files.iter().map(|f| f.binary).collect();
        assert_eq!(binary, [true, false]);
        assert_eq!(
            r.files[1].header,
            ["diff --git a/b b/b", "new file mode 100644"]
        );
    }

    #[test]
    fn hunk_headers_follow_the_typescript_regex() {
        assert!(match_hunk_header("@@ -1,2 +3 @@ fn()").is_some());
        assert!(match_hunk_header("@@ -1, +3 @@").is_none());
        assert!(match_hunk_header("@@ -1 +3 @@ x\r").is_none());
        assert!(match_hunk_header("@@ -a +3 @@").is_none());
        assert_eq!(range_count("12,3"), 3);
        assert_eq!(range_count("7"), 1);
        assert_eq!(range_count("1,99999999999999999999999"), u64::MAX);
    }
}
