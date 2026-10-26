//! Validation of caller input before it becomes git argv: remote names, URLs, refspecs, ref
//! patterns, sparse paths, proxy settings and the askpass environment (port of
//! `remote/internal/validate.ts`). Everything here is pure.

use std::collections::BTreeMap;
use std::sync::LazyLock;

use gitaverse_domain::{ParseRefNameOptions, RefName, RepoRelativePath};
use gitaverse_kernel::{
    AppError, DetailValue, ErrorCode, Message, MessageParam, REDACTED, Result, redact,
};
use gitaverse_ports::ProxySettings;
use regex::Regex;

/// Upper bound of a URL or refspec in UTF-16 code units, as in TypeScript (git has none; ours
/// keeps argv and logs reasonable).
pub(crate) const MAX_ARG_LENGTH: usize = 4096;

/// Largest integer JavaScript represents exactly (`Number.MAX_SAFE_INTEGER`).
const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// Compiles one of this crate's constant patterns; `None` (never matching) only if a constant is
/// broken, which the tests catch.
pub(crate) fn pattern(source: &str) -> Option<Regex> {
    let compiled = Regex::new(source);
    debug_assert!(compiled.is_ok(), "invalid pattern {source}");
    compiled.ok()
}

/// Whether `re` matches `text` (a broken constant pattern never matches).
pub(crate) fn matches(re: &LazyLock<Option<Regex>>, text: &str) -> bool {
    re.as_ref().is_some_and(|r| r.is_match(text))
}

/// Control characters (including TAB, CR, LF) and DEL.
pub(crate) fn has_control(s: &str) -> bool {
    s.chars().any(|c| c <= '\u{1f}' || c == '\u{7f}')
}

/// Any white space (JavaScript `\s`).
fn has_space(s: &str) -> bool {
    s.chars().any(char::is_whitespace)
}

fn message(
    key: &'static str,
    fallback: &'static str,
    params: &[(&'static str, MessageParam)],
) -> Message {
    params
        .iter()
        .fold(Message::new(key, fallback), |m, (name, value)| {
            m.with_param(name, value.clone())
        })
}

/// `InvalidArgument` raised by the remote engine before git runs (`key` is the full message
/// key, `error.remote.<name>`).
pub(crate) fn invalid(
    key: &'static str,
    fallback: &'static str,
    params: &[(&'static str, MessageParam)],
    details: Vec<(&str, DetailValue)>,
) -> AppError {
    details.into_iter().fold(
        AppError::new(ErrorCode::InvalidArgument, message(key, fallback, params)),
        |e, (k, v)| e.with_detail(k, v),
    )
}

fn invalid_what(key: &'static str, fallback: &'static str, what: &str) -> AppError {
    invalid(
        key,
        fallback,
        &[("what", MessageParam::from(what))],
        Vec::new(),
    )
}

/// Length in UTF-16 code units (the TypeScript `length`).
fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

fn basic_text<'a>(value: &'a str, what: &str) -> Result<&'a str> {
    if value.is_empty() {
        return Err(invalid_what(
            "error.remote.empty",
            "The {what} is empty.",
            what,
        ));
    }
    if utf16_len(value) > MAX_ARG_LENGTH {
        return Err(invalid_what(
            "error.remote.tooLong",
            "The {what} is too long.",
            what,
        ));
    }
    if has_control(value) {
        return Err(invalid_what(
            "error.remote.control",
            "The {what} contains a control character.",
            what,
        ));
    }
    if value.starts_with('-') {
        return Err(invalid_what(
            "error.remote.dash",
            "The {what} must not start with \"-\".",
            what,
        ));
    }
    Ok(value)
}

/// A remote name as git accepts it (`refs/remotes/<name>/x` is a valid ref name), never
/// starting with `-`, without white space.
///
/// # Errors
///
/// `InvalidArgument`.
pub(crate) fn check_remote_name(name: &str) -> Result<&str> {
    let n = basic_text(name, "remote name")?;
    if has_space(n) || RefName::parse(&format!("refs/remotes/{n}/x")).is_err() {
        return Err(invalid(
            "error.remote.remoteName",
            "\"{name}\" is not a valid remote name.",
            &[("name", MessageParam::from(n))],
            Vec::new(),
        ));
    }
    Ok(n)
}

static HELPER_TRANSPORT: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"^([A-Za-z][A-Za-z0-9+.-]*)::"));

