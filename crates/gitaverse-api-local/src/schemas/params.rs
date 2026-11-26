//! Parameter schemas of the methods that are not command wrappers (TS `queryParams` and the
//! inline schemas of `methodSchemas`): serde for the structure (`.strict()` is
//! `deny_unknown_fields`), [`Validate`] for the refinements.

use std::fmt;

use gitaverse_api::{Issues, Validate, check};
use gitaverse_ports::GpgAlgorithm;
use serde::{Deserialize, Serialize};

use super::commands::{CoAuthorParam, RepoScoped};
use super::rules::{abs_path, ref_text, short_text, short_text_min1, text};

/// Serde helper for an optional `f64` written as JS writes numbers (`30`, not `30.0`).
mod opt_num {
    use serde::{Deserialize, Deserializer, Serializer};

    #[allow(
        clippy::ref_option,
        reason = "serde's `serialize_with` passes a reference to the field"
    )]
    pub(super) fn serialize<S: Serializer>(n: &Option<f64>, s: S) -> Result<S::Ok, S::Error> {
        match n {
            Some(n) => gitaverse_api::wire::num::serialize(n, s),
            None => s.serialize_none(),
        }
    }

    /// zod `.optional()`: `null` is refused.
    pub(super) fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<f64>, D::Error> {
        f64::deserialize(d).map(Some)
    }
}

/// `commands.cancel` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase", deny_unknown_fields)]
pub struct CommandsCancelParams {
    /// The operation (the correlation id of the request that runs it; 1 to 512 characters).
    pub op_id: String,
}

impl Validate for CommandsCancelParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("opId", |i| check::len_between(i, &self.op_id, 1, 512));
    }
}

/// `undo.prune` parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase", deny_unknown_fields)]
pub struct UndoPruneParams {
    /// The repository.
    pub repo_id: String,
    /// How many of the newest entries to keep (0 to 1 000 000).
    pub count: u64,
    /// Keep only entries at most this many days old (fractions allowed; above 0, at most
    /// 100 000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        serialize_with = "opt_num::serialize",
        deserialize_with = "opt_num::deserialize"
    )]
    pub days: Option<f64>,
}

impl Validate for UndoPruneParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("count", |i| check::at_most(i, self.count, 1_000_000));
        check::optional(issues, "days", self.days.as_ref(), |i, d| {
            check::positive(i, *d);
            check::at_most(i, *d, 100_000.0);
        });
    }
}

impl RepoScoped for UndoPruneParams {
    fn repo_id(&self) -> &str {
        &self.repo_id
    }
}

/// `commit.previewTrailers` parameters (no repository).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase", deny_unknown_fields)]
pub struct CommitPreviewTrailersParams {
    /// The message (up to 1 MB).
    pub message: String,
    /// The co-authors (at most 100).
    pub co_authors: Vec<CoAuthorParam>,
}

impl Validate for CommitPreviewTrailersParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("message", |i| text(i, &self.message));
        issues.field("coAuthors", |i| {
            check::max_items(i, self.co_authors.len(), 100);
            self.co_authors.validate(i);
        });
    }
}

/// A licence with its holder and year (TS strict object member of the `licence` union).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct LicenceChoiceParam {
    /// The licence id (`MIT`; 1 to 256 characters).
    pub id: String,
    /// The copyright holder (up to 4096 characters).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub holder: Option<String>,
    /// The copyright year (1970 to 9999).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub year: Option<i64>,
}

/// The licence of `init.create`: an id, or an id with holder and year.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum LicenceParam {
    /// A licence id (1 to 256 characters).
    Id(String),
    /// A licence with holder and year.
    Choice(LicenceChoiceParam),
}

impl Validate for LicenceParam {
    fn validate(&self, issues: &mut Issues) {
        match self {
            Self::Id(id) => check::len_between(issues, id, 1, 256),
            Self::Choice(c) => {
                issues.field("id", |i| check::len_between(i, &c.id, 1, 256));
                check::optional(issues, "holder", c.holder.as_ref(), |i, h| {
                    short_text(i, h);
                });
                check::optional(issues, "year", c.year.as_ref(), |i, y| {
                    check::between(i, *y, 1970, 9999);
                });
            }
        }
    }
}

/// The README of `init.create`: `true` titles it with the directory name, a text with that
/// text, `false` writes none.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ReadmeParam {
    /// Write one titled with the directory name (`true`) or none (`false`).
    Flag(bool),
    /// Write one with this title (up to 4096 characters).
    Title(String),
}

impl Validate for ReadmeParam {
    fn validate(&self, issues: &mut Issues) {
        if let Self::Title(t) = self {
            short_text(issues, t);
        }
    }
}

/// `init.create` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase", deny_unknown_fields)]
pub struct InitCreateParams {
    /// Where to create the repository (an absolute host path).
    pub path: String,
    /// A bare repository.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub bare: Option<bool>,
    /// The initial branch.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub initial_branch: Option<String>,
    /// `.gitignore` templates (at most 100 names of 1 to 256 characters).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub gitignore_templates: Option<Vec<String>>,
    /// A licence.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub licence: Option<LicenceParam>,
    /// A README.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub readme: Option<ReadmeParam>,
}

