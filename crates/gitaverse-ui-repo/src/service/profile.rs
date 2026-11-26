//! The active profile and its git identity (F-141): `profiles.list`, `profiles.update` and the
//! identity entries of `config.list`, as the window's title bar and profile editor show them.
//!
//! Saving goes through `profiles.update`, which writes the global git config when the profile's
//! sync is on; no identity is ever passed to a commit, so git's own precedence (worktree,
//! repository, global, system config) decides every commit. Identity values are never logged.

use gitaverse_api::methods::ConfigList;
use gitaverse_api::{ConfigListParams, ErrorDto, NoParams};
use gitaverse_api_productivity::methods::{ProfilesList, ProfilesUpdate};
use gitaverse_api_productivity::{ProfileDto, ProfilesUpdateParams, ProfilesUpdatePatch};
use gitaverse_application::{ProfileIdentity, ProfileSigningFormat};
use gitaverse_domain::{ConfigEntry, ConfigScope};
use gitaverse_kernel::CallOptions;
use gitaverse_ui_model::{
    BridgeError, BridgeResult, GitIdentity, ProfileEdit, ProfileField, ProfileSaveError,
    ProfileView, RepoIdentityOverride, SigningChoice,
};

use super::{RepoService, bridge_error, render_message};
use crate::layout::{initials_of, make_author};

const USER_NAME: &str = "user.name";
const USER_EMAIL: &str = "user.email";
const USER_SIGNING_KEY: &str = "user.signingkey";

/// The value of `key` among `entries` of the scopes `keep` accepts (keys compared without case;
/// the last entry wins, as in git).
fn last_value(
    entries: &[ConfigEntry],
    key: &str,
    keep: impl Fn(ConfigScope) -> bool,
) -> Option<String> {
    entries
        .iter()
        .rfind(|e| keep(e.scope) && e.key.eq_ignore_ascii_case(key))
        .map(|e| e.value.clone())
}

/// The global git config's identity among `entries`.
pub(crate) fn global_identity(entries: &[ConfigEntry]) -> GitIdentity {
    let global = |s| s == ConfigScope::Global;
    GitIdentity {
        name: last_value(entries, USER_NAME, global),
        email: last_value(entries, USER_EMAIL, global),
        signing_key: last_value(entries, USER_SIGNING_KEY, global),
    }
}

/// The identity a repository's own config (local or worktree scope) sets; `None` when it sets
/// neither a name nor an email.
pub(crate) fn repo_override(entries: &[ConfigEntry]) -> Option<RepoIdentityOverride> {
    let own = |s| matches!(s, ConfigScope::Local | ConfigScope::Worktree);
    let found = RepoIdentityOverride {
        name: last_value(entries, USER_NAME, own),
        email: last_value(entries, USER_EMAIL, own),
    };
    (found.name.is_some() || found.email.is_some()).then_some(found)
}

/// The view of profile `p` with the global identity `global`: the initials of its display name
/// and the colour the graph gives commits of its email (so the avatar matches the user's own
/// commits).
pub(crate) fn profile_view(p: &ProfileDto, global: GitIdentity) -> ProfileView {
    let email = p.identity.email.clone().unwrap_or_default();
    ProfileView {
        id: p.id.clone(),
        display_name: p.name.clone(),
        initials: initials_of(&p.name),
        color: make_author(&p.name, &email).color,
        identity: GitIdentity {
            name: p.identity.name.clone(),
            email: p.identity.email.clone(),
            signing_key: p.identity.signing_key.clone(),
        },
        gitconfig_sync: p.gitconfig_sync,
        global,
        ssh_private_key: p.identity.ssh_private_key.clone(),
        ssh_public_key: p.identity.ssh_public_key.clone(),
        signing: match (p.identity.signing_format, &p.identity.signing_key) {
            (Some(ProfileSigningFormat::Ssh), _) => SigningChoice::SshKey,
            (Some(ProfileSigningFormat::Openpgp), _) | (None, Some(_)) => SigningChoice::GpgKey,
            (None, None) => SigningChoice::None,
        },
    }
}

/// The `profiles.update` patch of an editor draft: trimmed, blank fields unset; the avatar,
/// accounts and preferences are kept. The SSH key paths are kept whatever the signing choice;
/// the GPG key id only when signing with GPG.
pub(crate) fn profile_patch(edit: &ProfileEdit) -> ProfilesUpdatePatch {
    let opt = |s: &str| {
        let t = s.trim();
        (!t.is_empty()).then(|| t.to_owned())
    };
    ProfilesUpdatePatch {
        name: Some(edit.display_name.trim().to_owned()),
        identity: Some(ProfileIdentity {
            name: opt(&edit.git_name),
            email: opt(&edit.git_email),
            signing_key: match edit.signing {
                SigningChoice::GpgKey => opt(&edit.signing_key),
                SigningChoice::None | SigningChoice::SshKey => None,
            },
            signing_format: match edit.signing {
                SigningChoice::None => None,
                SigningChoice::SshKey => Some(ProfileSigningFormat::Ssh),
                SigningChoice::GpgKey => Some(ProfileSigningFormat::Openpgp),
            },
            ssh_private_key: opt(&edit.ssh_private_key),
            ssh_public_key: opt(&edit.ssh_public_key),
        }),
        avatar: None,
        integrations: None,
        preferences: None,
        gitconfig_sync: Some(edit.gitconfig_sync),
    }
}

