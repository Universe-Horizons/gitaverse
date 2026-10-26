//! The git credential protocol (gitcredentials(7)): URL parsing, request framing, response
//! parsing. Port of `protocol.ts`.
//!
//! Request framing is where credential-injection bugs live (a newline inside a value starts a
//! new attribute, CVE-2020-5260), so every value is checked for line breaks and NUL before it is
//! written, and error details never contain a value.

use std::collections::HashMap;

use gitaverse_kernel::{AppError, ErrorCode, Message, Result, Secret};
use gitaverse_ports::GitCredential;

use crate::js::{decode_uri_component, is_js_whitespace, js_trim, utf16_len};

/// Longest URL accepted (in UTF-16 code units, as TS measured it).
pub(crate) const MAX_URL_LENGTH: usize = 8192;

/// Largest `password_expiry_utc` accepted (`Number.MAX_SAFE_INTEGER`).
const MAX_SAFE_INTEGER: i64 = (1 << 53) - 1;

fn bad(field: &'static str, why: &'static str) -> AppError {
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new(
            "error.credentials.invalid",
            "Invalid credential: {field} {why}.",
        )
        .with_param("field", field)
        .with_param("why", why),
    )
    .with_detail("field", field)
}

/// `approve` without username or password stores nothing in git, so it is refused here.
pub(crate) fn invalid_approve() -> AppError {
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new(
            "error.credentials.approveIncomplete",
            "A credential to store needs a username and a password.",
        ),
    )
}

fn is_forbidden(c: char) -> bool {
    matches!(c, '\0' | '\r' | '\n')
}

fn has_forbidden(s: &str) -> bool {
    s.contains(is_forbidden)
}

/// Splits a remote URL into credential attributes. The password and user of the URL (if any)
/// are carried over; no other part of the URL is interpreted. Parsing is the WHATWG URL
/// standard's (`new URL` in TS): scheme and host are lower-cased, a default port is dropped and
/// an international domain name becomes its ASCII form.
///
/// # Errors
///
/// `InvalidArgument` for a URL without scheme or host, with control characters, over
/// 8192 UTF-16 code units, with invalid percent-encoding, or whose percent-decoded user, password or
/// path contains a line break or NUL (a TS gap: see `PARITY.md`).
pub fn credential_from_url(url: &str) -> Result<GitCredential> {
    let length = utf16_len(url);
    if length == 0 || length > MAX_URL_LENGTH {
        return Err(bad("url", "has an unusable length"));
    }
    if has_forbidden(url) {
        return Err(bad("url", "must not contain line breaks"));
    }
    let Ok(parsed) = url::Url::parse(js_trim(url)) else {
        return Err(bad("url", "is not a valid URL"));
    };
    let protocol = parsed.scheme().to_lowercase();
    let host_name = parsed.host_str().unwrap_or("");
    if protocol.is_empty() || host_name.is_empty() {
        return Err(bad("url", "has no host"));
    }
    // WHATWG `URL.host`: the host name and a non-default port.
    let host = match parsed.port() {
        Some(port) => format!("{host_name}:{port}"),
        None => host_name.to_owned(),
    };
    let raw_user = parsed.username();
    let raw_password = parsed.password().unwrap_or("");
    let username = if raw_user.is_empty() {
        None
    } else {
        Some(decode_uri_component(raw_user))
    };
    let password = if raw_password.is_empty() {
        None
    } else {
        Some(decode_uri_component(raw_password))
    };
    let path = decode_uri_component(parsed.path().strip_prefix('/').unwrap_or(parsed.path()));
    let (Some(path), Some(username), Some(password)) = (
        path,
        username.map_or(Some(None), |u| u.map(Some)),
        password.map_or(Some(None), |p| p.map(Some)),
    ) else {
        return Err(bad("url", "has invalid percent-encoding"));
    };
    // A decoded `%0A` would start a new attribute in the request (TS let it through).
    if has_forbidden(&path)
        || username.as_deref().is_some_and(has_forbidden)
        || password.as_deref().is_some_and(has_forbidden)
    {
        return Err(bad("url", "must not contain line breaks"));
    }
    Ok(GitCredential {
        protocol,
        host: host.to_lowercase(),
        path: (!path.is_empty()).then_some(path),
        username,
        password: password.map(Secret::new),
        ..GitCredential::default()
    })
}

