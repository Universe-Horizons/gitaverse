//! `git diff -p` patches. Port of `diff/unified-diff-parser.ts`.

use gitaverse_domain::{
    DiffLine, DiffLineKind, DiffStatus, FileDiff, FileDiffSummary, FileEol, Hunk, HunkHeader,
    NoNewlineAtEof, RepoRelativePath,
};
use gitaverse_kernel::{AppError, Result};

use crate::internal::bytes::{
    BACKSLASH, CR, DQUOTE, DelimiterSplitter, LF, SP, TAB, starts_with_ascii,
};
use crate::internal::errors::{Near, parse_error};
use crate::internal::streaming::{Driver, Grammar, Sink, impl_streaming_parser};
use crate::internal::utf8::{decode_owned, decode_utf8};
use crate::internal::values::rel_path_value;
use crate::text::{quoted_length, unquote_c_path};

const PARSER: &str = "unified diff";
const SUBMODULE_MODE: &str = "160000";

/// Options of [`UnifiedDiffParser`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct UnifiedDiffParserOptions {
    /// Keep at most this many bytes of hunk content per file; beyond it the file is
    /// `truncated`, only the complete hunks read so far are kept, and `additions`/`deletions`
    /// still count every line. Default: unlimited.
    pub max_bytes_per_file: Option<usize>,
}

/// Mutable state of the file diff being read.
#[derive(Debug, Default)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent header facts of one diff section, mirroring the TypeScript FileState"
)]
struct FileState {
    a_path: Option<String>,
    b_path: Option<String>,
    git_a: Option<String>,
    git_b: Option<String>,
    rename_from: Option<String>,
    rename_to: Option<String>,
    copy_from: Option<String>,
    copy_to: Option<String>,
    old_mode: Option<String>,
    new_mode: Option<String>,
    index_mode: Option<String>,
    is_new: bool,
    is_deleted: bool,
    binary: bool,
    similarity: Option<u8>,
    additions: u32,
    deletions: u32,
    bytes: usize,
    truncated: bool,
    cr_lines: i64,
    lf_lines: i64,
    no_newline_old: bool,
    no_newline_new: bool,
    hunks: Vec<Hunk>,
    /// The hunk being read.
    header: Option<HunkHeader>,
    lines: Vec<DiffLine>,
    old_left: u32,
    new_left: u32,
    old_no: u32,
    new_no: u32,
    /// In `GIT binary patch` data: skip until the next file.
    skipping: bool,
    /// Seen `---`/`+++`/Binary: no more extended headers.
    in_body: bool,
}

/// Strips `a/`/`b/` and the TAB git appends to names containing spaces; `None` for
/// `/dev/null`.
fn side_path(bytes: &[u8], prefix: &str) -> Option<String> {
    let bytes = bytes.strip_suffix(&[TAB]).unwrap_or(bytes);
    let name = unquote_c_path(bytes).path;
    if name == "/dev/null" {
        return None;
    }
    Some(match name.strip_prefix(prefix) {
        Some(rest) => rest.to_owned(),
        None => name,
    })
}

/// The `a/`-stripped and `b/`-stripped sides of a pair of names (each side only when it carries
/// its prefix).
fn pair(a: &str, b: &str) -> (Option<String>, Option<String>) {
    (
        a.strip_prefix("a/").map(str::to_owned),
        b.strip_prefix("b/").map(str::to_owned),
    )
}

/// The two names of a `diff --git <a> <b>` line (best effort; other headers take precedence).
fn git_line_paths(rest: &[u8]) -> (Option<String>, Option<String>) {
    if rest.first() == Some(&DQUOTE) {
        let Some(n) = quoted_length(rest) else {
            return (None, None);
        };
        if rest.get(n) != Some(&SP) {
            return (None, None);
        }
        let a = unquote_c_path(rest.get(..n).unwrap_or(&[])).path;
        let b = unquote_c_path(rest.get(n + 1..).unwrap_or(&[])).path;
        return pair(&a, &b);
    }
    if rest.last() == Some(&DQUOTE) {
        // Unquoted old name, quoted new name: split before the last ` "b/`.
        let Some(at) = memchr::memmem::rfind(rest, b" \"b/") else {
            return (None, None);
        };
        let a = decode_utf8(rest.get(..at).unwrap_or(&[]));
        let b = unquote_c_path(rest.get(at + 1..).unwrap_or(&[])).path;
        return pair(&a, &b);
    }
    let text = decode_utf8(rest);
    // Same name on both sides: "a/X b/X". (TypeScript measures in UTF-16 units; equal halves
    // have equal lengths in any unit.)
    let len = text.len();
    if len % 2 == 1 {
        let half = (len - 1) / 2;
        let left = if half >= 2 {
            text.get(2..half)
        } else {
            Some("")
        };
        let right = if half >= 2 {
            text.get(half + 3..)
        } else {
            Some("")
        };
        if left.is_some()
            && left == right
            && text.as_bytes().get(half) == Some(&SP)
            && let (Some(a), Some(b)) = (text.get(..half), text.get(half + 1..))
        {
            return pair(a, b);
        }
    }
    let Some(at) = text.find(" b/") else {
        return (None, None);
    };
    if text
        .get(at + 1..)
        .is_some_and(|after| after.contains(" b/"))
    {
        return (None, None);
    }
    match (text.get(..at), text.get(at + 1..)) {
        (Some(a), Some(b)) => pair(a, b),
        _ => (None, None),
    }
}

/// The file type part of a mode (`100`, `120`, `160`, `040`).
fn file_type(mode: &str) -> Option<&str> {
    mode.get(..3)
}

fn is_mode(s: &str) -> bool {
    s.len() == 6 && s.bytes().all(|b| (b'0'..=b'7').contains(&b))
}

fn is_hex(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// 1 or more ASCII digits.
fn number(s: &str) -> Option<u32> {
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()) {
        s.parse().ok()
    } else {
        None
    }
}

/// `start[,count]` of a hunk range (count 1 when omitted).
fn range(s: &str) -> Option<(u32, u32)> {
    match s.split_once(',') {
        Some((start, count)) => Some((number(start)?, number(count)?)),
        None => Some((number(s)?, 1)),
    }
}

