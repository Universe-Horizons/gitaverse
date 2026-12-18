//! Parameters of the productivity methods (the `params` schemas of `schemas.ts`): serde types
//! for the structure (every TS object is `.strict()`, so unknown keys are refused) and
//! [`Validate`] for the refinements, with the zod issue codes and TS messages.

use std::collections::BTreeMap;
use std::fmt;

use gitaverse_api::{IssueCode, Issues, JsonValue, Validate, check, wire};
use gitaverse_application::{
    BulkAction, InboxKind, InboxScope, InboxStateFilter, NotificationSeverity, ProfileAvatar,
    ProfileIdentity, ProfileIntegration, PullMode, SearchKind, SystemColourScheme,
    WritableEncoding, WriteEol,
};
use gitaverse_kernel::MessageParam;
use serde::de::{self, Deserializer, Visitor};
use serde::{Deserialize, Serialize, Serializer};

use super::{
    MAX_BLAME_LINES, MAX_FILE_TEXT_CHARS, MAX_JSONC_TEXT, MAX_KEYBINDING_ENTRIES,
    MAX_PROFILE_INTEGRATIONS, MAX_TERMINAL_WRITE_BYTES, all_ascii, bounded_text, fs_path_text,
    hex_color, id_list, id_text, max_text, name_text, opt_between, optional_nullable, path_text,
    repo_id_param, required_nullable, rev_text, setting_key_text, utf16_len,
};
use crate::schemas::FileVersionDto;

fn opt_repo_id(issues: &mut Issues, repo_id: Option<&String>) {
    check::optional(issues, "repoId", repo_id, |i, s| repo_id_param(i, s));
}

fn repo_id_field(issues: &mut Issues, repo_id: &str) {
    issues.field("repoId", |i| repo_id_param(i, repo_id));
}

// --- blame ------------------------------------------------------------------------------------

/// `blame.file`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BlameFileParams {
    /// The repository.
    pub repo_id: String,
    /// The revision to blame.
    pub rev: String,
    /// The file (repository-relative).
    pub path: String,
    /// Ignore whitespace-only changes (`-w`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub ignore_whitespace: Option<bool>,
    /// Detect moved lines (`-M`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub moves: Option<bool>,
    /// Detect copied lines (`-C`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub copies: Option<bool>,
    /// Leave the line texts out (`false`; the client has the file). Default: include them.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub lines: Option<bool>,
    /// Cut the hunk list at this many lines (1 to 2 000 000, default 100 000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub max_lines: Option<u32>,
}

impl Validate for BlameFileParams {
    fn validate(&self, issues: &mut Issues) {
        repo_id_field(issues, &self.repo_id);
        issues.field("rev", |i| rev_text(i, &self.rev));
        issues.field("path", |i| path_text(i, &self.path));
        opt_between(issues, "maxLines", self.max_lines, 1, MAX_BLAME_LINES);
    }
}

// --- search -----------------------------------------------------------------------------------

/// `search.query`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SearchQueryParams {
    /// The query (any text up to 1024 code units; empty lists entries).
    pub text: String,
    /// Only these kinds.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub kinds: Option<Vec<SearchKind>>,
    /// Most hits (1 to 1000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub limit: Option<u32>,
    /// Context repository.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub repo_id: Option<String>,
}

impl Validate for SearchQueryParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("text", |i| max_text(i, &self.text, 1024));
        check::optional(issues, "kinds", self.kinds.as_ref(), |i, k| {
            check::max_items(i, k.len(), gitaverse_application::SEARCH_KINDS.len());
        });
        opt_between(issues, "limit", self.limit, 1, 1000);
        opt_repo_id(issues, self.repo_id.as_ref());
    }
}

/// `search.rebuild`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SearchRebuildParams {
    /// Also refresh this repository's providers.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub repo_id: Option<String>,
}

impl Validate for SearchRebuildParams {
    fn validate(&self, issues: &mut Issues) {
        opt_repo_id(issues, self.repo_id.as_ref());
    }
}

/// `authors.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AuthorsListParams {
    /// The repository.
    pub repo_id: String,
    /// Reread the authors (`true`), serve the loaded ones (`false`); default: read on first use.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub refresh: Option<bool>,
}

impl Validate for AuthorsListParams {
    fn validate(&self, issues: &mut Issues) {
        repo_id_field(issues, &self.repo_id);
    }
}

// --- settings ---------------------------------------------------------------------------------

/// `settings.get` and `settings.reset`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsGetParams {
    /// The catalogue key (`ui.theme`).
    pub key: String,
    /// The repository whose overrides apply.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub repo_id: Option<String>,
}

