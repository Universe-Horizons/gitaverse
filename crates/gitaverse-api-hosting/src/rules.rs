//! The parameter rules of the hosting schemas (the primitives of `schemas.ts`: `line`,
//! `noDash`, `providerId`, `hostParam`, `baseUrlParam`, `tokenParam`, `freeText`, ...), as
//! checks that add zod issues at the current path of an [`Issues`]. Lengths count UTF-16 code
//! units, as zod does ([`js_len`](gitaverse_api::js_len) through `gitaverse_api::check`).

use gitaverse_api::{IssueCode, Issues, check};

/// Largest text of a pull request or issue body (characters; TS `maxBodyChars`).
pub const MAX_BODY_CHARS: usize = 1_000_000;
/// Largest diff the group returns inline (characters, UTF-16 code units; TS `maxDiffChars`);
/// longer diffs are cut and flagged.
pub const MAX_DIFF_CHARS: usize = 8_000_000;
/// Most items of a label, assignee or reviewer list (TS `maxListItems`).
pub const MAX_LIST_ITEMS: usize = 100;
/// `Number.MAX_SAFE_INTEGER`, the bound of issue and line numbers.
pub(crate) const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

/// True when `s` contains a control character (C0, DEL): never valid in names, URLs or tokens
/// (TS `hasControl`).
pub fn has_control(s: &str) -> bool {
    s.chars().any(|c| c < '\u{20}' || c == '\u{7f}')
}

/// True when `s` has a control character other than tab, LF and CR (free text may span lines;
/// TS `hasBadControl`).
fn has_bad_control(s: &str) -> bool {
    s.chars()
        .any(|c| (c < '\u{20}' && !matches!(c, '\t' | '\n' | '\r')) || c == '\u{7f}')
}

/// The JavaScript `\s` class (white space and line terminators).
pub(crate) fn is_js_space(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{0b}' | '\u{0c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

fn has_js_space(s: &str) -> bool {
    s.chars().any(is_js_space)
}

/// A short single-line text without control characters (TS `line(max)`).
pub(crate) fn line(issues: &mut Issues, s: &str, max: usize) {
    check::len_between(issues, s, 1, max);
    check::refine(issues, !has_control(s), "control character in text");
}

/// A name that a command line or URL path would take for an option when it starts with `-`
/// (TS `.refine(noDash, ...)`).
fn no_dash(issues: &mut Issues, s: &str) {
    check::refine(
        issues,
        !s.starts_with('-'),
        "a name cannot start with a dash",
    );
}

/// `^[A-Za-z][A-Za-z0-9_-]*$`, 1 to 64 characters (TS `providerId`).
pub(crate) fn provider_id(issues: &mut Issues, s: &str) {
    check::len_between(issues, s, 1, 64);
    let mut chars = s.chars();
    let ok = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    issues.check(ok, IssueCode::InvalidString, "invalid provider id");
}

/// The account id of an account-scoped method (TS `accountIdParam`: `line(512)`).
pub(crate) fn account_id(issues: &mut Issues, s: &str) {
    line(issues, s, 512);
}

/// A host name with optional port or an IPv6 literal; never a URL, path or credentials
/// (`^[A-Za-z0-9._:[\]-]+$`, 1 to 255 characters; TS `hostParam`).
pub(crate) fn host(issues: &mut Issues, s: &str) {
    check::len_between(issues, s, 1, 255);
    let ok = !s.is_empty()
        && s.chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | ':' | '[' | ']' | '-'));
    issues.check(ok, IssueCode::InvalidString, "invalid host");
}

/// An http(s) base URL of a self-hosted instance, without embedded credentials (TS
/// `baseUrlParam`).
pub(crate) fn base_url(issues: &mut Issues, s: &str) {
    check::len_between(issues, s, 1, 2048);
    check::refine(
        issues,
        !has_control(s) && !has_js_space(s),
        "whitespace in URL",
    );
    check::refine(
        issues,
        is_plain_http_url(s),
        "an http(s) URL without credentials is required",
    );
}

