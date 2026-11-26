//! Access to the user's global git configuration, for the optional profile sync (F-141). The
//! interface is deliberately tiny so tests can use a fake and hosts can adapt `ConfigPort`.
//! Port of `settings/global-git-config.ts`.

use std::sync::Arc;

use gitaverse_domain::{ConfigScope as EntryScope, RepositoryInfo};
use gitaverse_kernel::{BoxFuture, CallOptions, Message, Result};
use gitaverse_ports::{ConfigPort, ConfigScope};
use serde::{Deserialize, Serialize};

use crate::errors::{invalid, js_trim};
use crate::profiles::{GpgFormatChange, ProfileIdentity};

/// Reads and writes `--global` git config values; keys are `section.name` (TS
/// `GlobalGitConfig`).
pub trait GlobalGitConfig: Send + Sync {
    /// The value, `None` when unset.
    ///
    /// # Errors
    ///
    /// The config port's errors (`Io`, `InvalidArgument`).
    fn get<'a>(
        &'a self,
        key: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<String>>>;

    /// Sets `key` to `value`.
    ///
    /// # Errors
    ///
    /// The config port's errors.
    fn set<'a>(
        &'a self,
        key: &'a str,
        value: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>>;

    /// Removes `key`; succeeds when it was not set.
    ///
    /// # Errors
    ///
    /// The config port's errors.
    fn unset<'a>(&'a self, key: &'a str, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>>;
}

/// A [`GlobalGitConfig`] over a `ConfigPort` (TS `globalGitConfigFromPort`). `ConfigPort::set`
/// needs a repository to run git in, so `anchor` is any open repository: the `global` scope is
/// written regardless of it.
pub struct PortGlobalGitConfig {
    config: Arc<dyn ConfigPort>,
    anchor: RepositoryInfo,
}

impl std::fmt::Debug for PortGlobalGitConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PortGlobalGitConfig")
            .field("anchor", &self.anchor.id)
            .finish_non_exhaustive()
    }
}

/// Adapts a `ConfigPort` to [`GlobalGitConfig`] (see [`PortGlobalGitConfig`]).
pub fn global_git_config_from_port(
    config: Arc<dyn ConfigPort>,
    anchor: RepositoryInfo,
) -> PortGlobalGitConfig {
    PortGlobalGitConfig { config, anchor }
}

impl GlobalGitConfig for PortGlobalGitConfig {
    fn get<'a>(
        &'a self,
        key: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<String>>> {
        Box::pin(async move {
            let entries = self.config.list(None, opts).await?;
            // The last global entry wins, as in git.
            Ok(entries
                .into_iter()
                .rfind(|e| e.scope == EntryScope::Global && e.key.eq_ignore_ascii_case(key))
                .map(|e| e.value))
        })
    }

    fn set<'a>(
        &'a self,
        key: &'a str,
        value: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.config
            .set(&self.anchor, key, value, ConfigScope::Global, opts)
    }

    fn unset<'a>(&'a self, key: &'a str, opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        self.config
            .unset(&self.anchor, key, ConfigScope::Global, opts)
    }
}

/// A git key written by the identity sync (TS `IdentityConfigKey`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum IdentityConfigKey {
    /// `user.name`.
    #[serde(rename = "user.name")]
    UserName,
    /// `user.email`.
    #[serde(rename = "user.email")]
    UserEmail,
    /// `user.signingkey`.
    #[serde(rename = "user.signingkey")]
    UserSigningKey,
    /// `gpg.format` (Rust addition): `ssh` when the profile signs with its SSH key.
    #[serde(rename = "gpg.format")]
    GpgFormat,
}

impl IdentityConfigKey {
    /// The git key.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::UserName => "user.name",
            Self::UserEmail => "user.email",
            Self::UserSigningKey => "user.signingkey",
            Self::GpgFormat => "gpg.format",
        }
    }
}

