//! Turns runtime data into JSON-safe, redacted, bounded data for the diagnostics bundle (port of
//! `maintenance/sanitize.ts`): secrets and credential URLs are redacted (kernel `redact` and the
//! credential-key rules of `redact_value`), the user's home directory becomes `~`, long strings,
//! wide arrays and deep objects are cut. Pure; never fails.
//!
//! The input is a `serde_json::Value` (TS `unknown`): the JavaScript-only inputs of the TS
//! version (cycles, `Error`, `Uint8Array`, `Date`, `bigint`, functions, symbols, getters and
//! proxies) cannot occur, so their markers do not exist here (see `PARITY.md`).

use std::collections::BTreeMap;
use std::sync::OnceLock;

use gitaverse_kernel::{DetailValue, REDACTED, redact, redact_value};
use regex::Regex;
use serde_json::{Map, Number, Value};

/// A value after sanitising (TS `Safe`): plain JSON.
pub type Safe = Value;

/// Limits applied by [`sanitize`] (TS `SanitizeLimits`; `Default` is TS
/// `defaultSanitizeLimits`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SanitizeLimits {
    /// Longest string kept, in UTF-16 code units (the TS `length`).
    pub max_string: usize,
    /// Array elements kept.
    pub max_array: usize,
    /// Object keys kept.
    pub max_keys: usize,
    /// Containers nested deeper are replaced by a marker.
    pub max_depth: usize,
    /// Total containers visited.
    pub max_nodes: usize,
}

impl Default for SanitizeLimits {
    /// Generous for logs, small enough to keep a bundle shareable.
    fn default() -> Self {
        Self {
            max_string: 2000,
            max_array: 200,
            max_keys: 100,
            max_depth: 8,
            max_nodes: 50_000,
        }
    }
}

/// Options of [`sanitize`] (TS `{ home?, limits? }`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SanitizeOptions {
    /// Replaced by `~` everywhere (the user's home directory).
    pub home: Option<String>,
    /// The limits.
    pub limits: SanitizeLimits,
}

/// Containers nested this deep are `[Truncated]` after the kernel's key-based redaction (TS
/// `redact` runs before the walk and truncates at the kernel's depth limit).
const KERNEL_REDACT_MAX_DEPTH: usize = 16;

/// Token formats that are credentials wherever they appear in text.
fn known_tokens() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?-u:\b)(?:gh[pousr]_[A-Za-z0-9]{20,}|github_pat_[A-Za-z0-9_]{20,}|glpat-[A-Za-z0-9_-]{16,}|xox[abprs]-[A-Za-z0-9-]{10,}|AKIA[0-9A-Z]{16}|eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{5,})",
        )
        .ok()
    })
    .as_ref()
}

/// `password=...`, `token: ...` and similar assignments in log lines.
fn credential_assignment() -> Option<&'static Regex> {
    static RE: OnceLock<Option<Regex>> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?i)(?-u:\b)((?:access[_-]?|refresh[_-]?|auth[_-]?)?token|password|passwd|passphrase|secret|api[_-]?key)(\s*[=:]\s*)("[^"]*"|'[^']*'|[^\s,;&]+)"#,
        )
        .ok()
    })
    .as_ref()
}

/// Redacts credentials inside free text (TS `redactString`): the kernel's patterns (registered
/// secrets, URL userinfo, credential query parameters, `Authorization` headers) plus well-known
/// token formats and `password=...` style assignments, which diagnostics shared outside the
/// machine must not carry.
pub(crate) fn redact_string(s: &str) -> String {
    let text = redact(s).into_owned();
    let text = match known_tokens() {
        Some(re) => re.replace_all(&text, REDACTED).into_owned(),
        // The patterns are constants; a pattern that does not compile hides the whole text.
        None => return REDACTED.to_owned(),
    };
    match credential_assignment() {
        Some(re) => re
            .replace_all(&text, |c: &regex::Captures<'_>| {
                format!(
                    "{}{}{REDACTED}",
                    c.get(1).map_or("", |m| m.as_str()),
                    c.get(2).map_or("", |m| m.as_str())
                )
            })
            .into_owned(),
        None => REDACTED.to_owned(),
    }
}