impl Validate for InitCreateParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("path", |i| abs_path(i, &self.path));
        check::optional(
            issues,
            "initialBranch",
            self.initial_branch.as_ref(),
            |i, b| ref_text(i, b),
        );
        check::optional(
            issues,
            "gitignoreTemplates",
            self.gitignore_templates.as_ref(),
            |i, names| {
                check::max_items(i, names.len(), 100);
                check::each(i, names, |i, n| check::len_between(i, n, 1, 256));
            },
        );
        check::optional(issues, "licence", self.licence.as_ref(), |i, l| {
            l.validate(i);
        });
        check::optional(issues, "readme", self.readme.as_ref(), |i, r| r.validate(i));
    }
}

/// `signing.generateGpgKey` parameters. `Debug` leaves the passphrase out.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase", deny_unknown_fields)]
pub struct SigningGenerateGpgKeyParams {
    /// The user id's name (1 to 1024 characters).
    pub name: String,
    /// The user id's e-mail (1 to 1024 characters).
    pub email: String,
    /// The user id's comment (up to 1024 characters).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub comment: Option<String>,
    /// The algorithm (default `ed25519`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub algorithm: Option<GpgAlgorithm>,
    /// Days until expiry (1 to 36 500); absent or `null`: never expires.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_in_days: Option<u32>,
    /// The passphrase (1 to 4096 characters); absent: an unprotected key. Registered as a
    /// secret before it reaches the service.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub passphrase: Option<String>,
}

impl fmt::Debug for SigningGenerateGpgKeyParams {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SigningGenerateGpgKeyParams")
            .field("name", &self.name)
            .field("email", &self.email)
            .field("comment", &self.comment)
            .field("algorithm", &self.algorithm)
            .field("expires_in_days", &self.expires_in_days)
            .field("passphrase", &self.passphrase.as_ref().map(|_| "***"))
            .finish()
    }
}

impl Validate for SigningGenerateGpgKeyParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("name", |i| check::len_between(i, &self.name, 1, 1024));
        issues.field("email", |i| check::len_between(i, &self.email, 1, 1024));
        check::optional(issues, "comment", self.comment.as_ref(), |i, c| {
            check::max_len(i, c, 1024);
        });
        check::optional(
            issues,
            "expiresInDays",
            self.expires_in_days.as_ref(),
            |i, d| {
                check::positive(i, *d);
                check::at_most(i, *d, 36_500);
            },
        );
        check::optional(issues, "passphrase", self.passphrase.as_ref(), |i, p| {
            check::len_between(i, p, 1, 4096);
        });
    }
}

/// `signing.signers.add` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase", deny_unknown_fields)]
pub struct SigningSignersAddParams {
    /// The repository.
    pub repo_id: String,
    /// The signer's name (up to 1024 characters).
    pub name: String,
    /// The signer's e-mail, the principal (1 to 1024 characters).
    pub email: String,
    /// The SSH public key line (1 to 4096 characters).
    pub key: String,
}

impl Validate for SigningSignersAddParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("name", |i| check::max_len(i, &self.name, 1024));
        issues.field("email", |i| check::len_between(i, &self.email, 1, 1024));
        issues.field("key", |i| short_text_min1(i, &self.key));
    }
}

impl RepoScoped for SigningSignersAddParams {
    fn repo_id(&self) -> &str {
        &self.repo_id
    }
}

/// `signing.inspectSshKeyFiles` parameters (Rust addition): the two halves of an SSH key pair,
/// each a path (`~/` allowed) or, for the public half, a public key line. Blank or absent
/// halves are not checked.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase", deny_unknown_fields)]
pub struct SigningInspectSshKeyFilesParams {
    /// The private key path (up to 8192 characters, no NUL).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub private_key: Option<String>,
    /// The public key path or line (up to 8192 characters, no NUL).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub public_key: Option<String>,
}

impl Validate for SigningInspectSshKeyFilesParams {
    fn validate(&self, issues: &mut Issues) {
        let half = |i: &mut Issues, s: &String| {
            check::max_len(i, s, 8192);
            check::refine(i, !s.contains('\0'), "must not contain NUL");
        };
        check::optional(issues, "privateKey", self.private_key.as_ref(), half);
        check::optional(issues, "publicKey", self.public_key.as_ref(), half);
    }
}

/// `signing.signers.remove` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase", deny_unknown_fields)]
pub struct SigningSignersRemoveParams {
    /// The repository.
    pub repo_id: String,
    /// The signer's name (up to 1024 characters).
    pub name: String,
    /// The signer's e-mail, the principal (1 to 1024 characters).
    pub email: String,
}

impl Validate for SigningSignersRemoveParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("name", |i| check::max_len(i, &self.name, 1024));
        issues.field("email", |i| check::len_between(i, &self.email, 1, 1024));
    }
}

impl RepoScoped for SigningSignersRemoveParams {
    fn repo_id(&self) -> &str {
        &self.repo_id
    }
}

/// `signing.verify` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase", deny_unknown_fields)]
pub struct SigningVerifyParams {
    /// The repository.
    pub repo_id: String,
    /// The commit.
    pub oid: String,
}

impl Validate for SigningVerifyParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("oid", |i| check::oid(i, &self.oid));
    }
}

impl RepoScoped for SigningVerifyParams {
    fn repo_id(&self) -> &str {
        &self.repo_id
    }
}

gitaverse_api::object_only!(
    CommandsCancelParams,
    UndoPruneParams,
    CommitPreviewTrailersParams,
    LicenceChoiceParam,
    InitCreateParams,
    SigningGenerateGpgKeyParams,
    SigningSignersAddParams,
    SigningSignersRemoveParams,
    SigningVerifyParams,
    SigningInspectSshKeyFilesParams,
);