impl Validate for SettingsGetParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("key", |i| setting_key_text(i, &self.key));
        opt_repo_id(issues, self.repo_id.as_ref());
    }
}

/// `settings.reset` (the same shape as `settings.get`).
pub type SettingsResetParams = SettingsGetParams;

/// `settings.getAll`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsGetAllParams {
    /// The repository whose overrides apply.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub repo_id: Option<String>,
}

impl Validate for SettingsGetAllParams {
    fn validate(&self, issues: &mut Issues) {
        opt_repo_id(issues, self.repo_id.as_ref());
    }
}

/// `settings.set`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SettingsSetParams {
    /// The catalogue key.
    pub key: String,
    /// The value (free-form JSON; the service validates it against the key's schema). TS
    /// `z.unknown()` also accepts an absent value, read as `null`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub value: Option<JsonValue>,
    /// Write into this repository's overrides.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub repo_id: Option<String>,
}

impl Validate for SettingsSetParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("key", |i| setting_key_text(i, &self.key));
        opt_repo_id(issues, self.repo_id.as_ref());
    }
}

/// `keybindings.setUser`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeybindingsSetUserParams {
    /// The user entries (validated by the service).
    pub entries: Vec<JsonValue>,
}

impl Validate for KeybindingsSetUserParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("entries", |i| {
            check::max_items(i, self.entries.len(), MAX_KEYBINDING_ENTRIES);
        });
    }
}

/// `keybindings.import`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct KeybindingsImportParams {
    /// A `keybindings.json` text (JSONC).
    pub text: String,
}

impl Validate for KeybindingsImportParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("text", |i| max_text(i, &self.text, MAX_JSONC_TEXT));
    }
}

/// `themes.get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThemesGetParams {
    /// The theme id.
    pub id: String,
}

impl Validate for ThemesGetParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("id", |i| name_text(i, &self.id));
    }
}

/// `themes.active`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThemesActiveParams {
    /// The OS colour scheme.
    pub system: SystemColourScheme,
    /// The repository whose overrides apply.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub repo_id: Option<String>,
}

impl Validate for ThemesActiveParams {
    fn validate(&self, issues: &mut Issues) {
        opt_repo_id(issues, self.repo_id.as_ref());
    }
}

// --- ids --------------------------------------------------------------------------------------

macro_rules! id_params {
    ($($(#[$meta:meta])* $name:ident;)+) => {
        $(
            $(#[$meta])*
            #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
            #[serde(rename_all = "camelCase", deny_unknown_fields)]
            pub struct $name {
                /// The id.
                pub id: String,
            }

            impl Validate for $name {
                fn validate(&self, issues: &mut Issues) {
                    issues.field("id", |i| id_text(i, &self.id));
                }
            }
        )+
    };
}

id_params! {
    /// `profiles.get`.
    ProfilesGetParams;
    /// `profiles.switch`.
    ProfilesSwitchParams;
    /// `profiles.remove`.
    ProfilesRemoveParams;
    /// `workspaces.remove`.
    WorkspacesRemoveParams;
    /// `workspaces.refresh`.
    WorkspacesRefreshParams;
    /// `terminal.close`.
    TerminalCloseParams;
    /// `terminal.replay`.
    TerminalReplayParams;
}

// --- profiles ---------------------------------------------------------------------------------

/// The reason text of an `error.settings.profile-field` error (the first problem).
fn reason_of(e: &gitaverse_kernel::AppError) -> String {
    match e.message().param("reason") {
        Some(MessageParam::Text(s)) => s.clone(),
        Some(MessageParam::Number(n)) => n.to_string(),
        None => e.message().fallback.to_string(),
    }
}

/// The application-layer check of a profile record, as a `custom` issue at `name`.
fn record_check(issues: &mut Issues, name: &str, r: gitaverse_kernel::Result<()>) {
    if let Err(e) = r {
        issues.field(name, |i| {
            i.add(IssueCode::Custom, reason_of(&e));
        });
    }
}

fn profile_fields(
    issues: &mut Issues,
    name: Option<&String>,
    identity: Option<&ProfileIdentity>,
    avatar: Option<&ProfileAvatar>,
    integrations: Option<&Vec<ProfileIntegration>>,
) {
    check::optional(issues, "name", name, |i, n| name_text(i, n));
    if let Some(identity) = identity {
        record_check(issues, "identity", identity.validate());
    }
    if let Some(avatar) = avatar {
        record_check(issues, "avatar", avatar.validate());
    }
    if let Some(list) = integrations {
        issues.field("integrations", |i| {
            check::max_items(i, list.len(), MAX_PROFILE_INTEGRATIONS);
            for (n, integration) in list.iter().enumerate() {
                i.index(n, |i| {
                    if let Err(e) = integration.validate() {
                        i.add(IssueCode::Custom, reason_of(&e));
                    }
                });
            }
        });
    }
}

/// `profiles.create`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfilesCreateParams {
    /// Display name.
    pub name: String,
    /// The git identity.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub identity: Option<ProfileIdentity>,
    /// The avatar.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub avatar: Option<ProfileAvatar>,
    /// Connected accounts (references only, at most 50).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub integrations: Option<Vec<ProfileIntegration>>,
    /// Setting overrides (validated by the service).
    #[serde(
        default,
        serialize_with = "wire::opt_keyed::serialize",
        deserialize_with = "wire::present_keyed",
        skip_serializing_if = "Option::is_none"
    )]
    pub preferences: Option<BTreeMap<String, JsonValue>>,
    /// Sync the identity to the global git config while active.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub gitconfig_sync: Option<bool>,
}

