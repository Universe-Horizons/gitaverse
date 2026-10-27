//! Small helpers of integration-core: errors, encodings, host names and JavaScript string
//! semantics (port of `integrations/internal/support.ts`).

use std::collections::BTreeMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

use gitaverse_kernel::{AppError, ErrorCode, EventBus, Message};

/// An integration error. `key` is the complete message key (`integration.<name>`, TS adds the
/// prefix at run time; kernel message keys are static). Details are added with
/// [`AppError::with_detail`], which redacts them.
pub(crate) fn integration_error(
    code: ErrorCode,
    key: &'static str,
    fallback: &'static str,
) -> AppError {
    AppError::new(code, Message::new(key, fallback))
}

/// Emits `event` on `bus`; a panicking listener is a defect of the listener and is logged with
/// `message` instead of breaking the operation (TS catches a throwing listener and logs it; a
/// listener boundary, rust-coding-standards.md §5.6).
pub(crate) fn emit_logged<E: 'static>(bus: &EventBus<E>, event: &E, message: &'static str) {
    if catch_unwind(AssertUnwindSafe(|| bus.emit(event))).is_err() {
        tracing::error!("{message}");
    }
}

const BASE64URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Base64url without padding (RFC 4648 §5), as PKCE and `state` need.
pub(crate) fn base64url(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    let push = |out: &mut String, n: u32, count: usize| {
        for i in 0..count {
            let shift = 18 - 6 * i;
            let index = usize::try_from((n >> shift) & 63).unwrap_or(0);
            out.push(char::from(BASE64URL[index]));
        }
    };
    let (chunks, remainder) = bytes.as_chunks::<3>();
    for [a, b, c] in chunks {
        let n = (u32::from(*a) << 16) | (u32::from(*b) << 8) | u32::from(*c);
        push(&mut out, n, 4);
    }
    match *remainder {
        [a] => push(&mut out, u32::from(a) << 16, 2),
        [a, b] => push(&mut out, (u32::from(a) << 16) | (u32::from(b) << 8), 3),
        _ => {}
    }
    out
}

/// JavaScript `encodeURIComponent`: everything but `A-Z a-z 0-9 - _ . ! ~ * ' ( )` is
/// percent-encoded as UTF-8.
pub(crate) fn encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(char::from(b));
        } else {
            out.push('%');
            out.push(char::from(b"0123456789ABCDEF"[usize::from(b >> 4)]));
            out.push(char::from(b"0123456789ABCDEF"[usize::from(b & 15)]));
        }
    }
    out
}

fn hex_value(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// JavaScript `decodeURIComponent`: `None` for a malformed escape or escapes that are not
/// UTF-8 (TS throws `URIError`).
pub(crate) fn decode_uri_component(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hi = bytes.get(i + 1).copied().and_then(hex_value)?;
            let lo = bytes.get(i + 2).copied().and_then(hex_value)?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// `application/x-www-form-urlencoded` body (spaces as `%20`, which every server accepts), in
/// field order.
pub(crate) fn form_encode(fields: &[(&str, &str)]) -> String {
    fields
        .iter()
        .map(|(k, v)| format!("{}={}", encode_uri_component(k), encode_uri_component(v)))
        .collect::<Vec<_>>()
        .join("&")
}

/// Parses a form-encoded body; malformed escapes keep the raw text, the first of duplicate
/// keys wins.
pub(crate) fn form_decode(text: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for part in text.split('&') {
        if part.is_empty() {
            continue;
        }
        let (raw_key, raw_value) = part.split_once('=').unwrap_or((part, ""));
        let key = safe_decode(&raw_key.replace('+', " "));
        out.entry(key)
            .or_insert_with(|| safe_decode(&raw_value.replace('+', " ")));
    }
    out
}

fn safe_decode(s: &str) -> String {
    // A malformed %-escape keeps the text as it came (it is only compared, never executed).
    decode_uri_component(s).unwrap_or_else(|| s.to_owned())
}

/// Whether `s` ends with `:` followed by one or more ASCII digits; returns the index of `:`.
fn port_suffix(s: &str) -> Option<usize> {
    let colon = s.rfind(':')?;
    let digits = &s[colon + 1..];
    (!digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())).then_some(colon)
}

/// Normalises a host for comparisons: trimmed, lower case, no trailing dot, IPv6 brackets
/// kept, default ports (`:443`, `:80`, `:22`) removed.
pub(crate) fn normalize_host(host: &str) -> String {
    let mut h = js_trim(host).to_lowercase();
    if h.ends_with('.') {
        h.pop();
    }
    // `.` right before a `:<port>` suffix.
    if let Some(colon) = port_suffix(&h)
        && colon > 0
        && h.as_bytes()[colon - 1] == b'.'
    {
        h.remove(colon - 1);
    }
    if let Some(colon) = port_suffix(&h)
        && matches!(&h[colon + 1..], "443" | "80" | "22")
    {
        h.truncate(colon);
    }
    h
}

/// The host without `:port`.
pub(crate) fn host_name(host: &str) -> &str {
    if host.starts_with('[') {
        return host.find(']').map_or(host, |close| &host[..=close]);
    }
    host.rfind(':').map_or(host, |colon| &host[..colon])
}

/// Whether `s` contains a C0 control character or DEL.
pub(crate) fn has_control_char(s: &str) -> bool {
    s.chars().any(|c| c < '\u{20}' || c == '\u{7f}')
}

/// Case-insensitive equality (owners and logins are case-insensitive on every provider).
pub(crate) fn same_text(a: &str, b: &str) -> bool {
    a == b || a.to_lowercase() == b.to_lowercase()
}

/// JavaScript `\s`: ASCII white space, NBSP, the Unicode space separators, line and paragraph
/// separators and the BOM.
pub(crate) fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// JavaScript `String.prototype.trim`.
pub(crate) fn js_trim(s: &str) -> &str {
    s.trim_matches(is_js_space)
}

/// The JavaScript `length` of `s` (UTF-16 code units).
pub(crate) fn js_len(s: &str) -> usize {
    s.chars().map(char::len_utf16).sum()
}

/// Whether `c` is a Unicode letter or number (`\p{L}` or `\p{N}`).
pub(crate) fn is_letter_or_number(c: char) -> bool {
    use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};
    matches!(
        c.general_category_group(),
        GeneralCategoryGroup::Letter | GeneralCategoryGroup::Number
    )
}

/// `s.normalize('NFKD').replace(/\p{M}+/gu, '')`: compatibility decomposition without the
/// combining marks (accents are folded: `Ü` becomes `U`).
pub(crate) fn strip_marks(s: &str) -> String {
    use unicode_normalization::UnicodeNormalization;
    use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};
    s.nfkd()
        .filter(|c| c.general_category_group() != GeneralCategoryGroup::Mark)
        .collect()
}

/// Milliseconds of a duration, saturating.
pub(crate) fn millis(d: std::time::Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
#[path = "support_tests.rs"]
mod tests;
