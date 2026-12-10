//! Comment and string masking for JavaScript, TypeScript, Rust, Python, Go, Java, Kotlin and C#,
//! so a scanner never reads a comment as code and knows which text is inside a string literal.
//!
//! Masking replaces every byte of a comment (and, for [`Lexed::code`], of a string's contents)
//! with a space and keeps line breaks, so a byte offset or a line number in a masked text is the
//! same as in the source. Masked bytes are always whole characters.
//!
//! JavaScript: line and block comments, `'` and `"` strings (which end at a line break), template
//! literals with `${…}` expressions (the expressions stay code), and regular expression literals
//! where an expression may start. Rust: line, block (nested) and doc comments; plain, raw (any
//! number of `#`), byte and C strings; character literals (not lifetimes). Python: `#` comments,
//! docstrings (a string that is a statement of its own is a comment), strings with any prefix
//! (`r`, `b`, `f`, `u` and their pairs) and triple-quoted strings. Go: line and block comments,
//! interpreted strings, raw strings in backticks and runes. Java and Kotlin: line and block
//! comments (nested in Kotlin), strings, text blocks and raw strings (`"""`) and characters. C#:
//! line and block comments, regular, interpolated (`$"…"`), verbatim (`@"…"`) and raw (`"""…"""`)
//! strings and characters.

use crate::text::{blank, into_text, is_ident_byte};

/// The language of a source file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Lang {
    /// JavaScript and TypeScript.
    Js,
    /// Rust.
    Rust,
    /// Python.
    Python,
    /// Go.
    Go,
    /// Java.
    Java,
    /// Kotlin.
    Kotlin,
    /// C#.
    CSharp,
}

/// A source text, masked.
#[derive(Debug, Clone)]
pub(crate) struct Lexed {
    /// The text with comments blanked.
    pub(crate) no_comments: String,
    /// The text with comments and the contents of strings, characters and regular expressions
    /// blanked.
    pub(crate) code: String,
    /// The contents of the string literals, as byte ranges of the text, in order.
    pub(crate) strings: Vec<(usize, usize)>,
}

impl Lexed {
    /// Whether the byte at `offset` is code (not in a comment or a literal).
    pub(crate) fn is_code(&self, offset: usize) -> bool {
        self.code
            .as_bytes()
            .get(offset)
            .is_some_and(|&b| b != b' ' && b != b'\t' && b != b'\n' && b != b'\r')
    }
}

/// The spans a scan found.
#[derive(Debug, Default)]
struct Spans {
    comments: Vec<(usize, usize)>,
    strings: Vec<(usize, usize)>,
    other: Vec<(usize, usize)>,
}

/// Masks `text` as source of `lang`.
pub(crate) fn lex(text: &str, lang: Lang) -> Lexed {
    let src = text.as_bytes();
    let spans = match lang {
        Lang::Js => scan_js(src),
        Lang::Rust => scan_rust(src),
        Lang::Python => scan_python(src),
        Lang::Go => scan_c_like(src, CLike::GO),
        Lang::Java => scan_c_like(src, CLike::JAVA),
        Lang::Kotlin => scan_c_like(src, CLike::KOTLIN),
        Lang::CSharp => scan_c_like(src, CLike::CSHARP),
    };
    let mut no_comments = src.to_vec();
    for &(a, b) in &spans.comments {
        blank(&mut no_comments, a, b);
    }
    let mut code = no_comments.clone();
    for &(a, b) in spans.strings.iter().chain(&spans.other) {
        blank(&mut code, a, b);
    }
    Lexed {
        no_comments: into_text(no_comments),
        code: into_text(code),
        strings: spans.strings,
    }
}

/// The end (exclusive) of the line that holds `from`: the index of its `\n`, or the end.
fn line_end(src: &[u8], from: usize) -> usize {
    src.get(from..)
        .and_then(|rest| rest.iter().position(|&b| b == b'\n'))
        .map_or(src.len(), |p| from + p)
}