/// The transport of `<transport>::<address>` remote-helper syntax, lower-cased.
fn helper_transport(url: &str) -> Option<String> {
    HELPER_TRANSPORT
        .as_ref()?
        .captures(url)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_ascii_lowercase())
}

/// Remote helpers that run arbitrary commands or read from file descriptors.
const FORBIDDEN_TRANSPORTS: [&str; 2] = ["ext", "fd"];

static USERINFO: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"^([A-Za-z][A-Za-z0-9+.-]*)://([^/?#@\s]*)@"));

static SSH_SCHEME: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"(?i)^(?:ssh|git\+ssh|ssh\+git)$"));

/// A bare login name on an SSH-family URL (`ssh://git@host:7999/x`): not a credential.
fn ssh_user(scheme: &str, userinfo: &str) -> bool {
    matches(&SSH_SCHEME, scheme) && !userinfo.is_empty() && !userinfo.contains(':')
}

/// A remote URL or local path that may be passed to git.
///
/// Refused (`InvalidArgument`): empty, control characters, a leading `-`, the `ext::`/`fd::`
/// transports (they run programs), and any `scheme://userinfo@` URL: credentials must come
/// from askpass or the credential store (`details.reason: urlUserinfo`). The one exception is a
/// bare user name on an SSH-family URL (`ssh://git@host:7999/x`, also `git+ssh://`,
/// `ssh+git://`), which is the SSH login and which `redact()` keeps. Over HTTPS even a user
/// name alone is refused, because hosts accept a token as the user name; omit it and let
/// askpass ask. A URL `redact()` would change (a credential query parameter, a registered
/// secret) is refused with `reason: urlSecret`.
///
/// # Errors
///
/// `InvalidArgument`.
pub(crate) fn check_url(url: &str) -> Result<&str> {
    let u = basic_text(url, "URL")?;
    if let Some(transport) = helper_transport(u)
        && FORBIDDEN_TRANSPORTS.contains(&transport.as_str())
    {
        return Err(invalid(
            "error.remote.transport",
            "The \"{transport}\" transport is not allowed.",
            &[("transport", MessageParam::from(transport))],
            Vec::new(),
        ));
    }
    if u.starts_with(char::is_whitespace) {
        return Err(invalid(
            "error.remote.space",
            "The URL starts with white space.",
            &[],
            Vec::new(),
        ));
    }
    if let Some(caps) = USERINFO.as_ref().and_then(|r| r.captures(u)) {
        let scheme = caps.get(1).map_or("", |m| m.as_str());
        let userinfo = caps.get(2).map_or("", |m| m.as_str());
        if !ssh_user(scheme, userinfo) {
            return Err(invalid(
                "error.remote.urlUserinfo",
                "Credentials or a user name must not be embedded in the URL.",
                &[],
                vec![("reason", DetailValue::from("urlUserinfo"))],
            ));
        }
    }
    if redact(u) != u {
        return Err(invalid(
            "error.remote.urlSecret",
            "The URL contains a credential.",
            &[],
            vec![("reason", DetailValue::from("urlSecret"))],
        ));
    }
    Ok(u)
}

/// A configured remote name, or else a URL (anything with `:`, `/` or `\` is a URL).
///
/// # Errors
///
/// `InvalidArgument`.
pub(crate) fn check_remote_or_url(value: &str) -> Result<&str> {
    if let Ok(name) = check_remote_name(value)
        && !name.contains([':', '/', '\\'])
    {
        return Ok(name);
    }
    check_url(value)
}

static URL_WITH_USERINFO: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"(?s)^([A-Za-z][A-Za-z0-9+.-]*://)([^/?#@\s]*)@(.*)$"));

/// A configured URL as shown to the user, and whether it carried credentials.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DisplayUrl {
    /// The URL with its password and registered secrets hidden.
    pub(crate) url: String,
    /// The URL embedded userinfo or a credential.
    pub(crate) credentials: bool,
}

