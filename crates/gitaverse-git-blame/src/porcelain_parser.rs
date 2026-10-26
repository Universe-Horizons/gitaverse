//! [`BlamePorcelainParser`]: an incremental parser of `git blame --porcelain` output. Port of
//! `blame/porcelain-parser.ts`.
//!
//! Grammar (one entry per run of lines attributed to the same commit and original position):
//!
//! ```text
//! <oid> <orig-line> <final-line> <num-lines>      first line of an entry
//! [author ... committer ... summary ... previous <oid> <path> | boundary | filename <path>]
//! \t<content>
//! <oid> <orig-line+1> <final-line+1>               the entry's further lines, one header each
//! \t<content>
//! ```
//!
//! The commit headers appear only the first time a commit is shown (a later entry of a commit
//! that touched several paths repeats `filename`). Hunks are emitted as soon as their last line
//! has been read, so output does not depend on how the input is chunked.

use std::collections::HashMap;

use gitaverse_domain::{Oid, RepoRelativePath, Signature};
use gitaverse_git_parsers::{StreamingParser, unquote_c_path};
use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use gitaverse_ports::{BlameHunk, BlamePrevious};

const PARSER: &str = "blame porcelain";
const LF: u8 = b'\n';
const TAB: u8 = b'\t';
/// The longest `near` excerpt, in UTF-16 code units (as in TypeScript).
const EXCERPT_MAX: usize = 80;
/// The largest line number or count accepted: hunk positions are `u32` (TypeScript accepts any
/// safe integer; a file of more than 4 billion lines cannot be blamed anyway).
const LINE_MAX: u64 = u32::MAX as u64;

/// The first `EXCERPT_MAX` UTF-16 code units of `near`, with `...` when it was cut.
fn excerpt(near: &str) -> String {
    let mut units = 0;
    for (at, c) in near.char_indices() {
        units += c.len_utf16();
        if units > EXCERPT_MAX {
            return format!("{}...", near.get(..at).unwrap_or_default());
        }
    }
    near.to_owned()
}

fn parse_error(reason: &'static str, record: usize, near: &str) -> AppError {
    AppError::new(
        ErrorCode::ParseError,
        Message::new(
            "error.parse.gitOutput",
            "Unexpected output from git ({parser}): {reason}.",
        )
        .with_param("parser", PARSER)
        .with_param("reason", reason),
    )
    .with_detail("parser", PARSER)
    .with_detail("reason", reason)
    .with_detail("record", record)
    .with_detail("near", excerpt(near))
}

