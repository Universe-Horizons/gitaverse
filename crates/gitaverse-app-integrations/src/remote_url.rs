//! Remote URL parsing for hosting integrations (port of `integrations/remote-url.ts`): which
//! host and repository a git remote URL names, for every URL form git accepts (`https://`,
//! `http://`, `ssh://`, `git://`, `git+ssh://` and the scp-like `user@host:path`). Local paths
//! and `file://` URLs are not hosted and yield `None`.

use gitaverse_ports::{
    HostedRepoId, ProviderFactory, RemotePathInput, RemotePathMatch, RemoteScheme,
};
use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};

use crate::support::{
    decode_uri_component, has_control_char, host_name, is_js_space, js_len, js_trim,
    normalize_host, same_text,
};

/// A remote URL reduced to what matching needs (TS `ParsedRemoteUrl`, the same shape as
/// `RemotePathInput`): the scheme, the host (lower case, default port removed:
/// `github.com`, `git.example.com:7999`) and the path (without leading/trailing `/` and
/// `.git`, percent-decoded: `acme/app`, `group/sub/app`). Userinfo (and any password) is
/// dropped.
pub type ParsedRemoteUrl = RemotePathInput;

/// Longest URL accepted (UTF-16 code units).
const MAX_URL_LENGTH: usize = 4096;

/// JavaScript line terminators (what `.` does not match).
fn is_line_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn clean_path(raw: &str) -> Option<String> {
    let decoded = decode_uri_component(raw)?;
    if has_control_char(&decoded) {
        return None;
    }
    let mut p = String::with_capacity(decoded.len());
    for c in decoded.chars() {
        let c = if c == '\\' { '/' } else { c };
        if c == '/' && p.ends_with('/') {
            continue;
        }
        p.push(c);
    }
    let mut p = p.trim_start_matches('/');
    // `~user/` (a home-directory prefix).
    if let Some(rest) = p.strip_prefix('~') {
        p = rest.find('/').map_or("", |slash| &rest[slash + 1..]);
    }
    let mut p = p.trim_end_matches('/').to_owned();
    let len = p.len();
    if len >= 4 && p.as_bytes()[len - 4..].eq_ignore_ascii_case(b".git") {
        p.truncate(len - 4);
    }
    let p = p.trim_end_matches('/');
    if p.is_empty() {
        return None;
    }
    if p.split('/').any(|s| s.is_empty() || s == "." || s == "..") {
        return None;
    }
    Some(p.to_owned())
}

fn scheme_of(s: &str) -> Option<RemoteScheme> {
    match s.to_ascii_lowercase().as_str() {
        "https" => Some(RemoteScheme::Https),
        "http" => Some(RemoteScheme::Http),
        "ssh" | "git+ssh" | "ssh+git" => Some(RemoteScheme::Ssh),
        "git" => Some(RemoteScheme::Git),
        _ => None,
    }
}

/// `(?::\d{1,5})?$` after the host part: the rest is empty or a port of 1 to 5 digits.
fn valid_port_suffix(rest: &str) -> bool {
    rest.is_empty()
        || rest
            .strip_prefix(':')
            .is_some_and(|d| (1..=5).contains(&d.len()) && d.bytes().all(|b| b.is_ascii_digit()))
}

fn is_letter_or_number(c: char) -> bool {
    matches!(
        c.general_category_group(),
        GeneralCategoryGroup::Letter | GeneralCategoryGroup::Number
    )
}

fn valid_host(host: &str) -> bool {
    let len = js_len(host);
    if len == 0 || len > 255 {
        return false;
    }
    if host.starts_with('[') {
        let Some(close) = host.find(']') else {
            return false;
        };
        let inner = &host[1..close];
        return !inner.is_empty()
            && inner
                .bytes()
                .all(|b| b.is_ascii_hexdigit() || b == b':' || b == b'.')
            && valid_port_suffix(&host[close + 1..]);
    }
    let end = host
        .find(|c: char| !(is_letter_or_number(c) || matches!(c, '.' | '_' | '-')))
        .unwrap_or(host.len());
    end > 0 && valid_port_suffix(&host[end..])
}

/// `^([a-z][a-z0-9+.-]*)://([^/?#]*)([^?#]*)` (case-insensitive): scheme, authority, path.
fn split_scheme_url(text: &str) -> Option<(&str, &str, &str)> {
    let sep = text.find("://")?;
    let scheme = &text[..sep];
    let mut bytes = scheme.bytes();
    let first_ok = bytes.next().is_some_and(|b| b.is_ascii_alphabetic());
    if !first_ok || !bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-')) {
        return None;
    }
    let rest = &text[sep + 3..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let after = &rest[authority_end..];
    let path_end = after.find(['?', '#']).unwrap_or(after.len());
    Some((scheme, &rest[..authority_end], &after[..path_end]))
}

