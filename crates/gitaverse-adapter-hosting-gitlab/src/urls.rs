//! Base URLs, project paths, query strings and cursors of the GitLab REST API (v4). Port of
//! `urls.ts`.

use std::collections::BTreeMap;

use gitaverse_hosting_common::js::{encode_uri_component, is_js_whitespace};
use gitaverse_hosting_common::web::search_params;
use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use gitaverse_ports::{HostedPageQuery, HostedRepoId};
use url::Url;

use crate::errors::{gitlab_error, invalid};

/// The web root (`https://gitlab.com`, `https://host/gitlab`) and the API root below it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bases {
    /// The web root, without a trailing slash.
    pub web: String,
    /// `<web>/api/v4`.
    pub api: String,
}

impl Bases {
    fn from_web(web: String) -> Self {
        let api = format!("{web}/api/v4");
        Self { web, api }
    }
}

/// TS `hostPattern`: a DNS-like name or a bracketed IPv6 literal, then an optional `:port` of
/// up to 5 digits (ASCII, any case).
fn is_valid_host(host: &str) -> bool {
    let (name, port) = if let Some(rest) = host.strip_prefix('[') {
        let Some((inner, after)) = rest.split_once(']') else {
            return false;
        };
        if inner.is_empty()
            || !inner
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
        {
            return false;
        }
        if after.is_empty() {
            return true;
        }
        let Some(port) = after.strip_prefix(':') else {
            return false;
        };
        ("x", Some(port))
    } else {
        match host.split_once(':') {
            Some((name, port)) => (name, Some(port)),
            None => (host, None),
        }
    };
    let bytes = name.as_bytes();
    let alnum = |b: &u8| b.is_ascii_alphanumeric();
    let name_ok = match (bytes.first(), bytes.last()) {
        (Some(first), Some(last)) => {
            alnum(first)
                && alnum(last)
                && bytes
                    .iter()
                    .all(|b| b.is_ascii_alphanumeric() || *b == b'.' || *b == b'-')
        }
        _ => false,
    };
    let port_ok =
        port.is_none_or(|p| (1..=5).contains(&p.len()) && p.bytes().all(|b| b.is_ascii_digit()));
    name_ok && port_ok
}

fn bad_base_url(fallback: &'static str) -> AppError {
    invalid("hosting.gitlab.badBaseUrl", fallback)
}

/// Resolves the web and API roots. `base_url` may be the instance root, a root with a relative
/// URL path (`https://corp.example/gitlab`) or the API root itself (`.../api/v4`); credentials,
/// query and fragment in it are refused. Without `base_url`, the roots are `https://<host>`.
///
/// # Errors
///
/// `InvalidArgument` (`hosting.gitlab.badHost`, `hosting.gitlab.badBaseUrl`).
pub(crate) fn resolve_bases(host: &str, base_url: Option<&str>) -> Result<Bases> {
    let Some(base_url) = base_url else {
        if !is_valid_host(host) {
            return Err(invalid(
                "hosting.gitlab.badHost",
                "The GitLab host name is invalid.",
            ));
        }
        return Ok(Bases::from_web(format!(
            "https://{}",
            host.to_ascii_lowercase()
        )));
    };
    let Ok(url) = Url::parse(base_url) else {
        return Err(bad_base_url("The GitLab base URL is invalid."));
    };
    if !matches!(url.scheme(), "https" | "http")
        || !url.username().is_empty()
        || url.password().is_some_and(|p| !p.is_empty())
        || url.query().is_some_and(|q| !q.is_empty())
        || url.fragment().is_some_and(|f| !f.is_empty())
    {
        return Err(bad_base_url(
            "The GitLab base URL must be an http(s) URL without credentials, query or fragment.",
        ));
    }
    let path = url.path().trim_end_matches('/');
    let path = strip_suffix_ascii_ci(path, "/api/v4").unwrap_or(path);
    let origin = url.origin().ascii_serialization();
    Ok(Bases::from_web(format!("{origin}{path}")))
}

fn strip_suffix_ascii_ci<'a>(text: &'a str, suffix: &str) -> Option<&'a str> {
    let cut = text.len().checked_sub(suffix.len())?;
    let (head, tail) = (text.get(..cut)?, text.get(cut..)?);
    tail.eq_ignore_ascii_case(suffix).then_some(head)
}

/// The web root of `host` for OAuth endpoints; `None` when the host or base URL is invalid.
pub(crate) fn web_base(host: &str, base_url: Option<&str>) -> Option<String> {
    resolve_bases(host, base_url).ok().map(|b| b.web)
}

fn bad_segment(s: &str) -> bool {
    s.is_empty()
        || s == "."
        || s == ".."
        || s.chars()
            .any(|c| matches!(c, '\u{0}'..='\u{1f}' | '\u{7f}' | '\\'))
}

