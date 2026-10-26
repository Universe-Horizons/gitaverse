//! Credential store port (implementation-plan.md M-26): where credentials for remote
//! operations come from and go to.
//!
//! Moved here in the wave 2 port consolidation (rust-port-plan.md §3) from
//! `packages/adapter-credentials/src/types.ts` (the structural copy in
//! `packages/application/src/remote/ports.ts` is the same trait). The SSH key and agent records
//! of that file are not port types; they stay with the credentials adapter.

use gitaverse_kernel::{BoxFuture, CallOptions, Result, Secret};

/// The attributes of the git credential protocol (gitcredentials(7)) this core uses.
///
/// Not serialisable: it carries [`Secret`]s.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct GitCredential {
    /// `https`, `http`, `ssh`, ... (lower case).
    pub protocol: String,
    /// Host name, with `:port` when the URL had one (lower case).
    pub host: String,
    /// Path without the leading slash; only helpers with `credential.useHttpPath` use it.
    pub path: Option<String>,
    /// The account.
    pub username: Option<String>,
    /// The password or token.
    pub password: Option<Secret>,
    /// Unix seconds after which `password` is stale (`password_expiry_utc`).
    pub password_expiry_utc: Option<i64>,
    /// OAuth refresh token handed out by helpers such as git-credential-manager.
    pub oauth_refresh_token: Option<Secret>,
}

/// Where credentials for remote operations come from and go to.
pub trait CredentialStorePort: Send + Sync {
    /// Looks up the credential for `url`; `None` when nothing is stored (and no prompt is
    /// possible).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an unusable URL, `NotFound` when git is missing, `Io` when git or
    /// a helper fails, `Cancelled` / `Timeout` from `opts`.
    fn fill<'a>(
        &'a self,
        url: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<GitCredential>>>;

    /// Stores `credential` after a successful authentication (needs `username` and
    /// `password`).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` without a username or password or for unusable fields, `Io`,
    /// `Cancelled` / `Timeout`.
    fn approve<'a>(
        &'a self,
        credential: &'a GitCredential,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Erases `credential` after a failed authentication; succeeds when nothing matched.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for unusable fields, `Io`, `Cancelled` / `Timeout`.
    fn reject<'a>(
        &'a self,
        credential: &'a GitCredential,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Erases every credential this store remembers having approved.
    ///
    /// # Errors
    ///
    /// `Io`, `Cancelled` / `Timeout`.
    fn forget_all<'a>(&'a self, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>>;
}
