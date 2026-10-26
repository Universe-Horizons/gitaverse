//! Strategies for repository-relative paths and git's C-style path quoting (port of
//! `arb/paths.ts`).

use std::fmt::Write as _;

use proptest::prelude::*;

const PATH_CHARS: &[char] = &[
    'a', 'b', 'c', 'd', 'e', 'f', 'g', 'h', 'i', 'j', 'k', 'l', 'm', 'n', 'o', 'p', 'q', 'r', 's',
    't', 'u', 'v', 'w', 'x', 'y', 'z', '0', '1', '2', '3', '4', '5', '6', '7', '8', '9', 'A', 'B',
    'C', 'X', 'Y', 'Z', '.', '_', '-', '+', '=', ',', ';', '!', '@', '#', '$', '%', '&', '(', ')',
    '[', ']', '{', '}', '*', '?', '~', '^', '\'', '"', '\\', '`', ' ', '\t', '\n', '\r', '\u{1}',
    '\u{7f}', 'é', 'ñ', 'ü', '日', '本', 'ф', '😀',
];

/// `.` and `..` are not segments; TypeScript filtered them, the repair keeps the strategy free
/// of rejections.
fn repair_segment(s: String) -> String {
    if s == "." || s == ".." {
        format!("{s}_")
    } else {
        s
    }
}

fn arb_segment_text() -> BoxedStrategy<String> {
    prop::collection::vec(prop::sample::select(PATH_CHARS), 1..=10)
        .prop_map(|cs| repair_segment(cs.into_iter().collect()))
        .boxed()
}

fn arb_segment_bytes() -> BoxedStrategy<Vec<u8>> {
    let part = prop_oneof![
        arb_segment_text().prop_map(String::into_bytes),
        // Lone continuation bytes, overlong lead bytes and Latin-1 text: invalid UTF-8.
        prop::collection::vec(any::<u8>(), 1..=4).prop_map(|b| b
            .into_iter()
            .map(|x| 0x80 | (x & 0x7f))
            .collect::<Vec<u8>>()),
    ];
    prop::collection::vec(part, 1..=3)
        .prop_map(|parts| {
            let bytes = parts.concat();
            if bytes == b"." || bytes == b".." {
                [bytes, b"_".to_vec()].concat()
            } else {
                bytes
            }
        })
        .boxed()
}

/// Repository-relative paths with spaces, TAB, LF, CR, quotes, backslashes, glob characters,
/// control characters, non-ASCII and astral characters; never `.`/`..` segments or NUL. Up to
/// `max_depth` segments (TS default 4).
pub fn arb_repo_relative_path(max_depth: usize) -> BoxedStrategy<String> {
    prop::collection::vec(arb_segment_text(), 1..=max_depth.max(1))
        .prop_map(|segs| segs.join("/"))
        .boxed()
}

/// The raw bytes of such paths, possibly invalid UTF-8 (TS `allowInvalidUtf8: true`).
pub fn arb_repo_relative_path_bytes(max_depth: usize) -> BoxedStrategy<Vec<u8>> {
    prop::collection::vec(arb_segment_bytes(), 1..=max_depth.max(1))
        .prop_map(|segs| segs.join(&b'/'))
        .boxed()
}

/// Paths of plain ASCII names (`[a-z0-9_-]` segments), for tests that are not about quoting.
pub fn arb_simple_path() -> BoxedStrategy<String> {
    prop::collection::vec("[a-z0-9_-]{1,8}", 1..=3)
        .prop_map(|segs| segs.join("/"))
        .boxed()
}

/// True when git (with the default `core.quotePath=true`) quotes a path with these bytes.
pub fn needs_cquote(bytes: &[u8]) -> bool {
    bytes
        .iter()
        .any(|&b| b < 0x20 || b == b'"' || b == b'\\' || b >= 0x7f)
}

/// Quotes `path` like git's `quote_c_style` with `core.quotePath=true`: unchanged when no byte
/// needs quoting, otherwise wrapped in `"` with `\a \b \t \n \v \f \r \" \\` escapes and
/// three-digit octal for other control bytes, DEL and every byte at or above 0x80.
pub fn cquote_path(path: impl AsRef<[u8]>) -> String {
    let bytes = path.as_ref();
    if !needs_cquote(bytes) {
        return String::from_utf8_lossy(bytes).into_owned();
    }
    let mut out = String::from("\"");
    for &b in bytes {
        match b {
            0x07 => out.push_str("\\a"),
            0x08 => out.push_str("\\b"),
            0x09 => out.push_str("\\t"),
            0x0a => out.push_str("\\n"),
            0x0b => out.push_str("\\v"),
            0x0c => out.push_str("\\f"),
            0x0d => out.push_str("\\r"),
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            b if !(0x20..0x7f).contains(&b) => {
                let _ = write!(out, "\\{b:03o}");
            }
            b => out.push(char::from(b)),
        }
    }
    out.push('"');
    out
}