/// Replaces the user's home directory in text (TS `homeScrubber`); see [`home_scrubber`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HomeScrubber {
    /// The spellings of the home directory, in TS order (as given, `/`-separated,
    /// `\`-separated), without duplicates; empty for the identity.
    variants: Vec<Vec<char>>,
    /// Windows paths compare case-insensitively.
    ignore_case: bool,
}

/// Whether `c` ends a path (the TS lookahead after the home directory: end of text, a
/// separator, whitespace, a quote, a backtick, `:`, `;`, `,`, `)` or `]`).
fn is_path_boundary(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '\\' | '/' | '"' | '\'' | '`' | ':' | ';' | ',' | ')' | ']'
        )
}

fn same_char(a: char, b: char, ignore_case: bool) -> bool {
    if a == b {
        return true;
    }
    if !ignore_case {
        return false;
    }
    let mut la = a.to_lowercase();
    let mut lb = b.to_lowercase();
    match (la.next(), la.next(), lb.next(), lb.next()) {
        (Some(x), None, Some(y), None) => x == y,
        _ => false,
    }
}

impl HomeScrubber {
    /// `s` with every occurrence of the home directory that ends on a path boundary replaced
    /// by `~` (`/home/a` does not match inside `/home/ab`).
    pub fn scrub(&self, s: &str) -> String {
        if self.variants.is_empty() {
            return s.to_owned();
        }
        let chars: Vec<char> = s.chars().collect();
        let mut out = String::with_capacity(s.len());
        let mut i = 0;
        while i < chars.len() {
            let matched = self.variants.iter().find(|v| {
                let end = i + v.len();
                end <= chars.len()
                    && chars[i..end]
                        .iter()
                        .zip(v.iter())
                        .all(|(&a, &b)| same_char(a, b, self.ignore_case))
                    && chars.get(end).is_none_or(|&c| is_path_boundary(c))
            });
            if let Some(v) = matched {
                out.push('~');
                i += v.len();
            } else {
                out.push(chars[i]);
                i += 1;
            }
        }
        out
    }
}

/// A scrubber replacing `home` (and its forward and backslash spellings) by `~` in text,
/// matching on a path boundary only. The identity without a home or with one shorter than two
/// characters once trailing separators are removed. Windows homes (a drive letter or a
/// backslash) match case-insensitively.
pub fn home_scrubber(home: Option<&str>) -> HomeScrubber {
    let identity = HomeScrubber {
        variants: Vec::new(),
        ignore_case: false,
    };
    let Some(home) = home else { return identity };
    let trimmed = home.trim_end_matches(['\\', '/']);
    if trimmed.encode_utf16().count() < 2 {
        return identity;
    }
    let mut variants: Vec<Vec<char>> = Vec::new();
    for v in [
        trimmed.to_owned(),
        trimmed.replace('\\', "/"),
        trimmed.replace('/', "\\"),
    ] {
        let v: Vec<char> = v.chars().collect();
        if !variants.contains(&v) {
            variants.push(v);
        }
    }
    let bytes = trimmed.as_bytes();
    let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    HomeScrubber {
        variants,
        ignore_case: drive || trimmed.contains('\\'),
    }
}

/// Cuts `s` to `max` UTF-16 code units (the TS `length`) without splitting a surrogate pair,
/// noting how many units were cut (`abc… [+3 chars]`).
pub fn truncate(s: &str, max: usize) -> String {
    let total = s.encode_utf16().count();
    if total <= max {
        return s.to_owned();
    }
    let (head, units) = utf16_prefix(s, max);
    format!("{head}… [+{} chars]", total - units)
}

/// The longest prefix of `s` of at most `max` UTF-16 code units that does not split a
/// surrogate pair, and its length in code units.
pub(crate) fn utf16_prefix(s: &str, max: usize) -> (&str, usize) {
    let mut units = 0;
    let mut byte_end = 0;
    for (i, c) in s.char_indices() {
        let next = units + c.len_utf16();
        if next > max {
            break;
        }
        units = next;
        byte_end = i + c.len_utf8();
    }
    (&s[..byte_end], units)
}