impl Validate for ProfilesCreateParams {
    fn validate(&self, issues: &mut Issues) {
        profile_fields(
            issues,
            Some(&self.name),
            self.identity.as_ref(),
            self.avatar.as_ref(),
            self.integrations.as_ref(),
        );
    }
}

/// The `patch` of `profiles.update` (every member optional).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfilesUpdatePatch {
    /// New display name.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub name: Option<String>,
    /// New identity.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub identity: Option<ProfileIdentity>,
    /// New avatar.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub avatar: Option<ProfileAvatar>,
    /// New accounts.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub integrations: Option<Vec<ProfileIntegration>>,
    /// New preferences.
    #[serde(
        default,
        serialize_with = "wire::opt_keyed::serialize",
        deserialize_with = "wire::present_keyed",
        skip_serializing_if = "Option::is_none"
    )]
    pub preferences: Option<BTreeMap<String, JsonValue>>,
    /// New sync flag.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub gitconfig_sync: Option<bool>,
}

impl Validate for ProfilesUpdatePatch {
    fn validate(&self, issues: &mut Issues) {
        profile_fields(
            issues,
            self.name.as_ref(),
            self.identity.as_ref(),
            self.avatar.as_ref(),
            self.integrations.as_ref(),
        );
    }
}

/// `profiles.update`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProfilesUpdateParams {
    /// The profile.
    pub id: String,
    /// What changes.
    pub patch: ProfilesUpdatePatch,
}

impl Validate for ProfilesUpdateParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("id", |i| id_text(i, &self.id));
        issues.nested("patch", &self.patch);
    }
}

// --- workspaces -------------------------------------------------------------------------------

/// `workspaces.list`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspacesListParams {
    /// Check which repositories still exist.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub check_missing: Option<bool>,
}

impl Validate for WorkspacesListParams {
    fn validate(&self, _issues: &mut Issues) {}
}

/// `workspaces.get`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspacesGetParams {
    /// The workspace.
    pub id: String,
    /// Check which repositories still exist.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub check_missing: Option<bool>,
}

impl Validate for WorkspacesGetParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("id", |i| id_text(i, &self.id));
    }
}

/// `workspaces.create`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspacesCreateParams {
    /// The name.
    pub name: String,
    /// `#rrggbb`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub color: Option<String>,
}

impl Validate for WorkspacesCreateParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("name", |i| name_text(i, &self.name));
        check::optional(issues, "color", self.color.as_ref(), |i, c| hex_color(i, c));
    }
}

/// The `patch` of `workspaces.update`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspacesUpdatePatch {
    /// A new name.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub name: Option<String>,
    /// A new colour; `Some(None)` (TS `null`) removes it.
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub color: Option<Option<String>>,
    /// Hide or show.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub hidden: Option<bool>,
    /// Favourite or not.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub favourite: Option<bool>,
}

impl Validate for WorkspacesUpdatePatch {
    fn validate(&self, issues: &mut Issues) {
        check::optional(issues, "name", self.name.as_ref(), |i, n| name_text(i, n));
        if let Some(Some(c)) = &self.color {
            issues.field("color", |i| hex_color(i, c));
        }
    }
}

/// `workspaces.update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspacesUpdateParams {
    /// The workspace.
    pub id: String,
    /// What changes.
    pub patch: WorkspacesUpdatePatch,
}

impl Validate for WorkspacesUpdateParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("id", |i| id_text(i, &self.id));
        issues.nested("patch", &self.patch);
    }
}

