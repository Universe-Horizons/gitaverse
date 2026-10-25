//! GPG port for commit signing setup (F-149; the GPG adapter implements it with
//! `gpg --with-colons`). Port of `packages/ports/src/os/gpg.ts`.

use gitaverse_kernel::{BoxFuture, CallOptions, Result, Secret};
use serde::{Deserialize, Serialize};

/// Validity of a key, from the `--with-colons` validity field.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GpgValidity {
    /// Usable.
    Valid,
    /// Past its expiry date.
    Expired,
    /// Revoked.
    Revoked,
    /// Invalid (e.g. a bad self-signature).
    Invalid,
    /// Not determined.
    Unknown,
}

/// A secret key from the user's keyring.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpgKey {
    /// Long key id (16 hex digits), as accepted by `user.signingkey`.
    pub key_id: String,
    /// Fingerprint.
    pub fingerprint: String,
    /// User ids (`Name (comment) <email>`), primary first.
    pub user_ids: Vec<String>,
    /// Public key algorithm, e.g. `ed25519`, `rsa4096`.
    pub algorithm: String,
    /// Unix seconds.
    pub created: i64,
    /// Unix seconds; `None` when the key does not expire.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<i64>,
    /// The key (or a subkey) has the signing capability.
    pub can_sign: bool,
    /// Validity.
    pub validity: GpgValidity,
}

/// Algorithm of a new key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GpgAlgorithm {
    /// Ed25519 (the default).
    #[default]
    Ed25519,
    /// RSA, 3072 bits.
    Rsa3072,
    /// RSA, 4096 bits.
    Rsa4096,
}

/// Parameters of a new key.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GpgKeySpec {
    /// Real name.
    pub name: String,
    /// E-mail address.
    pub email: String,
    /// Comment of the user id.
    pub comment: Option<String>,
    /// Key algorithm.
    pub algorithm: GpgAlgorithm,
    /// Days until expiry; `None`: never expires.
    pub expires_in_days: Option<u32>,
    /// `None`: an unprotected key (gpg `%no-protection`).
    pub passphrase: Option<Secret>,
}

/// Talks to the GPG installation.
pub trait GpgPort: Send + Sync {
    /// The secret keys of the user's keyring.
    ///
    /// # Errors
    ///
    /// `NotFound` when gpg is not installed, `Io`.
    fn list_secret_keys<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<Vec<GpgKey>>>;

    /// Generates a key in the user's keyring and returns it.
    ///
    /// # Errors
    ///
    /// `NotFound` when gpg is missing, `InvalidArgument` for an unusable spec, `Io` when gpg
    /// fails.
    fn generate_key<'a>(
        &'a self,
        spec: &'a GpgKeySpec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<GpgKey>>;

    /// The gpg version string, or `None` when gpg is not installed.
    ///
    /// # Errors
    ///
    /// `Io` when gpg exists but cannot be run.
    fn version<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<Option<String>>>;
}