fn is_scheme(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
}

/// Validates `credential` for sending: protocol and host present and well formed, no value
/// with a line break or NUL, a non-negative safe-integer expiry.
///
/// # Errors
///
/// `InvalidArgument` with the offending field in the `field` detail (never its value).
pub(crate) fn validate_credential(credential: &GitCredential) -> Result<()> {
    if !is_scheme(&credential.protocol) {
        return Err(bad("protocol", "is not a URL scheme"));
    }
    if credential.host.is_empty()
        || credential
            .host
            .contains(|c: char| is_js_whitespace(c) || matches!(c, '\0' | '/' | '@'))
    {
        return Err(bad("host", "is not a host name"));
    }
    let fields: [(&'static str, Option<&str>); 4] = [
        ("path", credential.path.as_deref()),
        ("username", credential.username.as_deref()),
        ("password", credential.password.as_ref().map(Secret::expose)),
        (
            "oauthRefreshToken",
            credential.oauth_refresh_token.as_ref().map(Secret::expose),
        ),
    ];
    for (field, value) in fields {
        if value.is_some_and(has_forbidden) {
            return Err(bad(field, "must not contain line breaks or NUL"));
        }
    }
    if credential
        .password_expiry_utc
        .is_some_and(|e| !(0..=MAX_SAFE_INTEGER).contains(&e))
    {
        return Err(bad(
            "passwordExpiryUtc",
            "must be a non-negative whole number of seconds",
        ));
    }
    Ok(())
}

/// Renders the request body: `key=value` lines and the terminating blank line. The result holds
/// the secrets in clear text: it is meant for the child's stdin only.
pub fn encode_credential(credential: &GitCredential) -> String {
    let mut lines = vec![
        format!("protocol={}", credential.protocol),
        format!("host={}", credential.host),
    ];
    if let Some(path) = &credential.path {
        lines.push(format!("path={path}"));
    }
    if let Some(username) = &credential.username {
        lines.push(format!("username={username}"));
    }
    if let Some(password) = &credential.password {
        lines.push(format!("password={}", password.expose()));
    }
    if let Some(expiry) = credential.password_expiry_utc {
        lines.push(format!("password_expiry_utc={expiry}"));
    }
    if let Some(token) = &credential.oauth_refresh_token {
        lines.push(format!("oauth_refresh_token={}", token.expose()));
    }
    format!("{}\n\n", lines.join("\n"))
}

/// Parses what `git credential fill` printed. Unknown attributes (`capability[]`, `wwwauth[]`,
/// `quit`, ...) are ignored; a later attribute replaces an earlier one. `fallback` supplies
/// protocol, host and path when git did not echo them.
///
/// Returns `None` when the output carries no password.
pub fn parse_credential_output(text: &str, fallback: &GitCredential) -> Option<GitCredential> {
    let mut out: HashMap<&str, &str> = HashMap::new();
    for line in text.split('\n') {
        match line.find('=') {
            Some(eq) if eq > 0 => {
                out.insert(&line[..eq], &line[eq + 1..]);
            }
            _ => {}
        }
    }
    let password = out.get("password").copied().filter(|p| !p.is_empty())?;
    let expiry = out
        .get("password_expiry_utc")
        .filter(|e| (1..=15).contains(&e.len()) && e.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|e| e.parse::<i64>().ok());
    let path = out
        .get("path")
        .map(|p| (*p).to_owned())
        .or_else(|| fallback.path.clone())
        .filter(|p| !p.is_empty());
    Some(GitCredential {
        protocol: out
            .get("protocol")
            .map_or_else(|| fallback.protocol.clone(), |p| (*p).to_owned()),
        host: out
            .get("host")
            .map_or_else(|| fallback.host.clone(), |h| (*h).to_owned()),
        path,
        username: out.get("username").map(|u| (*u).to_owned()),
        password: Some(Secret::new(password)),
        password_expiry_utc: expiry,
        oauth_refresh_token: out
            .get("oauth_refresh_token")
            .filter(|t| !t.is_empty())
            .map(|t| Secret::new(*t)),
    })
}

/// `protocol://host`, the unit credentials are remembered per.
pub(crate) fn host_key(protocol: &str, host: &str) -> String {
    format!("{protocol}://{host}")
}

#[cfg(test)]
#[path = "protocol_tests.rs"]
mod tests;