/// Hides the password of a configured URL (`scheme://user:pass@` → `scheme://user:[REDACTED]@`)
/// and any registered secret, keeping the user name visible.
pub(crate) fn display_url(url: &str) -> DisplayUrl {
    let Some(caps) = URL_WITH_USERINFO.as_ref().and_then(|r| r.captures(url)) else {
        let r = redact(url).into_owned();
        let credentials = r != url;
        return DisplayUrl {
            url: r,
            credentials,
        };
    };
    let scheme = caps.get(1).map_or("", |m| m.as_str());
    let userinfo = caps.get(2).map_or("", |m| m.as_str());
    let rest = caps.get(3).map_or("", |m| m.as_str());
    let shown = match userinfo.split_once(':') {
        None => userinfo.to_owned(),
        Some((user, _)) => format!("{user}:{REDACTED}"),
    };
    let tail = redact(rest);
    DisplayUrl {
        url: format!("{scheme}{shown}@{tail}"),
        credentials: true,
    }
}

fn oid_like(side: &str) -> bool {
    (4..=64).contains(&side.len()) && side.bytes().all(|b| b.is_ascii_hexdigit())
}

/// One side of a refspec (empty allowed: deletion / remote HEAD).
fn check_ref_side(side: &str, allow_pattern: bool) -> bool {
    if side.is_empty() || side == "HEAD" || oid_like(side) {
        return true;
    }
    if side.starts_with('-') {
        return false;
    }
    let full = if side.starts_with("refs/") {
        side.to_owned()
    } else {
        format!("refs/heads/{side}")
    };
    RefName::parse_with(&full, ParseRefNameOptions { allow_pattern }).is_ok()
}

/// A fetch or push refspec: `[+|^]<src>[:<dst>]`. Each side is a ref name, `HEAD`, an object
/// id or (with a `*`) a pattern; both sides must agree on having a pattern.
///
/// # Errors
///
/// `InvalidArgument`.
pub(crate) fn check_refspec(spec: &str) -> Result<&str> {
    let s = basic_text(spec, "refspec")?;
    let body = s
        .strip_prefix('+')
        .or_else(|| s.strip_prefix('^'))
        .unwrap_or(s);
    let (src, dst) = match body.split_once(':') {
        Some((a, b)) => (a, Some(b)),
        None => (body, None),
    };
    let patterns = [src, dst.unwrap_or("")]
        .iter()
        .filter(|x| x.contains('*'))
        .count();
    let pattern = patterns > 0;
    let ok_sides = !body.is_empty()
        && body != ":"
        && !has_space(body)
        && !dst.is_some_and(|d| d.contains(':'))
        && check_ref_side(src, pattern)
        && dst.is_none_or(|d| check_ref_side(d, pattern))
        && dst.is_none_or(|d| d.is_empty() || patterns != 1)
        && !(s.starts_with('^') && dst.is_some());
    if !ok_sides {
        return Err(invalid(
            "error.remote.refspec",
            "\"{refspec}\" is not a valid refspec.",
            &[("refspec", MessageParam::from(s))],
            Vec::new(),
        ));
    }
    Ok(s)
}

/// A remote ref name or short name (lease refs, delete targets, ls-remote patterns).
///
/// # Errors
///
/// `InvalidArgument`.
pub(crate) fn check_remote_ref(reference: &str, allow_pattern: bool) -> Result<&str> {
    let r = basic_text(reference, "reference")?;
    if has_space(r) || r.contains(':') || !check_ref_side(r, allow_pattern) {
        return Err(invalid(
            "error.remote.ref",
            "\"{ref}\" is not a valid reference.",
            &[("ref", MessageParam::from(r))],
            Vec::new(),
        ));
    }
    Ok(r)
}

/// A branch or tag short name for `clone --branch`.
///
/// # Errors
///
/// `InvalidArgument`.
pub(crate) fn check_branch_name(name: &str) -> Result<&str> {
    let n = basic_text(name, "branch name")?;
    if has_space(n) || RefName::parse(&format!("refs/heads/{n}")).is_err() {
        return Err(invalid(
            "error.remote.branch",
            "\"{name}\" is not a valid branch name.",
            &[("name", MessageParam::from(n))],
            Vec::new(),
        ));
    }
    Ok(n)
}

/// A positive safe integer (depth, blob limit): `1..=2^53-1`.
///
/// # Errors
///
/// `InvalidArgument`.
pub(crate) fn check_positive_int(value: u64, what: &str) -> Result<u64> {
    if value > 0 && value <= MAX_SAFE_INTEGER {
        return Ok(value);
    }
    Err(invalid_what(
        "error.remote.positive",
        "The {what} must be a positive integer.",
        what,
    ))
}

