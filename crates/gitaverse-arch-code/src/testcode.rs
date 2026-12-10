//! Test code inside Rust source files. It says what the tests talk to, not what the program does,
//! so no detector of source text reads it.
//!
//! Every item under `#[cfg(test)]` or `#[cfg(all(test, …))]` is blanked (a space for each byte,
//! line breaks kept, so line numbers hold): from the attribute to the end of the item it stands
//! on, which is the matching `}` of the item's first `{`, or its `;` when that comes before any
//! `{`, and never past the end of the block the attribute is in. An inner `#![cfg(test)]` blanks
//! the rest of its block. Braces are found on the masked text, so a brace in a string or a
//! comment does not count.
//!
//! A module declared without a body under such an attribute (`#[cfg(test)] mod props;`) has its
//! file elsewhere: [`module_files`] names where, and the detectors read nothing from there.

use crate::lex::{Lang, lex};
use crate::text::{blank, into_text};

/// A Rust source text without its test items.
#[derive(Debug, Clone)]
pub(crate) struct Stripped {
    /// The text with every test item blanked.
    pub(crate) text: String,
    /// The names of the modules declared as test modules without a body.
    pub(crate) test_modules: Vec<String>,
}

/// `text` (Rust source) without its test items; see the module documentation.
pub(crate) fn strip_test_items(text: &str) -> Stripped {
    let lexed = lex(text, Lang::Rust);
    let code = lexed.code.as_bytes();
    let mut ranges = Vec::new();
    let mut test_modules = Vec::new();
    let mut i = 0;
    while let Some(p) = find_byte(code, b'#', i) {
        let Some((inner, close)) = attribute_at(code, p) else {
            i = p + 1;
            continue;
        };
        let body = attribute_body(code, p, close);
        if is_cfg_test(&body) {
            let end = if inner {
                block_end(code, close + 1)
            } else {
                item_end(code, close + 1, &mut test_modules)
            };
            ranges.push((p, end));
            i = end.max(close + 1);
        } else {
            i = close + 1;
        }
    }
    if ranges.is_empty() {
        return Stripped {
            text: text.to_owned(),
            test_modules,
        };
    }
    let mut bytes = text.as_bytes().to_vec();
    for (a, b) in ranges {
        blank(&mut bytes, a, b);
    }
    Stripped {
        text: into_text(bytes),
        test_modules,
    }
}

/// Where the file of the module `name`, declared in the file `declaring`, lives: `(the module's
/// file, the prefix of its directory)`. Next to the declaring file when that is `mod.rs`,
/// `lib.rs` or `main.rs`, inside the directory named after it otherwise.
pub(crate) fn module_files(declaring: &str, name: &str) -> (String, String) {
    let name = name.strip_prefix("r#").unwrap_or(name);
    let (dir, file) = declaring.rsplit_once('/').unwrap_or(("", declaring));
    let stem = file.strip_suffix(".rs").unwrap_or(file);
    let base = if matches!(stem, "mod" | "lib" | "main") {
        dir.to_owned()
    } else if dir.is_empty() {
        stem.to_owned()
    } else {
        format!("{dir}/{stem}")
    };
    if base.is_empty() {
        (format!("{name}.rs"), format!("{name}/"))
    } else {
        (format!("{base}/{name}.rs"), format!("{base}/{name}/"))
    }
}

fn find_byte(s: &[u8], b: u8, from: usize) -> Option<usize> {
    s.get(from..)?
        .iter()
        .position(|&x| x == b)
        .map(|p| from + p)
}

fn skip_ws(s: &[u8], mut i: usize) -> usize {
    while s.get(i).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
    }
    i
}

/// The attribute starting at `p` (`#`): `(inner, index of its closing ']')`.
fn attribute_at(code: &[u8], p: usize) -> Option<(bool, usize)> {
    let mut j = skip_ws(code, p + 1);
    let inner = code.get(j) == Some(&b'!');
    if inner {
        j = skip_ws(code, j + 1);
    }
    if code.get(j) != Some(&b'[') {
        return None;
    }
    Some((inner, matching(code, j, b'[', b']')?))
}