/// The end (exclusive) of a block comment starting at `start` (`/*`), nested when `nested`.
fn block_comment_end(src: &[u8], start: usize, nested: bool) -> usize {
    let mut depth = 0usize;
    let mut i = start;
    while let Some(&b) = src.get(i) {
        let next = src.get(i + 1).copied();
        if b == b'/' && next == Some(b'*') && (nested || depth == 0) {
            depth += 1;
            i += 2;
        } else if b == b'*' && next == Some(b'/') {
            depth = depth.saturating_sub(1);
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

/// A quoted literal whose contents start at `from`: `(contents end, end)`. Escapes are honoured;
/// with `stop_at_newline` an unescaped line break ends an unterminated literal.
fn quoted_end(src: &[u8], from: usize, quote: u8, stop_at_newline: bool) -> (usize, usize) {
    let mut i = from;
    while let Some(&b) = src.get(i) {
        if b == b'\\' {
            i += 2;
        } else if b == quote {
            return (i, i + 1);
        } else if b == b'\n' && stop_at_newline {
            return (i, i);
        } else {
            i += 1;
        }
    }
    (src.len(), src.len())
}

/// The end (exclusive) of the identifier starting at `i`.
fn skip_ident(src: &[u8], mut i: usize) -> usize {
    while src.get(i).copied().is_some_and(is_ident_byte) {
        i += 1;
    }
    i
}

/// Whether the byte at `i` starts a token (the byte before it is not part of an identifier).
fn ident_boundary(src: &[u8], i: usize) -> bool {
    i == 0 || !src.get(i - 1).copied().is_some_and(is_ident_byte)
}

/// The width in bytes of the UTF-8 character whose first byte is `b`.
fn utf8_width(b: u8) -> usize {
    match b {
        0xF0..=0xFF => 4,
        0xE0..=0xEF => 3,
        0xC0..=0xDF => 2,
        _ => 1,
    }
}

fn scan_rust(src: &[u8]) -> Spans {
    let mut s = Spans::default();
    let mut i = 0;
    while let Some(&b) = src.get(i) {
        let next = src.get(i + 1).copied();
        match b {
            b'/' if next == Some(b'/') => {
                let end = line_end(src, i);
                s.comments.push((i, end));
                i = end;
            }
            b'/' if next == Some(b'*') => {
                let end = block_comment_end(src, i, true);
                s.comments.push((i, end));
                i = end;
            }
            b'"' => {
                let (content_end, end) = quoted_end(src, i + 1, b'"', false);
                s.strings.push((i + 1, content_end));
                i = end;
            }
            b'r' | b'b' | b'c' if ident_boundary(src, i) => {
                if let Some((from, to, end, is_string)) = rust_prefixed(src, i) {
                    if is_string {
                        s.strings.push((from, to));
                    } else {
                        s.other.push((from, to));
                    }
                    i = end;
                } else {
                    i = skip_ident(src, i);
                }
            }
            b'\'' => {
                if let Some(end) = rust_char_end(src, i) {
                    s.other.push((i + 1, end - 1));
                    i = end;
                } else {
                    i += 1;
                }
            }
            _ if is_ident_byte(b) => i = skip_ident(src, i),
            _ => i += 1,
        }
    }
    s
}

/// A raw, byte or C string, or a byte character, starting at `i`: `(contents start, contents
/// end, end, is a string)`; `None` when the bytes at `i` are an identifier.
fn rust_prefixed(src: &[u8], i: usize) -> Option<(usize, usize, usize, bool)> {
    let mut j = i;
    if matches!(src.get(j), Some(b'b' | b'c')) {
        j += 1;
    }
    let raw = src.get(j) == Some(&b'r');
    if raw {
        j += 1;
    }
    if !raw && j == i + 1 && src.get(i) == Some(&b'b') && src.get(j) == Some(&b'\'') {
        let end = rust_char_end(src, j)?;
        return Some((j + 1, end - 1, end, false));
    }
    if raw {
        let hashes = src
            .get(j..)
            .map_or(0, |rest| rest.iter().take_while(|&&b| b == b'#').count());
        let open = j + hashes;
        if src.get(open) != Some(&b'"') {
            return None;
        }
        let mut k = open + 1;
        while let Some(&b) = src.get(k) {
            if b == b'"'
                && src
                    .get(k + 1..k + 1 + hashes)
                    .is_some_and(|tail| tail.iter().all(|&h| h == b'#'))
            {
                return Some((open + 1, k, k + 1 + hashes, true));
            }
            k += 1;
        }
        return Some((open + 1, src.len(), src.len(), true));
    }
    if j > i && src.get(j) == Some(&b'"') {
        let (content_end, end) = quoted_end(src, j + 1, b'"', false);
        return Some((j + 1, content_end, end, true));
    }
    None
}

/// The end (exclusive) of a character literal starting at `i` (`'`), or `None` for a lifetime
/// or a label.
fn rust_char_end(src: &[u8], i: usize) -> Option<usize> {
    let first = *src.get(i + 1)?;
    if first == b'\\' {
        // `'\n'`, `'\''`, `'\u{1F600}'`: the escaped character (at `i + 2`) may be a quote.
        let rest = src.get(i + 3..)?;
        let close = rest.iter().take(12).position(|&b| b == b'\'')?;
        return Some(i + 3 + close + 1);
    }
    if first == b'\'' || first == b'\n' {
        return None;
    }
    let after = i + 1 + utf8_width(first);
    (src.get(after) == Some(&b'\'')).then_some(after + 1)
}

/// What came before, for telling a regular expression from a division in JavaScript.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Prev {
    /// The start of the text.
    Start,
    /// A value: a literal, a closing parenthesis or bracket.
    Value,
    /// An identifier or keyword, at this byte range.
    Word(usize, usize),
    /// Punctuation.
    Punct(u8),
}

/// Keywords after which a `/` starts a regular expression.
const REGEX_KEYWORDS: [&str; 13] = [
    "return", "typeof", "case", "do", "else", "in", "of", "new", "delete", "void", "throw",
    "yield", "await",
];

fn regex_allowed(src: &[u8], prev: Prev) -> bool {
    match prev {
        Prev::Start => true,
        Prev::Value => false,
        Prev::Punct(p) => !matches!(p, b')' | b']'),
        Prev::Word(a, b) => src
            .get(a..b)
            .is_some_and(|w| REGEX_KEYWORDS.iter().any(|k| k.as_bytes() == w)),
    }
}

/// The end (exclusive, after the flags) of a regular expression whose body starts at `from`, or
/// `None` when the line ends first (then the `/` was a division after all).
fn regex_end(src: &[u8], from: usize) -> Option<usize> {
    let mut i = from;
    let mut class = false;
    while let Some(&b) = src.get(i) {
        match b {
            b'\\' => i += 2,
            b'\n' | b'\r' => return None,
            b'[' => {
                class = true;
                i += 1;
            }
            b']' => {
                class = false;
                i += 1;
            }
            b'/' if !class => return Some(skip_ident(src, i + 1)),
            _ => i += 1,
        }
    }
    None
}

/// The contents of a template literal from `from` (after a backtick or a `}` that closes an
/// expression) up to its closing backtick or its next `${`. Returns where code resumes.
fn scan_template(
    src: &[u8],
    from: usize,
    s: &mut Spans,
    stack: &mut Vec<usize>,
    depth: &mut usize,
) -> usize {
    let mut k = from;
    while let Some(&b) = src.get(k) {
        match b {
            b'\\' => k += 2,
            b'`' => {
                s.strings.push((from, k));
                return k + 1;
            }
            b'$' if src.get(k + 1) == Some(&b'{') => {
                s.strings.push((from, k));
                *depth += 1;
                stack.push(*depth);
                return k + 2;
            }
            _ => k += 1,
        }
    }
    s.strings.push((from, src.len().min(k)));
    src.len()
}

fn scan_js(src: &[u8]) -> Spans {
    let mut s = Spans::default();
    let mut i = 0;
    let mut prev = Prev::Start;
    let mut depth = 0usize;
    let mut templates: Vec<usize> = Vec::new();
    while let Some(&b) = src.get(i) {
        let next = src.get(i + 1).copied();
        match b {
            b' ' | b'\t' | b'\n' | b'\r' => i += 1,
            b'/' if next == Some(b'/') => {
                let end = line_end(src, i);
                s.comments.push((i, end));
                i = end;
            }
            b'/' if next == Some(b'*') => {
                let end = block_comment_end(src, i, false);
                s.comments.push((i, end));
                i = end;
            }
            b'/' if regex_allowed(src, prev) => {
                if let Some(end) = regex_end(src, i + 1) {
                    s.other.push((i + 1, end));
                    i = end;
                    prev = Prev::Value;
                } else {
                    i += 1;
                    prev = Prev::Punct(b'/');
                }
            }
            b'\'' | b'"' => {
                let (content_end, end) = quoted_end(src, i + 1, b, true);
                s.strings.push((i + 1, content_end));
                i = end.max(i + 1);
                prev = Prev::Value;
            }
            b'`' => {
                i = scan_template(src, i + 1, &mut s, &mut templates, &mut depth);
                prev = Prev::Value;
            }
            b'{' => {
                depth += 1;
                i += 1;
                prev = Prev::Punct(b);
            }
            b'}' => {
                if templates.last() == Some(&depth) {
                    templates.pop();
                    depth = depth.saturating_sub(1);
                    i = scan_template(src, i + 1, &mut s, &mut templates, &mut depth);
                    prev = Prev::Value;
                } else {
                    depth = depth.saturating_sub(1);
                    i += 1;
                    prev = Prev::Punct(b);
                }
            }
            b'0'..=b'9' => {
                i = skip_ident(src, i);
                prev = Prev::Value;
            }
            _ if is_ident_byte(b) => {
                let end = skip_ident(src, i);
                prev = Prev::Word(i, end);
                i = end;
            }
            _ => {
                i += 1;
                prev = Prev::Punct(b);
            }
        }
    }
    s
}

/// What a C-like language has beside line and block comments and `"` strings.
#[derive(Debug, Clone, Copy)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent features of a language's literals, set in constants"
)]
struct CLike {
    /// Block comments nest (Kotlin).
    nested: bool,
    /// Raw strings in backticks (Go).
    backtick_raw: bool,
    /// Strings of three or more quotes that may span lines (Java text blocks, Kotlin raw
    /// strings, C# raw strings).
    triple: bool,
    /// A backslash escapes inside those long strings (Java text blocks).
    long_escapes: bool,
    /// Verbatim and interpolated prefixes `@` and `$` (C#).
    prefixes: bool,
}

