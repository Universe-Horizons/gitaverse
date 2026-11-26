//! Profile model (F-141): identity, integrations, preferences, tabs and avatar per profile.
//! Profiles never contain credentials: integrations reference accounts by id only. Port of
//! `settings/profiles.ts`.

use std::collections::HashSet;

use gitaverse_app_appstate::OpenTab;
use gitaverse_kernel::{Message, MessageParam, Result};
use serde::{Deserialize, Serialize};

use crate::errors::{
    has_control_chars, invalid, is_js_space, is_lower_alnum, is_lower_alnum_dash, js_len, js_trim,
    matches_id,
};
use crate::model::SettingValues;
use crate::zod::check_len;

/// Schema version of the profiles document. Version 2 added the identity's `signingFormat`,
/// `sshPrivateKey` and `sshPublicKey`: an older application, whose identity refuses unknown
/// keys, then reports a newer document instead of resetting it. Version 1 documents parse
/// unchanged.
pub const PROFILES_SCHEMA_VERSION: u64 = 2;
/// Maximum number of profiles.
pub const MAX_PROFILES: usize = 50;
/// The id of the profile created on first run.
pub const DEFAULT_PROFILE_ID: &str = "default";

const NO_CONTROL: &str = "control characters are not allowed";

fn text(field: &str, s: &str, min: usize, max: usize, control: &str) -> Option<String> {
    if let Err(issue) = check_len(s, min, max) {
        return Some(format!("{field}: {}", issue.message));
    }
    has_control_chars(s).then(|| format!("{field}: {control}"))
}

fn optional(
    field: &str,
    s: Option<&String>,
    min: usize,
    max: usize,
    control: &str,
) -> Option<String> {
    s.and_then(|s| text(field, s, min, max, control))
}

fn invalid_record(what: &str, reason: &str) -> gitaverse_kernel::AppError {
    invalid(
        Message::new(
            "error.settings.profile-field",
            "The profile {what} is not valid: {reason}",
        )
        .with_param("what", what.to_owned())
        .with_param("reason", reason),
    )
}

/// How a profile signs commits (TS has no counterpart; Rust addition, F-141).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProfileSigningFormat {
    /// `openpgp`: GPG, with the key id in `signing_key`.
    Openpgp,
    /// `ssh`: the profile's SSH key (`ssh_private_key`, `ssh_public_key`).
    Ssh,
}

/// Git identity of a profile (TS `profileIdentitySchema`, `ProfileIdentity`; the signing format
/// and the SSH key pair are Rust additions).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileIdentity {
    /// `user.name` (1 to 200 characters, no control characters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// `user.email` (3 to 320 characters, an `@`, no white space).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// `user.signingkey` for GPG (1 to 512 characters). With `signing_format` `ssh` it is unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing_key: Option<String>,
    /// `signingFormat`: `ssh` signs with the SSH key below, `openpgp` with `signing_key`. Unset:
    /// `signing_key`, if any, is written as is and `gpg.format` is left alone (profiles saved
    /// before this field; see [`ProfileIdentity::with_legacy_signing_key_split`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing_format: Option<ProfileSigningFormat>,
    /// `sshPrivateKey`: absolute path of the private key (1 to 4096 characters, no control
    /// characters, not ending in `.pub`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_private_key: Option<String>,
    /// `sshPublicKey`: absolute path of the `.pub` file, or a public key line (`type base64
    /// [comment]`, optionally `key::`), 1 to 8192 characters, no control characters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh_public_key: Option<String>,
}

/// Whether `s` is an SSH key type name: `ssh-*`, `sk-*` or `ecdsa-sha2-nistp{256,384,521}`.
fn is_ssh_key_type(s: &str) -> bool {
    (s.starts_with("ssh-") && s.len() > 4)
        || (s.starts_with("sk-") && s.len() > 3)
        || matches!(
            s,
            "ecdsa-sha2-nistp256" | "ecdsa-sha2-nistp384" | "ecdsa-sha2-nistp521"
        )
}

/// Whether `value` is a public key line (`ssh-ed25519 AAAA... [comment]`), optionally prefixed
/// by `key::`, rather than a path.
pub fn is_public_key_line(value: &str) -> bool {
    let line = js_trim(value);
    let line = line.strip_prefix("key::").unwrap_or(line);
    let mut words = line.split_whitespace();
    words.next().is_some_and(is_ssh_key_type) && words.next().is_some()
}