/// The identity field a reason of the profile's identity check names (`name: ...`,
/// `email: ...`, `signingKey: ...`, `sshPrivateKey: ...`, `sshPublicKey: ...`,
/// `signingFormat: ...`).
fn identity_field(reason: &str) -> Option<ProfileField> {
    [
        ("name:", ProfileField::GitName),
        ("email:", ProfileField::GitEmail),
        ("signingKey:", ProfileField::SigningKey),
        ("sshPrivateKey:", ProfileField::SshPrivateKey),
        ("sshPublicKey:", ProfileField::SshPublicKey),
        ("signingFormat:", ProfileField::Signing),
    ]
    .into_iter()
    .find_map(|(prefix, field)| reason.starts_with(prefix).then_some(field))
}

/// The field and a sentence of the first `details.issues` entry of an
/// `error.api.invalidParams` that names one (the error's own message only lists the failing
/// paths, which says nothing to someone typing in the editor).
fn issue_field(e: &ErrorDto) -> Option<(ProfileField, String)> {
    let issues = e.details.get("issues")?.as_array()?;
    issues.iter().find_map(|issue| {
        let path = issue.get("path")?.as_str()?;
        let message = issue.get("message")?.as_str()?;
        if path == "patch.name" || path.starts_with("patch.name.") {
            return Some((
                ProfileField::DisplayName,
                format!("The display name is not valid: {message}"),
            ));
        }
        if path == "patch.identity" || path.starts_with("patch.identity.") {
            return identity_field(message)
                .map(|f| (f, format!("The profile identity is not valid: {message}")));
        }
        None
    })
}

/// A failed `profiles.update` as the editor shows it: the rendered message at the field it
/// belongs to (`None` for errors of no field: I/O, git, anything else). A parameter check's
/// error takes the sentence of the issue that names the field.
pub(crate) fn profile_save_error(e: &ErrorDto) -> ProfileSaveError {
    let field = match e.message.key.as_str() {
        "error.settings.profile-name" | "error.settings.duplicate-profile" => {
            Some(ProfileField::DisplayName)
        }
        "error.settings.profile-field" => {
            let text = |name| e.param(name).and_then(serde_json::Value::as_str);
            match (text("what"), text("reason")) {
                (Some("identity"), Some(reason)) => identity_field(reason),
                _ => None,
            }
        }
        "error.api.invalidParams" => {
            if let Some((field, message)) = issue_field(e) {
                return ProfileSaveError {
                    field: Some(field),
                    message,
                };
            }
            None
        }
        "error.settings.identity" | "error.settings.sync-unavailable" => Some(ProfileField::Sync),
        _ => None,
    };
    ProfileSaveError {
        field,
        message: render_message(&e.message),
    }
}

fn no_active_profile() -> BridgeError {
    BridgeError {
        code: "NotFound".to_owned(),
        message: "There is no active profile.".to_owned(),
    }
}

impl RepoService {
    /// The config entries of `repo_id` (every scope), or of the global and system scopes.
    async fn config_entries(
        &self,
        repo_id: Option<&str>,
        o: &CallOptions,
    ) -> Result<Vec<ConfigEntry>, ErrorDto> {
        let s = self.scoped(repo_id, o);
        self.client
            .call::<ConfigList>(
                ConfigListParams {
                    repo_id: repo_id.map(str::to_owned),
                },
                &s.opts,
            )
            .await
            .map(|r| r.entries)
    }

    /// The global git config's identity now; unset fields when it cannot be read.
    async fn global_git_identity(&self, o: &CallOptions) -> GitIdentity {
        match self.config_entries(None, o).await {
            Ok(entries) => global_identity(&entries),
            Err(e) => {
                tracing::debug!(code = e.code.as_str(), "ui.repo.globalIdentityUnread");
                GitIdentity::default()
            }
        }
    }

    /// The active profile with the global git config's identity.
    ///
    /// # Errors
    ///
    /// The core's error, or `NotFound` when no profile is active.
    pub async fn profile(&self, o: &CallOptions) -> BridgeResult<ProfileView> {
        let s = self.scoped(None, o);
        let list = self
            .client
            .call::<ProfilesList>(NoParams {}, &s.opts)
            .await
            .map_err(|e| bridge_error(&e))?;
        let active = list
            .active_id
            .as_deref()
            .and_then(|id| list.profiles.iter().find(|p| p.id == id))
            .ok_or_else(no_active_profile)?;
        let global = self.global_git_identity(o).await;
        Ok(profile_view(active, global))
    }

    /// Saves the editor's draft to profile `id` (the core writes the global git config when the
    /// sync is on) and answers the stored profile with the global identity read again.
    ///
    /// # Errors
    ///
    /// The core's error, mapped to the editor field it belongs to (for example an invalid email
    /// to [`ProfileField::GitEmail`]).
    pub async fn save_profile(
        &self,
        id: &str,
        edit: &ProfileEdit,
        o: &CallOptions,
    ) -> Result<ProfileView, ProfileSaveError> {
        let s = self.scoped(None, o);
        let saved = self
            .client
            .call::<ProfilesUpdate>(
                ProfilesUpdateParams {
                    id: id.to_owned(),
                    patch: profile_patch(edit),
                },
                &s.opts,
            )
            .await
            .map_err(|e| {
                tracing::debug!(
                    code = e.code.as_str(),
                    key = e.message.key.as_str(),
                    "ui.repo.profileSaveFailed"
                );
                profile_save_error(&e)
            })?;
        let global = self.global_git_identity(o).await;
        Ok(profile_view(&saved, global))
    }

    /// The `user.name`/`user.email` that repository `repo_id`'s own config sets.
    ///
    /// # Errors
    ///
    /// The core's error.
    pub async fn repo_identity_override(
        &self,
        repo_id: &str,
        o: &CallOptions,
    ) -> BridgeResult<Option<RepoIdentityOverride>> {
        self.config_entries(Some(repo_id), o)
            .await
            .map(|entries| repo_override(&entries))
            .map_err(|e| bridge_error(&e))
    }
}
