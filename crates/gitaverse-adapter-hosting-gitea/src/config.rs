//! Endpoint resolution and input validation (port of `config.ts`): which REST URL serves a host,
//! and which user-supplied names may be placed into a URL path or a query string.

use gitaverse_hosting_common::js::{encode_uri_component, is_js_whitespace, utf16_len};
use gitaverse_kernel::{AppError, ErrorCode, Message, MessageParam, Result};
use gitaverse_ports::HostedRepoId;
use url::Url;

/// Resolved endpoints of one Gitea or Forgejo installation (TS `Endpoints`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoints {
    /// REST base without trailing `/` (`https://codeberg.org/api/v1`).
    pub api: String,
    /// Web root without trailing `/` (`https://codeberg.org`, `https://git.example.com/gitea`).
    pub web: String,
    /// The origin of `api`; requests (and redirects) never leave it.
    pub origin: String,
}

/// An `InvalidArgument` error with the message key `key` (TS `invalid('<key>', ...)`, whose key
/// is prefixed with `gitea.`; Rust keys are static, so callers pass the full key).
pub(crate) fn invalid(key: &'static str, fallback: &'static str) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, Message::new(key, fallback))
}

/// [`invalid`] with message parameters.
pub(crate) fn invalid_with(
    key: &'static str,
    fallback: &'static str,
    params: &[(&'static str, &str)],
) -> AppError {
    let mut message = Message::new(key, fallback);
    for (name, value) in params {
        message = message.with_param(name, MessageParam::Text((*value).to_owned()));
    }
    AppError::new(ErrorCode::InvalidArgument, message)
}

/// Lower-cases a host and drops one trailing dot (also before a `:port`), after trimming.
pub fn normalize_host(host: &str) -> String {
    let lower = host.trim_matches(is_js_whitespace).to_lowercase();
    // TS: `.replace(/\.(?=:\d+$)|\.$/, '')`, the first match only.
    for (index, c) in lower.char_indices() {
        if c != '.' {
            continue;
        }
        let rest = lower.get(index + 1..).unwrap_or_default();
        let before_port = rest
            .strip_prefix(':')
            .is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()));
        if before_port || rest.is_empty() {
            let mut out = String::with_capacity(lower.len());
            out.push_str(lower.get(..index).unwrap_or_default());
            out.push_str(rest);
            return out;
        }
    }
    lower
}

fn strip_slashes(path: &str) -> &str {
    path.trim_end_matches('/')
}

fn parse_base(base_url: &str) -> Result<Url> {
    let url = Url::parse(base_url).map_err(|_| {
        invalid(
            "gitea.config.baseUrl",
            "The Gitea base URL is not a valid URL.",
        )
    })?;
    if url.scheme() != "https" && url.scheme() != "http" {
        return Err(invalid(
            "gitea.config.baseUrl",
            "The Gitea base URL must be http or https.",
        ));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(invalid(
            "gitea.config.baseUrl",
            "The Gitea base URL must not contain credentials.",
        ));
    }
    Ok(url)
}

fn bad_host() -> AppError {
    invalid("gitea.config.host", "Invalid host name.")
}

/// The endpoints for `host`, optionally overridden by `base_url` (web or API URL).
///
/// - No `base_url`: `https://<host>/api/v1`.
/// - A `base_url` is the web root of the installation (a sub-path install such as
///   `https://example.com/gitea` is supported); a trailing `/api/v1` or `/api/swagger` is
///   removed.
///
/// # Errors
///
/// `InvalidArgument` for an invalid host or base URL (never echoing the URL, which may hold
/// credentials).
pub fn resolve_endpoints(host: &str, base_url: Option<&str>) -> Result<Endpoints> {
    let h = normalize_host(host);
    if h.is_empty()
        || h.chars()
            .any(|c| is_js_whitespace(c) || matches!(c, '/' | '\\' | '@' | '?' | '#'))
    {
        return Err(bad_host());
    }
    let (root, origin) = match base_url {
        None => {
            let parsed = Url::parse(&format!("https://{h}")).map_err(|_| bad_host())?;
            let origin = parsed.origin().ascii_serialization();
            (origin.clone(), origin)
        }
        Some(base) => {
            let url = parse_base(base)?;
            let mut path = strip_slashes(url.path()).to_owned();
            for suffix in ["/api/v1", "/api/swagger"] {
                if path.to_lowercase().ends_with(suffix)
                    && let Some(cut) = path.len().checked_sub(suffix.len())
                    && path.is_char_boundary(cut)
                {
                    path.truncate(cut);
                }
            }
            let origin = url.origin().ascii_serialization();
            (format!("{origin}{path}"), origin)
        }
    };
    Ok(Endpoints {
        api: format!("{root}/api/v1"),
        web: root,
        origin,
    })
}

/// `[A-Za-z0-9_.-]+`, not only dots, at most 255 characters.
fn valid_segment(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 255
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
        && !s.bytes().all(|b| b == b'.')
}

