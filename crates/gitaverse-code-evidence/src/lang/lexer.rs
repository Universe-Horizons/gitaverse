//! A small Rust lexer: comment and string masking (byte offsets and line breaks kept), line
//! numbers, identifier and punctuation tokens, and the text normalisation that signature hashes
//! and labels use.
//!
//! Masking replaces every byte of a comment (line, block with nesting, doc) and, in
//! [`Mask::CommentsAndStrings`], of a string or character literal's contents (plain, raw with
//! any number of `#`, byte, C strings) with a space. Line breaks stay, so a byte offset or a line
//! number in the masked text is the same as in the source. Masked bytes are always whole
//! characters, so the result stays UTF-8.

/// What [`mask`] blanks out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mask {
    /// Comments only: what signature and body hashes read (a comment edit is not a change, a
    /// string edit is).
    Comments,
    /// Comments and the contents of string and character literals: what token scans read, so a
    /// name inside a string or a comment never counts as a use.
    CommentsAndStrings,
}

/// `text` with comments (and string contents) replaced by spaces; see the module docs.
pub(crate) fn mask(text: &str, what: Mask) -> String {
    let src = text.as_bytes();
    let mut out = src.to_vec();
    let strings = what == Mask::CommentsAndStrings;
    let mut i = 0;
    let blank = |out: &mut Vec<u8>, from: usize, to: usize| {
        for b in out.iter_mut().take(to).skip(from) {
            if *b != b'\n' && *b != b'\r' {
                *b = b' ';
            }
        }
    };
    while i < src.len() {
        let b = src[i];
        let next = src.get(i + 1).copied();
        match b {
            b'/' if next == Some(b'/') => {
                let end = memchr_newline(src, i);
                blank(&mut out, i, end);
                i = end;
            }
            b'/' if next == Some(b'*') => {
                let end = block_comment_end(src, i);
                blank(&mut out, i, end);
                i = end;
            }
            b'"' => {
                let end = string_end(src, i + 1);
                if strings {
                    blank(&mut out, i + 1, content_end(src, i + 1, end, 1));
                }
                i = end;
            }
            b'r' | b'b' | b'c' if starts_ident_boundary(src, i) => {
                if let Some((content_start, end, close_len)) = prefixed_literal(src, i) {
                    if strings {
                        blank(
                            &mut out,
                            content_start,
                            content_end(src, content_start, end, close_len),
                        );
                    }
                    i = end;
                } else {
                    i = skip_ident(src, i);
                }
            }
            b'\'' => {
                if let Some(end) = char_literal_end(src, i) {
                    if strings {
                        blank(&mut out, i + 1, end - 1);
                    }
                    i = end;
                } else {
                    // A lifetime or label: `'a`.
                    i += 1;
                }
            }
            _ if is_ident_start(b) => i = skip_ident(src, i),
            _ => i += 1,
        }
    }
    String::from_utf8(out).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned())
}

/// Where the contents of a literal that starts at `from` and ends at `end` stop: before its
/// closing delimiter of `close_len` bytes, or at the end of the text when it is unterminated
/// (so a multi-byte character at the very end is blanked whole).
fn content_end(src: &[u8], from: usize, end: usize, close_len: usize) -> usize {
    let terminated = close_len > 0 && end >= from + close_len && end <= src.len() && {
        let close = &src[end - close_len..end];
        close.first() == Some(&b'"') || close.first() == Some(&b'\'')
    };
    if terminated { end - close_len } else { end }
}

/// The index of the next `\n` at or after `from`, or the end.
fn memchr_newline(src: &[u8], from: usize) -> usize {
    src[from..]
        .iter()
        .position(|&b| b == b'\n')
        .map_or(src.len(), |p| from + p)
}

/// The end (exclusive) of the block comment starting at `start` (`/*`), with nesting.
fn block_comment_end(src: &[u8], start: usize) -> usize {
    let mut depth = 0usize;
    let mut i = start;
    while i < src.len() {
        if src[i] == b'/' && src.get(i + 1) == Some(&b'*') {
            depth += 1;
            i += 2;
        } else if src[i] == b'*' && src.get(i + 1) == Some(&b'/') {
            depth -= 1;
            i += 2;
            if depth == 0 {
                return i;
            }
        } else {
            i += 1;
        }
    }
    src.len()
}

/// The end (exclusive, after the closing quote) of a `"…"` string whose contents start at
/// `from`; escapes are honoured.
fn string_end(src: &[u8], from: usize) -> usize {
    let mut i = from;
    while i < src.len() {
        match src[i] {
            b'\\' => i += 2,
            b'"' => return i + 1,
            _ => i += 1,
        }
    }
    src.len()
}

