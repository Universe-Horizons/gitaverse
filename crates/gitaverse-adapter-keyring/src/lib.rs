//! Gitaverse keychain adapter (layer L4): [`KeyringSecretStore`] implements `SecretStorePort`
//! over the `keyring` crate. Rust addition for the Anthropic API key of "Analyse with Claude"
//! (ADR-0007); no TypeScript counterpart.
//!
//! - **Keychain or nothing.** Linux uses the Secret Service over the pure-Rust zbus stack
//!   (GNOME Keyring, `KWallet`), macOS the Keychain, Windows the Credential Manager. Any other
//!   platform, and a Linux session without a Secret Service, reports
//!   [`SecretBackend::Unavailable`]: nothing is stored, never in plain text.
//! - **Lazy.** [`KeyringSecretStore::new`] does no I/O. The first call probes the keychain once
//!   (a read of a probe entry) and remembers the answer.
//! - **Injectable.** [`KeyringSecretStore::with_builder`] takes the credential builder per
//!   instance; the process-global `keyring::set_default_credential_builder` is never called, so
//!   tests inject keyring's mock builder and run in parallel without touching D-Bus.
//! - **Off the executor.** Keychain calls block (D-Bus round trips), so each runs on the
//!   `blocking` pool.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use gitaverse_kernel::{AppError, BoxFuture, ErrorCode, Message, Result, Secret};
use gitaverse_ports::{SecretBackend, SecretStorePort};
use keyring::Entry;
use keyring::credential::CredentialBuilder;

/// The service and account of the probe entry (read, never written).
const PROBE: (&str, &str) = ("gitaverse", "keychain-probe");

#[derive(Default)]
struct State {
    backend: Option<SecretBackend>,
    entries: HashMap<(String, String), Arc<Entry>>,
}

/// `SecretStorePort` over the OS keychain.
pub struct KeyringSecretStore {
    builder: Option<Arc<CredentialBuilder>>,
    name: String,
    state: Arc<Mutex<State>>,
}

impl std::fmt::Debug for KeyringSecretStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("KeyringSecretStore")
            .field("name", &self.name)
            .field("builder", &self.builder.is_some())
            .finish_non_exhaustive()
    }
}

fn lock(m: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The platform's keychain builder and its name, `None` where there is no keychain.
#[cfg_attr(
    any(target_os = "linux", target_os = "macos", windows),
    expect(
        clippy::unnecessary_wraps,
        reason = "`None` on the platforms without a keychain backend"
    )
)]
fn platform_builder() -> Option<(Box<CredentialBuilder>, &'static str)> {
    #[cfg(target_os = "linux")]
    {
        Some((
            keyring::secret_service::default_credential_builder(),
            "Secret Service",
        ))
    }
    #[cfg(target_os = "macos")]
    {
        Some((
            keyring::macos::default_credential_builder(),
            "macOS Keychain",
        ))
    }
    #[cfg(windows)]
    {
        Some((
            keyring::windows::default_credential_builder(),
            "Windows Credential Manager",
        ))
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        None
    }
}

fn unavailable(reason: &str) -> AppError {
    AppError::new(
        ErrorCode::Unsupported,
        Message::new(
            "keyring.unavailable",
            "No keychain is available ({reason}); set ANTHROPIC_API_KEY instead.",
        )
        .with_param("reason", reason.to_owned()),
    )
}

fn keychain_error(e: &keyring::Error) -> AppError {
    // The error texts of keyring name the backend failure, never a stored value.
    AppError::new(
        ErrorCode::Io,
        Message::new("keyring.failed", "The keychain failed: {reason}")
            .with_param("reason", e.to_string()),
    )
}

impl KeyringSecretStore {
    /// The store of this platform's keychain. Does no I/O.
    pub fn new() -> Self {
        match platform_builder() {
            Some((builder, name)) => Self::with_builder(builder, name),
            None => Self {
                builder: None,
                name: String::new(),
                state: Arc::default(),
            },
        }
    }