/// Whether `value` names a `.pub` file (any case).
fn is_pub_file(value: &str) -> bool {
    value
        .get(value.len().saturating_sub(4)..)
        .is_some_and(|ext| ext.eq_ignore_ascii_case(".pub"))
}

/// Whether `value` looks like a file path: starts with `/`, `~` or a drive letter (`C:\`,
/// `C:/`), or holds a `/` or `\`.
fn looks_like_path(value: &str) -> bool {
    let b = value.as_bytes();
    value.starts_with('/')
        || value.starts_with('~')
        || (b.len() >= 3
            && b[0].is_ascii_alphabetic()
            && b[1] == b':'
            && matches!(b[2], b'\\' | b'/'))
        || value.contains('/')
        || value.contains('\\')
}

/// What the identity sync does with `gpg.format` (Rust addition, F-141).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GpgFormatChange {
    /// Leave `gpg.format` as it is.
    #[default]
    Keep,
    /// Set `gpg.format = ssh`.
    SetSsh,
    /// Unset `gpg.format` when it is `ssh`, so git's default (`openpgp`) applies; any other
    /// value (`x509`) is left alone.
    ClearSsh,
}

impl ProfileIdentity {
    /// Checks the schema rules.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`error.settings.profile-field`, what `identity`) with the first
    /// problem as `reason`.
    pub fn validate(&self) -> Result<()> {
        self.issue()
            .map_or(Ok(()), |r| Err(invalid_record("identity", &r)))
    }

    pub(crate) fn issue(&self) -> Option<String> {
        optional("name", self.name.as_ref(), 1, 200, NO_CONTROL)
            .or_else(|| {
                let email = self.email.as_ref()?;
                text("email", email, 3, 320, NO_CONTROL).or_else(|| {
                    (email.contains(is_js_space) || !email.contains('@'))
                        .then(|| "email: not an email address".to_owned())
                })
            })
            .or_else(|| optional("signingKey", self.signing_key.as_ref(), 1, 512, NO_CONTROL))
            .or_else(|| {
                let private = self.ssh_private_key.as_ref()?;
                text("sshPrivateKey", private, 1, 4096, NO_CONTROL).or_else(|| {
                    is_pub_file(js_trim(private))
                        .then(|| "sshPrivateKey: a .pub file is a public key".to_owned())
                })
            })
            .or_else(|| {
                let public = self.ssh_public_key.as_ref()?;
                text("sshPublicKey", public, 1, 8192, NO_CONTROL).or_else(|| {
                    (!is_pub_file(js_trim(public)) && !is_public_key_line(public))
                        .then(|| "sshPublicKey: not a .pub file or a public key line".to_owned())
                })
            })
            .or_else(|| {
                (self.signing_format == Some(ProfileSigningFormat::Ssh)
                    && self.ssh_private_key.is_none()
                    && self.ssh_public_key.is_none())
                .then(|| "signingFormat: signing with SSH needs an SSH key".to_owned())
            })
            .or_else(|| {
                (self.signing_format == Some(ProfileSigningFormat::Openpgp)
                    && self.signing_key.is_none())
                .then(|| "signingKey: signing with GPG needs a key id".to_owned())
            })
    }

    /// The value the sync writes to `user.signingkey`:
    ///
    /// - signing with SSH: the public key path when the private key is unset or sits next to
    ///   it (`<private>.pub`); else the private key path; else `key::<public key line>`;
    /// - otherwise `signing_key` as stored (a GPG key id, or the raw value of a profile saved
    ///   before the signing format existed).
    pub fn git_signing_key(&self) -> Option<String> {
        if self.signing_format != Some(ProfileSigningFormat::Ssh) {
            return self.signing_key.clone();
        }
        let public = self.ssh_public_key.as_deref().map(js_trim);
        let private = self.ssh_private_key.as_deref().map(js_trim);
        let public_line = public.filter(|p| is_public_key_line(p));
        let public_path = public.filter(|p| !is_public_key_line(p));
        if let Some(p) = public_path
            && private.is_none_or(|k| p == format!("{k}.pub"))
        {
            return Some(p.to_owned());
        }
        if let Some(k) = private {
            return Some(k.to_owned());
        }
        if let Some(line) = public_line {
            return Some(if line.starts_with("key::") {
                line.to_owned()
            } else {
                format!("key::{line}")
            });
        }
        public_path.map(str::to_owned)
    }