/// `workspaces.reorder`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspacesReorderParams {
    /// Every workspace id in the new order.
    pub ids: Vec<String>,
}

impl Validate for WorkspacesReorderParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("ids", |i| id_list(i, &self.ids));
    }
}

/// `workspaces.addRepo` and `workspaces.include`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspacesAddRepoParams {
    /// The workspace.
    pub workspace_id: String,
    /// The repository folder (absolute).
    pub path: String,
}

impl Validate for WorkspacesAddRepoParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("workspaceId", |i| id_text(i, &self.workspace_id));
        issues.field("path", |i| fs_path_text(i, &self.path));
    }
}

/// `workspaces.include` (the same shape as `workspaces.addRepo`).
pub type WorkspacesIncludeParams = WorkspacesAddRepoParams;

/// `workspaces.removeRepo`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspacesRemoveRepoParams {
    /// The workspace.
    pub workspace_id: String,
    /// The repository record.
    pub repo_id: String,
}

impl Validate for WorkspacesRemoveRepoParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("workspaceId", |i| id_text(i, &self.workspace_id));
        issues.field("repoId", |i| id_text(i, &self.repo_id));
    }
}

/// `workspaces.setFavourite`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspacesSetFavouriteParams {
    /// The repository record.
    pub repo_id: String,
    /// Favourite or not.
    pub favourite: bool,
}

impl Validate for WorkspacesSetFavouriteParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| id_text(i, &self.repo_id));
    }
}

/// `workspaces.setAlias`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspacesSetAliasParams {
    /// The repository record.
    pub repo_id: String,
    /// The display name; `None` (TS `null`, required) clears it.
    #[serde(deserialize_with = "required_nullable")]
    pub alias: Option<String>,
}

impl Validate for WorkspacesSetAliasParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| id_text(i, &self.repo_id));
        check::optional(issues, "alias", self.alias.as_ref(), |i, a| name_text(i, a));
    }
}

/// `workspaces.importCodeWorkspace`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspacesImportCodeWorkspaceParams {
    /// The `.code-workspace` file (absolute).
    pub path: String,
}

impl Validate for WorkspacesImportCodeWorkspaceParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("path", |i| fs_path_text(i, &self.path));
    }
}

/// `workspaces.syncFolder`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspacesSyncFolderParams {
    /// The folder to scan (absolute).
    pub path: String,
    /// Directory levels searched (0 to 32).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub max_depth: Option<u32>,
    /// Stop after this many repositories (1 to 10 000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub max_repos: Option<u32>,
    /// Also descend into hidden directories.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub include_hidden: Option<bool>,
    /// Stop after reading this many directories (1 to 200 000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub max_directories: Option<u32>,
}

impl Validate for WorkspacesSyncFolderParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("path", |i| fs_path_text(i, &self.path));
        opt_between(issues, "maxDepth", self.max_depth, 0, 32);
        opt_between(issues, "maxRepos", self.max_repos, 1, 10_000);
        opt_between(issues, "maxDirectories", self.max_directories, 1, 200_000);
    }
}

/// `workspaces.relocate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspacesRelocateParams {
    /// The repository record.
    pub repo_id: String,
    /// Its new folder (absolute).
    pub new_path: String,
}

impl Validate for WorkspacesRelocateParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| id_text(i, &self.repo_id));
        issues.field("newPath", |i| fs_path_text(i, &self.new_path));
    }
}

/// The `remotes` of a bulk fetch: `"all"` or remote names (TS `z.union([z.literal('all'),
/// z.array(nameText).max(100)])`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BulkRemotes {
    /// Every remote (`"all"`).
    All,
    /// These remotes.
    Names(Vec<String>),
}

impl Serialize for BulkRemotes {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::All => s.serialize_str("all"),
            Self::Names(names) => names.serialize(s),
        }
    }
}

impl<'de> Deserialize<'de> for BulkRemotes {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct RemotesVisitor;
        impl<'de> Visitor<'de> for RemotesVisitor {
            type Value = BulkRemotes;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("\"all\" or an array of remote names")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<BulkRemotes, E> {
                if v == "all" {
                    Ok(BulkRemotes::All)
                } else {
                    Err(E::invalid_value(de::Unexpected::Str(v), &self))
                }
            }

            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<BulkRemotes, A::Error> {
                let mut names = Vec::new();
                while let Some(name) = seq.next_element::<String>()? {
                    names.push(name);
                }
                Ok(BulkRemotes::Names(names))
            }
        }
        d.deserialize_any(RemotesVisitor)
    }
}