/// `^@@ -(\d+)(?:,(\d+))? \+(\d+)(?:,(\d+))? @@(?: (.*))?$`, where `.` excludes the JavaScript
/// line terminators (CR, U+2028, U+2029).
fn hunk_header(text: &str) -> Option<HunkHeader> {
    let rest = text.strip_prefix("@@ -")?;
    let (old, rest) = rest.split_once(" +")?;
    let (new, rest) = rest.split_once(" @@")?;
    let section = if rest.is_empty() {
        None
    } else {
        let s = rest.strip_prefix(' ')?;
        if s.contains(['\r', '\u{2028}', '\u{2029}']) {
            return None;
        }
        (!s.is_empty()).then(|| s.to_owned())
    };
    let (old_start, old_lines) = range(old)?;
    let (new_start, new_lines) = range(new)?;
    Some(HunkHeader {
        old_start,
        old_lines,
        new_start,
        new_lines,
        section,
    })
}

/// `^index [0-9a-f]+\.\.[0-9a-f]+(?: ([0-7]{6}))?$`: `Some(mode)` when valid.
#[expect(
    clippy::option_option,
    reason = "outer: the line is valid; inner: it carries a mode"
)]
fn index_line(text: &str) -> Option<Option<String>> {
    let rest = text.strip_prefix("index ")?;
    let (from, rest) = rest.split_once("..")?;
    let (to, mode) = match rest.split_once(' ') {
        Some((to, mode)) => (to, Some(mode)),
        None => (rest, None),
    };
    if !is_hex(from) || !is_hex(to) || mode.is_some_and(|m| !is_mode(m)) {
        return None;
    }
    Some(mode.map(str::to_owned))
}

/// `^(?:dis)?similarity index (\d{1,3})%$`.
fn score_line(text: &str) -> Option<u32> {
    let rest = text.strip_prefix("dis").unwrap_or(text);
    let digits = rest.strip_prefix("similarity index ")?.strip_suffix('%')?;
    if (1..=3).contains(&digits.len()) {
        number(digits)
    } else {
        None
    }
}

/// Streams `git diff -p` output (also `diff-tree -p --no-commit-id`, `show --format= -p`) as
/// one [`FileDiff`] per `diff --git` section, emitted when the next section starts (and at end).
///
/// Handles extended headers (modes, new/deleted file, rename/copy with similarity, index),
/// `---`/`+++` with `/dev/null`, C-quoted paths ([`unquote_c_path`]) and the TAB git appends to
/// names with spaces, `Binary files ... differ` and `GIT binary patch` sections (binary, no
/// hunks), submodule entries (mode 160000, `Subproject commit` lines), and `\ No newline at end
/// of file` on either side. Expects git's default `a/`/`b/` prefixes (the engine passes
/// `--src-prefix=a/ --dst-prefix=b/`) and `--no-color`.
///
/// Line text excludes the `+`/`-`/space marker and the LF; a CR of a CRLF line ending is kept in
/// `text`, so a patch rebuilt from the lines is byte-exact, and `eol` summarises the file
/// (`crlf` when every terminated line ends with CR, `mixed` when only some do).
///
/// Status: `A` new, `D` deleted, `R`/`C` rename/copy, `T` file type change (e.g. 100644 to
/// 120000), else `M`. The `* Unmerged path <p>` lines that `diff --cached` prints for conflicted
/// paths become `U` entries without hunks (the raw parser reports the same `U` status).
///
/// Failures (from `end`/`parse_all`): `ParseError` for text outside a file section, combined
/// (`diff --cc`) output, malformed hunk headers, or hunks whose line counts do not match.
#[derive(Debug)]
pub struct UnifiedDiffParser {
    driver: Driver<DiffGrammar>,
}

impl UnifiedDiffParser {
    /// A parser with `opts`.
    pub fn new(opts: UnifiedDiffParserOptions) -> Self {
        Self {
            driver: Driver::new(DiffGrammar {
                splitter: DelimiterSplitter::new(LF),
                state: DiffState {
                    max: opts.max_bytes_per_file.unwrap_or(usize::MAX),
                    file: None,
                    line: 0,
                },
            }),
        }
    }
}

impl Default for UnifiedDiffParser {
    fn default() -> Self {
        Self::new(UnifiedDiffParserOptions::default())
    }
}

impl_streaming_parser!(UnifiedDiffParser, FileDiff);

#[derive(Debug)]
struct DiffGrammar {
    splitter: DelimiterSplitter,
    state: DiffState,
}

#[derive(Debug)]
struct DiffState {
    max: usize,
    file: Option<FileState>,
    line: usize,
}

impl Grammar for DiffGrammar {
    type Record = FileDiff;

    fn feed(&mut self, chunk: &[u8], sink: &mut Sink<FileDiff>) {
        let Self { splitter, state } = self;
        splitter.push(chunk, |line| {
            let e = state.on_line(line, sink);
            state.line += 1;
            sink.check(e)
        });
    }

    fn finish(&mut self, sink: &mut Sink<FileDiff>) {
        let rest = self.splitter.rest();
        if !rest.is_empty() {
            let e = self.state.on_line(&rest, sink);
            if !sink.check(e) {
                return;
            }
        }
        let e = self.state.close(sink);
        sink.check(e);
    }
}

impl DiffState {
    fn bad(&self, reason: &str, near: Option<Near<'_>>) -> AppError {
        parse_error(PARSER, reason, Some(self.line), near)
    }

    fn on_line(&mut self, line: &[u8], sink: &mut Sink<FileDiff>) -> Option<AppError> {
        if let Some(rest) = line.strip_prefix(b"diff --git ") {
            if let Some(e) = self.close(sink) {
                return Some(e);
            }
            let (git_a, git_b) = git_line_paths(rest);
            self.file = Some(FileState {
                git_a,
                git_b,
                ..FileState::default()
            });
            return None;
        }
        if starts_with_ascii(line, "diff --cc ", 0)
            || starts_with_ascii(line, "diff --combined ", 0)
        {
            return Some(self.bad(
                "combined diff output is not supported",
                Some(Near::Bytes(line)),
            ));
        }
        if let Some(name) = line.strip_prefix(b"* Unmerged path ") {
            // `diff --cached` / `diff-index` during a conflict: the path is printed raw, with no
            // patch.
            if let Some(e) = self.close(sink) {
                return Some(e);
            }
            return self.unmerged(name, sink);
        }
        let Some(mut f) = self.file.take() else {
            return Some(self.bad(
                "text before the first diff --git line",
                Some(Near::Bytes(line)),
            ));
        };
        let result = self.in_file(&mut f, line);
        self.file = Some(f);
        result
    }