impl CLike {
    const GO: Self = Self {
        nested: false,
        backtick_raw: true,
        triple: false,
        long_escapes: false,
        prefixes: false,
    };
    const JAVA: Self = Self {
        nested: false,
        backtick_raw: false,
        triple: true,
        long_escapes: true,
        prefixes: false,
    };
    const KOTLIN: Self = Self {
        nested: true,
        backtick_raw: false,
        triple: true,
        long_escapes: false,
        prefixes: false,
    };
    const CSHARP: Self = Self {
        nested: false,
        backtick_raw: false,
        triple: true,
        long_escapes: false,
        prefixes: true,
    };
}

/// The number of `quote` bytes from `i` on.
fn run_of(src: &[u8], i: usize, quote: u8) -> usize {
    src.get(i..)
        .map_or(0, |rest| rest.iter().take_while(|&&b| b == quote).count())
}

/// A string of `n` quotes (three or more) whose contents start at `from`: `(contents end, end)`;
/// it ends at the first run of at least `n` quotes (the last `n` of a longer run close it). With
/// `escapes`, a backslash escapes the next byte.
fn long_string_end(src: &[u8], from: usize, quote: u8, n: usize, escapes: bool) -> (usize, usize) {
    let mut i = from;
    while let Some(&b) = src.get(i) {
        if escapes && b == b'\\' {
            i += 2;
        } else if b == quote {
            let run = run_of(src, i, quote);
            if run >= n {
                let close = i + run - n;
                return (close, close + n);
            }
            i += run;
        } else {
            i += 1;
        }
    }
    (src.len(), src.len())
}