/// Whether the kernel's key-based redaction (`redact_value`) treats `key` as a credential key.
fn is_credential_key(key: &str) -> bool {
    let probe = DetailValue::Map(BTreeMap::from([(
        key.to_owned(),
        DetailValue::Text("x".to_owned()),
    )]));
    match redact_value(&probe) {
        DetailValue::Map(m) => m.get(key).and_then(DetailValue::as_str) == Some(REDACTED),
        _ => false,
    }
}

/// Whether the kernel redacts a value under a credential key (anything but `null` and `""`).
fn redactable(v: &Value) -> bool {
    !matches!(v, Value::Null) && !matches!(v, Value::String(s) if s.is_empty())
}

struct Walker<'a> {
    limits: SanitizeLimits,
    scrub: &'a HomeScrubber,
    nodes: usize,
}

impl Walker<'_> {
    fn text(&self, s: &str) -> String {
        truncate(&self.scrub.scrub(&redact_string(s)), self.limits.max_string)
    }

    fn walk(&mut self, v: &Value, depth: usize) -> Safe {
        match v {
            Value::String(s) => Value::String(self.text(s)),
            // `-0` would not survive JSON (TS serialises it as `0`).
            Value::Number(n) => match n.as_f64() {
                Some(f) if f == 0.0 && !n.is_i64() && !n.is_u64() => Value::Number(Number::from(0)),
                _ => Value::Number(n.clone()),
            },
            Value::Bool(_) | Value::Null => v.clone(),
            Value::Array(_) | Value::Object(_) if depth >= KERNEL_REDACT_MAX_DEPTH => {
                Value::String(self.text("[Truncated]"))
            }
            Value::Array(items) => {
                if let Some(marker) = self.enter(depth) {
                    return marker;
                }
                let mut out: Vec<Safe> = items
                    .iter()
                    .take(self.limits.max_array)
                    .map(|x| self.walk(x, depth + 1))
                    .collect();
                if items.len() > self.limits.max_array {
                    out.push(Value::String(format!(
                        "[+{} more]",
                        items.len() - self.limits.max_array
                    )));
                }
                Value::Array(out)
            }
            Value::Object(entries) => {
                if let Some(marker) = self.enter(depth) {
                    return marker;
                }
                let mut out = Map::new();
                for (n, (k, x)) in entries.iter().enumerate() {
                    if n + 1 > self.limits.max_keys {
                        out.insert("…".to_owned(), Value::String("[+more keys]".to_owned()));
                        break;
                    }
                    let value = if is_credential_key(k) && redactable(x) {
                        Value::String(self.text(REDACTED))
                    } else {
                        self.walk(x, depth + 1)
                    };
                    out.insert(self.text(k), value);
                }
                Value::Object(out)
            }
        }
    }

    /// Counts a container; the marker replacing it when a limit is reached.
    fn enter(&mut self, depth: usize) -> Option<Safe> {
        self.nodes += 1;
        if self.nodes > self.limits.max_nodes {
            return Some(Value::String("[Truncated: too large]".to_owned()));
        }
        if depth >= self.limits.max_depth {
            return Some(Value::String("[Truncated: too deep]".to_owned()));
        }
        None
    }
}

/// Sanitises `value` (see the module documentation): credential keys and secrets in text are
/// redacted, the home directory becomes `~`, strings, arrays, keys, depth and the total number
/// of containers are bounded by `o.limits`.
pub fn sanitize(value: &Value, o: &SanitizeOptions) -> Safe {
    let scrub = home_scrubber(o.home.as_deref());
    let mut walker = Walker {
        limits: o.limits,
        scrub: &scrub,
        nodes: 0,
    };
    walker.walk(value, 0)
}

/// [`sanitize`] of any serialisable value; `"[unserializable]"` when it cannot be represented
/// as JSON.
pub(crate) fn sanitize_serialize<T: serde::Serialize + ?Sized>(
    value: &T,
    o: &SanitizeOptions,
) -> Safe {
    match serde_json::to_value(value) {
        Ok(v) => sanitize(&v, o),
        Err(_) => Value::String("[unserializable]".to_owned()),
    }
}