/// Whether the byte at `i` starts a new token (the previous byte is not part of an identifier).
fn starts_ident_boundary(src: &[u8], i: usize) -> bool {
    i == 0 || !is_ident_continue(src[i - 1])
}

/// A raw, byte or C string (or byte character) starting at `i`: `(contents start, end, length of
/// the closing delimiter)`; `None` when the bytes at `i` are an identifier.
fn prefixed_literal(src: &[u8], i: usize) -> Option<(usize, usize, usize)> {
    let mut j = i;
    // `b`, `c`, `br`, `cr` or `r`.
    if matches!(src.get(j), Some(b'b' | b'c')) {
        j += 1;
    }
    let raw = src.get(j) == Some(&b'r');
    if raw {
        j += 1;
    }
    if !raw && j == i + 1 && src[i] == b'b' && src.get(j) == Some(&b'\'') {
        // A byte character `b'x'`.
        let end = char_literal_end(src, j)?;
        return Some((j + 1, end, 1));
    }
    if raw {
        let hashes = src[j..].iter().take_while(|&&b| b == b'#').count();
        let open = j + hashes;
        if src.get(open) != Some(&b'"') {
            // `r#ident` (a raw identifier) or a plain identifier.
            return None;
        }
        let mut k = open + 1;
        while k < src.len() {
            if src[k] == b'"'
                && src
                    .get(k + 1..k + 1 + hashes)
                    .is_some_and(|tail| tail.iter().all(|&b| b == b'#'))
            {
                return Some((open + 1, k + 1 + hashes, 1 + hashes));
            }
            k += 1;
        }
        return Some((open + 1, src.len(), 0));
    }
    if j > i && src.get(j) == Some(&b'"') {
        return Some((j + 1, string_end(src, j + 1), 1));
    }
    None
}

/// The end (exclusive) of a character literal starting at `i` (`'`), or `None` for a lifetime.
fn char_literal_end(src: &[u8], i: usize) -> Option<usize> {
    let first = *src.get(i + 1)?;
    if first == b'\\' {
        // `'\n'`, `'\''`, `'\u{1F600}'`, `'\x7f'`.
        // The escaped character itself (at `i + 2`) may be a quote.
        let rest = src.get(i + 3..)?;
        let close = rest.iter().take(12).position(|&b| b == b'\'')?;
        return Some(i + 3 + close + 1);
    }
    if first == b'\'' || first == b'\n' {
        return None;
    }
    // One character (up to four bytes), then the closing quote.
    let len = utf8_len(first);
    (src.get(i + 1 + len) == Some(&b'\'')).then_some(i + 2 + len)
}

/// The length of the UTF-8 sequence that starts with `b`.
fn utf8_len(b: u8) -> usize {
    match b {
        0xF0..=0xFF => 4,
        0xE0..=0xEF => 3,
        0xC0..=0xDF => 2,
        _ => 1,
    }
}

/// Whether `b` can start an identifier (ASCII letters, `_`, any non-ASCII byte).
pub(crate) fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_' || b >= 0x80
}

/// Whether `b` can continue an identifier.
pub(crate) fn is_ident_continue(b: u8) -> bool {
    is_ident_start(b) || b.is_ascii_digit()
}

/// The end of the identifier starting at `i`.
fn skip_ident(src: &[u8], i: usize) -> usize {
    let mut j = i;
    while j < src.len() && is_ident_continue(src[j]) {
        j += 1;
    }
    j.max(i + 1)
}

/// Line starts of a text, for byte offset to line number conversion (1-based lines).
#[derive(Debug, Clone)]
pub(crate) struct LineIndex {
    starts: Vec<usize>,
}

impl LineIndex {
    /// The index of `text`.
    pub(crate) fn new(text: &str) -> Self {
        let mut starts = vec![0];
        starts.extend(
            text.bytes()
                .enumerate()
                .filter(|&(_, b)| b == b'\n')
                .map(|(i, _)| i + 1),
        );
        Self { starts }
    }

    /// The 1-based line of byte offset `offset`.
    pub(crate) fn line_of(&self, offset: usize) -> u32 {
        let line = self.starts.partition_point(|&s| s <= offset);
        u32::try_from(line).unwrap_or(u32::MAX).max(1)
    }