/// A C# verbatim string whose contents start at `from` (a doubled quote is an escaped one):
/// `(contents end, end)`.
fn verbatim_end(src: &[u8], from: usize) -> (usize, usize) {
    let mut i = from;
    while let Some(&b) = src.get(i) {
        if b == b'"' {
            if src.get(i + 1) == Some(&b'"') {
                i += 2;
            } else {
                return (i, i + 1);
            }
        } else {
            i += 1;
        }
    }
    (src.len(), src.len())
}

fn scan_c_like(src: &[u8], cfg: CLike) -> Spans {
    let mut s = Spans::default();
    let mut i = 0;
    while let Some(&b) = src.get(i) {
        let next = src.get(i + 1).copied();
        match b {
            b'/' if next == Some(b'/') => {
                let end = line_end(src, i);
                s.comments.push((i, end));
                i = end;
            }
            b'/' if next == Some(b'*') => {
                let end = block_comment_end(src, i, cfg.nested);
                s.comments.push((i, end));
                i = end;
            }
            b'@' | b'$' if cfg.prefixes && ident_boundary(src, i) => {
                // `@"…"`, `$"…"`, `$@"…"`, `@$"…"`, `$$"""…"""`.
                let mut j = i;
                let mut verbatim = false;
                while let Some(&p) = src.get(j).filter(|&&p| p == b'@' || p == b'$') {
                    verbatim |= p == b'@';
                    j += 1;
                }
                if src.get(j) == Some(&b'"') {
                    i = c_like_string(src, j, cfg, verbatim, &mut s);
                } else {
                    i = j.max(i + 1);
                }
            }
            b'"' => i = c_like_string(src, i, cfg, false, &mut s),
            b'`' if cfg.backtick_raw => {
                let close = src
                    .get(i + 1..)
                    .and_then(|rest| rest.iter().position(|&c| c == b'`'))
                    .map(|p| i + 1 + p);
                let (content_end, end) = close.map_or((src.len(), src.len()), |c| (c, c + 1));
                s.strings.push((i + 1, content_end));
                i = end;
            }
            b'\'' => {
                let (content_end, end) = quoted_end(src, i + 1, b'\'', true);
                s.other.push((i + 1, content_end));
                i = end.max(i + 1);
            }
            _ if is_ident_byte(b) => i = skip_ident(src, i),
            _ => i += 1,
        }
    }
    s
}