/// Validates a repository id (no empty or dot segments, no control characters or
/// backslashes, no slash in the name) and returns `owner/name`.
///
/// # Errors
///
/// `InvalidArgument` (`hosting.gitlab.badRepo`, detail `path`).
pub(crate) fn check_repo_id(id: &HostedRepoId) -> Result<String> {
    let full = format!("{}/{}", id.owner, id.name);
    if id.name.contains('/') || full.split('/').any(bad_segment) {
        return Err(gitlab_error(
            ErrorCode::InvalidArgument,
            Message::new("hosting.gitlab.badRepo", "The repository path is invalid."),
        )
        .with_detail("path", full));
    }
    Ok(full)
}

/// `projects/<url-encoded full path>`; slashes of nested groups become `%2F`.
///
/// # Errors
///
/// As [`check_repo_id`].
pub(crate) fn project_path(id: &HostedRepoId) -> Result<String> {
    check_repo_id(id).map(|full| format!("projects/{}", encode_uri_component(&full)))
}

/// `owner/name` split at the last slash; `None` without an owner or a name.
pub(crate) fn split_full_path(host: &str, full: &str) -> Option<HostedRepoId> {
    let slash = full.rfind('/')?;
    if slash == 0 || slash == full.len() - 1 {
        return None;
    }
    Some(HostedRepoId {
        host: host.to_owned(),
        owner: full.get(..slash)?.to_owned(),
        name: full.get(slash + 1..)?.to_owned(),
    })
}

/// Query parameters in order; `None` values are left out.
pub(crate) type Query = Vec<(&'static str, Option<String>)>;

/// Appends a query string built from the defined, non-empty values (TS `withQuery`).
pub(crate) fn with_query(path: &str, query: &[(&str, Option<String>)]) -> String {
    let mut pairs: Vec<(&str, &str)> = Vec::new();
    for (k, v) in query {
        let Some(v) = v.as_deref() else { continue };
        if v.is_empty() {
            continue;
        }
        // URLSearchParams.set: a repeated key keeps its first position and the last value.
        if let Some(slot) = pairs.iter_mut().find(|(name, _)| name == k) {
            slot.1 = v;
        } else {
            pairs.push((k, v));
        }
    }
    let text = search_params(pairs);
    if text.is_empty() {
        path.to_owned()
    } else {
        format!("{path}?{text}")
    }
}

const MAX_PAGE: u32 = 999_999;

/// Cursors are `p<page>`; opaque to callers.
pub(crate) fn encode_cursor(page: u32) -> String {
    format!("p{page}")
}

/// TS `/^[1-9]\d{0,5}$/`.
fn page_number(text: &str) -> Option<u32> {
    let bytes = text.as_bytes();
    let first = *bytes.first()?;
    if !(b'1'..=b'9').contains(&first) || bytes.len() > 6 || !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    text.parse().ok()
}

/// Parses a cursor; `None` when it was not produced by [`encode_cursor`].
pub(crate) fn decode_cursor(cursor: &str) -> Option<u32> {
    let page = page_number(cursor.strip_prefix('p')?)?;
    (page <= MAX_PAGE).then_some(page)
}

/// Default page size.
pub(crate) const DEFAULT_PER_PAGE: u32 = 30;
/// Maximum page size.
pub(crate) const MAX_PER_PAGE: u32 = 100;

/// `page` and `per_page` of a listing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct PageParams {
    /// 1-based page.
    pub(crate) page: u32,
    /// Page size, 1..=100.
    pub(crate) per_page: u32,
}

impl PageParams {
    /// The query pairs `page` and `per_page`.
    pub(crate) fn query(self) -> Query {
        vec![
            ("page", Some(self.page.to_string())),
            ("per_page", Some(self.per_page.to_string())),
        ]
    }
}

/// `page` and `per_page` for a page query (page size defaulted to 30 and clamped to 1..=100).
///
/// # Errors
///
/// `InvalidArgument` (`hosting.gitlab.badCursor`) for a cursor this adapter did not make.
pub(crate) fn page_params(q: &HostedPageQuery) -> Result<PageParams> {
    let page = match &q.cursor {
        None => 1,
        Some(cursor) => decode_cursor(cursor)
            .ok_or_else(|| invalid("hosting.gitlab.badCursor", "The page cursor is not valid."))?,
    };
    let per_page = q
        .per_page
        .map_or(DEFAULT_PER_PAGE, |p| p.clamp(1, MAX_PER_PAGE));
    Ok(PageParams { page, per_page })
}

/// The cursor of the page after the current one from `x-next-page`, or `None`.
pub(crate) fn next_cursor(headers: &BTreeMap<String, String>) -> Option<String> {
    let next = headers.get("x-next-page")?.trim_matches(is_js_whitespace);
    let page = page_number(next)?;
    (page <= MAX_PAGE).then(|| encode_cursor(page))
}

#[cfg(test)]
#[path = "urls_tests.rs"]
mod tests;