/// The `fetch` options of `workspaces.bulk`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspacesBulkFetch {
    /// Which remotes (default every remote).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub remotes: Option<BulkRemotes>,
    /// Delete stale remote-tracking refs.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub prune: Option<bool>,
    /// `--prune-tags`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub prune_tags: Option<bool>,
    /// `--tags` / `--no-tags`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub tags: Option<bool>,
}

impl Validate for WorkspacesBulkFetch {
    fn validate(&self, issues: &mut Issues) {
        if let Some(BulkRemotes::Names(names)) = &self.remotes {
            issues.field("remotes", |i| {
                check::max_items(i, names.len(), 100);
                check::each(i, names, |i, n| name_text(i, n));
            });
        }
    }
}

/// The `pull` options of `workspaces.bulk`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspacesBulkPull {
    /// The pull mode.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub mode: Option<PullMode>,
    /// Rebase with `--autostash`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub autostash: Option<bool>,
}

/// `workspaces.bulk`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspacesBulkParams {
    /// `fetch`, `pull` or `open`.
    pub action: BulkAction,
    /// The workspace.
    pub workspace_id: String,
    /// Only these repositories.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub repo_ids: Option<Vec<String>>,
    /// Repositories at the same time (1 to 16).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub concurrency: Option<u32>,
    /// Fetch options.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub fetch: Option<WorkspacesBulkFetch>,
    /// Pull options.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub pull: Option<WorkspacesBulkPull>,
    /// Journal fetches as undoable entries.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub record: Option<bool>,
    /// Keep the sessions the run opened.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub keep_open: Option<bool>,
}

impl Validate for WorkspacesBulkParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("workspaceId", |i| id_text(i, &self.workspace_id));
        check::optional(issues, "repoIds", self.repo_ids.as_ref(), |i, ids| {
            id_list(i, ids);
        });
        opt_between(issues, "concurrency", self.concurrency, 1, 16);
        if let Some(fetch) = &self.fetch {
            issues.nested("fetch", fetch);
        }
    }
}

/// `inbox.items`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct InboxItemsParams {
    /// The workspace.
    pub workspace_id: String,
    /// Which kinds (default all three).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub kinds: Option<Vec<InboxKind>>,
    /// Whose items.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub scope: Option<InboxScope>,
    /// Only these repositories.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub repo_ids: Option<Vec<String>>,
    /// Text filter (at most 256 code units).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub text: Option<String>,
    /// Open items only (default) or all.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub state: Option<InboxStateFilter>,
    /// Show draft pull requests.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub drafts: Option<bool>,
    /// Most items (1 to 5000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub limit: Option<u32>,
    /// Repositories read at the same time (1 to 16).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub concurrency: Option<u32>,
    /// Pages per repository and kind (1 to 20).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub max_pages: Option<u32>,
    /// Items per page (1 to 100).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub per_page: Option<u32>,
}

impl Validate for InboxItemsParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("workspaceId", |i| id_text(i, &self.workspace_id));
        check::optional(issues, "kinds", self.kinds.as_ref(), |i, k| {
            check::max_items(i, k.len(), 3);
        });
        check::optional(issues, "repoIds", self.repo_ids.as_ref(), |i, ids| {
            id_list(i, ids);
        });
        check::optional(issues, "text", self.text.as_ref(), |i, t| {
            max_text(i, t, 256);
        });
        opt_between(issues, "limit", self.limit, 1, 5000);
        opt_between(issues, "concurrency", self.concurrency, 1, 16);
        opt_between(issues, "maxPages", self.max_pages, 1, 20);
        opt_between(issues, "perPage", self.per_page, 1, 100);
    }
}

/// `wip.repos`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WipReposParams {
    /// The workspace.
    pub workspace_id: String,
    /// List clean repositories too.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub include_clean: Option<bool>,
    /// Repositories read at the same time (1 to 16).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub concurrency: Option<u32>,
    /// Only these repositories.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub repo_ids: Option<Vec<String>>,
}

impl Validate for WipReposParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("workspaceId", |i| id_text(i, &self.workspace_id));
        opt_between(issues, "concurrency", self.concurrency, 1, 16);
        check::optional(issues, "repoIds", self.repo_ids.as_ref(), |i, ids| {
            id_list(i, ids);
        });
    }
}

// --- repositories in a folder (F-195, Rust addition) -------------------------------------------

