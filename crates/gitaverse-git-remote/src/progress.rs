//! [`ProgressParser`]: git's `--progress` stderr as [`ProgressEvent`]s (port of
//! `remote/progress-parser.ts`).
//!
//! git redraws a meter in place by ending each update with `\r` and finishes it with `\n`
//! (`progress.c`); the server's meters arrive through the sideband prefixed with `remote: ` and
//! padded with spaces (or `ESC[K` when `TERM` is set). Every `\r`- or `\n`-terminated line is
//! one record, so the parser is independent of how stderr was chunked.

use std::sync::LazyLock;

use gitaverse_git_parsers::StreamingParser;
use gitaverse_kernel::{AppError, Result, redact};
use gitaverse_ports::{
    ProgressEvent, ProgressMessage, ProgressPhase, ProgressSource, ProgressUpdate,
};
use regex::Regex;

use crate::validate::pattern;

const CR: u8 = b'\r';
const LF: u8 = b'\n';

/// Longest line kept, in bytes; longer lines are cut, so the buffer stays bounded.
pub const MAX_PROGRESS_LINE_BYTES: usize = 16 * 1024;

fn phase_of(title: &str) -> ProgressPhase {
    match title.to_lowercase().as_str() {
        "enumerating objects" => ProgressPhase::Enumerating,
        "counting objects" => ProgressPhase::Counting,
        "compressing objects" => ProgressPhase::Compressing,
        "receiving objects" => ProgressPhase::Receiving,
        "resolving deltas" => ProgressPhase::Resolving,
        "unpacking objects" => ProgressPhase::Unpacking,
        "writing objects" => ProgressPhase::Writing,
        "updating files" | "checking out files" => ProgressPhase::CheckingOut,
        "checking connectivity" => ProgressPhase::Connectivity,
        "filtering content" => ProgressPhase::Filtering,
        _ => ProgressPhase::Other,
    }
}

static ANSI_SEQUENCE: LazyLock<Option<Regex>> = LazyLock::new(|| pattern("\x1b\\[[0-9;]*[A-Za-z]"));

const SIZE: &str = r"([0-9]+(?:\.[0-9]+)?) (bytes|KiB|MiB|GiB|TiB)";

/// `Title:  40% (2/5)[, 1.20 MiB | 600.00 KiB/s][, done.]`
static PERCENT_METER: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(&format!(
        r"^([A-Za-z][A-Za-z ]{{0,47}}):\s+([0-9]{{1,3}})% \(([0-9]+)/([0-9]+)\)(?:, {SIZE}(?: \| {SIZE}/s)?)?(, done\.?)?$"
    ))
});

/// `Title: 5[, 1.20 MiB | 600.00 KiB/s][, done.]`
static COUNT_METER: LazyLock<Option<Regex>> = LazyLock::new(|| {
    pattern(&format!(
        r"^([A-Za-z][A-Za-z ]{{0,47}}): ([0-9]+)(?:, {SIZE}(?: \| {SIZE}/s)?)?(, done\.?)?$"
    ))
});

/// `value` (a non-negative, finite float) rounded to whole bytes, `None` beyond `u64`.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "the value is checked to be finite and within 0..2^64 first"
)]
fn round_to_u64(value: f64) -> Option<u64> {
    let rounded = value.round();
    // 2^64 as f64; `as` saturates, the range check keeps the conversion exact.
    (rounded.is_finite() && (0.0..18_446_744_073_709_551_616.0).contains(&rounded))
        .then_some(rounded as u64)
}

fn bytes_of(value: Option<&str>, unit: Option<&str>) -> Option<u64> {
    let (value, unit) = (value?, unit?);
    let factor: f64 = match unit {
        "KiB" => 1024.0,
        "MiB" => 1024.0 * 1024.0,
        "GiB" => 1024.0 * 1024.0 * 1024.0,
        "TiB" => 1024.0 * 1024.0 * 1024.0 * 1024.0,
        _ => 1.0,
    };
    round_to_u64(value.parse::<f64>().ok()? * factor)
}

fn group<'a>(caps: &regex::Captures<'a>, i: usize) -> Option<&'a str> {
    caps.get(i).map(|m| m.as_str())
}

fn percent_meter(line: &str, source: ProgressSource) -> Option<ProgressEvent> {
    let caps = PERCENT_METER.as_ref()?.captures(line)?;
    let title = group(&caps, 1)?;
    let percent = group(&caps, 2)?.parse::<u16>().ok()?.min(100);
    Some(ProgressEvent::Progress(ProgressUpdate {
        source,
        phase: phase_of(title),
        title: title.to_owned(),
        current: group(&caps, 3)?.parse().ok()?,
        total: Some(group(&caps, 4)?.parse().ok()?),
        percent: u8::try_from(percent).ok(),
        bytes: bytes_of(group(&caps, 5), group(&caps, 6)),
        bytes_per_second: bytes_of(group(&caps, 7), group(&caps, 8)),
        done: caps.get(9).is_some(),
    }))
}