    /// What the sync does with `gpg.format`: set it for SSH, clear an `ssh` value for GPG, and
    /// leave it alone otherwise.
    pub fn gpg_format_change(&self) -> GpgFormatChange {
        match self.signing_format {
            Some(ProfileSigningFormat::Ssh) => GpgFormatChange::SetSsh,
            Some(ProfileSigningFormat::Openpgp) => GpgFormatChange::ClearSsh,
            None => GpgFormatChange::Keep,
        }
    }

    /// Splits the single signing key of a profile saved before the signing format existed
    /// (`signing_format` unset, `signing_key` set) into the new fields; `None` when there is
    /// nothing to split:
    ///
    /// - a public key line (`ssh-ed25519 AAAA...`, `key::...`) or a `.pub` path becomes the
    ///   public key, signing with SSH;
    /// - another path becomes the private key, signing with SSH;
    /// - anything else (a GPG key id, a fingerprint, an email) stays the GPG key id.
    ///
    /// [`git_signing_key`](Self::git_signing_key) of the result is the old value, except that a
    /// bare key line gains `key::` (the same meaning to git).
    pub fn with_legacy_signing_key_split(&self) -> Option<ProfileIdentity> {
        if self.signing_format.is_some() {
            return None;
        }
        let key = self.signing_key.as_deref()?;
        let value = js_trim(key).to_owned();
        let mut next = self.clone();
        if is_public_key_line(&value) || is_pub_file(&value) {
            next.ssh_public_key = Some(value);
            next.signing_key = None;
            next.signing_format = Some(ProfileSigningFormat::Ssh);
        } else if looks_like_path(&value) {
            next.ssh_private_key = Some(value);
            next.signing_key = None;
            next.signing_format = Some(ProfileSigningFormat::Ssh);
        } else {
            next.signing_format = Some(ProfileSigningFormat::Openpgp);
        }
        Some(next)
    }

    /// The identity with `value`, read from git's `user.signingkey`, in the right field:
    /// with `gpg.format = ssh`, or a value that looks like an SSH key (a key line, a `.pub` or
    /// another path), the SSH key fields; otherwise the GPG key id.
    pub(crate) fn with_git_signing_key(mut self, value: String, gpg_format: Option<&str>) -> Self {
        let ssh = gpg_format.is_some_and(|f| js_trim(f).eq_ignore_ascii_case("ssh"));
        let looks_ssh =
            is_public_key_line(&value) || is_pub_file(&value) || looks_like_path(&value);
        if ssh || looks_ssh {
            self.signing_format = Some(ProfileSigningFormat::Ssh);
            if is_public_key_line(&value) || is_pub_file(&value) {
                self.ssh_public_key = Some(value);
            } else {
                self.ssh_private_key = Some(value);
            }
        } else {
            self.signing_format = Some(ProfileSigningFormat::Openpgp);
            self.signing_key = Some(value);
        }
        self
    }
}

/// A connected account reference: provider and account id, never a token (TS
/// `profileIntegrationSchema`, `ProfileIntegration`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileIntegration {
    /// Provider id (`github`).
    pub provider: String,
    /// The account id in the integrations store.
    pub account_id: String,
}

impl ProfileIntegration {
    /// A reference to `account_id` of `provider`.
    pub fn new(provider: impl Into<String>, account_id: impl Into<String>) -> Self {
        Self {
            provider: provider.into(),
            account_id: account_id.into(),
        }
    }

    /// Checks the schema rules.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`error.settings.profile-field`, what `integrations`).
    pub fn validate(&self) -> Result<()> {
        self.issue()
            .map_or(Ok(()), |r| Err(invalid_record("integrations", &r)))
    }

    pub(crate) fn issue(&self) -> Option<String> {
        if !matches_id(&self.provider, is_lower_alnum, is_lower_alnum_dash, 63) {
            return Some("provider: invalid provider id".to_owned());
        }
        text("accountId", &self.account_id, 1, 256, NO_CONTROL)
    }
}

/// The avatar of a profile (TS `profileAvatarSchema`, `ProfileAvatar`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    deny_unknown_fields,
    from = "AvatarRepr"
)]
pub enum ProfileAvatar {
    /// `{ kind: "initials" }`.
    #[default]
    Initials,
    /// `{ kind: "url", url }`: an http(s) image.
    Url {
        /// The image URL (at most 2048 characters).
        url: String,
    },
    /// `{ kind: "file", path }`: a local image.
    File {
        /// The image path (1 to 4096 characters).
        path: String,
    },
}