/// `^[a-z]:(?:[\\/]|$)` (case-insensitive): a DOS drive prefix, which git treats as local.
fn is_dos_drive(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() >= 2
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && (b.len() == 2 || b[2] == b'\\' || b[2] == b'/')
}

/// The host and path of the scp-like syntax `[user@]host:path`, where no `/` comes before the
/// first `:` (TS `^(?:([^@/:]+)@)?(\[[^\]]+\]|[^/:@\s]+):(?!\/\/)(.*)$`).
fn split_scp_like(text: &str) -> Option<(&str, &str)> {
    // `([^@/:]+)@`: the user, when the first of `@ / :` is an `@` after at least one char.
    let rest = match text.find(['@', '/', ':']) {
        Some(i) if i > 0 && text.as_bytes()[i] == b'@' => &text[i + 1..],
        _ => text,
    };
    let tail = |host_end: usize| -> Option<(&str, &str)> {
        let after = rest[host_end..].strip_prefix(':')?;
        if after.starts_with("//") || after.contains(is_line_terminator) {
            return None;
        }
        Some((&rest[..host_end], after))
    };
    // `\[[^\]]+\]`, then the plain form `[^/:@\s]+` when the bracket form does not match.
    if rest.starts_with('[')
        && let Some(close) = rest.find(']')
        && close > 1
        && let Some(m) = tail(close + 1)
    {
        return Some(m);
    }
    let end = rest
        .find(|c: char| matches!(c, '/' | ':' | '@') || is_js_space(c))
        .unwrap_or(rest.len());
    if end == 0 {
        return None;
    }
    tail(end)
}

/// Parses a git remote URL. Credentials in the URL are ignored (never returned).
///
/// Returns `None` for local paths, `file://`, unknown schemes and malformed URLs.
pub fn parse_remote_url(url: &str) -> Option<ParsedRemoteUrl> {
    let text = js_trim(url);
    if text.is_empty() || js_len(text) > MAX_URL_LENGTH {
        return None;
    }
    if let Some((scheme, authority, path)) = split_scheme_url(text) {
        let scheme = scheme_of(scheme)?;
        let host_part = authority
            .rfind('@')
            .map_or(authority, |at| &authority[at + 1..]);
        let host = normalize_host(host_part);
        if !valid_host(&host) {
            return None;
        }
        let path = clean_path(path)?;
        return Some(RemotePathInput { host, path, scheme });
    }
    if is_dos_drive(text) || text.starts_with('/') || text.starts_with('.') {
        return None;
    }
    let (host, path) = split_scp_like(text)?;
    let host = normalize_host(host);
    if !valid_host(&host) {
        return None;
    }
    let path = clean_path(path)?;
    Some(RemotePathInput {
        host,
        path,
        scheme: RemoteScheme::Ssh,
    })
}

/// The generic layout: everything before the last segment is the owner.
pub fn generic_repo_id(input: &RemotePathInput) -> Option<HostedRepoId> {
    let slash = input.path.rfind('/')?;
    if slash == 0 {
        return None;
    }
    Some(HostedRepoId {
        host: input.host.clone(),
        owner: input.path[..slash].to_owned(),
        name: input.path[slash + 1..].to_owned(),
    })
}

/// The repository `input` names with `factory`'s layout (the generic one when the factory has
/// none, or when there is no factory).
pub(crate) fn repo_id_with(
    factory: Option<&dyn ProviderFactory>,
    input: &RemotePathInput,
) -> Option<HostedRepoId> {
    match factory.map_or(RemotePathMatch::Generic, |f| f.parse_remote_path(input)) {
        RemotePathMatch::Generic => generic_repo_id(input),
        RemotePathMatch::Repo(id) => Some(id),
        RemotePathMatch::NotARepository => None,
    }
}

/// The repository a remote URL names, using the factory's layout when it has one.
pub fn repo_id_of_remote(url: &str, factory: Option<&dyn ProviderFactory>) -> Option<HostedRepoId> {
    let parsed = parse_remote_url(url)?;
    repo_id_with(factory, &parsed)
}

/// Whether two ids name the same repository: host names compared without port (ssh and https
/// of one server differ only by port), owner and name case-insensitively.
pub fn same_repo(a: &HostedRepoId, b: &HostedRepoId) -> bool {
    host_name(&normalize_host(&a.host)) == host_name(&normalize_host(&b.host))
        && same_text(&a.owner, &b.owner)
        && same_text(&a.name, &b.name)
}

/// `owner/name`.
pub fn repo_full_name(id: &HostedRepoId) -> String {
    format!("{}/{}", id.owner, id.name)
}