/// `folders.scan`: the repositories below a folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FoldersScanParams {
    /// The folder to scan (absolute; the service checks it).
    pub path: String,
    /// When set, `folders.scanProgress` events carrying this id report the scan as it runs.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub scan_id: Option<String>,
    /// Directory levels searched (0 to 32; default 5).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub max_depth: Option<u32>,
    /// Most repositories listed (1 to 10 000; default 500).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub max_repos: Option<u32>,
    /// Most directories read (1 to 200 000; default 20 000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub max_directories: Option<u32>,
    /// Also search hidden directories.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub include_hidden: Option<bool>,
}

impl Validate for FoldersScanParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("path", |i| fs_path_text(i, &self.path));
        check::optional(issues, "scanId", self.scan_id.as_ref(), |i, s| {
            bounded_text(i, s, 1, 64, "control character in id");
        });
        opt_between(issues, "maxDepth", self.max_depth, 0, 32);
        opt_between(issues, "maxRepos", self.max_repos, 1, 10_000);
        opt_between(issues, "maxDirectories", self.max_directories, 1, 200_000);
    }
}

/// Most paths of one `folders.repos` call.
pub const MAX_FOLDER_REPO_PATHS: usize = 64;

/// `folders.repos`: branch, changes and last commit of repositories found by `folders.scan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FoldersReposParams {
    /// The repositories (1 to 64; a path that is not absolute is that path's failure).
    pub paths: Vec<String>,
    /// Repositories read at the same time (1 to 16; default 4).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub concurrency: Option<u32>,
}

impl Validate for FoldersReposParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("paths", |i| {
            check::min_items(i, self.paths.len(), 1);
            check::max_items(i, self.paths.len(), MAX_FOLDER_REPO_PATHS);
            check::each(i, &self.paths, |i, p| fs_path_text(i, p));
        });
        opt_between(issues, "concurrency", self.concurrency, 1, 16);
    }
}

// --- working files ----------------------------------------------------------------------------

/// `files.read`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FilesReadParams {
    /// The repository.
    pub repo_id: String,
    /// The file (repository-relative).
    pub path: String,
    /// Preferred encoding (`binary` is not a choice).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub encoding: Option<WritableEncoding>,
    /// Largest file read, in bytes (1 to 256 MiB).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub max_bytes: Option<u64>,
}

impl Validate for FilesReadParams {
    fn validate(&self, issues: &mut Issues) {
        repo_id_field(issues, &self.repo_id);
        issues.field("path", |i| path_text(i, &self.path));
        opt_between(issues, "maxBytes", self.max_bytes, 1, 256 * 1024 * 1024);
    }
}

impl Validate for FileVersionDto {
    fn validate(&self, issues: &mut Issues) {
        issues.field("mtimeMs", |i| {
            i.check(
                self.mtime_ms.is_finite(),
                IssueCode::InvalidType,
                "Expected number, received nan",
            );
            check::at_least(i, self.mtime_ms, 0.0);
        });
    }
}

/// `files.write`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FilesWriteParams {
    /// The repository.
    pub repo_id: String,
    /// The file (repository-relative).
    pub path: String,
    /// The text (at most 16 Mi UTF-16 code units).
    pub content: String,
    /// The encoding of the saved bytes.
    pub encoding: WritableEncoding,
    /// The line endings of the saved bytes.
    pub eol: WriteEol,
    /// Write a byte order mark.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub bom: Option<bool>,
    /// Stage the file in the same undo step.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub stage: Option<bool>,
    /// The version `files.read` returned (stale-write detection); `Some(None)` (TS `null`):
    /// the file must not exist; `None` (absent): no check.
    #[serde(
        default,
        deserialize_with = "optional_nullable",
        skip_serializing_if = "Option::is_none"
    )]
    pub expected: Option<Option<FileVersionDto>>,
}

impl Validate for FilesWriteParams {
    fn validate(&self, issues: &mut Issues) {
        repo_id_field(issues, &self.repo_id);
        issues.field("path", |i| path_text(i, &self.path));
        issues.field("content", |i| {
            i.check(
                utf16_len(&self.content) <= MAX_FILE_TEXT_CHARS,
                IssueCode::TooBig,
                format!("String must contain at most {MAX_FILE_TEXT_CHARS} character(s)"),
            );
        });
        if let Some(Some(v)) = &self.expected {
            issues.nested("expected", v);
        }
    }
}

/// `files.version`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FilesVersionParams {
    /// The repository.
    pub repo_id: String,
    /// The file (repository-relative).
    pub path: String,
}

impl Validate for FilesVersionParams {
    fn validate(&self, issues: &mut Issues) {
        repo_id_field(issues, &self.repo_id);
        issues.field("path", |i| path_text(i, &self.path));
    }
}