    /// A store over `builder`, reported as the keychain `name` (tests pass keyring's mock
    /// builder). Does no I/O.
    pub fn with_builder(builder: Box<CredentialBuilder>, name: &str) -> Self {
        Self {
            builder: Some(Arc::from(builder)),
            name: name.to_owned(),
            state: Arc::default(),
        }
    }

    /// The entry for `(service, account)`, built once and kept (keyring's mock credentials keep
    /// their value per entry).
    fn entry(&self, service: &str, account: &str) -> Result<Arc<Entry>> {
        let key = (service.to_owned(), account.to_owned());
        if let Some(e) = lock(&self.state).entries.get(&key) {
            return Ok(Arc::clone(e));
        }
        let builder = self
            .builder
            .as_ref()
            .ok_or_else(|| unavailable("no keychain on this platform"))?;
        let credential = builder
            .build(None, service, account)
            .map_err(|e| keychain_error(&e))?;
        let entry = Arc::new(Entry::new_with_credential(credential));
        lock(&self.state).entries.insert(key, Arc::clone(&entry));
        Ok(entry)
    }

    async fn probe(&self) -> SecretBackend {
        if let Some(b) = lock(&self.state).backend.clone() {
            return b;
        }
        let backend = if self.builder.is_none() {
            SecretBackend::Unavailable {
                reason: "no keychain on this platform".to_owned(),
            }
        } else {
            match self.entry(PROBE.0, PROBE.1) {
                Err(e) => SecretBackend::Unavailable {
                    reason: e.message().fallback.to_string(),
                },
                Ok(entry) => {
                    let read = blocking::unblock(move || entry.get_password().map(|_| ())).await;
                    match read {
                        Ok(()) | Err(keyring::Error::NoEntry) => SecretBackend::Keychain {
                            name: self.name.clone(),
                        },
                        Err(e) => SecretBackend::Unavailable {
                            reason: e.to_string(),
                        },
                    }
                }
            }
        };
        if let SecretBackend::Unavailable { reason } = &backend {
            tracing::info!(reason = %reason, "no keychain for secrets");
        }
        lock(&self.state).backend = Some(backend.clone());
        backend
    }

    async fn require(&self) -> Result<()> {
        match self.probe().await {
            SecretBackend::Keychain { .. } => Ok(()),
            SecretBackend::Unavailable { reason } => Err(unavailable(&reason)),
        }
    }
}

impl Default for KeyringSecretStore {
    fn default() -> Self {
        Self::new()
    }
}

impl SecretStorePort for KeyringSecretStore {
    fn get<'a>(
        &'a self,
        service: &'a str,
        account: &'a str,
    ) -> BoxFuture<'a, Result<Option<Secret>>> {
        Box::pin(async move {
            self.require().await?;
            let entry = self.entry(service, account)?;
            let read = blocking::unblock(move || entry.get_password()).await;
            match read {
                Ok(value) => Ok(Some(Secret::new(value))),
                Err(keyring::Error::NoEntry) => Ok(None),
                Err(e) => Err(keychain_error(&e)),
            }
        })
    }

    fn set<'a>(
        &'a self,
        service: &'a str,
        account: &'a str,
        value: &'a Secret,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.require().await?;
            let entry = self.entry(service, account)?;
            let value = value.clone();
            blocking::unblock(move || entry.set_password(value.expose()))
                .await
                .map_err(|e| keychain_error(&e))
        })
    }

    fn delete<'a>(&'a self, service: &'a str, account: &'a str) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.require().await?;
            let entry = self.entry(service, account)?;
            match blocking::unblock(move || entry.delete_credential()).await {
                Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
                Err(e) => Err(keychain_error(&e)),
            }
        })
    }

    fn backend(&self) -> BoxFuture<'_, SecretBackend> {
        Box::pin(self.probe())
    }
}

#[cfg(test)]
mod tests;