    fn in_file(&self, f: &mut FileState, line: &[u8]) -> Option<AppError> {
        if f.skipping {
            return None;
        }
        if f.header.is_some() {
            return self.hunk_line(f, line);
        }
        if line.starts_with(b"@@ ") {
            return self.start_hunk(f, line);
        }
        if line.first() == Some(&BACKSLASH) {
            return self.no_newline(f, line);
        }
        if f.in_body {
            return Some(self.bad("unexpected line between hunks", Some(Near::Bytes(line))));
        }
        self.extended(f, line)
    }

    fn extended(&self, f: &mut FileState, line: &[u8]) -> Option<AppError> {
        if let Some(rest) = line.strip_prefix(b"--- ") {
            f.a_path = side_path(rest, "a/");
            return None;
        }
        if let Some(rest) = line.strip_prefix(b"+++ ") {
            f.b_path = side_path(rest, "b/");
            f.in_body = true;
            return None;
        }
        let binary_patch = line.starts_with(b"GIT binary patch");
        if line.starts_with(b"Binary files ") || binary_patch {
            f.binary = true;
            f.in_body = true;
            f.skipping = binary_patch;
            return None;
        }
        let text = decode_owned(line);
        let value = |prefix: usize| unquote_c_path(line.get(prefix..).unwrap_or(&[])).path;
        let tail = |prefix: usize| text.get(prefix..).unwrap_or("").to_owned();
        if text.starts_with("old mode ") {
            f.old_mode = Some(tail(9));
        } else if text.starts_with("new mode ") {
            f.new_mode = Some(tail(9));
        } else if text.starts_with("deleted file mode ") {
            f.is_deleted = true;
            f.old_mode = Some(tail(18));
        } else if text.starts_with("new file mode ") {
            f.is_new = true;
            f.new_mode = Some(tail(14));
        } else if text.starts_with("rename from ") {
            f.rename_from = Some(value(12));
        } else if text.starts_with("rename to ") {
            f.rename_to = Some(value(10));
        } else if text.starts_with("copy from ") {
            f.copy_from = Some(value(10));
        } else if text.starts_with("copy to ") {
            f.copy_to = Some(value(8));
        } else if text.starts_with("similarity index ") || text.starts_with("dissimilarity index ")
        {
            let Some(score) = score_line(&text) else {
                return Some(self.bad("malformed similarity line", Some(Near::Text(&text))));
            };
            if text.starts_with("similarity") {
                f.similarity = u8::try_from(score).ok();
            }
        } else if text.starts_with("index ") {
            let Some(mode) = index_line(&text) else {
                return Some(self.bad("malformed index line", Some(Near::Text(&text))));
            };
            if mode.is_some() {
                f.index_mode = mode;
            }
        } else {
            let word = text.split_once(' ').map_or(text.as_str(), |(w, _)| w);
            return Some(self.bad(
                &format!("unknown extended header {word}"),
                Some(Near::Text(&text)),
            ));
        }
        for mode in [&f.old_mode, &f.new_mode].into_iter().flatten() {
            if !is_mode(mode) {
                return Some(self.bad("invalid file mode", Some(Near::Text(&text))));
            }
        }
        None
    }

    fn start_hunk(&self, f: &mut FileState, line: &[u8]) -> Option<AppError> {
        let text = decode_utf8(line);
        let Some(header) = hunk_header(&text) else {
            return Some(self.bad("malformed hunk header", Some(Near::Text(&text))));
        };
        f.in_body = true;
        f.lines = Vec::new();
        f.old_left = header.old_lines;
        f.new_left = header.new_lines;
        f.old_no = header.old_start;
        f.new_no = header.new_start;
        f.header = Some(header);
        if f.old_left == 0 && f.new_left == 0 {
            end_hunk(f);
        }
        None
    }

    fn hunk_line(&self, f: &mut FileState, line: &[u8]) -> Option<AppError> {
        let kind = match line.first() {
            Some(&BACKSLASH) => return self.no_newline(f, line),
            None | Some(&SP) => DiffLineKind::Context,
            Some(b'+') => DiffLineKind::Add,
            Some(b'-') => DiffLineKind::Del,
            Some(_) => {
                return Some(self.bad(
                    "hunk is shorter than its header says",
                    Some(Near::Bytes(line)),
                ));
            }
        };
        if (kind != DiffLineKind::Add && f.old_left == 0)
            || (kind != DiffLineKind::Del && f.new_left == 0)
        {
            return Some(self.bad(
                "hunk line exceeds the header counts",
                Some(Near::Bytes(line)),
            ));
        }
        let content = line.get(1..).unwrap_or(&[]);
        if content.last() == Some(&CR) {
            f.cr_lines += 1;
        } else {
            f.lf_lines += 1;
        }
        match kind {
            DiffLineKind::Add => f.additions = f.additions.saturating_add(1),
            DiffLineKind::Del => f.deletions = f.deletions.saturating_add(1),
            DiffLineKind::Context => {}
        }
        if !f.truncated {
            f.bytes = f.bytes.saturating_add(line.len() + 1);
            if f.bytes > self.max {
                f.truncated = true;
            }
        }
        let (old_no, new_no) = (f.old_no, f.new_no);
        if kind != DiffLineKind::Add {
            f.old_left -= 1;
            f.old_no = f.old_no.saturating_add(1);
        }
        if kind != DiffLineKind::Del {
            f.new_left -= 1;
            f.new_no = f.new_no.saturating_add(1);
        }
        if !f.truncated {
            let mut l = DiffLine::new(kind, decode_owned(content));
            match kind {
                DiffLineKind::Context => {
                    l.old_no = Some(old_no);
                    l.new_no = Some(new_no);
                }
                DiffLineKind::Add => l.new_no = Some(new_no),
                DiffLineKind::Del => l.old_no = Some(old_no),
            }
            f.lines.push(l);
        }
        if f.old_left == 0 && f.new_left == 0 {
            end_hunk(f);
        }
        None
    }