/// The stored shape of [`ProfileAvatar`]: serde ignores extra keys next to the tag of a unit
/// variant, so `initials` is read as an empty struct variant to keep zod's `.strict()`.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
enum AvatarRepr {
    Initials {},
    Url { url: String },
    File { path: String },
}

impl From<AvatarRepr> for ProfileAvatar {
    fn from(r: AvatarRepr) -> Self {
        match r {
            AvatarRepr::Initials {} => Self::Initials,
            AvatarRepr::Url { url } => Self::Url { url },
            AvatarRepr::File { path } => Self::File { path },
        }
    }
}

fn is_http_url(url: &str) -> bool {
    let lower = url.get(..8).unwrap_or(url).to_ascii_lowercase();
    let rest = if lower.starts_with("https://") {
        url.get(8..)
    } else if lower.starts_with("http://") {
        url.get(7..)
    } else {
        None
    };
    rest.is_some_and(|r| !r.is_empty() && !r.contains(is_js_space))
}

impl ProfileAvatar {
    /// Checks the schema rules.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`error.settings.profile-field`, what `avatar`).
    pub fn validate(&self) -> Result<()> {
        self.issue()
            .map_or(Ok(()), |r| Err(invalid_record("avatar", &r)))
    }

    pub(crate) fn issue(&self) -> Option<String> {
        match self {
            Self::Initials => None,
            Self::Url { url } => {
                if js_len(url) > 2048 {
                    return Some("url: String must contain at most 2048 character(s)".to_owned());
                }
                if !is_http_url(url) {
                    return Some("url: not an http(s) URL".to_owned());
                }
                has_control_chars(url).then(|| format!("url: {NO_CONTROL}"))
            }
            Self::File { path } => text("path", path, 1, 4096, "invalid path"),
        }
    }
}

/// A stored profile (TS `profileSchema`, `Profile`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Profile {
    /// Slug id (`[a-z0-9][a-z0-9-]{0,62}`).
    pub id: String,
    /// Display name (1 to 100 characters).
    pub name: String,
    /// The git identity.
    pub identity: ProfileIdentity,
    /// The avatar.
    pub avatar: ProfileAvatar,
    /// Connected accounts (at most 50).
    pub integrations: Vec<ProfileIntegration>,
    /// Sparse setting overrides (profile-eligible keys only; validated by the settings
    /// catalogue).
    pub preferences: SettingValues,
    /// Tabs saved when the profile was left; restored when it is switched to (at most 100).
    pub tabs: Vec<OpenTab>,
    /// Write the identity to the global git config while this profile is active.
    pub gitconfig_sync: bool,
    /// Creation time, milliseconds since the Unix epoch.
    pub created_at: u64,
    /// Last change, milliseconds since the Unix epoch.
    pub updated_at: u64,
}

fn reason_of(e: &gitaverse_kernel::AppError) -> String {
    match e.message().param("reason") {
        Some(MessageParam::Text(s)) => s.clone(),
        Some(MessageParam::Number(n)) => n.to_string(),
        None => e.message().fallback.to_string(),
    }
}

impl Profile {
    /// Checks the schema rules.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`error.settings.profile-field`, what `profile`) with the first
    /// problem as `reason`.
    pub fn validate(&self) -> Result<()> {
        self.issue()
            .map_or(Ok(()), |r| Err(invalid_record("profile", &r)))
    }

    pub(crate) fn issue(&self) -> Option<String> {
        if !matches_id(&self.id, is_lower_alnum, is_lower_alnum_dash, 62) {
            return Some("id: invalid profile id".to_owned());
        }
        text("name", &self.name, 1, 100, NO_CONTROL)
            .or_else(|| self.identity.issue().map(|r| format!("identity.{r}")))
            .or_else(|| self.avatar.issue().map(|r| format!("avatar.{r}")))
            .or_else(|| {
                (self.integrations.len() > 50)
                    .then(|| "integrations: Array must contain at most 50 element(s)".to_owned())
            })
            .or_else(|| {
                self.integrations
                    .iter()
                    .find_map(ProfileIntegration::issue)
                    .map(|r| format!("integrations.{r}"))
            })
            .or_else(|| {
                (self.tabs.len() > 100)
                    .then(|| "tabs: Array must contain at most 100 element(s)".to_owned())
            })
            .or_else(|| {
                self.tabs
                    .iter()
                    .find_map(|t| t.validate().err())
                    .map(|e| format!("tabs.{}", reason_of(&e)))
            })
    }
}