/// Lossy UTF-8 decoding that keeps a leading BOM (a BOM at the start of a line is content).
fn decode(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

/// 40 or 64 lower-case hex digits (TS `/^(?:[0-9a-f]{40}|[0-9a-f]{64})$/`).
pub(crate) fn is_full_oid(s: &str) -> bool {
    (s.len() == 40 || s.len() == 64) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// A non-empty run of ASCII digits as a number (`None` for anything else or an overflow).
fn digits(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// `+HHMM`/`-HHMM` as minutes east of UTC.
fn parse_tz(text: &str) -> Option<i32> {
    let bytes = text.as_bytes();
    let [sign @ (b'+' | b'-'), rest @ ..] = bytes else {
        return None;
    };
    if rest.len() != 4 || !rest.iter().all(u8::is_ascii_digit) {
        return None;
    }
    let num = |i: usize| rest.get(i).map_or(0, |d| i32::from(d - b'0'));
    let minutes = (num(0) * 10 + num(1)) * 60 + num(2) * 10 + num(3);
    Some(if *sign == b'-' { -minutes } else { minutes })
}

/// 1 to 15 ASCII digits (TS `/^\d{1,15}$/`).
fn parse_time(text: &str) -> Option<i64> {
    if text.len() > 15 {
        return None;
    }
    digits(text).and_then(|n| i64::try_from(n).ok())
}

fn strip_angles(mail: &str) -> String {
    mail.strip_prefix('<')
        .and_then(|m| m.strip_suffix('>'))
        .unwrap_or(mail)
        .to_owned()
}

/// A path of a `filename`/`previous` header; git C-quotes unusual file names there.
fn path_from_header(value: &str) -> Result<RepoRelativePath> {
    if value.starts_with('"') {
        RepoRelativePath::parse(&unquote_c_path(value.as_bytes()).path)
    } else {
        RepoRelativePath::parse(value)
    }
}

/// `previous <oid> <path>` (TS `/^([0-9a-f]{40}|[0-9a-f]{64}) (.+)$/s`).
fn parse_previous(value: &str) -> Option<BlamePrevious> {
    let (oid, path) = value.split_once(' ')?;
    if !is_full_oid(oid) || path.is_empty() {
        return None;
    }
    Some(BlamePrevious {
        oid: Oid::parse(oid).ok()?,
        path: path_from_header(path).ok()?,
    })
}

#[derive(Debug, Default)]
struct PartialPerson {
    name: Option<String>,
    email: Option<String>,
    time: Option<i64>,
    offset_minutes: Option<i32>,
}

impl PartialPerson {
    fn signature(&self) -> Option<Signature> {
        Some(Signature {
            name: self.name.clone()?,
            email: self.email.clone()?,
            time: self.time?,
            offset_minutes: self.offset_minutes?,
        })
    }
}

/// What the commit headers said about one commit (shared by every entry of the commit).
#[derive(Debug, Default)]
struct CommitMeta {
    author: PartialPerson,
    committer: PartialPerson,
    summary: String,
    previous: Option<BlamePrevious>,
    boundary: bool,
    filename: Option<RepoRelativePath>,
}

/// The validated commit header of an entry, set with its first line.
#[derive(Debug)]
struct Resolved {
    author: Signature,
    committer: Signature,
    path: RepoRelativePath,
}

/// The entry being read.
#[derive(Debug)]
struct Group {
    oid: Oid,
    final_start: u64,
    orig_start: u64,
    count: u64,
    lines: Vec<String>,
    /// A `filename` header inside this entry (a commit that touched several paths).
    path: Option<RepoRelativePath>,
    /// A `previous` header inside this entry (git prints it with `filename`, per path).
    previous: Option<BlamePrevious>,
    resolved: Option<Resolved>,
    /// True between a header line and its content line.
    awaiting_content: bool,
}

impl Group {
    fn len(&self) -> u64 {
        u64::try_from(self.lines.len()).unwrap_or(u64::MAX)
    }
}

/// Parses `git blame --porcelain` into one [`BlameHunk`] per entry (implements
/// [`StreamingParser`]).
///
/// After a parse error `push` returns nothing more and `end` returns `Err(ParseError)`; hunks
/// returned before the error stay valid. `end` also fails when the output is truncated inside an
/// entry or a line (a killed git is never mistaken for a short file). The parser buffers at
/// most one line and one entry.
#[derive(Debug, Default)]
pub struct BlamePorcelainParser {
    pending: Vec<u8>,
    error: Option<AppError>,
    started: bool,
    line: usize,
    group: Option<Group>,
    commits: HashMap<Oid, CommitMeta>,
    out: Vec<BlameHunk>,
}

impl BlamePorcelainParser {
    /// A fresh parser.
    pub fn new() -> Self {
        Self::default()
    }

    fn fail(&mut self, reason: &'static str, near: &str) {
        if self.error.is_none() {
            self.error = Some(parse_error(reason, self.line, near));
        }
    }

    fn on_line(&mut self, bytes: &[u8]) {
        self.line += 1;
        let awaiting = self.group.as_ref().is_some_and(|g| g.awaiting_content);
        if awaiting {
            if let Some((&TAB, content)) = bytes.split_first() {
                self.on_content(decode(content));
            } else {
                self.on_meta(&decode(bytes));
            }
            return;
        }
        self.on_header(&decode(bytes));
    }

    fn on_header(&mut self, line: &str) {
        let parts: Vec<&str> = line.split(' ').collect();
        let (oid_text, orig_text, final_text, count_text) = match parts.as_slice() {
            [o, a, b] => (*o, *a, *b, None),
            [o, a, b, c] => (*o, *a, *b, Some(*c)),
            _ => return self.fail("malformed entry header", line),
        };
        let (Some(orig), Some(fin)) = (digits_or_huge(orig_text), digits_or_huge(final_text))
        else {
            return self.fail("malformed entry header", line);
        };
        let count = match count_text.map(digits_or_huge) {
            Some(None) => return self.fail("malformed entry header", line),
            Some(Some(c)) => Some(c),
            None => None,
        };
        if !is_full_oid(oid_text) {
            return self.fail("malformed entry header", line);
        }
        let Ok(oid) = Oid::parse(oid_text) else {
            return self.fail("malformed entry header", line);
        };
        if !(1..=LINE_MAX).contains(&orig) || !(1..=LINE_MAX).contains(&fin) {
            return self.fail("invalid line number", line);
        }
        let Some(count) = count else {
            // A further line of the current entry.
            match &mut self.group {
                Some(g) if g.oid == oid => {
                    if orig != g.orig_start + g.len() || fin != g.final_start + g.len() {
                        self.fail("line numbers are not consecutive", line);
                    } else {
                        g.awaiting_content = true;
                    }
                }
                _ => self.fail("line header without an entry", line),
            }
            return;
        };
        if self.group.is_some() {
            return self.fail("entry ended before its last line", line);
        }
        if !(1..=LINE_MAX).contains(&count) {
            return self.fail("invalid line count", line);
        }
        self.commits.entry(oid.clone()).or_default();
        self.group = Some(Group {
            oid,
            final_start: fin,
            orig_start: orig,
            count,
            lines: Vec::new(),
            path: None,
            previous: None,
            resolved: None,
            awaiting_content: true,
        });
    }

    fn on_meta(&mut self, line: &str) {
        let Some(g) = self.group.as_mut() else {
            return;
        };
        if !g.lines.is_empty() {
            return self.fail("commit header after the first line of an entry", line);
        }
        let (key, value) = line.split_once(' ').unwrap_or((line, ""));
        let Some(m) = self.commits.get_mut(&g.oid) else {
            return;
        };
        match key {
            "author" => m.author.name = Some(value.to_owned()),
            "committer" => m.committer.name = Some(value.to_owned()),
            "author-mail" => m.author.email = Some(strip_angles(value)),
            "committer-mail" => m.committer.email = Some(strip_angles(value)),
            "author-time" | "committer-time" => {
                let Some(time) = parse_time(value) else {
                    return self.fail("invalid date", line);
                };
                if key == "author-time" {
                    m.author.time = Some(time);
                } else {
                    m.committer.time = Some(time);
                }
            }
            "author-tz" | "committer-tz" => {
                let Some(tz) = parse_tz(value) else {
                    return self.fail("invalid time zone", line);
                };
                if key == "author-tz" {
                    m.author.offset_minutes = Some(tz);
                } else {
                    m.committer.offset_minutes = Some(tz);
                }
            }
            "summary" => value.clone_into(&mut m.summary),
            "boundary" => m.boundary = true,
            "previous" => {
                let Some(previous) = parse_previous(value) else {
                    return self.fail("invalid previous", line);
                };
                g.previous = Some(previous.clone());
                m.previous = Some(previous);
            }
            "filename" => {
                let Ok(path) = path_from_header(value) else {
                    return self.fail("invalid file name", line);
                };
                // git prints `previous` (when there is one) and `filename` together for each
                // path of a commit: a `filename` without `previous` means this path has no
                // parent version, even if another path of the same commit had one.
                m.filename = Some(path.clone());
                m.previous.clone_from(&g.previous);
                g.path = Some(path);
            }
            // `ignored`, `unblamable` and headers of newer git versions carry nothing we model.
            _ => {}
        }
    }

    fn on_content(&mut self, text: String) {
        let Some(g) = self.group.as_mut() else {
            return;
        };
        let Some(m) = self.commits.get(&g.oid) else {
            return;
        };
        if g.resolved.is_none() {
            let (Some(author), Some(committer)) = (m.author.signature(), m.committer.signature())
            else {
                let near = g.oid.as_str().to_owned();
                return self.fail("entry without commit header", &near);
            };
            let Some(path) = g.path.clone().or_else(|| m.filename.clone()) else {
                let near = g.oid.as_str().to_owned();
                return self.fail("entry without file name", &near);
            };
            g.resolved = Some(Resolved {
                author,
                committer,
                path,
            });
        }
        g.lines.push(text);
        g.awaiting_content = false;
        if g.len() < g.count {
            return;
        }
        let (summary, previous, boundary) = (m.summary.clone(), m.previous.clone(), m.boundary);
        let Some(g) = self.group.take() else {
            return;
        };
        let Some(resolved) = g.resolved else {
            return;
        };
        // Both numbers were checked against LINE_MAX (u32::MAX) in the entry header.
        let (Ok(final_start), Ok(line_count), Ok(orig_start)) = (
            u32::try_from(g.final_start),
            u32::try_from(g.count),
            u32::try_from(g.orig_start),
        ) else {
            return self.fail("invalid line number", g.oid.as_str());
        };
        self.out.push(BlameHunk {
            oid: g.oid,
            final_start,
            line_count,
            orig_start,
            path: resolved.path,
            author: resolved.author,
            committer: resolved.committer,
            summary,
            previous,
            boundary,
            lines: g.lines,
        });
    }

    /// Parses a complete output in one call; must be called on a fresh parser.
    ///
    /// # Errors
    ///
    /// `ParseError` when the output does not match the grammar; `Internal` when the parser has
    /// already been fed.
    pub fn parse_all(self, bytes: &[u8]) -> Result<Vec<BlameHunk>> {
        StreamingParser::parse_all(self, bytes)
    }
}

/// A run of digits as a number; a run too long for `u64` is `u64::MAX` (so it fails the range
/// checks like TypeScript's unsafe integers), anything else `None`.
fn digits_or_huge(s: &str) -> Option<u64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(digits(s).unwrap_or(u64::MAX))
}

impl StreamingParser for BlamePorcelainParser {
    type Record = BlameHunk;

    fn push(&mut self, chunk: &[u8]) -> Vec<BlameHunk> {
        self.started = true;
        if self.error.is_some() || chunk.is_empty() {
            return Vec::new();
        }
        let mut rest = chunk;
        while let Some(lf) = rest.iter().position(|&b| b == LF) {
            let (tail, after) = rest.split_at(lf);
            if self.pending.is_empty() {
                self.on_line(tail);
            } else {
                let mut line = std::mem::take(&mut self.pending);
                line.extend_from_slice(tail);
                self.on_line(&line);
            }
            if self.error.is_some() {
                return std::mem::take(&mut self.out);
            }
            rest = after.get(1..).unwrap_or_default();
        }
        // Copy: the caller may reuse its buffer.
        self.pending.extend_from_slice(rest);
        std::mem::take(&mut self.out)
    }

    fn end(mut self) -> Result<Vec<BlameHunk>> {
        self.started = true;
        if self.error.is_none() {
            if !self.pending.is_empty() {
                self.fail("output ends inside a line", "");
            } else if let Some(g) = &self.group {
                let near = g.oid.as_str().to_owned();
                self.fail("output ends inside an entry", &near);
            }
        }
        match self.error {
            Some(e) => Err(e),
            None => Ok(self.out),
        }
    }

    fn error(&self) -> Option<&AppError> {
        self.error.as_ref()
    }

    fn parse_all(mut self, bytes: &[u8]) -> Result<Vec<BlameHunk>> {
        if self.started {
            return Err(AppError::internal(
                "parse_all must be called on a fresh parser",
            ));
        }
        let mut hunks = self.push(bytes);
        hunks.extend(self.end()?);
        Ok(hunks)
    }
}
