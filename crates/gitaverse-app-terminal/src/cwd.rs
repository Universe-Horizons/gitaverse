//! Working-directory tracking from the shell's own reports: OSC 7 (`ESC ] 7 ; file://host/path`)
//! and the `ConPTY`/Windows Terminal form OSC 9;9 (`ESC ] 9 ; 9 ; path`), terminated by BEL or
//! `ESC \`. The output itself is never modified. Port of `terminal/cwd.ts`.
//!
//! TS matched the sequences with regular expressions; this is the same grammar as a hand-written
//! scanner (no regex dependency), with the same leftmost-match semantics.

use gitaverse_domain::RepoPath;

use crate::support::utf16_len;

/// Longest path accepted, and (plus 16) longest unterminated sequence held between chunks, in
/// UTF-16 code units (TS `maxCwdLength`).
pub const MAX_CWD_LENGTH: usize = 4096;

const ESC: char = '\x1b';
const BEL: char = '\x07';

/// Which report a payload came from (TS `'7' | '9;9'`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CwdReportKind {
    /// OSC 7: a `file://host/path` URI, percent-encoded.
    Osc7,
    /// OSC 9;9: a plain native path, optionally in double quotes.
    Osc99,
}

/// `[\x00-\x1f\x7f]`
fn is_control(c: char) -> bool {
    matches!(c, '\0'..='\x1f' | '\x7f')
}

/// `decodeURIComponent`: every `%` starts two hex digits, and the decoded bytes are UTF-8.
fn decode_uri_component(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        if b == b'%' {
            let hex = bytes.get(i + 1..i + 3)?;
            let text = std::str::from_utf8(hex).ok()?;
            out.push(u8::from_str_radix(text, 16).ok()?);
            i += 3;
        } else {
            out.push(b);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `^/[A-Za-z]:[\\/]`: how file URIs spell a Windows drive path (`/C:/Users/x`).
fn is_uri_drive_path(p: &str) -> bool {
    let mut chars = p.chars();
    matches!(
        (chars.next(), chars.next(), chars.next(), chars.next()),
        (Some('/'), Some(d), Some(':'), Some('/' | '\\')) if d.is_ascii_alphabetic()
    )
}

/// Extracts the absolute directory from an OSC payload, or `None` when unusable (not a
/// `file://` URI with a path, malformed percent-encoding, control characters, a relative path,
/// or longer than [`MAX_CWD_LENGTH`]).
pub fn parse_cwd_payload(kind: CwdReportKind, payload: &str) -> Option<RepoPath> {
    if payload.is_empty() || utf16_len(payload) > MAX_CWD_LENGTH {
        return None;
    }
    let path = match kind {
        CwdReportKind::Osc7 => {
            let rest = payload.strip_prefix("file://")?;
            let slash = rest.find('/')?;
            let decoded = decode_uri_component(rest.get(slash..)?)?;
            if is_uri_drive_path(&decoded) {
                decoded.get(1..)?.to_owned()
            } else {
                decoded
            }
        }
        CwdReportKind::Osc99 => payload
            .strip_prefix('"')
            .and_then(|p| p.strip_suffix('"'))
            .unwrap_or(payload)
            .to_owned(),
    };
    if path.is_empty() || path.chars().any(is_control) {
        return None;
    }
    RepoPath::parse(&path).ok()
}

/// A complete report starting at the ESC at byte `at` of `text`: its kind, payload and the byte
/// offset just past its terminator. TS `/\x1b\](7|9;9);([^\x07\x1b]*)(?:\x07|\x1b\\)/`.
fn match_report(text: &str, at: usize) -> Option<(CwdReportKind, &str, usize)> {
    let after = text.get(at + 1..)?.strip_prefix(']')?;
    let (kind, payload_start) = if after.starts_with("7;") {
        (CwdReportKind::Osc7, at + 4)
    } else if after.starts_with("9;9;") {
        (CwdReportKind::Osc99, at + 6)
    } else {
        return None;
    };
    let rest = text.get(payload_start..)?;
    let stop = rest.find([BEL, ESC])?;
    let payload = rest.get(..stop)?;
    let terminator = payload_start + stop;
    let term = rest.get(stop..)?;
    if term.starts_with(BEL) {
        Some((kind, payload, terminator + 1))
    } else if term.starts_with("\x1b\\") {
        Some((kind, payload, terminator + 2))
    } else {
        None
    }
}

/// `ESC ]` followed by a payload without BEL or ESC up to the end of `s` (the part after ESC).
fn is_open_osc(s: &str) -> bool {
    s.strip_prefix(']')
        .is_some_and(|body| !body.contains([BEL, ESC]))
}

/// Where a sequence cut by the end of the chunk starts in `tail`: ESC, `ESC ]`, or
/// `ESC ] payload` optionally followed by a final ESC. TS
/// `/\x1b(?:\](?:[^\x07\x1b]*\x1b?)?)?$/` (leftmost match).
fn partial_start(tail: &str) -> Option<usize> {
    let last = tail.rfind(ESC)?;
    let after_last = tail.get(last + 1..)?;
    if after_last.is_empty() {
        // The final ESC may end an open payload that starts at the previous ESC.
        if let Some(prev) = tail.get(..last)?.rfind(ESC)
            && is_open_osc(tail.get(prev + 1..last)?)
        {
            return Some(prev);
        }
        return Some(last);
    }
    is_open_osc(after_last).then_some(last)
}

/// Incremental scanner over terminal output; sequences split across chunks are reassembled.
#[derive(Debug, Clone, Default)]
pub struct CwdTracker {
    pending: String,
}

impl CwdTracker {
    /// A tracker with nothing pending.
    pub fn new() -> Self {
        Self::default()
    }

    /// Feeds a chunk; returns the last directory reported in it, if any.
    pub fn feed(&mut self, chunk: &str) -> Option<RepoPath> {
        let mut text = std::mem::take(&mut self.pending);
        text.push_str(chunk);
        let mut last = None;
        let mut end = 0;
        let mut from = 0;
        while let Some(found) = text.get(from..).and_then(|s| s.find(ESC)) {
            let at = from + found;
            if let Some((kind, payload, next)) = match_report(&text, at) {
                if let Some(cwd) = parse_cwd_payload(kind, payload) {
                    last = Some(cwd);
                }
                end = next;
                from = next;
            } else {
                from = at + 1;
            }
        }
        let tail = text.get(end..).unwrap_or_default();
        if let Some(start) = partial_start(tail) {
            let held = tail.get(start..).unwrap_or_default();
            if utf16_len(held) <= MAX_CWD_LENGTH + 16 {
                held.clone_into(&mut self.pending);
            }
        }
        last
    }
}
