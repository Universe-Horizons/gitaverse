//! [`Secret`] and redaction. Port of `packages/kernel/src/secret.ts`.
//!
//! Redaction needs to know secret values, so [`Secret::new`] records every secret in a bounded,
//! process-wide [`SecretRegistry`] that [`redact`] consults. Besides registered secrets,
//! [`redact`] removes URL credentials (`scheme://user:pass@host`; a bare SSH user name such as
//! `ssh://git@host` is kept), credential query parameters and `Authorization` /
//! `Proxy-Authorization` header values. [`redact_value`] also blanks values stored under
//! credential-like keys (`password`, `token`, `authorization`, ...).
//!
//! The patterns are hand-written scanners that match exactly what the TypeScript regular
//! expressions match (ASCII case-insensitive, JavaScript `\b` and `\s` semantics).

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, Mutex};

use crate::error::DetailValue;
use crate::wake::lock;

/// What every redacted span is replaced with.
pub const REDACTED: &str = "[REDACTED]";

/// What a container nested deeper than [`MAX_DEPTH`] is replaced with.
pub(crate) const TRUNCATED: &str = "[Truncated]";

/// Upper bound on remembered secrets. Secrets are few (tokens, passwords, askpass answers); the
/// bound only protects against a caller minting secrets in a loop. The oldest are forgotten
/// first.
const MAX_SECRETS: usize = 1024;

/// Containers nested deeper than this are replaced by `[Truncated]`.
pub(crate) const MAX_DEPTH: usize = 16;

/// A credential (token, password, askpass answer). Never logged, never put in argv.
///
/// It has no `Display` and no `Serialize`; `Debug` prints `Secret(***)`. Reading the value
/// needs an explicit [`Secret::expose`].
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    /// Wraps `value` and registers it in the global [`SecretRegistry`], so that [`redact`]
    /// (and therefore [`AppError`](crate::AppError)) never emits it. The empty string is
    /// wrapped but not registered: it cannot leak anything.
    pub fn new(value: impl Into<String>) -> Self {
        let value = value.into();
        SecretRegistry::global().register(&value);
        Self(value)
    }

    /// Wraps `value` **without** registering it for redaction.
    ///
    /// For values that travel through a `Secret`-typed channel (an askpass answer) but are not
    /// credentials: a user name or ssh's `yes` to a host-key prompt. Registering those would
    /// make [`redact`] mask every later occurrence of the word, process-wide. TS brands such
    /// values with a cast (`value as Secret`) without registering them.
    pub fn unregistered(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    /// The secret value. Every call site is a place where the secret may leave the core.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(***)")
    }
}

#[derive(Debug)]
struct RegistryState {
    /// Oldest first; re-registration moves a secret to the end.
    order: Vec<String>,
    /// Snapshot of `order` for readers; rebuilt lazily after a registration.
    snapshot: Option<Arc<[String]>>,
}

/// A bounded set of secret values that redaction masks (at most 1024; the oldest are forgotten
/// first, and registering a secret again refreshes it).
///
/// The process normally uses only [`SecretRegistry::global`]. Separate registries exist so that
/// tests can register arbitrary values without masking text in unrelated, concurrent tests.
#[derive(Debug)]
pub struct SecretRegistry {
    state: Mutex<RegistryState>,
}

static GLOBAL: SecretRegistry = SecretRegistry::new();

impl Default for SecretRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl SecretRegistry {
    /// An empty registry.
    pub const fn new() -> Self {
        Self {
            state: Mutex::new(RegistryState {
                order: Vec::new(),
                snapshot: None,
            }),
        }
    }