/// The git keys written by the identity sync, in write order (TS `identityConfigKeys`).
pub const IDENTITY_CONFIG_KEYS: [IdentityConfigKey; 4] = [
    IdentityConfigKey::UserName,
    IdentityConfigKey::UserEmail,
    IdentityConfigKey::UserSigningKey,
    IdentityConfigKey::GpgFormat,
];

/// Previous values of the identity keys (Memento): `None` means the key was unset (TS
/// `IdentityMemento`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct IdentityMemento {
    /// `user.name`.
    #[serde(rename = "user.name")]
    pub user_name: Option<String>,
    /// `user.email`.
    #[serde(rename = "user.email")]
    pub user_email: Option<String>,
    /// `user.signingkey`.
    #[serde(rename = "user.signingkey")]
    pub user_signing_key: Option<String>,
    /// `gpg.format` (Rust addition; absent in older mementos).
    #[serde(rename = "gpg.format", default)]
    pub gpg_format: Option<String>,
}

impl IdentityMemento {
    /// The value of `key`.
    pub fn get(&self, key: IdentityConfigKey) -> Option<&str> {
        match key {
            IdentityConfigKey::UserName => self.user_name.as_deref(),
            IdentityConfigKey::UserEmail => self.user_email.as_deref(),
            IdentityConfigKey::UserSigningKey => self.user_signing_key.as_deref(),
            IdentityConfigKey::GpgFormat => self.gpg_format.as_deref(),
        }
    }

    fn set(&mut self, key: IdentityConfigKey, value: Option<String>) {
        match key {
            IdentityConfigKey::UserName => self.user_name = value,
            IdentityConfigKey::UserEmail => self.user_email = value,
            IdentityConfigKey::UserSigningKey => self.user_signing_key = value,
            IdentityConfigKey::GpgFormat => self.gpg_format = value,
        }
    }
}

/// The identity a profile syncs (TS `SyncedIdentity`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncedIdentity {
    /// `user.name`.
    pub name: String,
    /// `user.email`.
    pub email: String,
    /// `user.signingkey`; removed when `None`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing_key: Option<String>,
    /// What happens to `gpg.format` (Rust addition; `keep` by default).
    #[serde(default)]
    pub gpg_format: GpgFormatChange,
}

/// Whether a `gpg.format` value is `ssh` (git compares it without case).
fn is_ssh_format(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.trim().eq_ignore_ascii_case("ssh"))
}

/// Writes `identity` to the global config: `user.name` and `user.email` are set,
/// `user.signingkey` is set or removed, and `gpg.format` is set to `ssh`, cleared when it is
/// `ssh`, or left alone ([`GpgFormatChange`]). All previous values are captured first so a
/// failure part-way (or a later step of the caller) can be undone with [`restore_identity`].
/// Values that are already right are not written.
///
/// # Errors
///
/// The config's errors (the config is then restored to its previous state, best effort);
/// `InvalidArgument` (`error.settings.identity`) for an empty name or email, before anything is
/// written.
pub async fn apply_identity(
    git: &dyn GlobalGitConfig,
    identity: &SyncedIdentity,
    opts: &CallOptions,
) -> Result<IdentityMemento> {
    let mut previous = IdentityMemento::default();
    for key in IDENTITY_CONFIG_KEYS {
        previous.set(key, git.get(key.as_str(), opts).await?);
    }
    if identity.name.is_empty() || identity.email.is_empty() {
        return Err(invalid(Message::new(
            "error.settings.identity",
            "A synced identity needs a name and an email.",
        )));
    }
    let gpg_format = match identity.gpg_format {
        GpgFormatChange::Keep => None,
        GpgFormatChange::SetSsh => Some(Some("ssh")),
        GpgFormatChange::ClearSsh => {
            is_ssh_format(previous.get(IdentityConfigKey::GpgFormat)).then_some(None)
        }
    };
    let wanted = [
        (IdentityConfigKey::UserName, Some(identity.name.as_str())),
        (IdentityConfigKey::UserEmail, Some(identity.email.as_str())),
        (
            IdentityConfigKey::UserSigningKey,
            identity.signing_key.as_deref(),
        ),
    ]
    .into_iter()
    .chain(gpg_format.map(|v| (IdentityConfigKey::GpgFormat, v)));
    for (key, value) in wanted {
        if previous.get(key) == value {
            continue;
        }
        let r = match value {
            None => git.unset(key.as_str(), opts).await,
            Some(v) => git.set(key.as_str(), v, opts).await,
        };
        if let Err(e) = r {
            // Best effort: the original error is what the caller needs.
            let _ = restore_identity(git, &previous).await;
            return Err(e);
        }
    }
    Ok(previous)
}