    /// `\ No newline at end of file` refers to the line before it.
    fn no_newline(&self, f: &mut FileState, line: &[u8]) -> Option<AppError> {
        // Beyond the byte cap the line the marker refers to was not kept: nothing to annotate.
        if f.truncated {
            return None;
        }
        // Inside a hunk the current lines; otherwise those of the last complete hunk (which,
        // while nothing is truncated, is the last stored hunk).
        let lines = if f.header.is_some() {
            Some(&mut f.lines)
        } else {
            f.hunks.last_mut().map(|h| &mut h.lines)
        };
        let Some(last) = lines.and_then(|l| l.last_mut()) else {
            return Some(self.bad(
                "\"\\ No newline\" without a preceding line",
                Some(Near::Bytes(line)),
            ));
        };
        if last.no_newline == Some(true) {
            return Some(self.bad(
                "duplicate \"\\ No newline\" marker",
                Some(Near::Bytes(line)),
            ));
        }
        last.no_newline = Some(true);
        let kind = last.kind;
        // The terminator counted for this line does not exist.
        if last.text.ends_with('\r') {
            f.cr_lines -= 1;
        } else {
            f.lf_lines -= 1;
        }
        if kind != DiffLineKind::Add {
            f.no_newline_old = true;
        }
        if kind != DiffLineKind::Del {
            f.no_newline_new = true;
        }
        None
    }

    /// A conflicted path (`* Unmerged path <p>`): a `U` entry without hunks.
    fn unmerged(&self, name: &[u8], sink: &mut Sink<FileDiff>) -> Option<AppError> {
        let path = match rel_path_value(PARSER, &decode_utf8(name), Some(self.line)) {
            Ok(p) => p,
            Err(e) => return Some(e),
        };
        sink.emit(FileDiff {
            summary: FileDiffSummary {
                path,
                orig_path: None,
                status: DiffStatus::Unmerged,
                similarity: None,
                additions: None,
                deletions: None,
                binary: false,
                mode_old: None,
                mode_new: None,
                submodule: None,
            },
            hunks: Vec::new(),
            eol: FileEol::Lf,
            truncated: false,
            no_newline_at_eof: NoNewlineAtEof::default(),
        });
        None
    }

    fn close(&mut self, sink: &mut Sink<FileDiff>) -> Option<AppError> {
        let f = self.file.take()?;
        if f.header.is_some() {
            return Some(self.bad("output ends inside a hunk", None));
        }
        match self.build(f) {
            Ok(d) => {
                sink.emit(d);
                None
            }
            Err(e) => Some(e),
        }
    }

    fn build(&self, f: FileState) -> Result<FileDiff> {
        let is_rename = f.rename_from.is_some() || f.rename_to.is_some();
        let is_copy = f.copy_from.is_some() || f.copy_to.is_some();
        let old_name = f.rename_from.or(f.copy_from).or(f.a_path).or(f.git_a);
        let new_name = f.rename_to.or(f.copy_to).or(f.b_path).or(f.git_b);
        let name = if f.is_deleted {
            old_name.as_ref().or(new_name.as_ref())
        } else {
            new_name.as_ref().or(old_name.as_ref())
        };
        let Some(name) = name else {
            return Err(self.bad("cannot determine the file name", None));
        };
        let path: RepoRelativePath = rel_path_value(PARSER, name, Some(self.line))?;
        let orig_path = match (&old_name, is_rename || is_copy) {
            (Some(o), true) => Some(rel_path_value(PARSER, o, Some(self.line))?),
            _ => None,
        };
        let mode_old = f
            .old_mode
            .or_else(|| (!f.is_new).then(|| f.index_mode.clone()).flatten());
        let mode_new = f
            .new_mode
            .or_else(|| (!f.is_deleted).then(|| f.index_mode.clone()).flatten());
        let status = if f.is_new {
            DiffStatus::Added
        } else if f.is_deleted {
            DiffStatus::Deleted
        } else if is_rename {
            DiffStatus::Renamed
        } else if is_copy {
            DiffStatus::Copied
        } else if let (Some(o), Some(n)) = (&mode_old, &mode_new)
            && file_type(o) != file_type(n)
        {
            DiffStatus::TypeChanged
        } else {
            DiffStatus::Modified
        };
        let terminated = f.cr_lines + f.lf_lines;
        let eol = if f.cr_lines == 0 {
            FileEol::Lf
        } else if f.cr_lines == terminated {
            FileEol::Crlf
        } else {
            FileEol::Mixed
        };
        let submodule = mode_old.as_deref() == Some(SUBMODULE_MODE)
            || mode_new.as_deref() == Some(SUBMODULE_MODE);
        Ok(FileDiff {
            summary: FileDiffSummary {
                path,
                orig_path,
                status,
                similarity: f.similarity.filter(|_| is_rename || is_copy),
                additions: (!f.binary).then_some(f.additions),
                deletions: (!f.binary).then_some(f.deletions),
                binary: f.binary,
                mode_old,
                mode_new,
                submodule: submodule.then_some(true),
            },
            hunks: f.hunks,
            eol,
            truncated: f.truncated,
            no_newline_at_eof: NoNewlineAtEof {
                old: f.no_newline_old,
                new: f.no_newline_new,
            },
        })
    }
}