    /// The process-wide registry used by [`Secret::new`] and [`redact`].
    pub fn global() -> &'static Self {
        &GLOBAL
    }

    /// Remembers `value` (ignored when empty).
    pub fn register(&self, value: &str) {
        if value.is_empty() {
            return;
        }
        let mut state = lock(&self.state);
        if let Some(pos) = state.order.iter().position(|s| s == value) {
            state.order.remove(pos);
        }
        state.order.push(value.to_owned());
        if state.order.len() > MAX_SECRETS {
            state.order.remove(0);
        }
        state.snapshot = None;
    }

    /// Number of remembered secrets.
    pub fn len(&self) -> usize {
        lock(&self.state).order.len()
    }

    /// Whether no secret is remembered.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn snapshot(&self) -> Arc<[String]> {
        let mut state = lock(&self.state);
        if let Some(snapshot) = &state.snapshot {
            return Arc::clone(snapshot);
        }
        let snapshot: Arc<[String]> = state.order.clone().into();
        state.snapshot = Some(Arc::clone(&snapshot));
        snapshot
    }

    /// Redacts one string with this registry's secrets, then the structural credential
    /// patterns (see the module documentation).
    pub fn redact<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let secrets = self.snapshot();
        let masked = mask_secrets(text, &secrets);
        let step = apply(masked, redact_url_credentials);
        let step = apply(step, redact_credential_query);
        apply(step, redact_authorization)
    }
}

/// Returns `text` with credentials removed: registered secrets, URL userinfo, credential query
/// parameters and `Authorization` header values. Never fails; borrows when nothing changed.
pub fn redact(text: &str) -> Cow<'_, str> {
    SecretRegistry::global().redact(text)
}

/// Returns a deep copy of `value` with credentials removed: every string is passed through
/// [`redact`], values under credential-like keys become `[REDACTED]` (unless null or empty), and
/// containers nested deeper than 16 levels become `[Truncated]`.
pub fn redact_value(value: &DetailValue) -> DetailValue {
    redact_value_at(value, 0)
}

fn redact_value_at(value: &DetailValue, depth: usize) -> DetailValue {
    match value {
        DetailValue::Text(s) => DetailValue::Text(redact(s).into_owned()),
        DetailValue::Null | DetailValue::Bool(_) | DetailValue::Int(_) => value.clone(),
        DetailValue::List(_) | DetailValue::Map(_) if depth >= MAX_DEPTH => {
            DetailValue::Text(TRUNCATED.to_owned())
        }
        DetailValue::List(items) => DetailValue::List(
            items
                .iter()
                .map(|item| redact_value_at(item, depth + 1))
                .collect(),
        ),
        DetailValue::Map(entries) => DetailValue::Map(
            entries
                .iter()
                .map(|(k, v)| (k.clone(), redact_keyed(k, v, depth + 1)))
                .collect::<BTreeMap<_, _>>(),
        ),
    }
}

/// Redacts `value` stored under `key` at nesting `depth`.
pub(crate) fn redact_keyed(key: &str, value: &DetailValue, depth: usize) -> DetailValue {
    let blank = !matches!(value, DetailValue::Null)
        && !matches!(value, DetailValue::Text(s) if s.is_empty());
    if blank && is_credential_key(key) {
        return DetailValue::Text(REDACTED.to_owned());
    }
    redact_value_at(value, depth)
}

/// Object keys whose values are credentials regardless of shape (ASCII case-insensitive).
fn is_credential_key(key: &str) -> bool {
    const KEYS: [&str; 27] = [
        "authorization",
        "proxy-authorization",
        "password",
        "passwd",
        "passphrase",
        "token",
        "accesstoken",
        "access_token",
        "refreshtoken",
        "refresh_token",
        "idtoken",
        "id_token",
        "privatetoken",
        "private_token",
        "secret",
        "clientsecret",
        "client_secret",
        "cookie",
        "set-cookie",
        "apikey",
        "api-key",
        "api_key",
        "privatekey",
        "private-key",
        "private_key",
        "credential",
        "credentials",
    ];
    KEYS.iter().any(|k| k.eq_ignore_ascii_case(key))
}