/// Reads the identity the global config holds now: `user.name`, `user.email` and
/// `user.signingkey`, each trimmed. The signing key goes to the SSH key fields (signing with
/// SSH) when `gpg.format` is `ssh` or the value looks like an SSH key (a key line, a `.pub` or
/// another path), else it is the GPG key id. A value that is empty or breaks the profile
/// identity rules (name 1 to 200 characters without control characters; email 3 to 320
/// characters with an `@` and no white space; a GPG key id 1 to 512 characters, an SSH public
/// key up to 8192) is left out, so the identity is always a valid [`ProfileIdentity`]. The flag
/// is `true` when a non-blank value was left out that way: git still holds it, so syncing the
/// identity as read would overwrite or remove it. Used to seed the first profile; the values
/// are never logged.
///
/// # Errors
///
/// The config's errors.
pub async fn read_identity(
    git: &dyn GlobalGitConfig,
    opts: &CallOptions,
) -> Result<(ProfileIdentity, bool)> {
    let mut read = [None, None, None, None];
    for (slot, key) in read.iter_mut().zip(IDENTITY_CONFIG_KEYS) {
        *slot = git
            .get(key.as_str(), opts)
            .await?
            .map(|v| js_trim(&v).to_owned())
            .filter(|v| !v.is_empty());
    }
    let [name, email, signing_key, gpg_format] = read;
    let mut dropped = false;
    let mut keep = |value: Option<String>, field: fn(String) -> ProfileIdentity| {
        let value = value?;
        if field(value.clone()).issue().is_none() {
            Some(value)
        } else {
            dropped = true;
            None
        }
    };
    let identity = ProfileIdentity {
        name: keep(name, |v| ProfileIdentity {
            name: Some(v),
            ..ProfileIdentity::default()
        }),
        email: keep(email, |v| ProfileIdentity {
            email: Some(v),
            ..ProfileIdentity::default()
        }),
        ..ProfileIdentity::default()
    };
    let identity = match signing_key {
        None => identity,
        Some(value) => {
            let with_key = identity
                .clone()
                .with_git_signing_key(value, gpg_format.as_deref());
            if with_key.issue().is_none() {
                with_key
            } else {
                dropped = true;
                identity
            }
        }
    };
    Ok((identity, dropped))
}

/// Puts the identity keys back to `memento`. Never cancelled; keeps going after a failure.
///
/// # Errors
///
/// The first failure of the config.
pub async fn restore_identity(git: &dyn GlobalGitConfig, memento: &IdentityMemento) -> Result<()> {
    let opts = CallOptions::default();
    let mut first = None;
    for key in IDENTITY_CONFIG_KEYS {
        let value = memento.get(key);
        if let Ok(current) = git.get(key.as_str(), &opts).await
            && current.as_deref() == value
        {
            continue;
        }
        let r = match value {
            None => git.unset(key.as_str(), &opts).await,
            Some(v) => git.set(key.as_str(), v, &opts).await,
        };
        if let Err(e) = r {
            first.get_or_insert(e);
        }
    }
    first.map_or(Ok(()), Err)
}

#[cfg(test)]
#[path = "global_git_config_tests.rs"]
mod tests;