fn end_hunk(f: &mut FileState) {
    let lines = std::mem::take(&mut f.lines);
    if let Some(header) = f.header.take()
        && !f.truncated
    {
        f.hunks.push(Hunk { header, lines });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StreamingParser;
    use crate::test_util::assert_empty;
    use crate::test_util::{
        bytes, expect_parse_error, feed_chunks, one_byte_chunks, record_of, unwrap,
    };

    fn parse_bytes(input: &[u8], max: Option<usize>) -> Vec<FileDiff> {
        unwrap(
            UnifiedDiffParser::new(UnifiedDiffParserOptions {
                max_bytes_per_file: max,
            })
            .parse_all(input),
        )
    }

    fn parse(text: &str) -> Vec<FileDiff> {
        parse_bytes(text.as_bytes(), None)
    }

    fn fail(text: &str, reason: &str) {
        expect_parse_error(
            UnifiedDiffParser::default().parse_all(text.as_bytes()),
            reason,
        );
    }

    fn lines(l: &[&str]) -> String {
        let mut s = l.join("\n");
        s.push('\n');
        s
    }

    fn modified() -> String {
        lines(&[
            "diff --git a/file.txt b/file.txt",
            "index 1234567..89abcde 100644",
            "--- a/file.txt",
            "+++ b/file.txt",
            "@@ -1,3 +1,3 @@ function f() {",
            " one",
            "-two",
            "+TWO",
            " three",
        ])
    }

    fn line(kind: DiffLineKind, text: &str, old: Option<u32>, new: Option<u32>) -> DiffLine {
        DiffLine {
            kind,
            text: text.into(),
            old_no: old,
            new_no: new,
            no_newline: None,
        }
    }

    fn paths(files: &[FileDiff]) -> Vec<String> {
        files.iter().map(|f| f.summary.path.to_string()).collect()
    }

    #[test]
    fn returns_nothing_for_empty_output() {
        assert_empty(&parse(""));
    }

    #[test]
    fn parses_a_modified_file_with_line_numbers_and_the_section_heading() {
        assert_eq!(
            parse(&modified()),
            [FileDiff {
                summary: FileDiffSummary {
                    path: RepoRelativePath::parse("file.txt").unwrap(),
                    orig_path: None,
                    status: DiffStatus::Modified,
                    similarity: None,
                    additions: Some(1),
                    deletions: Some(1),
                    binary: false,
                    mode_old: Some("100644".into()),
                    mode_new: Some("100644".into()),
                    submodule: None,
                },
                hunks: vec![Hunk {
                    header: HunkHeader {
                        old_start: 1,
                        old_lines: 3,
                        new_start: 1,
                        new_lines: 3,
                        section: Some("function f() {".into()),
                    },
                    lines: vec![
                        line(DiffLineKind::Context, "one", Some(1), Some(1)),
                        line(DiffLineKind::Del, "two", Some(2), None),
                        line(DiffLineKind::Add, "TWO", None, Some(2)),
                        line(DiffLineKind::Context, "three", Some(3), Some(3)),
                    ],
                }],
                eol: FileEol::Lf,
                truncated: false,
                no_newline_at_eof: NoNewlineAtEof {
                    old: false,
                    new: false
                },
            }]
        );
    }

    #[test]
    fn parses_several_hunks_and_omitted_counts_single_line_ranges() {
        let f = parse(&lines(&[
            "diff --git a/x b/x",
            "--- a/x",
            "+++ b/x",
            "@@ -1 +1 @@",
            "-a",
            "+b",
            "@@ -10,2 +10,3 @@",
            " c",
            "+d",
            " e",
        ]))
        .remove(0);
        let headers: Vec<_> = f.hunks.iter().map(|h| h.header.clone()).collect();
        let h = |os, ol, ns, nl| HunkHeader {
            old_start: os,
            old_lines: ol,
            new_start: ns,
            new_lines: nl,
            section: None,
        };
        assert_eq!(headers, [h(1, 1, 1, 1), h(10, 2, 10, 3)]);
        let view: Vec<_> = f.hunks[1]
            .lines
            .iter()
            .map(|l| (l.kind, l.old_no, l.new_no))
            .collect();
        assert_eq!(
            view,
            [
                (DiffLineKind::Context, Some(10), Some(10)),
                (DiffLineKind::Add, None, Some(11)),
                (DiffLineKind::Context, Some(11), Some(12)),
            ]
        );
    }

    #[test]
    fn parses_new_and_deleted_files() {
        let files = parse(&lines(&[
            "diff --git a/new.txt b/new.txt",
            "new file mode 100755",
            "index 0000000..1111111",
            "--- /dev/null",
            "+++ b/new.txt",
            "@@ -0,0 +1,2 @@",
            "+a",
            "+b",
            "diff --git a/old.txt b/old.txt",
            "deleted file mode 100644",
            "index 1111111..0000000",
            "--- a/old.txt",
            "+++ /dev/null",
            "@@ -1 +0,0 @@",
            "-a",
        ]));
        let view: Vec<_> = files
            .iter()
            .map(|f| {
                let s = &f.summary;
                (
                    s.status,
                    s.path.to_string(),
                    s.mode_old.clone(),
                    s.mode_new.clone(),
                    s.additions,
                    s.deletions,
                )
            })
            .collect();
        assert_eq!(
            view,
            [
                (
                    DiffStatus::Added,
                    "new.txt".into(),
                    None,
                    Some("100755".into()),
                    Some(2),
                    Some(0)
                ),
                (
                    DiffStatus::Deleted,
                    "old.txt".into(),
                    Some("100644".into()),
                    None,
                    Some(0),
                    Some(1)
                ),
            ]
        );
    }

    #[test]
    fn parses_empty_new_and_deleted_files_no_hunks() {
        let files = parse(&lines(&[
            "diff --git a/empty b/empty",
            "new file mode 100644",
            "index 0000000..e69de29",
            "diff --git a/gone b/gone",
            "deleted file mode 100644",
            "index e69de29..0000000",
        ]));
        let view: Vec<_> = files
            .iter()
            .map(|f| (f.summary.status, f.summary.path.to_string(), f.hunks.len()))
            .collect();
        assert_eq!(
            view,
            [
                (DiffStatus::Added, "empty".into(), 0),
                (DiffStatus::Deleted, "gone".into(), 0)
            ]
        );
    }

    #[test]
    fn parses_a_pure_rename_a_rename_with_changes_and_a_copy() {
        let files = parse(&lines(&[
            "diff --git a/old name.txt b/new name.txt",
            "similarity index 100%",
            "rename from old name.txt",
            "rename to new name.txt",
            "diff --git a/a.txt b/b.txt",
            "similarity index 87%",
            "rename from a.txt",
            "rename to b.txt",
            "index 1111111..2222222 100644",
            "--- a/a.txt",
            "+++ b/b.txt",
            "@@ -1 +1 @@",
            "-x",
            "+y",
            "diff --git a/src.txt b/copy.txt",
            "similarity index 95%",
            "copy from src.txt",
            "copy to copy.txt",
        ]));
        let view: Vec<_> = files
            .iter()
            .map(|f| {
                let s = &f.summary;
                (
                    s.status,
                    s.orig_path.as_ref().map(ToString::to_string),
                    s.path.to_string(),
                    s.similarity,
                )
            })
            .collect();
        assert_eq!(
            view,
            [
                (
                    DiffStatus::Renamed,
                    Some("old name.txt".into()),
                    "new name.txt".into(),
                    Some(100)
                ),
                (
                    DiffStatus::Renamed,
                    Some("a.txt".into()),
                    "b.txt".into(),
                    Some(87)
                ),
                (
                    DiffStatus::Copied,
                    Some("src.txt".into()),
                    "copy.txt".into(),
                    Some(95)
                ),
            ]
        );
    }

    #[test]
    fn ignores_dissimilarity_break_rewrites_but_keeps_the_change() {
        let f = parse(&lines(&[
            "diff --git a/x b/x",
            "dissimilarity index 80%",
            "index 1..2 100644",
            "--- a/x",
            "+++ b/x",
            "@@ -1 +1 @@",
            "-a",
            "+b",
        ]))
        .remove(0);
        assert_eq!(f.summary.status, DiffStatus::Modified);
        assert_eq!(f.summary.similarity, None);
    }

    #[test]
    fn parses_mode_changes_and_file_type_changes() {
        let files = parse(&lines(&[
            "diff --git a/run.sh b/run.sh",
            "old mode 100644",
            "new mode 100755",
            "diff --git a/link b/link",
            "old mode 100644",
            "new mode 120000",
            "index 1111111..2222222",
            "--- a/link",
            "+++ b/link",
            "@@ -1 +1 @@",
            "-file content",
            "+target",
            "\\ No newline at end of file",
        ]));
        let view: Vec<_> = files
            .iter()
            .map(|f| {
                (
                    f.summary.status,
                    f.summary.mode_old.clone(),
                    f.summary.mode_new.clone(),
                )
            })
            .collect();
        assert_eq!(
            view,
            [
                (
                    DiffStatus::Modified,
                    Some("100644".into()),
                    Some("100755".into())
                ),
                (
                    DiffStatus::TypeChanged,
                    Some("100644".into()),
                    Some("120000".into())
                ),
            ]
        );
    }

    #[test]
    fn handles_no_newline_at_end_of_file_on_the_old_new_and_both_sides() {
        let files = parse(&lines(&[
            "diff --git a/old b/old",
            "--- a/old",
            "+++ b/old",
            "@@ -1 +1 @@",
            "-a",
            "\\ No newline at end of file",
            "+a",
            "diff --git a/new b/new",
            "--- a/new",
            "+++ b/new",
            "@@ -1 +1 @@",
            "-a",
            "+a",
            "\\ No newline at end of file",
            "diff --git a/both b/both",
            "--- a/both",
            "+++ b/both",
            "@@ -1,2 +1,2 @@",
            " x",
            "-a",
            "\\ No newline at end of file",
            "+b",
            "\\ No newline at end of file",
            "diff --git a/ctx b/ctx",
            "--- a/ctx",
            "+++ b/ctx",
            "@@ -1,2 +1,2 @@",
            "-x",
            "+y",
            " last",
            "\\ No newline at end of file",
        ]));
        let view: Vec<_> = files
            .iter()
            .map(|f| (f.summary.path.to_string(), f.no_newline_at_eof))
            .collect();
        let nn = |old, new| NoNewlineAtEof { old, new };
        assert_eq!(
            view,
            [
                ("old".into(), nn(true, false)),
                ("new".into(), nn(false, true)),
                ("both".into(), nn(true, true)),
                ("ctx".into(), nn(true, true)),
            ]
        );
        let flags = |i: usize| -> Vec<Option<bool>> {
            files[i].hunks[0]
                .lines
                .iter()
                .map(|l| l.no_newline)
                .collect()
        };
        assert_eq!(flags(0), [Some(true), None]);
        assert_eq!(flags(2), [None, Some(true), Some(true)]);
        assert_eq!(
            files[3].hunks[0].lines[2],
            DiffLine {
                no_newline: Some(true),
                ..line(DiffLineKind::Context, "last", Some(2), Some(2))
            }
        );
    }

    #[test]
    fn keeps_cr_of_crlf_lines_in_text_and_summarises_eol() {
        let files = parse_bytes(
            &bytes!(
                "diff --git a/w b/w\n--- a/w\n+++ b/w\n@@ -1,2 +1,2 @@\n one\r\n-two\r\n+TWO\r\n",
                "diff --git a/m b/m\n--- a/m\n+++ b/m\n@@ -1,2 +1,2 @@\n one\r\n-two\n+TWO\n",
                "diff --git a/u b/u\n--- a/u\n+++ b/u\n@@ -1 +1 @@\n-a\n+b\r\n\\ No newline at end of file\n",
            ),
            None,
        );
        let eols: Vec<_> = files.iter().map(|f| f.eol).collect();
        assert_eq!(eols, [FileEol::Crlf, FileEol::Mixed, FileEol::Lf]);
        let texts: Vec<_> = files[0].hunks[0]
            .lines
            .iter()
            .map(|l| l.text.as_str())
            .collect();
        assert_eq!(texts, ["one\r", "two\r", "TWO\r"]);
        // A CR right before "\ No newline" is content, not a line ending.
        assert_eq!(files[2].hunks[0].lines[1].text, "b\r");
    }

    #[test]
    fn parses_binary_files_both_forms_without_hunks() {
        let files = parse(&lines(&[
            "diff --git a/img.png b/img.png",
            "index 1111111..2222222 100644",
            "Binary files a/img.png and b/img.png differ",
            "diff --git a/data.bin b/data.bin",
            "new file mode 100644",
            "index 0000000..3333333",
            "GIT binary patch",
            "literal 12",
            "zcmZ?wbhEHbjOBY$",
            "",
            "literal 0",
            "HcmV?d00001",
            "",
            "diff --git a/after.txt b/after.txt",
            "--- a/after.txt",
            "+++ b/after.txt",
            "@@ -1 +1 @@",
            "-a",
            "+b",
        ]));
        let view: Vec<_> = files
            .iter()
            .map(|f| {
                (
                    f.summary.path.to_string(),
                    f.summary.status,
                    f.summary.binary,
                    f.hunks.len(),
                    f.summary.additions,
                )
            })
            .collect();
        assert_eq!(
            view,
            [
                ("img.png".into(), DiffStatus::Modified, true, 0, None),
                ("data.bin".into(), DiffStatus::Added, true, 0, None),
                ("after.txt".into(), DiffStatus::Modified, false, 1, Some(1)),
            ]
        );
    }

    #[test]
    fn reports_unmerged_path_lines_diff_cached_during_a_conflict_as_u_entries() {
        let files = parse(&lines(&[
            "diff --git a/before.txt b/before.txt",
            "--- a/before.txt",
            "+++ b/before.txt",
            "@@ -1 +1 @@",
            "-a",
            "+b",
            "* Unmerged path conflict file.txt",
            "* Unmerged path 日本語/衝突.md",
            "diff --git a/after.txt b/after.txt",
            "old mode 100644",
            "new mode 100755",
        ]));
        let view: Vec<_> = files
            .iter()
            .map(|f| (f.summary.path.to_string(), f.summary.status, f.hunks.len()))
            .collect();
        assert_eq!(
            view,
            [
                ("before.txt".into(), DiffStatus::Modified, 1),
                ("conflict file.txt".into(), DiffStatus::Unmerged, 0),
                ("日本語/衝突.md".into(), DiffStatus::Unmerged, 0),
                ("after.txt".into(), DiffStatus::Modified, 0),
            ]
        );
        assert_eq!(
            serde_json::to_value(&files[1]).unwrap(),
            serde_json::json!({
                "path": "conflict file.txt",
                "status": "U",
                "binary": false,
                "hunks": [],
                "eol": "lf",
                "truncated": false,
                "noNewlineAtEof": { "old": false, "new": false },
            })
        );
        // Alone, and as the whole output.
        let statuses: Vec<_> = parse("* Unmerged path x\n")
            .iter()
            .map(|f| f.summary.status)
            .collect();
        assert_eq!(statuses, [DiffStatus::Unmerged]);
    }

    #[test]
    fn parses_submodule_entries() {
        let f = parse(&lines(&[
            "diff --git a/vendor/lib b/vendor/lib",
            "index 1111111..2222222 160000",
            "--- a/vendor/lib",
            "+++ b/vendor/lib",
            "@@ -1 +1 @@",
            "-Subproject commit 1111111111111111111111111111111111111111",
            "+Subproject commit 2222222222222222222222222222222222222222",
        ]))
        .remove(0);
        assert_eq!(f.summary.path.as_str(), "vendor/lib");
        assert_eq!(f.summary.status, DiffStatus::Modified);
        assert_eq!(f.summary.submodule, Some(true));
        assert_eq!(f.summary.mode_old.as_deref(), Some("160000"));
    }

    #[test]
    fn decodes_c_quoted_names_names_with_spaces_trailing_tab_and_unicode() {
        let files = parse(&lines(&[
            r#"diff --git "a/tab\there" "b/tab\there""#,
            "new file mode 100644",
            "index 0000000..1111111",
            "--- /dev/null",
            r#"+++ "b/tab\there""#,
            "@@ -0,0 +1 @@",
            "+x",
            "diff --git a/with space.txt b/with space.txt",
            "--- a/with space.txt\t",
            "+++ b/with space.txt\t",
            "@@ -1 +1 @@",
            "-x",
            "+y",
            "diff --git a/日本語.md b/日本語.md",
            "old mode 100644",
            "new mode 100755",
            r#"diff --git "a/caf\303\251" "b/new\nline""#,
            "similarity index 100%",
            r#"rename from "caf\303\251""#,
            r#"rename to "new\nline""#,
            r#"diff --git a/plain "b/quo\"te""#,
            "similarity index 100%",
            "rename from plain",
            r#"rename to "quo\"te""#,
        ]));
        let view: Vec<_> = files
            .iter()
            .map(|f| {
                (
                    f.summary.path.to_string(),
                    f.summary.orig_path.as_ref().map(ToString::to_string),
                )
            })
            .collect();
        assert_eq!(
            view,
            [
                ("tab\there".into(), None),
                ("with space.txt".into(), None),
                ("日本語.md".into(), None),
                ("new\nline".into(), Some("café".into())),
                ("quo\"te".into(), Some("plain".into())),
            ]
        );
    }

    #[test]
    fn takes_names_from_the_diff_git_line_when_no_other_header_has_them() {
        let files = parse(&lines(&[
            "diff --git a/a b/a b/a b/a",
            "old mode 100644",
            "new mode 100755",
            r#"diff --git "a/x y" "b/x y""#,
            "old mode 100644",
            "new mode 100755",
            r#"diff --git a/p "b/q\tr""#,
            "old mode 100644",
            "new mode 100755",
            "diff --git a/left b/right",
            "old mode 100644",
            "new mode 100755",
        ]));
        assert_eq!(paths(&files), ["a b/a", "x y", "q\tr", "right"]);
        // One usable side is enough.
        assert_eq!(
            paths(&parse(
                "diff --git \"a/x\" y\nold mode 100644\nnew mode 100755\n"
            )),
            ["x"]
        );
    }

    #[test]
    fn splits_a_diff_git_line_of_two_different_quoted_names() {
        let files = parse(&lines(&[
            r#"diff --git "a/x y" "b/z w""#,
            "old mode 100644",
            "new mode 100755",
        ]));
        assert_eq!(paths(&files), ["z w"]);
    }

    #[test]
    fn prefers_the_minus_plus_header_names_over_the_diff_git_line() {
        let files = parse(&lines(&[
            "diff --git a/x b/x",
            "--- a/y",
            "+++ b/y",
            "@@ -1 +1 @@",
            "-a",
            "+b",
        ]));
        assert_eq!(paths(&files), ["y"]);
    }

    #[test]
    fn one_rename_or_copy_header_is_enough_to_mark_the_entry() {
        let files = parse(&lines(&[
            "diff --git a/p b/q",
            "rename from p",
            "diff --git a/r b/s",
            "copy from r",
        ]));
        let view: Vec<_> = files
            .iter()
            .map(|f| {
                (
                    f.summary.status,
                    f.summary.orig_path.as_ref().map(ToString::to_string),
                )
            })
            .collect();
        assert_eq!(
            view,
            [
                (DiffStatus::Renamed, Some("p".to_owned())),
                (DiffStatus::Copied, Some("r".to_owned())),
            ]
        );
    }

    #[test]
    fn a_crlf_file_whose_last_line_has_no_newline_stays_crlf() {
        // The last line has no terminator at all, so it counts as neither CRLF nor LF.
        let files = parse_bytes(
            b"diff --git a/c b/c\n--- a/c\n+++ b/c\n@@ -1 +1,2 @@\n-a\r\n+a\r\n+b\n\\ No newline at end of file\n",
            None,
        );
        assert_eq!(files[0].eol, FileEol::Crlf);
    }

    #[test]
    fn truncates_only_past_max_bytes_counting_each_line_with_its_newline() {
        let text = "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-a\n+b\n";
        // Two hunk lines of 2 bytes plus a newline each: 6 bytes.
        assert!(!parse_bytes(text.as_bytes(), Some(6))[0].truncated);
        assert!(parse_bytes(text.as_bytes(), Some(5))[0].truncated);
    }

    #[test]
    fn fails_when_no_name_can_be_determined() {
        fail(
            "diff --git a/x b/y b/z\nold mode 100644\nnew mode 100755\n",
            "file name",
        );
        fail(
            "diff --git x y\nold mode 100644\nnew mode 100755\n",
            "file name",
        );
        fail(
            "diff --git \"a/x\nold mode 100644\nnew mode 100755\n",
            "file name",
        );
        fail(
            "diff --git a/x \"c/y\"\nold mode 100644\nnew mode 100755\n",
            "file name",
        );
    }

    #[test]
    fn accepts_output_without_a_final_newline() {
        let m = modified();
        assert_eq!(parse(&m[..m.len() - 1])[0].hunks[0].lines.len(), 4);
    }

    #[test]
    fn treats_an_empty_line_inside_a_hunk_as_an_empty_context_line() {
        let f =
            parse("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n\n-a\n+b\n").remove(0);
        assert_eq!(
            f.hunks[0].lines[0],
            line(DiffLineKind::Context, "", Some(1), Some(1))
        );
    }

    #[test]
    fn keeps_lines_that_look_like_headers_inside_hunks() {
        let f = parse(
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n-diff --git a/y b/y\n+--- a/z\n @@ -1 +1 @@\n",
        )
        .remove(0);
        let texts: Vec<_> = f.hunks[0].lines.iter().map(|l| l.text.as_str()).collect();
        assert_eq!(texts, ["diff --git a/y b/y", "--- a/z", "@@ -1 +1 @@"]);
    }

    #[test]
    fn truncates_a_file_beyond_max_bytes_per_file_but_keeps_counting() {
        let text = lines(&[
            "diff --git a/big b/big",
            "--- a/big",
            "+++ b/big",
            "@@ -1,2 +1,2 @@",
            "-aaaa",
            "+bbbb",
            " cccc",
            "@@ -10,1 +10,2 @@",
            " dddd",
            "+eeee",
            "\\ No newline at end of file",
            "diff --git a/small b/small",
            "--- a/small",
            "+++ b/small",
            "@@ -1 +1 @@",
            "-x",
            "+y",
        ]);
        let files = parse_bytes(text.as_bytes(), Some(20));
        let (big, small) = (&files[0], &files[1]);
        assert!(big.truncated);
        let counts: Vec<_> = big.hunks.iter().map(|h| h.lines.len()).collect();
        assert_eq!(counts, [3]);
        assert_eq!(
            (big.summary.additions, big.summary.deletions),
            (Some(2), Some(1))
        );
        assert_eq!(big.no_newline_at_eof, NoNewlineAtEof::default());
        assert!(!small.truncated);
        assert_eq!(small.hunks.len(), 1);
        let none = parse_bytes(text.as_bytes(), Some(0)).remove(0);
        assert_empty(&none.hunks);
        assert!(none.truncated);
    }

    #[test]
    fn is_chunk_invariant_including_splits_inside_utf_8_and_crlf() {
        let input = bytes!(
            modified(),
            "diff --git a/ü b/ü\n--- a/ü\n+++ b/ü\n@@ -1 +1 @@\n-é\r\n+😀\r\n"
        );
        assert_eq!(
            unwrap(feed_chunks(
                UnifiedDiffParser::default(),
                &one_byte_chunks(&input)
            )),
            parse_bytes(&input, None)
        );
    }

    #[test]
    fn emits_each_file_when_the_next_one_starts() {
        let mut p = UnifiedDiffParser::default();
        assert_empty(&p.push(modified().as_bytes()));
        assert_eq!(paths(&p.push(b"diff --git a/y b/y\n")), ["file.txt"]);
        assert_eq!(paths(&unwrap(p.end())), ["y"]);
    }

    #[test]
    fn rejects_malformed_patches() {
        let cases = [
            ("text before the first file", "hello\n", "before the first"),
            ("combined diffs", "diff --cc file\n", "combined"),
            (
                "combined diffs (long form)",
                "diff --combined file\n",
                "combined",
            ),
            (
                "an unknown extended header",
                "diff --git a/x b/x\nweird header\n",
                "unknown extended header weird",
            ),
            (
                "an unknown one-word header",
                "diff --git a/x b/x\nweird\n",
                "unknown extended header weird",
            ),
            (
                "a malformed hunk header",
                "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -a +b @@\n",
                "hunk header",
            ),
            (
                "a malformed similarity line",
                "diff --git a/x b/y\nsimilarity index lots\n",
                "similarity",
            ),
            (
                "a malformed index line",
                "diff --git a/x b/x\nindex xyz\n",
                "index line",
            ),
            (
                "an index line with a non-hex old id",
                "diff --git a/x b/x\nindex xyz..1234567\n",
                "index line",
            ),
            (
                "an index line with a non-hex new id",
                "diff --git a/x b/x\nindex 1234567..xyz\n",
                "index line",
            ),
            (
                "an index line with an empty id",
                "diff --git a/x b/x\nindex ..1234567 100644\n",
                "index line",
            ),
            (
                "a signed hunk range",
                "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -+1 +1 @@\n",
                "hunk header",
            ),
            (
                "an invalid mode",
                "diff --git a/x b/x\nold mode 1234\n",
                "mode",
            ),
            (
                "a short hunk",
                "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n a\nzz\n",
                "shorter",
            ),
            (
                "a hunk cut at end",
                "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n a\n",
                "ends inside a hunk",
            ),
            (
                "too many deletions",
                "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1,2 @@\n-a\n-b\n",
                "exceeds",
            ),
            (
                "too many additions",
                "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1 @@\n+a\n+b\n",
                "exceeds",
            ),
            (
                "a line between hunks",
                "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n+b\nstray\n",
                "between hunks",
            ),
            (
                "a lone no-newline marker",
                "diff --git a/x b/x\n\\ No newline at end of file\n",
                "without a preceding line",
            ),
            (
                "a duplicate no-newline marker",
                "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1 +1 @@\n-a\n\\ No newline at end of file\n\\ No newline at end of file\n+b\n",
                "duplicate",
            ),
            (
                "an invalid path",
                "diff --git a/../x b/../x\n--- a/../x\n+++ b/../x\n",
                "path",
            ),
            ("an invalid unmerged path", "* Unmerged path /abs\n", "path"),
            (
                "an unmerged line inside a hunk",
                "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@\n a\n* Unmerged path y\n",
                "ends inside a hunk",
            ),
            (
                "an invalid rename source",
                "diff --git a/x b/y\nrename from /abs\nrename to y\n",
                "path",
            ),
        ];
        for (_what, text, reason) in cases {
            fail(text, reason);
        }
    }

    #[test]
    fn rejects_a_malformed_last_line_without_a_newline() {
        fail("diff --git a/x b/x\nbogus", "unknown extended header");
    }

    #[test]
    fn reports_the_line_number_of_the_failure() {
        let d = expect_parse_error(
            UnifiedDiffParser::default()
                .parse_all(b"diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ bad\n"),
            "",
        );
        assert_eq!(record_of(&d), Some(3));
    }
}