fn apply(input: Cow<'_, str>, f: fn(&str) -> Option<String>) -> Cow<'_, str> {
    match f(&input) {
        Some(changed) => Cow::Owned(changed),
        None => input,
    }
}

/// Masks every occurrence of every secret, including overlapping ones: covered bytes are
/// marked first and each maximal covered run becomes one marker, so no secret can survive inside
/// or across the unmasked fragments.
fn mask_secrets<'a>(text: &'a str, secrets: &[String]) -> Cow<'a, str> {
    let mut covered: Option<Vec<bool>> = None;
    for secret in secrets {
        let mut from = 0;
        while let Some(found) = text.get(from..).and_then(|rest| rest.find(secret.as_str())) {
            let start = from + found;
            let end = start + secret.len();
            let marks = covered.get_or_insert_with(|| vec![false; text.len()]);
            if let Some(range) = marks.get_mut(start..end) {
                range.fill(true);
            }
            // Overlapping occurrences: continue one character after this start.
            from = start
                + text
                    .get(start..)
                    .and_then(|r| r.chars().next())
                    .map_or(1, char::len_utf8);
        }
    }
    let Some(marks) = covered else {
        return Cow::Borrowed(text);
    };
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < marks.len() {
        let is_covered = marks.get(i).copied().unwrap_or(false);
        let start = i;
        while i < marks.len() && marks.get(i).copied().unwrap_or(false) == is_covered {
            i += 1;
        }
        if is_covered {
            out.push_str(REDACTED);
        } else {
            // Covered runs start and end on character boundaries (they are whole matches).
            out.push_str(text.get(start..i).unwrap_or_default());
        }
    }
    Cow::Owned(out)
}