/// Whether `s` parses as an `http:` or `https:` URL without a user name or password (TS: `new
/// URL(s)` succeeds, the protocol is `http:`/`https:` and `username`/`password` are empty).
///
/// A focused port of the WHATWG URL parser for the two special schemes: the scheme is matched
/// without case, any number of `/` or `\` may follow it, the authority ends at `/`, `\`, `?`
/// or `#`, the user information is what precedes the last `@`, the port is at most 65535, an
/// IPv6 literal is bracketed, and a host may not contain a forbidden host code point.
pub(crate) fn is_plain_http_url(s: &str) -> bool {
    let Some((scheme, rest)) = s.split_once(':') else {
        return false;
    };
    if !(scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https")) {
        return false;
    }
    let rest = rest.trim_start_matches(['/', '\\']);
    let end = rest.find(['/', '\\', '?', '#']).unwrap_or(rest.len());
    let authority = rest.get(..end).unwrap_or_default();
    let host_port = match authority.rsplit_once('@') {
        // `https://@h` and `https://:@h` have an empty user name and password.
        Some((userinfo, host_port)) => {
            if userinfo.chars().any(|c| c != ':') {
                return false;
            }
            host_port
        }
        None => authority,
    };
    let (host, port) = if let Some(after) = host_port.strip_prefix('[') {
        let Some((literal, tail)) = after.split_once(']') else {
            return false;
        };
        if literal.is_empty()
            || !literal
                .chars()
                .all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.')
        {
            return false;
        }
        match tail {
            "" => (literal, None),
            t => match t.strip_prefix(':') {
                Some(p) => (literal, Some(p)),
                None => return false,
            },
        }
    } else {
        match host_port.rsplit_once(':') {
            Some((h, p)) => (h, Some(p)),
            None => (host_port, None),
        }
    };
    let ipv6 = host_port.starts_with('[');
    if host.is_empty() || (!ipv6 && host.chars().any(is_forbidden_host_char)) {
        return false;
    }
    match port {
        None | Some("") => true,
        Some(p) => {
            p.chars().all(|c| c.is_ascii_digit()) && p.parse::<u32>().is_ok_and(|n| n <= 65_535)
        }
    }
}

/// The WHATWG forbidden host code points (plus `%`, which a valid host never keeps after
/// percent-decoding of ASCII text).
fn is_forbidden_host_char(c: char) -> bool {
    matches!(
        c,
        '\0' | '\t'
            | '\n'
            | '\r'
            | ' '
            | '#'
            | '%'
            | '/'
            | ':'
            | '<'
            | '>'
            | '?'
            | '@'
            | '['
            | '\\'
            | ']'
            | '^'
            | '|'
    ) || c < '\u{20}'
        || c == '\u{7f}'
}

/// An access token: printable, no whitespace, 8 to 4096 characters (TS `tokenParam`).
pub(crate) fn token(issues: &mut Issues, s: &str) {
    check::len_between(issues, s, 8, 4096);
    check::refine(
        issues,
        !has_control(s) && !has_js_space(s),
        "whitespace or control character in token",
    );
}

/// A user, organisation, group path or project key (TS `ownerName`: `line(512)`).
pub(crate) fn owner_name(issues: &mut Issues, s: &str) {
    line(issues, s, 512);
}

/// A repository name on the provider, without path separators (TS `repoName`).
pub(crate) fn repo_name(issues: &mut Issues, s: &str) {
    line(issues, s, 255);
    check::refine(
        issues,
        !s.contains(['/', '\\']) && s != "." && s != "..",
        "bad name",
    );
}

/// A login or user handle (TS `login`: `line(255)`).
pub(crate) fn login(issues: &mut Issues, s: &str) {
    line(issues, s, 255);
}

/// A branch name or ref; the services validate it fully (TS `refText`).
pub(crate) fn ref_text(issues: &mut Issues, s: &str) {
    line(issues, s, 1024);
    no_dash(issues, s);
}

/// A git remote name (TS `remoteName`).
pub(crate) fn remote_name(issues: &mut Issues, s: &str) {
    line(issues, s, 255);
    no_dash(issues, s);
}

/// Free text (titles, descriptions): control characters other than tab and line breaks are
/// refused (TS `freeText(max)`).
pub(crate) fn free_text(issues: &mut Issues, s: &str, max: usize) {
    check::max_len(issues, s, max);
    check::refine(issues, !has_bad_control(s), "control character in text");
}

/// A title (TS `titleText`: `freeText(1024)`).
pub(crate) fn title_text(issues: &mut Issues, s: &str) {
    free_text(issues, s, 1024);
}

/// A body (TS `bodyText`: `freeText(maxBodyChars)`).
pub(crate) fn body_text(issues: &mut Issues, s: &str) {
    free_text(issues, s, MAX_BODY_CHARS);
}

/// A search text (TS `searchText`: `freeText(1024)`).
pub(crate) fn search_text(issues: &mut Issues, s: &str) {
    free_text(issues, s, 1024);
}

/// Labels (TS `labelList`).
pub(crate) fn label_list(issues: &mut Issues, items: &[String]) {
    check::each(issues, items, |i, s| line(i, s, 255));
    check::max_items(issues, items.len(), MAX_LIST_ITEMS);
}