fn bad_owner(owner: &str) -> AppError {
    invalid_with(
        "gitea.repo.owner",
        "Invalid repository owner: {owner}",
        &[("owner", owner)],
    )
}

/// Validates a repository id and returns the `owner/name` URL path (each segment encoded).
///
/// # Errors
///
/// `InvalidArgument` for an owner or name that could escape the path.
pub(crate) fn repo_path(id: &HostedRepoId) -> Result<String> {
    if !valid_segment(&id.owner) {
        return Err(bad_owner(&id.owner));
    }
    if !valid_segment(&id.name) {
        return Err(invalid_with(
            "gitea.repo.name",
            "Invalid repository name: {name}",
            &[("name", &id.name)],
        ));
    }
    Ok(format!(
        "{}/{}",
        encode_uri_component(&id.owner),
        encode_uri_component(&id.name)
    ))
}

/// Validates an owner (user or organisation) name.
///
/// # Errors
///
/// `InvalidArgument` for an unsafe name.
pub(crate) fn check_owner(owner: &str) -> Result<&str> {
    if valid_segment(owner) {
        Ok(owner)
    } else {
        Err(bad_owner(owner))
    }
}

/// Whether `login` is safe to embed in a URL path or query value
/// (`^[A-Za-z0-9_][A-Za-z0-9_.-]*$`, at most 255 characters).
pub(crate) fn valid_login(login: &str) -> bool {
    let bytes = login.as_bytes();
    bytes.len() <= 255
        && bytes
            .first()
            .is_some_and(|b| b.is_ascii_alphanumeric() || *b == b'_')
        && bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// Validates a login; the error names what it was used for.
///
/// # Errors
///
/// `InvalidArgument` for an unsafe login.
pub(crate) fn check_login<'a>(login: &'a str, what: &str) -> Result<&'a str> {
    if valid_login(login) {
        Ok(login)
    } else {
        Err(invalid_with(
            "gitea.login",
            "Invalid {what}: {login}",
            &[("what", what), ("login", login)],
        ))
    }
}

/// The largest safe JavaScript integer (`Number.MAX_SAFE_INTEGER`).
pub(crate) const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// Validates a positive integer pull request or issue number (a safe JavaScript integer).
///
/// # Errors
///
/// `InvalidArgument` for 0 or a number above `2^53 - 1`.
pub(crate) fn check_number(n: u64) -> Result<u64> {
    if (1..=MAX_SAFE_INTEGER).contains(&n) {
        Ok(n)
    } else {
        Err(AppError::new(
            ErrorCode::InvalidArgument,
            Message::new("gitea.number", "Invalid number: {n}").with_param("n", n.to_string()),
        ))
    }
}

/// Validates a git ref name for use in a URL path or query value (no control characters,
/// white space, `~^:?*[\`, `..`, or a leading or trailing `/`).
///
/// # Errors
///
/// `InvalidArgument` for an unsafe ref.
pub(crate) fn check_ref(reference: &str) -> Result<&str> {
    let units = utf16_len(reference);
    let forbidden = |c: char| {
        c <= '\u{1f}'
            || c == '\u{7f}'
            || is_js_whitespace(c)
            || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\')
    };
    if units == 0
        || units > 1024
        || reference.chars().any(forbidden)
        || reference.contains("..")
        || reference.starts_with('/')
        || reference.ends_with('/')
    {
        return Err(invalid("gitea.ref", "Invalid ref name."));
    }
    Ok(reference)
}

/// Validates a head branch for a pull request (`:` is not allowed; the adapter adds `owner:`).
///
/// # Errors
///
/// `InvalidArgument` for an unsafe branch name.
pub(crate) fn check_branch(branch: &str) -> Result<&str> {
    check_ref(branch)
}

/// Encodes a ref (or file path) segment by segment, keeping `/`.
pub(crate) fn encode_path(path: &str) -> String {
    path.split('/')
        .map(encode_uri_component)
        .collect::<Vec<_>>()
        .join("/")
}

/// `per_page` clamped to 1..=100 (default 30).
pub(crate) fn clamp_per_page(per_page: Option<u32>) -> u32 {
    per_page.map_or(30, |n| n.clamp(1, 100))
}

/// Whether `s` is a page number `^[1-9]\d{0,5}$`.
pub(crate) fn is_page_number(s: &str) -> bool {
    let bytes = s.as_bytes();
    (1..=6).contains(&bytes.len())
        && bytes.first().is_some_and(|b| (b'1'..=b'9').contains(b))
        && bytes.iter().all(u8::is_ascii_digit)
}

/// Parses an opaque cursor (a page number) back; `None` is page 1.
///
/// # Errors
///
/// `InvalidArgument` for anything but `1..=999999` written plainly.
pub(crate) fn parse_cursor(cursor: Option<&str>) -> Result<u32> {
    let Some(cursor) = cursor else {
        return Ok(1);
    };
    if !is_page_number(cursor) {
        return Err(invalid("gitea.cursor", "Invalid page cursor."));
    }
    cursor
        .parse()
        .map_err(|_| invalid("gitea.cursor", "Invalid page cursor."))
}

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