/// JavaScript `\w` (ASCII word characters).
fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// JavaScript `\s`.
fn is_js_space(c: char) -> bool {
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

/// `\b` before a word character at byte `p`.
fn word_start(bytes: &[u8], p: usize) -> bool {
    p == 0 || bytes.get(p - 1).is_none_or(|&b| !is_word_byte(b))
}

fn starts_with_ignore_case(hay: &[u8], needle: &[u8]) -> bool {
    hay.get(..needle.len())
        .is_some_and(|h| h.eq_ignore_ascii_case(needle))
}

/// End (exclusive) of the longest run, from `from`, of characters for which `keep` holds.
fn scan_chars(text: &str, from: usize, keep: impl Fn(char) -> bool) -> usize {
    let mut end = from;
    for c in text.get(from..).unwrap_or_default().chars() {
        if !keep(c) {
            break;
        }
        end += c.len_utf8();
    }
    end
}

/// Applies `matcher` at every byte position, left to right, like a global regular-expression
/// replace: a match `(end, replacement)` replaces `text[p..end]` and scanning resumes at `end`.
fn replace_all(
    text: &str,
    matcher: impl Fn(&str, usize) -> Option<(usize, String)>,
) -> Option<String> {
    let mut out = String::new();
    let mut last = 0;
    let mut changed = false;
    let mut p = 0;
    while p < text.len() {
        match matcher(text, p) {
            Some((end, replacement)) if end > p => {
                if text.get(p..end) != Some(replacement.as_str()) {
                    out.push_str(text.get(last..p).unwrap_or_default());
                    out.push_str(&replacement);
                    last = end;
                    changed = true;
                }
                p = end;
            }
            _ => p += 1,
        }
    }
    if !changed {
        return None;
    }
    out.push_str(text.get(last..).unwrap_or_default());
    Some(out)
}

/// `\b([a-z][a-z0-9+.-]*://)([^/?#@\s]+)@` (case-insensitive). SSH-family schemes keep a bare
/// user name (the login account, never a credential); a `user:password` pair and every other
/// scheme's userinfo are redacted whole, because hosts accept a token as the user name.
fn redact_url_credentials(text: &str) -> Option<String> {
    replace_all(text, |text, p| {
        let bytes = text.as_bytes();
        if !bytes.get(p)?.is_ascii_alphabetic() || !word_start(bytes, p) {
            return None;
        }
        let mut q = p + 1;
        while bytes
            .get(q)
            .is_some_and(|&c| c.is_ascii_alphanumeric() || matches!(c, b'+' | b'.' | b'-'))
        {
            q += 1;
        }
        if bytes.get(q..q + 3) != Some(b"://".as_slice()) {
            return None;
        }
        let scheme_end = q + 3;
        let user_end = scan_chars(text, scheme_end, |c| {
            !matches!(c, '/' | '?' | '#' | '@') && !is_js_space(c)
        });
        if user_end == scheme_end || bytes.get(user_end) != Some(&b'@') {
            return None;
        }
        let scheme = text.get(p..scheme_end)?;
        let userinfo = text.get(scheme_end..user_end)?;
        let ssh = ["ssh://", "git+ssh://", "ssh+git://"]
            .iter()
            .any(|s| s.eq_ignore_ascii_case(scheme));
        let replacement = if ssh && !userinfo.contains(':') {
            format!("{scheme}{userinfo}@")
        } else {
            format!("{scheme}{REDACTED}@")
        };
        Some((user_end + 1, replacement))
    })
}

/// `([?&](?:access_token|...|signature)=)[^&#\s]+` (case-insensitive).
fn redact_credential_query(text: &str) -> Option<String> {
    const NAMES: [&str; 14] = [
        "access_token",
        "refresh_token",
        "id_token",
        "private_token",
        "token",
        "password",
        "passwd",
        "client_secret",
        "api_key",
        "api-key",
        "apikey",
        "key",
        "sig",
        "signature",
    ];
    replace_all(text, |text, p| {
        let bytes = text.as_bytes();
        if !matches!(bytes.get(p)?, b'?' | b'&') {
            return None;
        }
        let rest = bytes.get(p + 1..)?;
        NAMES.iter().find_map(|name| {
            if !starts_with_ignore_case(rest, name.as_bytes())
                || rest.get(name.len()) != Some(&b'=')
            {
                return None;
            }
            let value_start = p + 1 + name.len() + 1;
            let value_end = scan_chars(text, value_start, |c| {
                !matches!(c, '&' | '#') && !is_js_space(c)
            });
            if value_end == value_start {
                return None;
            }
            let prefix = text.get(p..value_start)?;
            Some((value_end, format!("{prefix}{REDACTED}")))
        })
    })
}

/// `\b((?:proxy-)?authorization[ \t]*[:=][ \t]*)((?:basic|bearer|...)[ \t]+)?[^\r\n]*`
/// (case-insensitive). A well-known auth scheme (and its original spacing) is kept.
fn redact_authorization(text: &str) -> Option<String> {
    const SCHEMES: [&str; 7] = [
        "basic",
        "bearer",
        "token",
        "digest",
        "negotiate",
        "ntlm",
        "aws4-hmac-sha256",
    ];
    let is_blank = |b: &u8| matches!(b, b' ' | b'\t');
    replace_all(text, |text, p| {
        let bytes = text.as_bytes();
        if !bytes.get(p)?.is_ascii_alphabetic() || !word_start(bytes, p) {
            return None;
        }
        let rest = bytes.get(p..)?;
        let mut q = if starts_with_ignore_case(rest, b"proxy-authorization") {
            p + "proxy-authorization".len()
        } else if starts_with_ignore_case(rest, b"authorization") {
            p + "authorization".len()
        } else {
            return None;
        };
        while bytes.get(q).is_some_and(is_blank) {
            q += 1;
        }
        if !matches!(bytes.get(q), Some(b':' | b'=')) {
            return None;
        }
        q += 1;
        while bytes.get(q).is_some_and(is_blank) {
            q += 1;
        }
        let prefix_end = q;
        let mut scheme_end = prefix_end;
        for scheme in SCHEMES {
            if starts_with_ignore_case(bytes.get(q..)?, scheme.as_bytes()) {
                let mut r = q + scheme.len();
                let spaces = r;
                while bytes.get(r).is_some_and(is_blank) {
                    r += 1;
                }
                if r > spaces {
                    scheme_end = r;
                    break;
                }
            }
        }
        let mut end = scheme_end;
        while bytes.get(end).is_some_and(|b| !matches!(b, b'\r' | b'\n')) {
            end += 1;
        }
        let kept = text.get(p..scheme_end)?;
        Some((end, format!("{kept}{REDACTED}")))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn r(text: &str) -> String {
        redact(text).into_owned()
    }

    fn map(entries: &[(&str, DetailValue)]) -> DetailValue {
        DetailValue::Map(
            entries
                .iter()
                .map(|(k, v)| ((*k).to_owned(), v.clone()))
                .collect(),
        )
    }

    fn text(s: &str) -> DetailValue {
        DetailValue::Text(s.to_owned())
    }

    #[test]
    fn returns_the_same_string_wrapped() {
        let s = Secret::new("pa55word-kernel-unit");
        assert_eq!(s.expose(), "pa55word-kernel-unit");
        assert_eq!(format!("{s:?}"), "Secret(***)");
    }

    #[test]
    fn an_unregistered_secret_is_wrapped_but_not_masked() {
        let s = Secret::unregistered("kernel-unregistered-value-7Qx");
        assert_eq!(s.expose(), "kernel-unregistered-value-7Qx");
        assert_eq!(format!("{s:?}"), "Secret(***)");
        assert_eq!(
            r("said kernel-unregistered-value-7Qx"),
            "said kernel-unregistered-value-7Qx"
        );
    }

    #[test]
    fn does_not_register_the_empty_string() {
        let reg = SecretRegistry::new();
        reg.register("");
        assert!(reg.is_empty());
        assert_eq!(reg.redact("unchanged"), "unchanged");
        let _empty = Secret::new("");
        assert_eq!(r("unchanged"), "unchanged");
    }

    #[test]
    fn masks_registered_secrets_everywhere_including_overlaps_and_repeats() {
        let reg = SecretRegistry::new();
        reg.register("abcXYZ1");
        reg.register("XYZ1qq");
        assert_eq!(
            reg.redact("pre abcXYZ1qq post abcXYZ1"),
            format!("pre {REDACTED} post {REDACTED}")
        );
    }

    #[test]
    fn prefers_masking_the_longer_secret_when_one_contains_another() {
        let reg = SecretRegistry::new();
        reg.register("zq7");
        reg.register("zq7-longer-77");
        assert_eq!(
            reg.redact("x=zq7-longer-77;zq7"),
            format!("x={REDACTED};{REDACTED}")
        );
    }

    #[test]
    fn url_credentials() {
        let cases = [
            (
                "https://user:pw@github.com/o/r.git",
                format!("https://{REDACTED}@github.com/o/r.git"),
            ),
            (
                "http://ghp_token@host:8080/x",
                format!("http://{REDACTED}@host:8080/x"),
            ),
            ("ssh://git@host/x", "ssh://git@host/x".to_owned()),
            (
                "ssh://git@host:7999/p/r.git",
                "ssh://git@host:7999/p/r.git".to_owned(),
            ),
            ("git+ssh://git@host/x", "git+ssh://git@host/x".to_owned()),
            ("SSH+GIT://git@host/x", "SSH+GIT://git@host/x".to_owned()),
            ("ssh://git:pw@host/x", format!("ssh://{REDACTED}@host/x")),
            ("sshx://git@host/x", format!("sshx://{REDACTED}@host/x")),
            ("https://git@host/x", format!("https://{REDACTED}@host/x")),
            (
                "fatal: unable to access 'https://u:p@h.example/': 403",
                format!("fatal: unable to access 'https://{REDACTED}@h.example/': 403"),
            ),
            (
                "https://host/path?q=a@b",
                "https://host/path?q=a@b".to_owned(),
            ),
            (
                "git@github.com:o/r.git",
                "git@github.com:o/r.git".to_owned(),
            ),
            ("no url here", "no url here".to_owned()),
        ];
        for (input, expected) in cases {
            assert_eq!(r(input), expected, "{input}");
        }
    }

    #[test]
    fn credential_query_parameters() {
        let cases = [
            (
                "https://h/x?access_token=abc&x=1",
                format!("https://h/x?access_token={REDACTED}&x=1"),
            ),
            (
                "https://h/x?a=1&private_token=zz#frag",
                format!("https://h/x?a=1&private_token={REDACTED}#frag"),
            ),
            (
                "https://h/x?PASSWORD=p",
                format!("https://h/x?PASSWORD={REDACTED}"),
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(r(input), expected, "{input}");
        }
    }

    #[test]
    fn authorization_headers() {
        let cases = [
            (
                "Authorization: Bearer abc.def",
                format!("Authorization: Bearer {REDACTED}"),
            ),
            (
                "authorization: basic dXNlcg==",
                format!("authorization: basic {REDACTED}"),
            ),
            (
                "Proxy-Authorization: Negotiate YII=",
                format!("Proxy-Authorization: Negotiate {REDACTED}"),
            ),
            (
                "Authorization: rawtoken",
                format!("Authorization: {REDACTED}"),
            ),
            (
                "Authorization:\tBearer\tx y z",
                format!("Authorization:\tBearer\t{REDACTED}"),
            ),
            (
                "http.extraHeader=Authorization: token ghp_x",
                format!("http.extraHeader=Authorization: token {REDACTED}"),
            ),
            (
                "a\nAuthorization: Bearer x\r\nb",
                format!("a\nAuthorization: Bearer {REDACTED}\r\nb"),
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(r(input), expected, "{input:?}");
        }
    }

    #[test]
    fn handles_unicode_and_paths_with_spaces_untouched() {
        let t = "C:\\Users\\Zoë Ü\\my repo\\file name.txt ünïcødé 😀";
        assert_eq!(r(t), t);
        assert!(matches!(redact(t), Cow::Borrowed(_)));
    }

    #[test]
    fn redact_value_equals_redact_for_strings() {
        assert_eq!(
            redact_value(&text("https://u:p@h/")),
            text(&r("https://u:p@h/"))
        );
    }

    #[test]
    fn passes_primitives_through() {
        for v in [
            DetailValue::Int(1),
            DetailValue::Bool(true),
            DetailValue::Null,
        ] {
            assert_eq!(redact_value(&v), v);
        }
    }

    #[test]
    fn deep_copies_plain_objects_and_arrays_without_mutating_input() {
        let input = map(&[
            ("a", DetailValue::from(vec!["https://u:p@h/x"])),
            ("b", map(&[("c", text("ok"))])),
        ]);
        let out = redact_value(&input);
        assert_eq!(
            out,
            map(&[
                (
                    "a",
                    DetailValue::List(vec![text(&format!("https://{REDACTED}@h/x"))])
                ),
                ("b", map(&[("c", text("ok"))])),
            ])
        );
        let DetailValue::Map(m) = &input else {
            unreachable!()
        };
        assert_eq!(m["a"], DetailValue::from(vec!["https://u:p@h/x"]));
    }

    #[test]
    fn blanks_credential_like_keys_but_keeps_empty_or_nullish_values() {
        let input = map(&[
            ("password", text("x")),
            ("Token", DetailValue::Int(42)),
            ("access_token", text("y")),
            ("apiKey", text("k")),
            ("api-key", text("k")),
            ("cookie", text("c")),
            ("credentials", map(&[("user", text("u"))])),
            ("passphrase", text("")),
            ("secret", DetailValue::Null),
            ("clientSecret", DetailValue::Null),
            ("username", text("alice")),
        ]);
        assert_eq!(
            redact_value(&input),
            map(&[
                ("password", text(REDACTED)),
                ("Token", text(REDACTED)),
                ("access_token", text(REDACTED)),
                ("apiKey", text(REDACTED)),
                ("api-key", text(REDACTED)),
                ("cookie", text(REDACTED)),
                ("credentials", text(REDACTED)),
                ("passphrase", text("")),
                ("secret", DetailValue::Null),
                ("clientSecret", DetailValue::Null),
                ("username", text("alice")),
            ])
        );
    }

    #[test]
    fn truncates_very_deep_structures() {
        let mut deep = map(&[("leaf", text("x"))]);
        for _ in 0..40 {
            deep = map(&[("next", deep)]);
        }
        let json = serde_json::to_string(&redact_value(&deep)).unwrap();
        assert!(json.contains(TRUNCATED));
    }

    #[test]
    fn forgets_the_oldest_secrets_beyond_the_registry_bound() {
        let reg = SecretRegistry::new();
        reg.register("first-secret-registered");
        for i in 0..1100 {
            reg.register(&format!("bulk-secret-{i:05}"));
        }
        assert_eq!(reg.redact("bulk-secret-01099"), REDACTED);
        assert_eq!(
            reg.redact("first-secret-registered"),
            "first-secret-registered"
        );
    }

    #[test]
    fn re_registering_refreshes_a_secret() {
        let reg = SecretRegistry::new();
        reg.register("refreshed-secret");
        for i in 0..1000 {
            reg.register(&format!("r-{i:05}"));
        }
        reg.register("refreshed-secret");
        for i in 0..100 {
            reg.register(&format!("s-{i:05}"));
        }
        assert_eq!(reg.redact("refreshed-secret"), REDACTED);
    }

    #[test]
    fn uses_the_documented_marker() {
        assert_eq!(REDACTED, "[REDACTED]");
    }

    #[test]
    fn query_parameter_is_redacted() {
        for name in [
            "access_token",
            "refresh_token",
            "id_token",
            "private_token",
            "token",
            "password",
            "passwd",
            "client_secret",
            "api_key",
            "api-key",
            "apikey",
            "key",
            "sig",
            "signature",
        ] {
            assert_eq!(
                r(&format!("https://h/p?x=1&{name}=v4lue&y=2")),
                format!("https://h/p?x=1&{name}={REDACTED}&y=2"),
                "{name}"
            );
        }
    }

    #[test]
    fn leaves_non_credential_query_parameters_alone() {
        let url = "https://h/p?tokens=1&mykey=2&page=3";
        assert_eq!(r(url), url);
    }

    #[test]
    fn authorization_variants() {
        let cases = [
            (
                "Authorization : Bearer abc",
                format!("Authorization : Bearer {REDACTED}"),
            ),
            (
                "Authorization:Bearer abc",
                format!("Authorization:Bearer {REDACTED}"),
            ),
            ("Authorization:abc", format!("Authorization:{REDACTED}")),
            (
                "authorization=Digest a=1, b=2",
                format!("authorization=Digest {REDACTED}"),
            ),
            (
                "Authorization: NTLM x",
                format!("Authorization: NTLM {REDACTED}"),
            ),
            (
                "Authorization: AWS4-HMAC-SHA256 Credential=x",
                format!("Authorization: AWS4-HMAC-SHA256 {REDACTED}"),
            ),
            (
                "Authorization: Token t",
                format!("Authorization: Token {REDACTED}"),
            ),
            // A scheme name glued to the credential is part of the credential.
            (
                "Authorization: Bearerabc",
                format!("Authorization: {REDACTED}"),
            ),
            // Not at the start of the text, with an `=` (base64 padding) inside the credential.
            (
                "> Proxy-Authorization: Basic abcdefghi=jk",
                format!("> Proxy-Authorization: Basic {REDACTED}"),
            ),
        ];
        for (input, expected) in cases {
            assert_eq!(r(input), expected, "{input:?}");
        }
    }

    #[test]
    fn credential_key_is_blanked() {
        for key in [
            "authorization",
            "Proxy-Authorization",
            "password",
            "passwd",
            "passphrase",
            "token",
            "accessToken",
            "access_token",
            "refreshToken",
            "refresh_token",
            "idToken",
            "id_token",
            "privateToken",
            "private_token",
            "secret",
            "clientSecret",
            "client_secret",
            "cookie",
            "Set-Cookie",
            "apiKey",
            "api_key",
            "privateKey",
            "private-key",
            "private_key",
            "credential",
            "credentials",
        ] {
            assert_eq!(
                redact_value(&map(&[(key, text("v"))])),
                map(&[(key, text(REDACTED))]),
                "{key}"
            );
        }
    }

    #[test]
    fn key_is_not_a_credential_key() {
        for key in [
            "tokenizer",
            "mytoken",
            "secrets_dir",
            "passwordHint",
            "cookies",
            "keyring",
        ] {
            assert_eq!(
                redact_value(&map(&[(key, text("v"))])),
                map(&[(key, text("v"))]),
                "{key}"
            );
        }
    }

    #[test]
    fn keeps_exactly_1024_secrets_the_1025th_registration_forgets_the_oldest() {
        let reg = SecretRegistry::new();
        reg.register("boundary-oldest");
        for i in 1..1024 {
            reg.register(&format!("boundary-{i:05}"));
        }
        assert_eq!(reg.redact("boundary-oldest"), REDACTED);
        reg.register("boundary-last");
        assert_eq!(reg.redact("boundary-oldest"), "boundary-oldest");
        assert_eq!(reg.redact("boundary-00001"), REDACTED);
        assert_eq!(reg.len(), 1024);
    }

    fn nest_lists(levels: usize) -> DetailValue {
        let mut v = text("leaf");
        for _ in 0..levels {
            v = DetailValue::List(vec![v]);
        }
        v
    }

    #[test]
    fn keeps_16_levels_of_containers_and_truncates_the_17th() {
        assert_eq!(redact_value(&nest_lists(16)), nest_lists(16));
        let json = serde_json::to_string(&redact_value(&nest_lists(17))).unwrap();
        assert!(json.contains(TRUNCATED));
    }

    #[test]
    fn counts_depth_through_maps_too() {
        let mut m = text("leaf");
        for _ in 0..20 {
            m = map(&[("k", m)]);
        }
        let mut inner = redact_value(&m);
        for _ in 0..16 {
            let DetailValue::Map(entries) = inner else {
                break;
            };
            inner = entries["k"].clone();
        }
        assert_eq!(inner, text(TRUNCATED));
    }

    #[test]
    fn matches_start_only_at_a_word_boundary_as_the_ts_regex_does() {
        // `\b` before the scheme or the header name: a word character (letter, digit or `_`)
        // right before it means there is no match there, exactly as in TypeScript.
        for unchanged in [
            "_https://tok@host/x",
            "9p://tok@host/x",
            "xauthorization: Bearer abc",
            "_authorization: Bearer abc",
            "1authorization: Bearer abc",
        ] {
            assert_eq!(r(unchanged), unchanged);
        }
        assert_eq!(
            r("-https://tok@host/x"),
            format!("-https://{REDACTED}@host/x")
        );
    }

    #[test]
    fn userinfo_never_spans_whitespace() {
        // A URL followed later by an e-mail address: the `@` belongs to the address.
        for unchanged in [
            "see https://example.com and mail me@example.org",
            "https://a\tb@h",
            "https://a\u{a0}b@h",
            "https://a\u{2003}b@h",
            "https://a\u{3000}b@h",
            "https://a\u{feff}b@h",
        ] {
            assert_eq!(r(unchanged), unchanged);
        }
    }

    #[test]
    fn a_registry_is_empty_until_something_is_registered() {
        let reg = SecretRegistry::new();
        assert!(reg.is_empty());
        reg.register("hunter2");
        assert!(!reg.is_empty());
    }

    #[test]
    fn redact_borrows_when_nothing_changes() {
        assert!(matches!(redact("plain text"), Cow::Borrowed(_)));
    }

    /// Markers are replaced by a character no generated secret contains, so markers cannot hide
    /// leaks.
    fn unmask(s: &str) -> String {
        s.replace(REDACTED, "\u{0}")
    }

    fn arb_secret_text() -> impl Strategy<Value = String> {
        "[^\u{0}]{1,24}"
    }

    fn arb_text() -> impl Strategy<Value = String> {
        "(?s).{0,40}"
    }

    fn arb_userinfo() -> impl Strategy<Value = String> {
        "[A-Za-z0-9._~%!$&'()*+,;=-]{1,20}"
    }

    fn arb_domain() -> impl Strategy<Value = String> {
        "[a-z][a-z0-9-]{0,10}(\\.[a-z][a-z0-9]{0,8}){0,2}\\.[a-z]{2,6}"
    }

    #[derive(Debug, Clone)]
    enum Part {
        Text(String),
        Secret(usize),
    }

    proptest! {
        #[test]
        fn never_leaks_url_userinfo_passwords(
            user in arb_userinfo(),
            pass in arb_userinfo(),
            host in arb_domain(),
        ) {
            let marker = format!("PW{pass}");
            let out = r(&format!("clone https://{user}:{marker}@{host}/r.git failed"));
            prop_assert!(!out.contains(&marker));
            let expected = format!("https://{REDACTED}@{host}/r.git");
            prop_assert!(out.contains(&expected));
        }

        #[test]
        fn never_leaks_a_registered_secret_embedded_anywhere_in_a_string(
            value in arb_secret_text(),
            prefix in arb_text(),
            suffix in arb_text(),
            copies in 0usize..=3,
        ) {
            let reg = SecretRegistry::new();
            reg.register(&value);
            let t = format!("{prefix}{}", format!("{value}{suffix}").repeat(copies + 1));
            prop_assert!(!unmask(&reg.redact(&t)).contains(&value));
        }

        #[test]
        fn never_leaks_any_of_several_overlapping_secrets(
            values in prop::collection::vec(arb_secret_text(), 1..=5),
            parts in prop::collection::vec(
                prop_oneof![arb_text().prop_map(Part::Text), (0usize..=4).prop_map(Part::Secret)],
                0..=10,
            ),
        ) {
            let reg = SecretRegistry::new();
            for v in &values {
                reg.register(v);
            }
            let t: String = parts
                .iter()
                .map(|p| match p {
                    Part::Text(s) => s.clone(),
                    Part::Secret(i) => values[i % values.len()].clone(),
                })
                .collect();
            let out = unmask(&reg.redact(&t));
            for v in &values {
                prop_assert!(!out.contains(v.as_str()));
            }
        }
    }
}