/// The attribute's text between `[` and `]`, without whitespace.
fn attribute_body(code: &[u8], p: usize, close: usize) -> String {
    let open = find_byte(code, b'[', p).unwrap_or(close);
    code.get(open + 1..close)
        .unwrap_or_default()
        .iter()
        .filter(|b| !b.is_ascii_whitespace())
        .map(|&b| char::from(b))
        .collect()
}

/// Whether an attribute body (whitespace removed) is `cfg(test)` or `cfg(all(test, …))`.
pub(crate) fn is_cfg_test(body: &str) -> bool {
    let Some(inner) = body.strip_prefix("cfg(").and_then(|b| b.strip_suffix(')')) else {
        return false;
    };
    if inner == "test" {
        return true;
    }
    inner
        .strip_prefix("all(")
        .and_then(|b| b.strip_suffix(')'))
        .is_some_and(|args| top_level_args(args).any(|a| a == "test"))
}

/// The comma-separated arguments of `args` at parenthesis depth 0.
fn top_level_args(args: &str) -> impl Iterator<Item = &str> {
    let mut depth = 0i32;
    let mut start = 0;
    let mut parts = Vec::new();
    for (i, c) in args.char_indices() {
        match c {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(args.get(start..i).unwrap_or(""));
                start = i + 1;
            }
            _ => {}
        }
    }
    parts.push(args.get(start..).unwrap_or(""));
    parts.into_iter()
}

/// The index of the delimiter that closes the one at `open`.
fn matching(code: &[u8], open: usize, o: u8, c: u8) -> Option<usize> {
    let mut depth = 0usize;
    for (k, &b) in code.iter().enumerate().skip(open) {
        if b == o {
            depth += 1;
        } else if b == c {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return Some(k);
            }
        }
    }
    None
}

/// The end (exclusive) of the block that holds `from`: the index of its closing `}`, or the end.
fn block_end(code: &[u8], from: usize) -> usize {
    let mut depth = 0usize;
    for (k, &b) in code.iter().enumerate().skip(from) {
        match b {
            b'{' => depth += 1,
            b'}' if depth == 0 => return k,
            b'}' => depth -= 1,
            _ => {}
        }
    }
    code.len()
}

/// The end (exclusive) of the item that starts after an attribute closing at `from - 1`; records
/// a module declared without a body.
fn item_end(code: &[u8], from: usize, modules: &mut Vec<String>) -> usize {
    // Further attributes of the same item.
    let mut k = skip_ws(code, from);
    while code.get(k) == Some(&b'#') {
        match attribute_at(code, k) {
            Some((false, close)) => k = skip_ws(code, close + 1),
            _ => break,
        }
    }
    if let Some(name) = module_declaration(code, k) {
        modules.push(name);
    }
    let mut depth = 0i32;
    let mut j = k;
    while let Some(&b) = code.get(j) {
        match b {
            b'(' | b'[' => depth += 1,
            b')' | b']' => {
                depth -= 1;
                if depth < 0 {
                    // The attribute stood inside an argument list: stop at its end.
                    return j;
                }
            }
            b'{' => return matching(code, j, b'{', b'}').map_or(code.len(), |c| c + 1),
            // The end of the block the attribute is in.
            b'}' => return j,
            b';' if depth == 0 => return j + 1,
            _ => {}
        }
        j += 1;
    }
    code.len()
}

/// The name of a module declared without a body at `k` (`pub(crate) mod name;`).
fn module_declaration(code: &[u8], k: usize) -> Option<String> {
    let mut words = Vec::new();
    let mut i = k;
    // Up to six words and the parenthesised visibility before the `;`.
    for _ in 0..8 {
        i = skip_ws(code, i);
        match code.get(i) {
            Some(b';') => break,
            Some(b'(') => i = matching(code, i, b'(', b')')? + 1,
            Some(&b) if b.is_ascii_alphanumeric() || b == b'_' || b == b'#' => {
                let start = i;
                while code
                    .get(i)
                    .is_some_and(|&c| c.is_ascii_alphanumeric() || c == b'_' || c == b'#')
                {
                    i += 1;
                }
                words.push(String::from_utf8_lossy(code.get(start..i)?).into_owned());
            }
            _ => return None,
        }
    }
    if code.get(i) != Some(&b';') {
        return None;
    }
    match words.as_slice() {
        [m, name] | [_, m, name] if m == "mod" => Some(name.clone()),
        _ => None,
    }
}

#[cfg(test)]
mod tests;
