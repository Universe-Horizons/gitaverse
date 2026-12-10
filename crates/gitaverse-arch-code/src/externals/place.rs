//! Whether a string literal stands where the code keeps or tests a host: the rule that lets a
//! bare catalogue host (`"gitlab.com"`) count as a use of its product.
//!
//! A bare host is only a name, and user-facing text names hosts too: a clone dialog's hint
//! `("GitLab", "gitlab.com")`, a label, a placeholder, a tooltip. Being bound to a constant proves
//! nothing (that hint is a constant), and a crate's role is not known from its files, so the
//! rule asks what the code does with the literal. It is in a host's place when
//!
//! - a value is compared with it (`h == "gitlab.com"`, `"gitlab.com" != h`, `h.eq("…")`);
//! - it is the value, directly or inside `vec![…]`, an array, a tuple or a call such as
//!   `Some(…)` or `String::from(…)`, of a constant, static, variable, field or object key whose
//!   name says it holds a host or an address (`default_hosts: vec!["gitlab.com".to_owned()]`,
//!   `const API_HOST: &str = "…"`);
//! - it is an argument of a function or method whose name, or whose receiver's name, says so
//!   (`.host("…")`, `with_base_url("…")`, `hosts.push("…")`);
//! - it is what a function whose name says so returns first in its body
//!   (`fn default_host() -> &'static str { "gitlab.com" }`, `return 'gitlab.com'`).
//!
//! A name says so when one of its words (split at `_`, `-` and lower-to-upper case changes) is
//! one of [`HOST_WORDS`]. Everything else is not a host's place: a match arm's value, a value
//! after another statement, a literal bound to `hint`, `label`, `CLONE_PROVIDERS` or any other
//! name, an argument of `label(…)` or `tooltip(…)`.
//!
//! A miss costs a `Heuristic` find the URLs of the same code usually give anyway; a false find
//! puts a system in the diagram that the program never talks to.

use crate::lex::Lexed;
use crate::text::is_ident_byte;

/// The words that make a name say it holds a host or an address.
const HOST_WORDS: [&str; 18] = [
    "host",
    "hosts",
    "hostname",
    "hostnames",
    "url",
    "urls",
    "uri",
    "uris",
    "endpoint",
    "endpoints",
    "domain",
    "domains",
    "origin",
    "origins",
    "server",
    "servers",
    "base",
    "api",
];

/// Methods that compare their receiver with their argument.
const COMPARISONS: [&str; 3] = ["eq", "ne", "eq_ignore_ascii_case"];

/// How far back, in bytes, the code before a literal is read; a literal further than this from
/// the start of its statement is not in a host's place.
const REACH: usize = 4096;

/// Whether the string literal whose content is `text[a..b]` stands where the code keeps or tests
/// a host (see the module documentation). `a` and `b` are offsets of `lexed`'s texts.
pub(crate) fn in_host_place(lexed: &Lexed, a: usize, b: usize) -> bool {
    let code = lexed.code.as_bytes();
    compared_after(code, b) || from_before(lexed, literal_start(code, a))
}

/// Whether `name` says it holds a host or an address.
pub(crate) fn names_a_host(name: &str) -> bool {
    words(name).iter().any(|w| HOST_WORDS.contains(&w.as_str()))
}