/// Logins (TS `loginList`).
pub(crate) fn login_list(issues: &mut Issues, items: &[String]) {
    check::each(issues, items, |i, s| login(i, s));
    check::max_items(issues, items.len(), MAX_LIST_ITEMS);
}

/// An issue or pull request number: a positive safe integer (TS `issueNumber`).
pub(crate) fn issue_number(issues: &mut Issues, n: u64) {
    check::between(issues, n, 1, MAX_SAFE_INTEGER);
}

/// A paging cursor (TS `cursor`: `line(2048)`).
pub(crate) fn cursor(issues: &mut Issues, s: &str) {
    line(issues, s, 2048);
}

/// A page size, 1 to 100 (TS `perPage`).
pub(crate) fn per_page(issues: &mut Issues, n: u32) {
    check::between(issues, n, 1, 100);
}

/// An OpenSSH public key line: `^[A-Za-z0-9@._-]+ [A-Za-z0-9+/=]+( .*)?$` and no control
/// character (TS `hosting.sshKey.upload` `publicKey`).
pub(crate) fn ssh_public_key(issues: &mut Issues, s: &str) {
    check::len_between(issues, s, 1, 16_384);
    issues.check(
        is_ssh_key_line(s),
        IssueCode::InvalidString,
        "an OpenSSH public key is required",
    );
    check::refine(
        issues,
        !has_control(s),
        "an OpenSSH public key is on one line",
    );
}

/// The regex of [`ssh_public_key`]; `.` does not match the JavaScript line terminators.
fn is_ssh_key_line(s: &str) -> bool {
    let Some((kind, rest)) = s.split_once(' ') else {
        return false;
    };
    if kind.is_empty()
        || !kind
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '@' | '.' | '_' | '-'))
    {
        return false;
    }
    let b64_end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=')))
        .unwrap_or(rest.len());
    if b64_end == 0 {
        return false;
    }
    match rest.get(b64_end..) {
        None | Some("") => true,
        Some(comment) => {
            comment.starts_with(' ')
                && !comment
                    .chars()
                    .any(|c| matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}'))
        }
    }
}

/// A full object id, 40 or 64 hex digits of any case (TS `expectedHeadSha`).
pub(crate) fn full_object_id(issues: &mut Issues, s: &str) {
    let ok = (s.len() == 40 || s.len() == 64) && s.chars().all(|c| c.is_ascii_hexdigit());
    issues.check(ok, IssueCode::InvalidString, "a full object id is required");
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fails(f: impl FnOnce(&mut Issues)) -> bool {
        let mut i = Issues::new();
        f(&mut i);
        !i.is_empty()
    }

    #[test]
    fn urls_follow_the_whatwg_shape_for_http_and_https() {
        for good in [
            "https://ghe.example.com/api/v3",
            "http://127.0.0.1:8080",
            "https://[::1]:3000/x",
            "HTTPS://ghe.example",
            "https:ghe.example",
            "https://@ghe.example",
            "https://ghe.example:/x",
            "https://h?x=1",
        ] {
            assert!(is_plain_http_url(good), "{good}");
        }
        for bad in [
            "https://u:p@ghe.example.com",
            "https://u@ghe.example.com",
            "javascript:alert(1)",
            "file:///etc/passwd",
            "ghe.example",
            "ftp://ghe.example",
            "https://",
            "https://h:99999",
            "https://h:12a",
            "https://[zz]/",
            "https://[::1",
            "https://[::1]x",
            "https://a<b/",
        ] {
            assert!(!is_plain_http_url(bad), "{bad}");
        }
    }

    #[test]
    fn ssh_keys_and_object_ids() {
        assert!(is_ssh_key_line("ssh-ed25519 AAAA"));
        assert!(is_ssh_key_line("ssh-ed25519 AAAA= me@host x"));
        assert!(!is_ssh_key_line("ssh-ed25519 AAAA\u{2028}x"));
        assert!(!is_ssh_key_line("ssh-ed25519 AAAA\tx"));
        assert!(!is_ssh_key_line("ssh-ed25519 "));
        assert!(!is_ssh_key_line(" AAAA"));
        assert!(!fails(|i| full_object_id(i, &"A".repeat(64))));
        assert!(fails(|i| full_object_id(i, "abc")));
        assert!(fails(|i| host(i, "")));
        assert!(fails(|i| provider_id(i, "")));
        assert!(has_bad_control("a\u{1b}"));
        assert!(!has_bad_control("a\r\n\t"));
        assert!(is_js_space('\u{feff}'));
        assert!(!is_js_space('\u{85}'));
    }
}
