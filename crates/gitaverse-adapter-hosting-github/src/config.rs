//! Endpoint resolution and input validation: which REST, GraphQL and web URLs serve a host, and
//! which user-supplied names may be placed into a URL path or a search query (port of
//! `config.ts`).

pub(crate) use gitaverse_hosting_common::js::trim as js_trim;
use gitaverse_hosting_common::js::{encode_uri_component, is_js_whitespace, utf16_len};
use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use gitaverse_ports::HostedRepoId;
use url::Url;

/// The resolved endpoints of one GitHub installation (TS `Endpoints`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoints {
    /// REST base without a trailing `/` (`https://api.github.com`,
    /// `https://ghe.example.com/api/v3`).
    pub rest: String,
    /// GraphQL endpoint.
    pub graphql: String,
    /// Web origin (`https://github.com`), used for OAuth endpoints and web links.
    pub web: String,
    /// The origin of `rest`; requests (and redirects) never leave it.
    pub origin: String,
}

/// An `InvalidArgument` error with a `github.*` message key.
pub(crate) fn invalid(message: Message) -> AppError {
    AppError::new(ErrorCode::InvalidArgument, message)
}

const DOT_COM_HOSTS: [&str; 3] = ["github.com", "www.github.com", "api.github.com"];

/// Lower-cases a host, trims it and drops one trailing dot.
pub(crate) fn normalize_host(host: &str) -> String {
    let lower = js_trim(host).to_lowercase();
    match lower.strip_suffix('.') {
        Some(stripped) => stripped.to_owned(),
        None => lower,
    }
}

/// Whether `host` is github.com (or an alias of it).
pub(crate) fn is_dot_com(host: &str) -> bool {
    let h = normalize_host(host);
    DOT_COM_HOSTS.contains(&h.as_str()) || h == "ssh.github.com"
}

/// GitHub Enterprise Cloud with data residency (`octocorp.ghe.com`).
pub(crate) fn is_ghe_cloud(host: &str) -> bool {
    normalize_host(host).ends_with(".ghe.com")
}

fn invalid_base(fallback: &'static str) -> AppError {
    invalid(Message::new("github.config.baseUrl", fallback))
}

fn invalid_host() -> AppError {
    invalid(Message::new("github.config.host", "Invalid host name."))
}

fn parse_base(base_url: &str) -> Result<Url> {
    let url = Url::parse(base_url)
        .map_err(|_| invalid_base("The GitHub base URL is not a valid URL."))?;
    if url.scheme() != "https" && url.scheme() != "http" {
        return Err(invalid_base("The GitHub base URL must be http or https."));
    }
    if !url.username().is_empty() || url.password().is_some() {
        return Err(invalid_base(
            "The GitHub base URL must not contain credentials.",
        ));
    }
    Ok(url)
}

/// `new URL(x).origin` of a parsed URL.
fn origin_of(url: &Url) -> String {
    url.origin().ascii_serialization()
}

/// The origin of `url` text, or the text itself when it does not parse (it always does here:
/// the callers pass origins and origin-prefixed paths).
fn origin_of_text(url: &str) -> String {
    Url::parse(url).map_or_else(|_| url.to_owned(), |u| origin_of(&u))
}

/// The endpoints for `host`, optionally overridden by `base_url` (web or API URL).
///
/// - github.com: `https://api.github.com`, GraphQL `https://api.github.com/graphql`.
/// - `*.ghe.com`: `https://api.<host>`.
/// - GitHub Enterprise Server: `https://<host>/api/v3` and `https://<host>/api/graphql`.
/// - A `base_url` ending in `/api/v3` is taken as the REST base; `https://api.github.com` and
///   `https://api.*.ghe.com` bases use the `/graphql` form; any other base gets `/api/v3`
///   appended.
///
/// # Errors
///
/// `InvalidArgument` for an empty host or one with whitespace, `/`, `\`, `@`, `?` or `#`, and
/// for a base URL that does not parse, is not `http`/`https` or carries credentials (the
/// credentials never reach the error).
pub fn resolve_endpoints(host: &str, base_url: Option<&str>) -> Result<Endpoints> {
    let h = normalize_host(host);
    if h.is_empty()
        || h.chars()
            .any(|c| is_js_whitespace(c) || matches!(c, '/' | '\\' | '@' | '?' | '#'))
    {
        return Err(invalid_host());
    }
    let Some(base_url) = base_url else {
        if is_dot_com(&h) {
            return Ok(from_api_host(
                "https://api.github.com",
                "https://github.com",
            ));
        }
        let own = parse_base(&format!("https://{h}")).map_err(|_| invalid_host())?;
        if is_ghe_cloud(&h) {
            let api = parse_base(&format!("https://api.{h}")).map_err(|_| invalid_host())?;
            return Ok(from_api_host(&origin_of(&api), &origin_of(&own)));
        }
        let own_origin = origin_of(&own);
        return Ok(from_ghes(&own_origin, &own_origin));
    };
    let url = parse_base(base_url)?;
    let origin = origin_of(&url);
    let path = url.path().trim_end_matches('/');
    let lower_host = url.host_str().unwrap_or_default().to_lowercase();
    if lower_host == "api.github.com" {
        return Ok(from_api_host(&origin, "https://github.com"));
    }
    if let Some(web_host) = lower_host.strip_prefix("api.")
        && lower_host.ends_with(".ghe.com")
    {
        return Ok(from_api_host(
            &origin,
            &format!("{}://{web_host}", url.scheme()),
        ));
    }
    if let Some(root) = path.strip_suffix("/api/v3") {
        return Ok(from_ghes(&format!("{origin}{root}"), &origin));
    }
    if let Some(root) = path.strip_suffix("/api/graphql") {
        return Ok(from_ghes(&format!("{origin}{root}"), &origin));
    }
    Ok(from_ghes(&format!("{origin}{path}"), &origin))
}