/// The words of an identifier, in lower case: split at `_`, `-`, `$` and where a lower-case
/// letter or a digit is followed by an upper-case one (`apiBaseURL`: api, base, url).
fn words(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut prev_lower = false;
    for c in name.chars() {
        if c == '_' || c == '-' || c == '$' {
            if !word.is_empty() {
                out.push(std::mem::take(&mut word));
            }
            prev_lower = false;
            continue;
        }
        if c.is_ascii_uppercase() && prev_lower && !word.is_empty() {
            out.push(std::mem::take(&mut word));
        }
        prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        word.push(c.to_ascii_lowercase());
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

/// The offset where the literal's token starts: before its opening quote, its raw-string `#`s
/// and its prefix letters (`r`, `b`, `c`).
fn literal_start(code: &[u8], a: usize) -> usize {
    let mut i = a;
    if i > 0 && matches!(code.get(i - 1), Some(b'"' | b'\'' | b'`')) {
        i -= 1;
    }
    while i > 0 && code.get(i - 1) == Some(&b'#') {
        i -= 1;
    }
    let mut letters = 0;
    while letters < 2 && i > 0 && matches!(code.get(i - 1), Some(b'r' | b'b' | b'c')) {
        i -= 1;
        letters += 1;
    }
    i
}

/// Whether `==` or `!=` follows the literal whose content ends at `b`.
fn compared_after(code: &[u8], b: usize) -> bool {
    let mut i = b;
    while matches!(code.get(i), Some(b'"' | b'\'' | b'`' | b'#')) {
        i += 1;
    }
    while code.get(i).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
    }
    matches!(
        (code.get(i), code.get(i + 1)),
        (Some(b'=' | b'!'), Some(b'='))
    )
}

/// Whether the code before the literal that starts at `start` puts it in a host's place.
fn from_before(lexed: &Lexed, start: usize) -> bool {
    let code = lexed.code.as_bytes();
    let floor = start.saturating_sub(REACH);
    let mut depth = 0_usize;
    let mut i = start;
    while i > floor {
        i -= 1;
        let Some(&c) = code.get(i) else {
            return false;
        };
        match c {
            b')' | b']' => depth += 1,
            b'}' if depth > 0 => depth += 1,
            b'(' | b'[' | b'{' if depth > 0 => depth -= 1,
            // The end of the statement before.
            b'}' | b';' if depth == 0 => return false,
            b'(' => {
                if call_names_a_host(code, i) {
                    return true;
                }
            }
            // A body's value: the place is the function's.
            b'{' => return function_name(code, floor, i).is_some_and(|n| names_a_host(&n)),
            b'=' if depth == 0 => {
                let prev = i.checked_sub(1).and_then(|p| code.get(p)).copied();
                let next = code.get(i + 1).copied();
                // `==`, `!=`, `===`, `!==`: a comparison. `=>`: a match arm's or an arrow's
                // value. `<=`, `+=` and the like: no binding.
                return match (prev, next) {
                    (Some(b'=' | b'!'), _) => true,
                    (_, Some(b'>' | b'='))
                    | (
                        Some(b'<' | b'>' | b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'^'),
                        _,
                    ) => false,
                    _ => binding_name(lexed, floor, i).is_some_and(|n| names_a_host(&n)),
                };
            }
            b':' if depth == 0 => {
                if i > 0 && code.get(i - 1) == Some(&b':') {
                    i -= 1;
                    continue;
                }
                return key_before(lexed, i).is_some_and(|n| names_a_host(&n));
            }
            _ => {}
        }
    }
    false
}

/// Whether the call whose `(` is at `open` compares, or names a host in its function's or its
/// receiver's name (`hosts.push(`, `.with_host(`); a tuple or a grouping has no name.
fn call_names_a_host(code: &[u8], open: usize) -> bool {
    let mut end = skip_space_back(code, open);
    if end > 0 && code.get(end - 1) == Some(&b'!') {
        end -= 1;
    }
    let Some((from, callee)) = ident_ending(code, end) else {
        return false;
    };
    if COMPARISONS.contains(&callee.as_str()) || names_a_host(&callee) {
        return true;
    }
    let dot = skip_space_back(code, from);
    dot > 0
        && code.get(dot - 1) == Some(&b'.')
        && ident_ending(code, skip_space_back(code, dot - 1))
            .is_some_and(|(_, receiver)| names_a_host(&receiver))
}

/// The name a single `=` at `eq` binds: the name before the type annotation (`const NAME: T =`,
/// `let name: T =`), else the name just before the `=` (`self.host =`, `placeholder=`).
fn binding_name(lexed: &Lexed, floor: usize, eq: usize) -> Option<String> {
    let code = lexed.code.as_bytes();
    let mut depth = 0_usize;
    let mut i = eq;
    while i > floor {
        i -= 1;
        match code.get(i).copied()? {
            b')' | b']' | b'>' => depth += 1,
            b'(' | b'[' | b'<' if depth > 0 => depth -= 1,
            b';' | b'{' | b'}' | b',' | b'(' | b'[' if depth == 0 => break,
            b':' if depth == 0 => {
                if i > 0 && code.get(i - 1) == Some(&b':') {
                    i -= 1;
                    continue;
                }
                return ident_ending(code, skip_space_back(code, i)).map(|(_, n)| n);
            }
            _ => {}
        }
    }
    ident_ending(code, skip_space_back(code, eq)).map(|(_, n)| n)
}

/// The key a single `:` at `colon` follows: a name (`host:`) or a quoted key (`"baseURL":`).
fn key_before(lexed: &Lexed, colon: usize) -> Option<String> {
    let code = lexed.code.as_bytes();
    let end = skip_space_back(code, colon);
    if end > 0 && matches!(code.get(end - 1), Some(b'"' | b'\'')) {
        let close = end - 1;
        let k = lexed.strings.partition_point(|&(_, b)| b < close);
        let &(a, b) = lexed.strings.get(k)?;
        return (b == close).then(|| lexed.no_comments.get(a..b).map(str::to_owned))?;
    }
    ident_ending(code, end).map(|(_, n)| n)
}

/// The name of the function whose body opens at `open` (`fn name`, `function name`), if the
/// code between the statement before it and `open` declares one.
fn function_name(code: &[u8], floor: usize, open: usize) -> Option<String> {
    let mut i = open;
    while i > floor && !matches!(code.get(i - 1), Some(b';' | b'{' | b'}')) {
        i -= 1;
    }
    let mut keyword = false;
    while i < open {
        if !code.get(i).copied().is_some_and(is_ident_byte) {
            i += 1;
            continue;
        }
        let from = i;
        while i < open && code.get(i).copied().is_some_and(is_ident_byte) {
            i += 1;
        }
        let token = code.get(from..i)?;
        if keyword {
            return ident_ending(code, i).map(|(_, n)| n);
        }
        keyword = token == b"fn" || token == b"function";
    }
    None
}

/// The offset just after the last non-space byte before `at`.
fn skip_space_back(code: &[u8], at: usize) -> usize {
    let mut i = at;
    while i > 0 && code.get(i - 1).is_some_and(u8::is_ascii_whitespace) {
        i -= 1;
    }
    i
}

/// The identifier that ends at `end`, with its start; `None` when none does or it starts with a
/// digit.
fn ident_ending(code: &[u8], end: usize) -> Option<(usize, String)> {
    let mut from = end;
    while from > 0 && code.get(from - 1).copied().is_some_and(is_ident_byte) {
        from -= 1;
    }
    let name = code.get(from..end)?;
    if name.is_empty() || name.first().is_some_and(u8::is_ascii_digit) {
        return None;
    }
    String::from_utf8(name.to_vec()).ok().map(|n| (from, n))
}