fn count_meter(line: &str, source: ProgressSource) -> Option<ProgressEvent> {
    let caps = COUNT_METER.as_ref()?.captures(line)?;
    let title = group(&caps, 1)?;
    let phase = phase_of(title);
    // A count-only line is a meter only for known titles ("Total: 3" is not a meter).
    if phase == ProgressPhase::Other {
        return None;
    }
    Some(ProgressEvent::Progress(ProgressUpdate {
        source,
        phase,
        title: title.to_owned(),
        current: group(&caps, 2)?.parse().ok()?,
        total: None,
        percent: None,
        bytes: bytes_of(group(&caps, 3), group(&caps, 4)),
        bytes_per_second: bytes_of(group(&caps, 5), group(&caps, 6)),
        done: caps.get(7).is_some(),
    }))
}

/// Parses one complete line (terminator removed). Returns `None` for blank lines. Message text
/// is redacted. A meter whose numbers do not fit the record's integer types is kept as a
/// message.
pub fn parse_progress_line(raw: &str) -> Option<ProgressEvent> {
    let cleaned = match ANSI_SEQUENCE.as_ref() {
        Some(re) => re.replace_all(raw, ""),
        None => raw.into(),
    };
    let mut line: &str = &cleaned;
    let mut source = ProgressSource::Local;
    if let Some(rest) = line.strip_prefix("remote:") {
        source = ProgressSource::Remote;
        line = rest.strip_prefix(' ').unwrap_or(rest);
    }
    let line = line.trim_end();
    if line.trim().is_empty() {
        return None;
    }
    if let Some(event) = percent_meter(line, source).or_else(|| count_meter(line, source)) {
        return Some(event);
    }
    Some(ProgressEvent::Message(ProgressMessage {
        source,
        text: redact(line).into_owned(),
    }))
}

/// Chunk-safe parser of `--progress` stderr into [`ProgressEvent`]s (a
/// [`StreamingParser`]).
///
/// Lines end at `\r` or `\n` (`\r\n` counts once). Decoding is UTF-8 (lossy) per complete
/// line, so multi-byte characters split across chunks are preserved. A line longer than
/// [`MAX_PROGRESS_LINE_BYTES`] is cut at that length and the rest of it is skipped, so memory
/// stays bounded. Message text is redacted (URL credentials). The parser never fails: unknown
/// lines are messages. It is single use: [`end`](StreamingParser::end) consumes it.
#[derive(Debug, Default)]
pub struct ProgressParser {
    pending: Vec<u8>,
    skipping: bool,
    last_was_cr: bool,
}

impl ProgressParser {
    /// A fresh parser.
    pub fn new() -> Self {
        Self::default()
    }

    fn append(&mut self, part: &[u8]) {
        if part.is_empty() || self.skipping {
            return;
        }
        let room = MAX_PROGRESS_LINE_BYTES.saturating_sub(self.pending.len());
        if part.len() > room {
            self.pending
                .extend_from_slice(part.get(..room).unwrap_or(part));
            self.skipping = true;
            return;
        }
        self.pending.extend_from_slice(part);
    }

    fn flush_line(&mut self, out: &mut Vec<ProgressEvent>) {
        let bytes = std::mem::take(&mut self.pending);
        self.skipping = false;
        if let Some(event) = parse_progress_line(&String::from_utf8_lossy(&bytes)) {
            out.push(event);
        }
    }
}

impl StreamingParser for ProgressParser {
    type Record = ProgressEvent;

    fn push(&mut self, chunk: &[u8]) -> Vec<ProgressEvent> {
        let mut out = Vec::new();
        let mut start = 0;
        for (i, &b) in chunk.iter().enumerate() {
            if b != CR && b != LF {
                continue;
            }
            let crlf = b == LF && self.last_was_cr && i == start && self.pending.is_empty();
            self.last_was_cr = b == CR;
            if !crlf {
                self.append(chunk.get(start..i).unwrap_or_default());
                self.flush_line(&mut out);
            }
            start = i + 1;
        }
        if start < chunk.len() {
            self.last_was_cr = false;
            self.append(chunk.get(start..).unwrap_or_default());
        }
        out
    }

    fn end(mut self) -> Result<Vec<ProgressEvent>> {
        let mut out = Vec::new();
        if !self.pending.is_empty() || self.skipping {
            self.flush_line(&mut out);
        }
        Ok(out)
    }

    fn error(&self) -> Option<&AppError> {
        None
    }

    fn parse_all(mut self, bytes: &[u8]) -> Result<Vec<ProgressEvent>> {
        let mut first = self.push(bytes);
        first.extend(self.end()?);
        Ok(first)
    }
}

#[cfg(test)]
#[path = "progress_tests.rs"]
mod tests;