/// `files.changedSince`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FilesChangedSinceParams {
    /// The repository.
    pub repo_id: String,
    /// The file (repository-relative).
    pub path: String,
    /// The version seen earlier; `None` (TS `null`, required): the file did not exist.
    #[serde(deserialize_with = "required_nullable")]
    pub seen: Option<FileVersionDto>,
}

impl Validate for FilesChangedSinceParams {
    fn validate(&self, issues: &mut Issues) {
        repo_id_field(issues, &self.repo_id);
        issues.field("path", |i| path_text(i, &self.path));
        if let Some(v) = &self.seen {
            issues.nested("seen", v);
        }
    }
}

// --- terminal ---------------------------------------------------------------------------------

fn terminal_size(issues: &mut Issues, name: &str, n: u32) {
    issues.field(name, |i| check::between(i, n, 1, 10_000));
}

/// `terminal.open`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalOpenParams {
    /// The repository.
    pub repo_id: String,
    /// Starting directory: a worktree of the repository (default the session's).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub worktree: Option<String>,
    /// Initial width (1 to 10 000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub cols: Option<u32>,
    /// Initial height (1 to 10 000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub rows: Option<u32>,
    /// Extra environment variables (at most 64).
    #[serde(
        default,
        serialize_with = "wire::opt_keyed::serialize",
        deserialize_with = "wire::present_keyed",
        skip_serializing_if = "Option::is_none"
    )]
    pub env: Option<BTreeMap<String, String>>,
}

impl Validate for TerminalOpenParams {
    fn validate(&self, issues: &mut Issues) {
        repo_id_field(issues, &self.repo_id);
        check::optional(issues, "worktree", self.worktree.as_ref(), |i, w| {
            fs_path_text(i, w);
        });
        if let Some(cols) = self.cols {
            terminal_size(issues, "cols", cols);
        }
        if let Some(rows) = self.rows {
            terminal_size(issues, "rows", rows);
        }
        if let Some(env) = &self.env {
            issues.field("env", |i| {
                for (name, value) in env {
                    i.field(name, |i| {
                        max_text(i, name, 64);
                        let valid = name
                            .bytes()
                            .next()
                            .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
                            && all_ascii(name, |b| b.is_ascii_alphanumeric() || b == b'_');
                        i.check(valid, IssueCode::InvalidString, "invalid variable name");
                        max_text(i, value, 4096);
                    });
                }
                check::refine(i, env.len() <= 64, "too many variables");
            });
        }
    }
}

/// The input of `terminal.write`: text, or bytes decoded as UTF-8 with one streaming decoder
/// per terminal (TS `string | Uint8Array`; bytes are a `$bin` `Uint8Array` marker in JSON).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalInput {
    /// Text.
    Text(String),
    /// UTF-8 bytes (a character may span two writes).
    Bytes(Vec<u8>),
}

impl Serialize for TerminalInput {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Text(t) => s.serialize_str(t),
            Self::Bytes(b) => wire::bin::serialize(b, s),
        }
    }
}

impl<'de> Deserialize<'de> for TerminalInput {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Repr {
            Text(String),
            Bytes(#[serde(with = "wire::bin")] Vec<u8>),
        }
        match Repr::deserialize(d) {
            Ok(Repr::Text(t)) => Ok(Self::Text(t)),
            Ok(Repr::Bytes(b)) => Ok(Self::Bytes(b)),
            Err(_) => Err(de::Error::custom(
                "expected a string or a Uint8Array (invalid_union)",
            )),
        }
    }
}

/// `terminal.write`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalWriteParams {
    /// The terminal.
    pub id: String,
    /// Text or bytes (at most 1 MiB).
    pub data: TerminalInput,
}

impl Validate for TerminalWriteParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("id", |i| id_text(i, &self.id));
        issues.field("data", |i| match &self.data {
            TerminalInput::Text(t) => max_text(i, t, MAX_TERMINAL_WRITE_BYTES),
            TerminalInput::Bytes(b) => {
                check::refine(i, b.len() <= MAX_TERMINAL_WRITE_BYTES, "input too large");
            }
        });
    }
}

/// `terminal.resize`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalResizeParams {
    /// The terminal.
    pub id: String,
    /// New width (1 to 10 000).
    pub cols: u32,
    /// New height (1 to 10 000).
    pub rows: u32,
}

impl Validate for TerminalResizeParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("id", |i| id_text(i, &self.id));
        terminal_size(issues, "cols", self.cols);
        terminal_size(issues, "rows", self.rows);
    }
}