/// The stored profiles document (TS `profilesDocumentSchema`, `ProfilesDocument`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfilesDocument {
    /// At least 1.
    pub schema_version: u64,
    /// The active profile (`""` only while there is none).
    pub active_id: String,
    /// The profiles in creation order (at most [`MAX_PROFILES`]).
    pub profiles: Vec<Profile>,
}

impl ProfilesDocument {
    /// Checks the schema rules: each profile, unique ids, an existing active profile.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` (`error.settings.profile-field`, what `profiles`).
    pub fn validate(&self) -> Result<()> {
        self.issue()
            .map_or(Ok(()), |r| Err(invalid_record("profiles", &r)))
    }

    pub(crate) fn issue(&self) -> Option<String> {
        if self.schema_version < 1 {
            return Some("schemaVersion: Number must be greater than or equal to 1".to_owned());
        }
        if self.profiles.len() > MAX_PROFILES {
            return Some(format!(
                "profiles: Array must contain at most {MAX_PROFILES} element(s)"
            ));
        }
        if let Some(r) = self.profiles.iter().find_map(Profile::issue) {
            return Some(format!("profiles.{r}"));
        }
        let ids: HashSet<&str> = self.profiles.iter().map(|p| p.id.as_str()).collect();
        if ids.len() != self.profiles.len() {
            return Some("duplicate profile id".to_owned());
        }
        if !self.profiles.is_empty() && !ids.contains(self.active_id.as_str()) {
            return Some("the active profile does not exist".to_owned());
        }
        None
    }
}

/// What `ProfileService::create` takes (TS `NewProfile`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NewProfile {
    /// Display name (trimmed; 1 to 100 characters).
    pub name: String,
    /// Git identity (default: none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<ProfileIdentity>,
    /// Avatar (default: initials).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<ProfileAvatar>,
    /// Connected accounts (default: none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrations: Option<Vec<ProfileIntegration>>,
    /// Setting overrides (profile-eligible keys).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferences: Option<SettingValues>,
    /// Sync the identity to the global git config while active (default false).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gitconfig_sync: Option<bool>,
}

impl NewProfile {
    /// A profile description with only a name.
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }
}

/// What `ProfileService::update` may change (tabs are managed by switching), TS
/// `ProfilePatch`: `None` keeps the current value.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfilePatch {
    /// New name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// New identity.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<ProfileIdentity>,
    /// New avatar.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<ProfileAvatar>,
    /// New accounts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrations: Option<Vec<ProfileIntegration>>,
    /// New preferences.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preferences: Option<SettingValues>,
    /// New sync flag.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gitconfig_sync: Option<bool>,
}

/// Builder of [`NewProfile`] (Builder pattern): `ProfileBuilder::new("Work").identity(..)
/// .integration("github", "acct-1").build()`.
#[derive(Debug, Clone, Default)]
pub struct ProfileBuilder {
    name: String,
    identity: Option<ProfileIdentity>,
    avatar: Option<ProfileAvatar>,
    integrations: Vec<ProfileIntegration>,
    preferences: SettingValues,
    sync: Option<bool>,
}

