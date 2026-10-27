//! `ProxyService` (F-084): proxy and custom CA settings, either for every network command this
//! core runs (per-command environment, nothing persisted) or written to git's configuration
//! (`http.proxy`, `http.sslCAInfo`) so terminals and other tools share them. Port of
//! `remote/proxy-service.ts`.
//!
//! Proxy credentials are never stored: URLs with userinfo are refused (git asks for proxy
//! credentials through the credential flow). TLS verification cannot be switched off here.

use std::sync::{Mutex, MutexGuard, PoisonError};

use gitaverse_app_session::{RepoWriteOptions, RepositorySession};
use gitaverse_domain::ChangeArea;
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Result};
use gitaverse_ports::{ConfigScope, ProxySettings};
use serde::{Deserialize, Serialize};

use crate::support::{has_control, js_len, remote_error};

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Proxy and CA values in git's configuration.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitProxyConfig {
    /// `http.proxy` (effective value), or `None`.
    pub proxy: Option<String>,
    /// `http.sslCAInfo` (effective value), or `None`.
    pub ca_info: Option<String>,
}

/// What a write does to one configuration key (TS `string | null | undefined`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum ConfigChange {
    /// Leave the key alone (TS absent).
    #[default]
    Keep,
    /// Unset the key (TS `null`).
    Unset,
    /// Set the key to this value.
    Set(String),
}

/// A change of [`GitProxyConfig`].
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GitProxyChange {
    /// `http.proxy`.
    pub proxy: ConfigChange,
    /// `http.sslCAInfo`.
    pub ca_info: ConfigChange,
}

fn invalid(what: &str) -> AppError {
    remote_error(
        ErrorCode::InvalidArgument,
        "remote.proxy.invalid",
        "The {what} setting is invalid.",
    )
    .with_detail("what", what)
}

/// Splits `rest` (after `scheme://`) into host and the optional `:port[/]` tail, checking the
/// TS pattern `(\[[0-9A-Fa-f:.]+\]|[A-Za-z0-9](?:[A-Za-z0-9.-]{0,251}[A-Za-z0-9])?)(:\d{1,5})?/?$`;
/// returns the port digits (`""` without a port) when it matches.
fn host_and_port(rest: &str) -> Option<&str> {
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let tail = if let Some(inner) = rest.strip_prefix('[') {
        let close = inner.find(']')?;
        let literal = &inner[..close];
        if literal.is_empty()
            || !literal
                .chars()
                .all(|c| c.is_ascii_hexdigit() || c == ':' || c == '.')
        {
            return None;
        }
        &rest[close + 2..]
    } else {
        let end = rest.find(':').unwrap_or(rest.len());
        let host = &rest[..end];
        let bytes = host.as_bytes();
        let ok = match bytes {
            [] => false,
            [only] => only.is_ascii_alphanumeric(),
            [first, middle @ .., last] => {
                first.is_ascii_alphanumeric()
                    && last.is_ascii_alphanumeric()
                    && middle.len() <= 251
                    && middle
                        .iter()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-'))
            }
        };
        if !ok {
            return None;
        }
        &rest[end..]
    };
    if tail.is_empty() {
        return Some("");
    }
    let digits = tail.strip_prefix(':')?;
    if digits.is_empty() || digits.len() > 5 || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(digits)
}

/// Whether `url` is a proxy URL this core accepts: `http(s)`, `socks5(h)` or `socks4(a)`, a
/// host name or bracketed IPv6 literal, an optional port 1..=65535 and an optional final `/`;
/// no userinfo, path, query or white space.
pub fn is_valid_proxy_url(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    if !matches!(
        scheme,
        "http" | "https" | "socks5" | "socks5h" | "socks4" | "socks4a"
    ) {
        return false;
    }
    match host_and_port(rest) {
        None => false,
        Some("") => true,
        Some(port) => port.parse::<u32>().is_ok_and(|n| (1..=65_535).contains(&n)),
    }
}

/// `^[A-Za-z0-9.*:[\]\-_, ]{0,4096}$`.
fn is_no_proxy_list(s: &str) -> bool {
    js_len(s) <= 4096
        && s.chars().all(|c| {
            c.is_ascii_alphanumeric()
                || matches!(c, '.' | '*' | ':' | '[' | ']' | '-' | '_' | ',' | ' ')
        })
}