fn from_api_host(api: &str, web: &str) -> Endpoints {
    Endpoints {
        rest: api.to_owned(),
        graphql: format!("{api}/graphql"),
        web: web.to_owned(),
        origin: origin_of_text(api),
    }
}

/// `root` is the instance root (scheme, host and optional sub-path); REST lives under
/// `/api/v3`.
fn from_ghes(root: &str, web: &str) -> Endpoints {
    Endpoints {
        rest: format!("{root}/api/v3"),
        graphql: format!("{root}/api/graphql"),
        web: web.to_owned(),
        origin: origin_of_text(root),
    }
}

fn is_name_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')
}

/// `/^[A-Za-z0-9][A-Za-z0-9._-]*$/`.
fn is_owner_segment(s: &str) -> bool {
    let bytes = s.as_bytes();
    bytes.first().is_some_and(u8::is_ascii_alphanumeric) && bytes.iter().all(|&b| is_name_byte(b))
}

/// `/^[A-Za-z0-9._-]+$/`.
fn is_name_segment(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(is_name_byte)
}

/// Validates a repository id and returns the `owner/name` URL path (each segment encoded).
pub(crate) fn repo_path(id: &HostedRepoId) -> Result<String> {
    if !is_owner_segment(&id.owner) || id.owner.contains("..") || id.owner.ends_with('.') {
        return Err(invalid(
            Message::new("github.repo.owner", "Invalid repository owner: {owner}")
                .with_param("owner", id.owner.as_str()),
        ));
    }
    if !is_name_segment(&id.name) || id.name == "." || id.name == ".." {
        return Err(invalid(
            Message::new("github.repo.name", "Invalid repository name: {name}")
                .with_param("name", id.name.as_str()),
        ));
    }
    Ok(format!(
        "{}/{}",
        encode_uri_component(&id.owner),
        encode_uri_component(&id.name)
    ))
}

/// `/^[A-Za-z0-9](?:[A-Za-z0-9-]|\[bot\])*$/`.
fn login_pattern(login: &str) -> bool {
    let bytes = login.as_bytes();
    if !bytes.first().is_some_and(u8::is_ascii_alphanumeric) {
        return false;
    }
    let mut rest = bytes.get(1..).unwrap_or_default();
    while let Some((&b, tail)) = rest.split_first() {
        if b.is_ascii_alphanumeric() || b == b'-' {
            rest = tail;
        } else if let Some(tail) = rest.strip_prefix(b"[bot]") {
            rest = tail;
        } else {
            return false;
        }
    }
    true
}

/// Whether `login` is safe to embed in a search qualifier or URL path.
pub(crate) fn valid_login(login: &str) -> bool {
    // The pattern is ASCII-only, so the byte length is the JavaScript length of any match.
    !login.is_empty() && login.len() <= 100 && login_pattern(login)
}

/// Validates a login; the error names what it was used for.
pub(crate) fn check_login<'a>(login: &'a str, what: &str) -> Result<&'a str> {
    if valid_login(login) {
        Ok(login)
    } else {
        Err(invalid(
            Message::new("github.login", "Invalid {what}: {login}")
                .with_param("what", what)
                .with_param("login", login),
        ))
    }
}

/// `Number.MAX_SAFE_INTEGER`.
pub(crate) const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// Validates a positive integer pull request or issue number (at most
/// `Number.MAX_SAFE_INTEGER`, as in TypeScript).
pub(crate) fn check_number(n: u64) -> Result<u64> {
    if n > 0 && n <= MAX_SAFE_INTEGER {
        Ok(n)
    } else {
        Err(invalid(
            Message::new("github.number", "Invalid number: {n}").with_param("n", n.to_string()),
        ))
    }
}

/// Validates a git ref name for use in a URL path or search qualifier (no control, space or
/// git-illegal characters, no `..`, no leading or trailing `/`).
pub(crate) fn check_ref(reference: &str) -> Result<&str> {
    let bad_char = |c: char| {
        c < '\u{20}'
            || c == '\u{7f}'
            || is_js_whitespace(c)
            || matches!(c, '~' | '^' | ':' | '?' | '*' | '[' | '\\')
    };
    let len = utf16_len(reference);
    if len == 0
        || len > 1024
        || reference.chars().any(bad_char)
        || reference.contains("..")
        || reference.starts_with('/')
        || reference.ends_with('/')
    {
        return Err(invalid(Message::new("github.ref", "Invalid ref name.")));
    }
    Ok(reference)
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

/// Parses an opaque cursor (a page number) back; `None` is page 1.
pub(crate) fn parse_cursor(cursor: Option<&str>) -> Result<u32> {
    let Some(cursor) = cursor else {
        return Ok(1);
    };
    if is_page_number(cursor) {
        cursor
            .parse()
            .map_err(|_| invalid(Message::new("github.cursor", "Invalid page cursor.")))
    } else {
        Err(invalid(Message::new(
            "github.cursor",
            "Invalid page cursor.",
        )))
    }
}

/// `/^[1-9]\d{0,5}$/`.
pub(crate) fn is_page_number(text: &str) -> bool {
    let bytes = text.as_bytes();
    (1..=6).contains(&bytes.len())
        && bytes.first().is_some_and(|&b| (b'1'..=b'9').contains(&b))
        && bytes.iter().all(u8::is_ascii_digit)
}

#[cfg(test)]
mod tests;
