//! Credentials kept in process memory only, for the lifetime of the session. Port of
//! `in-memory-session-store.ts`.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gitaverse_kernel::{BoxFuture, CallOptions, Result};
use gitaverse_ports::{ClockPort, CredentialStorePort, GitCredential};

use crate::protocol::{credential_from_url, host_key, invalid_approve, validate_credential};

/// A [`CredentialStorePort`] with the semantics git helpers have, minus persistence:
/// credentials are kept per `protocol://host` and username (the path is ignored, as with
/// `credential.useHttpPath=false`); `fill` returns the most recently approved one, or the one
/// for the username in the URL; `reject` erases the entries that agree with every attribute
/// given.
pub struct InMemorySessionStore {
    /// Approval order; re-approving moves an entry to the end.
    entries: Mutex<Vec<(String, GitCredential)>>,
    /// Enables `password_expiry_utc`: an expired credential is not returned.
    clock: Option<Arc<dyn ClockPort>>,
}

impl Default for InMemorySessionStore {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for InMemorySessionStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("InMemorySessionStore")
            .field("len", &self.len())
            .finish_non_exhaustive()
    }
}

fn ready<'a, T: Send + 'a>(value: T) -> BoxFuture<'a, T> {
    Box::pin(std::future::ready(value))
}

impl InMemorySessionStore {
    /// A store without a clock: `password_expiry_utc` is advisory only.
    pub fn new() -> Self {
        Self {
            entries: Mutex::new(Vec::new()),
            clock: None,
        }
    }

    /// A store that drops credentials past their `password_expiry_utc` on `clock`'s wall time.
    pub fn with_clock(clock: Arc<dyn ClockPort>) -> Self {
        Self {
            entries: Mutex::new(Vec::new()),
            clock: Some(clock),
        }
    }

    /// Number of stored credentials (for tests and diagnostics; never exposes secrets).
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// Nothing is stored.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn lock(&self) -> MutexGuard<'_, Vec<(String, GitCredential)>> {
        self.entries.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn fill_now(&self, url: &str, opts: &CallOptions) -> Result<Option<GitCredential>> {
        opts.cancel.check()?;
        let wanted = credential_from_url(url)?;
        // Whole seconds of wall time, as TS compared them (`Math.floor(now / 1000)`).
        let now_seconds = self
            .clock
            .as_ref()
            .map(|c| i64::try_from(c.now().as_secs()).unwrap_or(i64::MAX));
        let wanted_key = host_key(&wanted.protocol, &wanted.host);
        let mut entries = self.lock();
        let mut found = None;
        entries.retain(|(_, c)| {
            if host_key(&c.protocol, &c.host) != wanted_key {
                return true;
            }
            if wanted.username.is_some() && c.username != wanted.username {
                return true;
            }
            if let (Some(now), Some(expiry)) = (now_seconds, c.password_expiry_utc)
                && expiry <= now
            {
                return false;
            }
            found = Some(c.clone());
            true
        });
        Ok(found)
    }

    fn approve_now(&self, credential: &GitCredential, opts: &CallOptions) -> Result<()> {
        opts.cancel.check()?;
        validate_credential(credential)?;
        let (Some(username), Some(_)) = (&credential.username, &credential.password) else {
            return Err(invalid_approve());
        };
        let key = format!(
            "{}\n{username}",
            host_key(&credential.protocol, &credential.host)
        );
        let mut entries = self.lock();
        entries.retain(|(k, _)| *k != key);
        entries.push((key, credential.clone()));
        Ok(())
    }

    fn reject_now(&self, credential: &GitCredential, opts: &CallOptions) -> Result<()> {
        opts.cancel.check()?;
        validate_credential(credential)?;
        let target = host_key(&credential.protocol, &credential.host);
        self.lock().retain(|(_, c)| {
            let matches = host_key(&c.protocol, &c.host) == target
                && (credential.username.is_none() || c.username == credential.username)
                && (credential.password.is_none() || c.password == credential.password);
            !matches
        });
        Ok(())
    }
}

impl CredentialStorePort for InMemorySessionStore {
    fn fill<'a>(
        &'a self,
        url: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<GitCredential>>> {
        ready(self.fill_now(url, opts))
    }

    fn approve<'a>(
        &'a self,
        credential: &'a GitCredential,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(self.approve_now(credential, opts))
    }

    fn reject<'a>(
        &'a self,
        credential: &'a GitCredential,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        ready(self.reject_now(credential, opts))
    }

    fn forget_all<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        let result = opts.cancel.check().map(|()| self.lock().clear());
        ready(result)
    }
}

#[cfg(test)]
#[path = "in_memory_session_store_tests.rs"]
mod tests;