/// Sparse-checkout cone directories: repository-relative, forward slashes, no `..`, no
/// newline (they travel on stdin, one per line). Leading and trailing slashes are removed.
///
/// # Errors
///
/// `InvalidArgument`.
pub(crate) fn check_sparse_paths(paths: &[String]) -> Result<Vec<String>> {
    if paths.is_empty() {
        return Err(invalid(
            "error.remote.sparseEmpty",
            "Sparse checkout needs at least one directory.",
            &[],
            Vec::new(),
        ));
    }
    let mut out = Vec::with_capacity(paths.len());
    for p in paths {
        if has_control(p) {
            return Err(invalid(
                "error.remote.sparsePath",
                "A sparse checkout directory is invalid.",
                &[],
                Vec::new(),
            ));
        }
        let trimmed = p.trim_matches('/');
        match RepoRelativePath::parse(trimmed) {
            Ok(parsed) if !trimmed.starts_with('-') => out.push(parsed.as_str().to_owned()),
            _ => {
                return Err(invalid(
                    "error.remote.sparsePath",
                    "\"{path}\" is not a valid sparse checkout directory.",
                    &[("path", MessageParam::from(p.as_str()))],
                    Vec::new(),
                ));
            }
        }
    }
    Ok(out)
}

/// Names of the environment variables an askpass session may set (the timeout travels in the
/// environment when the helper binary runs without a launcher).
pub(crate) const ASKPASS_ENV_KEYS: [&str; 6] = [
    "GIT_ASKPASS",
    "SSH_ASKPASS",
    "SSH_ASKPASS_REQUIRE",
    "GITAVERSE_ASKPASS_SOCKET",
    "GITAVERSE_ASKPASS_TOKEN",
    "GITAVERSE_ASKPASS_TIMEOUT_MS",
];

/// The askpass environment, refused when it names anything else (no environment injection).
///
/// # Errors
///
/// `InvalidArgument`.
pub(crate) fn check_askpass_env(env: &BTreeMap<String, String>) -> Result<Vec<(String, String)>> {
    for (k, v) in env {
        if !ASKPASS_ENV_KEYS.contains(&k.as_str()) || v.contains('\0') {
            return Err(invalid(
                "error.remote.askpassEnv",
                "The askpass environment variable {name} is not allowed.",
                &[("name", MessageParam::from(k.as_str()))],
                Vec::new(),
            ));
        }
    }
    Ok(env.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
}

static PROXY_URL: LazyLock<Option<Regex>> =
    LazyLock::new(|| pattern(r"(?i)^(?:https?|socks5h?|socks4a?)://[^/?#@\s]+(?::[0-9]+)?/?$"));

/// Proxy and CA settings as environment variables (`http_proxy`, `https_proxy`, `no_proxy`,
/// `GIT_SSL_CAINFO`), in that order.
///
/// # Errors
///
/// `InvalidArgument` for a proxy URL with credentials, a path or another scheme, and for empty,
/// dash-led or control-character values.
pub(crate) fn proxy_env(p: &ProxySettings) -> Result<Vec<(String, String)>> {
    let mut env = Vec::new();
    if let Some(url) = &p.url {
        let base = basic_text(url, "proxy URL")?;
        if !matches(&PROXY_URL, base) {
            return Err(invalid(
                "error.remote.proxyUrl",
                "The proxy URL must be scheme://host:port without credentials.",
                &[],
                Vec::new(),
            ));
        }
        env.push(("http_proxy".to_owned(), base.to_owned()));
        env.push(("https_proxy".to_owned(), base.to_owned()));
    }
    if let Some(list) = &p.no_proxy {
        let base = basic_text(list, "no-proxy list")?;
        env.push(("no_proxy".to_owned(), base.to_owned()));
    }
    if let Some(path) = &p.ca_info {
        let text = path.to_str().ok_or_else(|| {
            invalid_what(
                "error.remote.control",
                "The {what} contains a control character.",
                "CA bundle path",
            )
        })?;
        let base = basic_text(text, "CA bundle path")?;
        env.push(("GIT_SSL_CAINFO".to_owned(), base.to_owned()));
    }
    Ok(env)
}

#[cfg(test)]
#[path = "validate_tests.rs"]
mod tests;
