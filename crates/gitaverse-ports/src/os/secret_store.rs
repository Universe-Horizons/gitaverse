//! Secret store port: credentials kept in the operating system's keychain (Secret Service on
//! Linux, Keychain on macOS, Credential Manager on Windows). Rust addition for the Anthropic API
//! key (ADR-0007).
//!
//! Unlike [`CredentialStorePort`](crate::CredentialStorePort), which goes through the user's git
//! credential helpers and may store in plain text, an implementation of this port refuses to
//! store anything when no keychain is available.

use gitaverse_kernel::{BoxFuture, Result, Secret};
use serde::{Deserialize, Serialize};

/// Where secrets go.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum SecretBackend {
    /// A keychain answered.
    Keychain {
        /// Its name ("Secret Service", "macOS Keychain", ...).
        name: String,
    },
    /// No keychain: nothing can be stored.
    Unavailable {
        /// Why, for the user.
        reason: String,
    },
}

impl SecretBackend {
    /// True when secrets can be stored.
    pub fn is_available(&self) -> bool {
        matches!(self, Self::Keychain { .. })
    }
}

/// Reads and writes secrets by `(service, account)`.
pub trait SecretStorePort: Send + Sync {
    /// The secret, `None` when none is stored.
    ///
    /// # Errors
    ///
    /// `Unsupported` when no keychain is available, `Io` when it fails.
    fn get<'a>(
        &'a self,
        service: &'a str,
        account: &'a str,
    ) -> BoxFuture<'a, Result<Option<Secret>>>;

    /// Stores `value`, replacing any earlier one.
    ///
    /// # Errors
    ///
    /// `Unsupported` when no keychain is available (never a plain-text fallback), `Io`.
    fn set<'a>(
        &'a self,
        service: &'a str,
        account: &'a str,
        value: &'a Secret,
    ) -> BoxFuture<'a, Result<()>>;

    /// Removes the secret; removing a missing one succeeds.
    ///
    /// # Errors
    ///
    /// `Unsupported` when no keychain is available, `Io`.
    fn delete<'a>(&'a self, service: &'a str, account: &'a str) -> BoxFuture<'a, Result<()>>;

    /// The backend, probed on first use and then remembered.
    fn backend(&self) -> BoxFuture<'_, SecretBackend>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backends_serialise_with_a_kind_tag() {
        let k = SecretBackend::Keychain {
            name: "Secret Service".into(),
        };
        assert!(k.is_available());
        assert_eq!(serde_json::to_value(&k).unwrap()["kind"], "keychain");
        let u = SecretBackend::Unavailable {
            reason: "no D-Bus".into(),
        };
        assert!(!u.is_available());
        assert_eq!(serde_json::to_value(&u).unwrap()["kind"], "unavailable");
    }
}