impl ProfileBuilder {
    /// A builder for a profile called `name`.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            ..Self::default()
        }
    }

    /// Renames the profile.
    #[must_use]
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Sets the identity.
    #[must_use]
    pub fn identity(mut self, identity: ProfileIdentity) -> Self {
        self.identity = Some(identity);
        self
    }

    /// Sets the avatar.
    #[must_use]
    pub fn avatar(mut self, avatar: ProfileAvatar) -> Self {
        self.avatar = Some(avatar);
        self
    }

    /// Adds a connected account reference.
    #[must_use]
    pub fn integration(
        mut self,
        provider: impl Into<String>,
        account_id: impl Into<String>,
    ) -> Self {
        self.integrations
            .push(ProfileIntegration::new(provider, account_id));
        self
    }

    /// Sets one preference (a profile-eligible setting key).
    #[must_use]
    pub fn preference(mut self, key: impl Into<String>, value: serde_json::Value) -> Self {
        self.preferences.insert(key.into(), value);
        self
    }

    /// Enables or disables the global git config sync.
    #[must_use]
    pub fn sync_git_config(mut self, enabled: bool) -> Self {
        self.sync = Some(enabled);
        self
    }

    /// The plain description; it is validated by `ProfileService::create`.
    pub fn build(&self) -> NewProfile {
        NewProfile {
            name: self.name.clone(),
            identity: self.identity.clone(),
            avatar: self.avatar.clone(),
            integrations: Some(self.integrations.clone()),
            preferences: Some(self.preferences.clone()),
            gitconfig_sync: self.sync,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn profile_records_round_trip_the_ts_json() {
        let ts = json!({
            "schemaVersion": 1,
            "activeId": "default",
            "profiles": [{
                "id": "default",
                "name": "Default",
                "identity": {"name": "Ada", "email": "ada@x.org", "signingKey": "K"},
                "avatar": {"kind": "url", "url": "https://x/a.png"},
                "integrations": [{"provider": "github", "accountId": "acct-1"}],
                "preferences": {"ui.theme": "light"},
                "tabs": [{"repoPath": "/a", "order": 0}],
                "gitconfigSync": false,
                "createdAt": 1,
                "updatedAt": 2
            }]
        });
        let doc: ProfilesDocument = serde_json::from_value(ts.clone()).unwrap();
        assert!(doc.validate().is_ok());
        assert_eq!(serde_json::to_value(&doc).unwrap(), ts);
        assert_eq!(
            serde_json::to_value(ProfileAvatar::Initials).unwrap(),
            json!({"kind": "initials"})
        );
    }

    #[test]
    fn structural_rejections_of_the_ts_schemas() {
        // `unknown identity key`, `integration with token`, `unknown avatar kind` (TS create
        // cases): serde rejects them before the service sees them.
        assert!(serde_json::from_value::<ProfileIdentity>(json!({"token": "ghp_x"})).is_err());
        assert!(
            serde_json::from_value::<ProfileIntegration>(
                json!({"provider": "github", "accountId": "x", "token": "t"})
            )
            .is_err()
        );
        assert!(serde_json::from_value::<ProfileAvatar>(json!({"kind": "blob"})).is_err());
        assert!(
            serde_json::from_value::<ProfileAvatar>(json!({"kind": "initials", "x": 1})).is_err()
        );
        assert!(serde_json::from_value::<NewProfile>(json!({"name": "a", "extra": 1})).is_err());
    }

    #[test]
    fn document_rules() {
        let p = |id: &str| Profile {
            id: id.into(),
            name: "P".into(),
            identity: ProfileIdentity::default(),
            avatar: ProfileAvatar::Initials,
            integrations: Vec::new(),
            preferences: SettingValues::new(),
            tabs: Vec::new(),
            gitconfig_sync: false,
            created_at: 0,
            updated_at: 0,
        };
        let doc = |active: &str, profiles: Vec<Profile>| ProfilesDocument {
            schema_version: PROFILES_SCHEMA_VERSION,
            active_id: active.into(),
            profiles,
        };
        assert_eq!(
            doc("a", vec![p("a"), p("a")]).issue().as_deref(),
            Some("duplicate profile id")
        );
        assert_eq!(
            doc("b", vec![p("a")]).issue().as_deref(),
            Some("the active profile does not exist")
        );
        assert!(doc("", Vec::new()).issue().is_none());
        assert!(doc("A", vec![p("A")]).issue().is_some());
        assert!(
            ProfileAvatar::File {
                path: "a\nb".into()
            }
            .validate()
            .is_err()
        );
        assert!(ProfileIntegration::new("Git Hub", "x").validate().is_err());
        assert!(
            ProfileIdentity {
                email: Some("a b@c".into()),
                ..ProfileIdentity::default()
            }
            .validate()
            .is_err()
        );
    }

    fn ssh(private: Option<&str>, public: Option<&str>) -> ProfileIdentity {
        ProfileIdentity {
            signing_format: Some(ProfileSigningFormat::Ssh),
            ssh_private_key: private.map(str::to_owned),
            ssh_public_key: public.map(str::to_owned),
            ..ProfileIdentity::default()
        }
    }

    fn legacy(key: &str) -> ProfileIdentity {
        ProfileIdentity {
            signing_key: Some(key.to_owned()),
            ..ProfileIdentity::default()
        }
    }

    #[test]
    fn the_ssh_fields_round_trip_in_camel_case_and_a_version_1_identity_still_parses() {
        let value = json!({
            "name": "Alex Example",
            "signingFormat": "ssh",
            "sshPrivateKey": "/home/alex/.ssh/id_ed25519",
            "sshPublicKey": "/home/alex/.ssh/id_ed25519.pub"
        });
        let identity: ProfileIdentity = serde_json::from_value(value.clone()).unwrap();
        assert_eq!(identity.signing_format, Some(ProfileSigningFormat::Ssh));
        assert_eq!(serde_json::to_value(&identity).unwrap(), value);
        let gpg: ProfileIdentity =
            serde_json::from_value(json!({"signingFormat": "openpgp", "signingKey": "K"})).unwrap();
        assert_eq!(gpg.signing_format, Some(ProfileSigningFormat::Openpgp));
        let v1: ProfileIdentity =
            serde_json::from_value(json!({"name": "A", "signingKey": "K"})).unwrap();
        assert_eq!(v1.signing_format, None);
        assert!(v1.ssh_private_key.is_none() && v1.ssh_public_key.is_none());
        assert!(
            serde_json::from_value::<ProfileIdentity>(json!({"signingFormat": "x509"})).is_err()
        );
    }

    #[test]
    fn identity_rules_of_the_ssh_fields_and_the_signing_format() {
        let reason = |i: ProfileIdentity| i.issue();
        assert_eq!(
            reason(ssh(Some("/k/id.pub"), None)).as_deref(),
            Some("sshPrivateKey: a .pub file is a public key")
        );
        assert!(
            reason(ssh(Some(&"a".repeat(4097)), None))
                .unwrap()
                .starts_with("sshPrivateKey: ")
        );
        assert!(
            reason(ssh(Some("/k/a\nb"), None))
                .unwrap()
                .starts_with("sshPrivateKey: ")
        );
        assert_eq!(
            reason(ssh(None, Some("/k/id_ed25519"))).as_deref(),
            Some("sshPublicKey: not a .pub file or a public key line")
        );
        assert!(
            reason(ssh(None, Some(&format!("ssh-rsa {}", "A".repeat(8200)))))
                .unwrap()
                .starts_with("sshPublicKey: ")
        );
        assert!(reason(ssh(None, Some("ssh-ed25519 AAAAC3 alex@example.com"))).is_none());
        assert!(
            reason(ssh(
                None,
                Some(&format!("key::ssh-rsa {}", "A".repeat(740)))
            ))
            .is_none()
        );
        assert!(reason(ssh(Some("/k/id"), Some("/k/id.pub"))).is_none());
        assert_eq!(
            reason(ssh(None, None)).as_deref(),
            Some("signingFormat: signing with SSH needs an SSH key")
        );
        assert_eq!(
            reason(ProfileIdentity {
                signing_format: Some(ProfileSigningFormat::Openpgp),
                ..ProfileIdentity::default()
            })
            .as_deref(),
            Some("signingKey: signing with GPG needs a key id")
        );
        // The paths may be kept while signing with GPG or not at all.
        assert!(
            reason(ProfileIdentity {
                signing_format: None,
                ..ssh(Some("/k/id"), Some("/k/id.pub"))
            })
            .is_none()
        );
    }

    #[test]
    fn public_key_lines_are_told_from_paths() {
        assert!(is_public_key_line("ssh-ed25519 AAAA alex@example.com"));
        assert!(is_public_key_line("  key::ssh-rsa AAAA"));
        assert!(is_public_key_line("ecdsa-sha2-nistp256 AAAA"));
        assert!(is_public_key_line("sk-ssh-ed25519@openssh.com AAAA"));
        assert!(!is_public_key_line("ssh-ed25519"));
        assert!(!is_public_key_line("ecdsa-sha2-nistp999 AAAA"));
        assert!(!is_public_key_line("/home/alex/.ssh/id_ed25519.pub"));
        assert!(!is_public_key_line("3AA5C34371567BD2"));
    }

    #[test]
    fn the_git_signing_key_follows_one_rule() {
        let rows: [(ProfileIdentity, Option<&str>); 9] = [
            // The .pub next to the private key: the .pub path.
            (ssh(Some("/k/id"), Some("/k/id.pub")), Some("/k/id.pub")),
            // Only a .pub: the .pub path.
            (ssh(None, Some("/k/id.pub")), Some("/k/id.pub")),
            // The private key elsewhere: the private key path.
            (ssh(Some("/k/id"), Some("/other/id.pub")), Some("/k/id")),
            // Only the private key.
            (ssh(Some("/k/id"), None), Some("/k/id")),
            // A literal line: key::, never doubled.
            (
                ssh(None, Some("ssh-ed25519 AAAA c")),
                Some("key::ssh-ed25519 AAAA c"),
            ),
            (
                ssh(None, Some("key::ssh-ed25519 AAAA")),
                Some("key::ssh-ed25519 AAAA"),
            ),
            // A literal line with a private key: the private key path.
            (ssh(Some("/k/id"), Some("ssh-ed25519 AAAA")), Some("/k/id")),
            // GPG: the key id.
            (
                ProfileIdentity {
                    signing_format: Some(ProfileSigningFormat::Openpgp),
                    signing_key: Some("3AA5C34371567BD2".into()),
                    ..ssh(Some("/k/id"), Some("/k/id.pub"))
                },
                Some("3AA5C34371567BD2"),
            ),
            // Not migrated yet: the raw value.
            (legacy("/k/id.pub"), Some("/k/id.pub")),
        ];
        for (identity, want) in rows {
            assert_eq!(identity.git_signing_key().as_deref(), want, "{identity:?}");
        }
        assert_eq!(ProfileIdentity::default().git_signing_key(), None);
    }

    #[test]
    fn the_gpg_format_change_follows_the_signing_format() {
        assert_eq!(
            ssh(Some("/k/id"), None).gpg_format_change(),
            GpgFormatChange::SetSsh
        );
        assert_eq!(
            ProfileIdentity {
                signing_format: Some(ProfileSigningFormat::Openpgp),
                ..ProfileIdentity::default()
            }
            .gpg_format_change(),
            GpgFormatChange::ClearSsh
        );
        assert_eq!(legacy("K").gpg_format_change(), GpgFormatChange::Keep);
    }

    #[test]
    fn the_legacy_signing_key_is_split_once() {
        let split = |key: &str| legacy(key).with_legacy_signing_key_split().unwrap();
        let line = "ssh-ed25519 AAAAC3 alex@example.com";
        let rows: [(&str, ProfileIdentity); 8] = [
            (line, ssh(None, Some(line))),
            ("key::ssh-rsa AAAA", ssh(None, Some("key::ssh-rsa AAAA"))),
            (
                "/home/alex/.ssh/id_ed25519.pub",
                ssh(None, Some("/home/alex/.ssh/id_ed25519.pub")),
            ),
            ("~/.ssh/id_ed25519", ssh(Some("~/.ssh/id_ed25519"), None)),
            (
                "/home/alex/.ssh/id_rsa",
                ssh(Some("/home/alex/.ssh/id_rsa"), None),
            ),
            (
                "C:\\Users\\alex\\.ssh\\id_ed25519",
                ssh(Some("C:\\Users\\alex\\.ssh\\id_ed25519"), None),
            ),
            (
                "C:/Users/alex/.ssh/id_ed25519",
                ssh(Some("C:/Users/alex/.ssh/id_ed25519"), None),
            ),
            (
                " 3AA5C34371567BD2 ",
                ProfileIdentity {
                    signing_format: Some(ProfileSigningFormat::Openpgp),
                    signing_key: Some(" 3AA5C34371567BD2 ".into()),
                    ..ProfileIdentity::default()
                },
            ),
        ];
        for (key, want) in rows {
            let got = split(key);
            assert_eq!(got, want, "{key}");
            assert!(got.issue().is_none(), "{key}");
            assert!(
                got.with_legacy_signing_key_split().is_none(),
                "idempotent: {key}"
            );
            let old = js_trim(key);
            let expected = if old == line {
                format!("key::{line}")
            } else {
                old.to_owned()
            };
            assert_eq!(
                got.git_signing_key().map(|k| js_trim(&k).to_owned()),
                Some(expected),
                "same value for git: {key}"
            );
        }
        assert!(
            ProfileIdentity::default()
                .with_legacy_signing_key_split()
                .is_none()
        );
        assert!(
            ssh(Some("/k/id"), None)
                .with_legacy_signing_key_split()
                .is_none()
        );
    }
}
