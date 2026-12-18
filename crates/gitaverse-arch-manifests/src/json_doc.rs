//! A JSON reader: `serde_json` for the values, and a small tokenizer that gives the lines of
//! every key path (the key's line to the end of its value).

use std::collections::HashMap;

use serde_json::Value;

use crate::lines::LineIndex;

/// Deeper values than this have no lines (`serde_json` refuses deeper documents anyway).
const MAX_DEPTH: usize = 160;

/// A parsed JSON document and the lines of its key paths.
pub(crate) struct JsonDoc {
    /// The document.
    pub(crate) value: Value,
    lines: HashMap<String, (u32, u32)>,
}

/// Why a text is not JSON.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct JsonError {
    /// The line of the error (1-based).
    pub(crate) line: u32,
}

impl JsonDoc {
    /// The first line (of the key) and the last line (of the value) at `path`: object keys, or
    /// array indexes written as numbers. The empty path is the whole document.
    pub(crate) fn lines(&self, path: &[&str]) -> Option<(u32, u32)> {
        self.lines.get(&path.join("\u{0}")).copied()
    }

    /// Like [`Self::lines`], falling back to the nearest ancestor path that has lines.
    pub(crate) fn lines_or_parent(&self, path: &[&str]) -> (u32, u32) {
        (0..=path.len())
            .rev()
            .find_map(|n| path.get(..n).and_then(|p| self.lines(p)))
            .unwrap_or((1, 1))
    }
}

/// Parses `text` (a leading byte-order mark is ignored).
pub(crate) fn parse(text: &str) -> Result<JsonDoc, JsonError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let value: Value = serde_json::from_str(text).map_err(|e| JsonError {
        line: u32::try_from(e.line())
            .unwrap_or(u32::MAX)
            .clamp(1, crate::lines::last_line(text)),
    })?;
    let mut tokenizer = Tokenizer {
        bytes: text.as_bytes(),
        text,
        pos: 0,
        index: LineIndex::new(text),
        lines: HashMap::new(),
    };
    let mut path = Vec::new();
    tokenizer.skip_ws();
    let start = tokenizer.pos;
    if let Some(end) = tokenizer.value(&mut path, 0) {
        let first = tokenizer.index.line_of(start);
        let last = tokenizer.index.line_of(end.saturating_sub(1));
        tokenizer.lines.insert(String::new(), (first, last));
    }
    Ok(JsonDoc {
        value,
        lines: tokenizer.lines,
    })
}

struct Tokenizer<'t> {
    bytes: &'t [u8],
    text: &'t str,
    pos: usize,
    index: LineIndex,
    lines: HashMap<String, (u32, u32)>,
}

impl Tokenizer<'_> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn skip_ws(&mut self) {
        while matches!(self.peek(), Some(b' ' | b'\t' | b'\n' | b'\r')) {
            self.pos += 1;
        }
    }

    fn record(&mut self, path: &[String], first_offset: usize, end: usize) {
        let first = self.index.line_of(first_offset);
        let last = self.index.line_of(end.saturating_sub(1)).max(first);
        self.lines.insert(path.join("\u{0}"), (first, last));
    }

    /// Reads the value at the cursor and returns the offset just past it.
    fn value(&mut self, path: &mut Vec<String>, depth: usize) -> Option<usize> {
        if depth > MAX_DEPTH {
            return None;
        }
        self.skip_ws();
        match self.peek()? {
            b'{' => {
                self.pos += 1;
                loop {
                    self.skip_ws();
                    match self.peek()? {
                        b'}' => {
                            self.pos += 1;
                            return Some(self.pos);
                        }
                        b',' => self.pos += 1,
                        b'"' => {
                            let key_start = self.pos;
                            let key_end = self.string()?;
                            let raw = self.text.get(key_start..key_end)?;
                            let key: String = serde_json::from_str(raw).ok()?;
                            self.skip_ws();
                            if self.peek()? != b':' {
                                return None;
                            }
                            self.pos += 1;
                            path.push(key);
                            let end = self.value(path, depth + 1)?;
                            self.record(path, key_start, end);
                            path.pop();
                        }
                        _ => return None,
                    }
                }
            }
            b'[' => {
                self.pos += 1;
                let mut i = 0usize;
                loop {
                    self.skip_ws();
                    match self.peek()? {
                        b']' => {
                            self.pos += 1;
                            return Some(self.pos);
                        }
                        b',' => self.pos += 1,
                        _ => {
                            let start = self.pos;
                            path.push(i.to_string());
                            let end = self.value(path, depth + 1)?;
                            self.record(path, start, end);
                            path.pop();
                            i += 1;
                        }
                    }
                }
            }
            b'"' => self.string(),
            _ => {
                while let Some(b) = self.peek() {
                    if matches!(b, b',' | b']' | b'}' | b' ' | b'\t' | b'\n' | b'\r') {
                        break;
                    }
                    self.pos += 1;
                }
                Some(self.pos)
            }
        }
    }

    /// Skips the string at the cursor and returns the offset just past its closing quote.
    fn string(&mut self) -> Option<usize> {
        self.pos += 1;
        loop {
            match self.peek()? {
                b'\\' => self.pos += 2,
                b'"' => {
                    self.pos += 1;
                    return Some(self.pos);
                }
                _ => self.pos += 1,
            }
        }
    }
}

#[cfg(test)]
#[path = "json_doc_tests.rs"]
mod tests;