/// A string of a C-like language whose first quote is at `i`; returns where code resumes.
fn c_like_string(src: &[u8], i: usize, cfg: CLike, verbatim: bool, s: &mut Spans) -> usize {
    let run = run_of(src, i, b'"');
    if cfg.triple && run >= 3 {
        let (content_end, end) = long_string_end(src, i + run, b'"', run, cfg.long_escapes);
        s.strings.push((i + run, content_end));
        return end;
    }
    if run == 2 {
        // An empty string.
        s.strings.push((i + 1, i + 1));
        return i + 2;
    }
    let (content_end, end) = if verbatim {
        verbatim_end(src, i + 1)
    } else {
        quoted_end(src, i + 1, b'"', true)
    };
    s.strings.push((i + 1, content_end));
    end.max(i + 1)
}

/// Whether the bytes at `i` start a Python string (an optional prefix of up to two letters among
/// `r`, `b`, `u` and `f`, then a quote): the index of the quote.
fn python_quote(src: &[u8], i: usize) -> Option<usize> {
    let mut j = i;
    while j < i + 2
        && src
            .get(j)
            .is_some_and(|c| matches!(c.to_ascii_lowercase(), b'r' | b'b' | b'u' | b'f'))
    {
        j += 1;
    }
    matches!(src.get(j), Some(b'\'' | b'"')).then_some(j)
}

/// Whether only blanks, a comment or a `;` follow `from` on its line.
fn rest_of_line_is_empty(src: &[u8], from: usize) -> bool {
    let end = line_end(src, from);
    src.get(from..end).is_none_or(|rest| {
        let t = rest
            .iter()
            .position(|&c| !matches!(c, b' ' | b'\t' | b'\r'))
            .and_then(|p| rest.get(p));
        matches!(t, None | Some(b'#' | b';'))
    })
}

fn scan_python(src: &[u8]) -> Spans {
    let mut s = Spans::default();
    let mut i = 0;
    let mut depth = 0usize;
    // Whether the next token starts a statement.
    let mut stmt_start = true;
    while let Some(&b) = src.get(i) {
        match b {
            b'#' => {
                let end = line_end(src, i);
                s.comments.push((i, end));
                i = end;
            }
            b'\n' => {
                if depth == 0 {
                    stmt_start = true;
                }
                i += 1;
            }
            b' ' | b'\t' | b'\r' | b'\x0c' => i += 1,
            b'\\' => {
                // A line continuation: the statement goes on.
                i += 2;
            }
            _ if (b == b'\'' || b == b'"' || is_ident_byte(b))
                && ident_boundary(src, i)
                && python_quote(src, i).is_some() =>
            {
                let q = python_quote(src, i).unwrap_or(i);
                let quote = src.get(q).copied().unwrap_or(b'"');
                let run = run_of(src, q, quote);
                let (from, content_end, end) = if run >= 3 {
                    let (ce, e) = long_string_end(src, q + 3, quote, 3, true);
                    (q + 3, ce, e)
                } else if run == 2 {
                    (q + 1, q + 1, q + 2)
                } else {
                    let (ce, e) = quoted_end(src, q + 1, quote, true);
                    (q + 1, ce, e.max(q + 1))
                };
                if stmt_start && depth == 0 && rest_of_line_is_empty(src, end) {
                    // A docstring, or a string that is a statement of its own.
                    s.comments.push((i, end));
                } else {
                    s.strings.push((from, content_end));
                }
                stmt_start = false;
                i = end;
            }
            b'(' | b'[' | b'{' => {
                depth += 1;
                stmt_start = false;
                i += 1;
            }
            b')' | b']' | b'}' => {
                depth = depth.saturating_sub(1);
                stmt_start = false;
                i += 1;
            }
            b';' => {
                stmt_start = depth == 0;
                i += 1;
            }
            _ if is_ident_byte(b) => {
                i = skip_ident(src, i);
                stmt_start = false;
            }
            _ => {
                stmt_start = false;
                i += 1;
            }
        }
    }
    s
}

#[cfg(test)]
mod tests;