/// Whether `path` is an absolute native path without control characters.
fn is_absolute_file(path: &str) -> bool {
    if path.is_empty() || js_len(path) > 4096 || has_control(path) {
        return false;
    }
    let b = path.as_bytes();
    path.starts_with('/')
        || (b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'\\' | b'/'))
        || path.starts_with("\\\\")
}

/// Validates per-command settings.
///
/// # Errors
///
/// `InvalidArgument` (`details.what`: `url`, `noProxy`, `caInfo`).
pub fn validate_proxy_settings(s: &ProxySettings) -> Result<&ProxySettings> {
    if s.url.as_deref().is_some_and(|u| !is_valid_proxy_url(u)) {
        return Err(invalid("url"));
    }
    if s.no_proxy.as_deref().is_some_and(|n| !is_no_proxy_list(n)) {
        return Err(invalid("noProxy"));
    }
    if s.ca_info
        .as_ref()
        .is_some_and(|p| p.to_str().is_none_or(|p| !is_absolute_file(p)))
    {
        return Err(invalid("caInfo"));
    }
    Ok(s)
}

/// Proxy and CA settings (F-084).
#[derive(Debug, Default)]
pub struct ProxyService {
    settings: Mutex<Option<ProxySettings>>,
}

impl ProxyService {
    /// A service with no per-command settings.
    pub fn new() -> Self {
        Self::default()
    }

    /// The per-command settings applied to every network command, if any.
    pub fn current(&self) -> Option<ProxySettings> {
        lock(&self.settings).clone()
    }

    /// Sets (or with `None` clears) the per-command settings: `http_proxy`/`https_proxy`,
    /// `no_proxy` and `GIT_SSL_CAINFO` of every later network command. Nothing is persisted.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (nothing changes).
    pub fn configure(&self, settings: Option<&ProxySettings>) -> Result<()> {
        let Some(settings) = settings else {
            *lock(&self.settings) = None;
            return Ok(());
        };
        validate_proxy_settings(settings)?;
        let empty =
            settings.url.is_none() && settings.no_proxy.is_none() && settings.ca_info.is_none();
        *lock(&self.settings) = (!empty).then(|| settings.clone());
        Ok(())
    }

    /// The effective `http.proxy` and `http.sslCAInfo` of the repository.
    ///
    /// # Errors
    ///
    /// The configuration port's errors.
    pub async fn read(
        &self,
        session: &RepositorySession,
        o: &CallOptions,
    ) -> Result<GitProxyConfig> {
        let proxy = session
            .engine
            .config
            .get(&session.info, "http.proxy", o)
            .await?;
        let ca_info = session
            .engine
            .config
            .get(&session.info, "http.sslCAInfo", o)
            .await?;
        Ok(GitProxyConfig { proxy, ca_info })
    }

    /// Writes the values to git's configuration in `scope` (`Global`: the user's, shared by
    /// every repository; `Local`: this repository), under the repository write lock.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (nothing is written), `Io` when the file is locked, `Cancelled` /
    /// `Timeout` while waiting for the lock.
    pub async fn write(
        &self,
        session: &RepositorySession,
        change: &GitProxyChange,
        scope: ConfigScope,
        o: &CallOptions,
    ) -> Result<()> {
        if let ConfigChange::Set(p) = &change.proxy
            && !is_valid_proxy_url(p)
        {
            return Err(invalid("url"));
        }
        if let ConfigChange::Set(c) = &change.ca_info
            && !is_absolute_file(c)
        {
            return Err(invalid("caInfo"));
        }
        let config = &session.engine.config;
        let info = &session.info;
        let apply = |key: &'static str, value: &ConfigChange| {
            let value = value.clone();
            async move {
                match value {
                    ConfigChange::Keep => Ok(()),
                    ConfigChange::Unset => config.unset(info, key, scope, o).await,
                    ConfigChange::Set(v) => config.set(info, key, &v, scope, o).await,
                }
            }
        };
        session
            .lock
            .write(
                |_cancel| async {
                    apply("http.proxy", &change.proxy).await?;
                    apply("http.sslCAInfo", &change.ca_info).await
                },
                &RepoWriteOptions::touching(&[ChangeArea::Config]),
                o,
            )
            .await
    }
}

#[cfg(test)]
#[path = "proxy_service_tests.rs"]
mod tests;