/// `terminal.list`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TerminalListParams {
    /// Only this repository's terminals.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub repo_id: Option<String>,
    /// Only terminals of this worktree.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub worktree: Option<String>,
}

impl Validate for TerminalListParams {
    fn validate(&self, issues: &mut Issues) {
        opt_repo_id(issues, self.repo_id.as_ref());
        check::optional(issues, "worktree", self.worktree.as_ref(), |i, w| {
            fs_path_text(i, w);
        });
    }
}

// --- notifications ----------------------------------------------------------------------------

/// A parameter value of a request message: a string (at most 1000 code units) or a number.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum MessageParamValue {
    /// A number.
    Number(#[serde(with = "wire::num")] f64),
    /// A string.
    Text(String),
}

/// A message from a client (TS `requestMessage`, not strict: unknown keys are ignored).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RequestMessage {
    /// Translation key (`[A-Za-z0-9._-]`, 1 to 200 characters).
    pub key: String,
    /// English text (1 to 2000 characters).
    pub fallback: String,
    /// Placeholder values.
    #[serde(
        default,
        serialize_with = "wire::opt_keyed::serialize",
        deserialize_with = "wire::present_keyed",
        skip_serializing_if = "Option::is_none"
    )]
    pub params: Option<BTreeMap<String, MessageParamValue>>,
}

impl Validate for RequestMessage {
    fn validate(&self, issues: &mut Issues) {
        issues.field("key", |i| {
            check::len_between(i, &self.key, 1, 200);
            i.check(
                !self.key.is_empty()
                    && all_ascii(&self.key, |b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-')
                    }),
                IssueCode::InvalidString,
                "invalid message key",
            );
        });
        issues.field("fallback", |i| {
            check::len_between(i, &self.fallback, 1, 2000);
        });
        if let Some(params) = &self.params {
            issues.field("params", |i| {
                for (k, v) in params {
                    if let MessageParamValue::Text(t) = v {
                        i.field(k, |i| max_text(i, t, 1000));
                    }
                }
            });
        }
    }
}

/// A scalar of notification data (TS `jsonScalar`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum JsonScalar {
    /// `null`.
    Null,
    /// A boolean.
    Bool(bool),
    /// A number.
    Number(#[serde(with = "wire::num")] f64),
    /// A string (at most 2000 code units).
    Text(String),
}

/// `notifications.notify`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NotificationsNotifyParams {
    /// How severe.
    pub severity: NotificationSeverity,
    /// Who raises it (`[A-Za-z0-9._:-]`, 1 to 100 characters).
    pub source: String,
    /// Optional title.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub title: Option<RequestMessage>,
    /// The text.
    pub message: RequestMessage,
    /// Notifications with the same key are duplicates.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub dedupe_key: Option<String>,
    /// Opaque data for the host (at most 32 scalars).
    #[serde(
        default,
        serialize_with = "wire::opt_keyed::serialize",
        deserialize_with = "wire::present_keyed",
        skip_serializing_if = "Option::is_none"
    )]
    pub data: Option<BTreeMap<String, JsonScalar>>,
}

impl Validate for NotificationsNotifyParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("source", |i| {
            check::len_between(i, &self.source, 1, 100);
            i.check(
                !self.source.is_empty()
                    && all_ascii(&self.source, |b| {
                        b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b':' | b'-')
                    }),
                IssueCode::InvalidString,
                "invalid source",
            );
        });
        if let Some(title) = &self.title {
            issues.nested("title", title);
        }
        issues.nested("message", &self.message);
        check::optional(issues, "dedupeKey", self.dedupe_key.as_ref(), |i, k| {
            check::len_between(i, k, 1, 256);
        });
        if let Some(data) = &self.data {
            issues.field("data", |i| {
                for (k, v) in data {
                    i.field(k, |i| {
                        max_text(i, k, 200);
                        if let JsonScalar::Text(t) = v {
                            max_text(i, t, 2000);
                        }
                    });
                }
                check::refine(i, data.len() <= 32, "too many data members");
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remotes_accept_all_or_names_only() {
        let all: BulkRemotes = serde_json::from_str("\"all\"").unwrap();
        assert_eq!(all, BulkRemotes::All);
        let names: BulkRemotes = serde_json::from_str("[\"a\"]").unwrap();
        assert_eq!(names, BulkRemotes::Names(vec!["a".into()]));
        assert!(serde_json::from_str::<BulkRemotes>("\"some\"").is_err());
        assert_eq!(serde_json::to_string(&BulkRemotes::All).unwrap(), "\"all\"");
    }
}