    /// The byte range of 1-based `line` (without its line break).
    pub(crate) fn line_span(&self, line: u32, text_len: usize) -> (usize, usize) {
        let i = usize::try_from(line)
            .unwrap_or(usize::MAX)
            .saturating_sub(1);
        let start = self.starts.get(i).copied().unwrap_or(text_len);
        let end = self
            .starts
            .get(i + 1)
            .map_or(text_len, |&n| n.saturating_sub(1));
        (start.min(text_len), end.max(start).min(text_len))
    }
}

/// One token of a masked text.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Tok<'a> {
    /// An identifier or keyword (`r#` stripped from raw identifiers).
    Ident(&'a str),
    /// One punctuation byte; `::` is reported as two `:` tokens.
    Punct(u8),
}

/// A token and its byte offset.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Token<'a> {
    /// The token.
    pub(crate) tok: Tok<'a>,
    /// Its byte offset in the text.
    pub(crate) at: usize,
}

impl<'a> Token<'a> {
    /// Whether this is the identifier `s`.
    pub(crate) fn is_ident(&self, s: &str) -> bool {
        self.tok == Tok::Ident(s)
    }

    /// Whether this is the punctuation `c`.
    pub(crate) fn is_punct(&self, c: u8) -> bool {
        self.tok == Tok::Punct(c)
    }

    /// The identifier, if this is one.
    pub(crate) fn ident(&self) -> Option<&'a str> {
        match self.tok {
            Tok::Ident(s) => Some(s),
            Tok::Punct(_) => None,
        }
    }
}

/// The tokens of a masked text (numbers and quotes are skipped; `'a` lifetimes give `'` then
/// the identifier).
pub(crate) fn tokens(masked: &str) -> Vec<Token<'_>> {
    let src = masked.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < src.len() {
        let b = src[i];
        if b.is_ascii_whitespace() {
            i += 1;
        } else if b.is_ascii_digit() {
            // A number literal, with its suffix (`1u32`, `0x1F`, `1.5e3`).
            while i < src.len() && (is_ident_continue(src[i]) || src[i] == b'.') {
                if src[i] == b'.' && !src.get(i + 1).is_some_and(u8::is_ascii_digit) {
                    break;
                }
                i += 1;
            }
        } else if is_ident_start(b) {
            let mut start = i;
            if b == b'r'
                && src.get(i + 1) == Some(&b'#')
                && src.get(i + 2).is_some_and(|&c| is_ident_start(c))
            {
                start = i + 2;
            }
            let end = skip_ident(src, start);
            if let Some(s) = masked.get(start..end) {
                out.push(Token {
                    tok: Tok::Ident(s),
                    at: start,
                });
            }
            i = end;
        } else {
            if b != b'"' {
                out.push(Token {
                    tok: Tok::Punct(b),
                    at: i,
                });
            }
            i += 1;
        }
    }
    out
}

/// `text` normalised for hashing: whitespace dropped except a single space between two
/// identifier characters, and a trailing comma before a closing bracket dropped, so a
/// reformatted (rustfmt) item hashes the same.
pub(crate) fn hash_form(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut pending_space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            pending_space = true;
            continue;
        }
        if pending_space {
            let prev_ident = out
                .chars()
                .next_back()
                .is_some_and(|p| p.is_alphanumeric() || p == '_');
            if prev_ident && (c.is_alphanumeric() || c == '_') {
                out.push(' ');
            }
            pending_space = false;
        }
        if matches!(c, ')' | ']' | '}' | '>') && out.ends_with(',') {
            out.pop();
        }
        out.push(c);
    }
    out
}

/// `text` normalised for display: runs of whitespace become one space, no space just inside
/// brackets, and no trailing comma before a closing bracket.
pub(crate) fn display_form(text: &str) -> String {
    let mut out = String::with_capacity(text.len().min(512));
    let mut pending_space = false;
    for c in text.chars() {
        if c.is_whitespace() {
            pending_space = !out.is_empty();
            continue;
        }
        if matches!(c, ')' | ']' | '}' | '>') && out.ends_with(',') {
            out.pop();
        }
        if pending_space && !matches!(c, ')' | ']' | ',' | ';') && !out.ends_with(['(', '[']) {
            out.push(' ');
        }
        pending_space = false;
        out.push(c);
    }
    out
}

/// `s` cut to at most `max` characters, with `…` as the last one when cut.
pub(crate) fn truncate_chars(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// 64-bit FNV-1a: a stable hash (the same in every run and build) of normalised item text.
pub(crate) fn fnv1a(text: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in text.bytes() {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

#[cfg(test)]
mod tests;
