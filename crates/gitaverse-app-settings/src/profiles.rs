//! Profile model (F-141): identity, integrations, preferences, tabs and avatar per profile.
//! Profiles never contain credentials: integrations reference accounts by id only. Port of
//! `settings/profiles.ts`.

use std::collections::HashSet;

use gitaverse_app_appstate::OpenTab;
use gitaverse_kernel::{Message, MessageParam, Result};
use serde::{Deserialize, Serialize};

use crate::errors::{
    has_control_chars, invalid, is_js_space, is_lower_alnum, is_lower_alnum_dash, js_len,
    matches_id,
};
use crate::model::SettingValues;
use crate::zod::check_len;

/// Schema version of the profiles document.
pub const PROFILES_SCHEMA_VERSION: u64 = 1;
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

/// Git identity of a profile (TS `profileIdentitySchema`, `ProfileIdentity`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfileIdentity {
    /// `user.name` (1 to 200 characters, no control characters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// `user.email` (3 to 320 characters, an `@`, no white space).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    /// `user.signingkey` (1 to 512 characters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signing_key: Option<String>,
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
            schema_version: 1,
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
}
