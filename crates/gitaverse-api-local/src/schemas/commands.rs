//! The parameter shapes of every command kind (TS `commandShapes`): one declaration per kind
//! yields the command shape `commands.run` validates (`relativeShapes`, repository-relative
//! paths, strict objects; TS `commandSchemas[kind]`) and the parameters of the kind's
//! convenience method (`withRepo(nativeShapes[kind])`, native or absolute paths, plus
//! `repoId`). The two share their fields and their refinements; only the path rule differs
//! ([`Relative`] or [`Native`]).
//!
//! No defaults and no transforms here (as in TS): the services and handlers apply defaults.

use gitaverse_api::{Issue, Issues, Payload, Validate, check, decode_params};
use gitaverse_application::{
    CheckoutPolicy, IgnoreFile, LocalPathList, LocalResetMode, SigningFormat, SigningScope,
};
use serde::de::Deserializer;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::rules::{
    self, MAX_NAMES, Native, PathRule, Relative, abs_path, abs_paths, path_array, path_list,
    ref_text, ref_texts, short_text, short_text_min1, stash_index, text_min1,
};

/// A parameter object that names its repository (the convenience methods).
pub(crate) trait RepoScoped {
    /// The repository id as sent.
    fn repo_id(&self) -> &str;
}

/// `T | null` with the key required (TS `.nullable()` without `.optional()`): a missing key is
/// a structural error, `null` is `None`.
fn required_nullable<'de, D, T>(d: D) -> Result<Option<T>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(d)
}

// --- shared pieces ------------------------------------------------------------------------------

/// A co-author (TS `identityParam` of this group, strict): name up to 1024 characters, e-mail
/// 1 to 1024.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct CoAuthorParam {
    /// Name (may be empty).
    pub name: String,
    /// E-mail.
    pub email: String,
}

impl Validate for CoAuthorParam {
    fn validate(&self, issues: &mut Issues) {
        issues.field("name", |i| check::max_len(i, &self.name, 1024));
        issues.field("email", |i| check::len_between(i, &self.email, 1, 1024));
    }
}

/// One hunk of a [`SelectionParam`] (strict): its index and optionally the selected lines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct SelectedHunkParam {
    /// Position of the hunk in the file diff.
    pub index: usize,
    /// Selected line positions (at least one); absent selects the whole hunk.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "gitaverse_api::wire::present"
    )]
    pub lines: Option<Vec<usize>>,
}

impl Validate for SelectedHunkParam {
    fn validate(&self, issues: &mut Issues) {
        check::optional(issues, "lines", self.lines.as_ref(), |i, lines| {
            check::min_items(i, lines.len(), 1);
        });
    }
}

/// A hunk selection (TS `selectionParam`, strict): a repository-relative path and at least one
/// hunk. The path is repository-relative in both shapes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct SelectionParam {
    /// The file (repository-relative).
    pub path: String,
    /// The selected hunks.
    pub hunks: Vec<SelectedHunkParam>,
}

impl Validate for SelectionParam {
    fn validate(&self, issues: &mut Issues) {
        issues.field("path", |i| rules::rel_path(i, &self.path));
        issues.field("hunks", |i| {
            check::min_items(i, self.hunks.len(), 1);
            self.hunks.validate(i);
        });
    }
}

/// What `discard` throws away (TS `z.discriminatedUnion('kind', ...)`, strict members).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum DiscardTargetParam {
    /// Whole paths (`'all'` or a list).
    Paths {
        /// The paths.
        paths: LocalPathList,
    },
    /// Hunks of one file.
    Hunks {
        /// The selection.
        selection: SelectionParam,
        /// Diff context lines (0 to 1000).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "gitaverse_api::wire::present"
        )]
        context: Option<u32>,
    },
}

fn discard_target<P: PathRule>(issues: &mut Issues, target: &DiscardTargetParam) {
    match target {
        DiscardTargetParam::Paths { paths } => {
            issues.field("paths", |i| path_list::<P>(i, paths));
        }
        DiscardTargetParam::Hunks { selection, context } => {
            issues.nested("selection", selection);
            check::optional(issues, "context", context.as_ref(), |i, c| {
                rules::context(i, *c);
            });
        }
    }
}

fn opt_context(issues: &mut Issues, context: Option<u32>) {
    check::optional(issues, "context", context.as_ref(), |i, c| {
        rules::context(i, *c);
    });
}

fn opt_paths<P: PathRule>(issues: &mut Issues, paths: Option<&Vec<String>>) {
    check::optional(issues, "paths", paths, |i, p| path_array::<P>(i, p));
}

fn opt_ref_text(issues: &mut Issues, name: &str, value: Option<&String>) {
    check::optional(issues, name, value, |i, v| ref_text(i, v));
}

fn opt_short_text_min1(issues: &mut Issues, name: &str, value: Option<&String>) {
    check::optional(issues, name, value, |i, v| short_text_min1(i, v));
}

fn issues_of<T: Validate + serde::de::DeserializeOwned + Clone + Send + Sync + 'static>(
    params: &Value,
) -> Vec<Issue> {
    decode_params::<T>(Payload::Json(params.clone()))
        .err()
        .unwrap_or_default()
}

// --- the shapes ---------------------------------------------------------------------------------

macro_rules! command_shapes {
    (
        $(
            $kind:literal => $shape:ident / $params:ident {
                $( $(#[$fmeta:meta])* $field:ident : $fty:ty, )*
            }
            validate($i:ident, $s:ident, $p:ident) $body:block
        )*
    ) => {
        $(
            #[doc = concat!(
                "The `", $kind, "` command as `commands.run` validates it (TS ",
                "`commandSchemas['", $kind, "']`: repository-relative paths, strict)."
            )]
            #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
            #[serde(remote = "Self", rename_all = "camelCase", deny_unknown_fields)]
            pub struct $shape {
                $( $(#[$fmeta])* pub $field: $fty, )*
            }

            gitaverse_api::object_only!($shape, $params);

            impl $shape {
                /// The command kind.
                pub const KIND: &'static str = $kind;
                /// The field names, in declaration order.
                pub const FIELDS: &'static [&'static str] = &[$(stringify!($field)),*];
            }

            impl Validate for $shape {
                #[allow(unused_variables)]
                fn validate(&self, issues: &mut Issues) {
                    #[allow(dead_code)]
                    type $p = Relative;
                    let $s = self;
                    let $i = issues;
                    $body
                }
            }

            #[doc = concat!(
                "Parameters of the convenience method of `", $kind, "` (TS ",
                "`withRepo(nativeShapes['", $kind, "'])`: native or absolute paths, strict)."
            )]
            #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
            #[serde(remote = "Self", rename_all = "camelCase", deny_unknown_fields)]
            pub struct $params {
                /// The repository, as issued by `repos.open`.
                pub repo_id: String,
                $( $(#[$fmeta])* pub $field: $fty, )*
            }

            impl $params {
                /// The field names of the shape (without `repoId`), in declaration order.
                pub const FIELDS: &'static [&'static str] = &[$(stringify!($field)),*];
            }

            impl Validate for $params {
                #[allow(unused_variables)]
                fn validate(&self, issues: &mut Issues) {
                    #[allow(dead_code)]
                    type $p = Native;
                    issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
                    let $s = self;
                    let $i = issues;
                    $body
                }
            }

            impl RepoScoped for $params {
                fn repo_id(&self) -> &str {
                    &self.repo_id
                }
            }
        )*

        /// The command kinds that have a wire schema, in TS order (TS
        /// `Object.keys(commandSchemas)`).
        pub const COMMAND_SCHEMA_KINDS: &[&str] = &[$($kind),*];

        /// The field names of each command shape, relative and native, in TS order (the
        /// convenience shapes cover the same fields as the pipeline shapes).
        pub const COMMAND_SHAPE_FIELDS: &[(&str, &[&str], &[&str])] =
            &[$(($kind, $shape::FIELDS, $params::FIELDS)),*];

        /// Validates `params` against the schema of `kind` (TS `commandSchemas[kind].safeParse`):
        /// `None` for an unknown kind, otherwise the issues (empty when valid), with paths
        /// relative to `params`.
        pub fn validate_command(kind: &str, params: &Value) -> Option<Vec<Issue>> {
            match kind {
                $( $kind => Some(issues_of::<$shape>(params)), )*
                _ => None,
            }
        }
    };
}

command_shapes! {
    "stage" => StageCommand / StagingStageParams {
        /// `'all'` or the paths (1 to 100 000).
        paths: LocalPathList,
    }
    validate(i, s, P) {
        i.field("paths", |i| path_list::<P>(i, &s.paths));
    }

    "unstage" => UnstageCommand / StagingUnstageParams {
        /// `'all'` or the paths (1 to 100 000).
        paths: LocalPathList,
    }
    validate(i, s, P) {
        i.field("paths", |i| path_list::<P>(i, &s.paths));
    }

    "stageHunks" => StageHunksCommand / StagingStageHunksParams {
        /// The hunks to stage.
        selection: SelectionParam,
        /// Diff context lines (0 to 1000; default 3).
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        context: Option<u32>,
    }
    validate(i, s, P) {
        i.nested("selection", &s.selection);
        opt_context(i, s.context);
    }

    "unstageHunks" => UnstageHunksCommand / StagingUnstageHunksParams {
        /// The hunks to unstage.
        selection: SelectionParam,
        /// Diff context lines (0 to 1000; default 3).
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        context: Option<u32>,
    }
    validate(i, s, P) {
        i.nested("selection", &s.selection);
        opt_context(i, s.context);
    }

    "applyPatch" => ApplyPatchCommand / StagingApplyPatchParams {
        /// The patch text (1 byte to 1 MB).
        patch: String,
        /// Apply to the index (default true).
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        index: Option<bool>,
        /// Apply to the worktree.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        worktree: Option<bool>,
        /// Apply in reverse.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        reverse: Option<bool>,
    }
    validate(i, s, P) {
        i.field("patch", |i| text_min1(i, &s.patch));
    }

    "discard" => DiscardCommand / StagingDiscardParams {
        /// What to discard.
        target: DiscardTargetParam,
        /// Also reset the index.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        staged: Option<bool>,
        /// Also delete untracked files.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        untracked: Option<bool>,
        /// Also delete ignored files.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        ignored: Option<bool>,
    }
    validate(i, s, P) {
        i.field("target", |i| discard_target::<P>(i, &s.target));
    }

    "clean" => CleanCommand / StagingCleanParams {
        /// Only these paths (1 to 100 000).
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        paths: Option<Vec<String>>,
        /// Also directories (default true).
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        directories: Option<bool>,
        /// Also ignored files.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        ignored: Option<bool>,
    }
    validate(i, s, P) {
        opt_paths::<P>(i, s.paths.as_ref());
    }

    "revertHunkFromCommit" => RevertHunkFromCommitCommand / StagingRevertHunkParams {
        /// The commit.
        oid: String,
        /// The hunks of the commit's diff to revert.
        selection: SelectionParam,
        /// Diff context lines (0 to 1000; default 3).
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        context: Option<u32>,
        /// Revert into the index instead of the worktree.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        to_index: Option<bool>,
    }
    validate(i, s, P) {
        i.field("oid", |i| check::oid(i, &s.oid));
        i.nested("selection", &s.selection);
        opt_context(i, s.context);
    }

    "restoreFromCommit" => RestoreFromCommitCommand / RestoreFromCommitNativeParams {
        /// The commit.
        oid: String,
        /// The paths (1 to 100 000).
        paths: Vec<String>,
        /// Also restore the index.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        staged: Option<bool>,
    }
    validate(i, s, P) {
        i.field("oid", |i| check::oid(i, &s.oid));
        i.field("paths", |i| path_array::<P>(i, &s.paths));
    }

    "commit" => CommitCommand / CommitCreateParams {
        /// The message (1 byte to 1 MB).
        message: String,
        /// Amend HEAD.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        amend: Option<bool>,
        /// Skip the hooks.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        no_verify: Option<bool>,
        /// Sign (default: the configuration).
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        sign: Option<bool>,
        /// Co-authors (at most 100), added as trailers.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        co_authors: Option<Vec<CoAuthorParam>>,
        /// Allow a commit without changes.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        allow_empty: Option<bool>,
    }
    validate(i, s, P) {
        i.field("message", |i| text_min1(i, &s.message));
        check::optional(i, "coAuthors", s.co_authors.as_ref(), |i, list| {
            check::max_items(i, list.len(), 100);
            list.validate(i);
        });
    }

    "commit.amendMessage" => CommitAmendMessageCommand / CommitAmendMessageNativeParams {
        /// The new message (1 byte to 1 MB).
        message: String,
        /// Skip the hooks.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        no_verify: Option<bool>,
    }
    validate(i, s, P) {
        i.field("message", |i| text_min1(i, &s.message));
    }

    "branch.create" => BranchCreateCommand / BranchCreateParams {
        /// The branch name.
        name: String,
        /// Where it starts (default HEAD).
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        start_point: Option<String>,
        /// Replace an existing branch.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        force: Option<bool>,
        /// Track the start point when it is a remote branch.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        track: Option<bool>,
    }
    validate(i, s, P) {
        i.field("name", |i| ref_text(i, &s.name));
        opt_ref_text(i, "startPoint", s.start_point.as_ref());
    }

    "branch.delete" => BranchDeleteCommand / BranchDeleteParams {
        /// The branches (1 to 10 000).
        names: Vec<String>,
        /// Delete unmerged branches too.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        force: Option<bool>,
        /// The names are remote-tracking branches.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        remote: Option<bool>,
    }
    validate(i, s, P) {
        i.field("names", |i| ref_texts(i, &s.names));
    }

    "branch.rename" => BranchRenameCommand / BranchRenameParams {
        /// The current name.
        from: String,
        /// The new name.
        to: String,
        /// Replace an existing branch.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        force: Option<bool>,
    }
    validate(i, s, P) {
        i.field("from", |i| ref_text(i, &s.from));
        i.field("to", |i| ref_text(i, &s.to));
    }

    "branch.checkout" => BranchCheckoutCommand / BranchCheckoutParams {
        /// The branch or revision.
        target: String,
        /// What happens to local changes (default `refuse`).
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        policy: Option<CheckoutPolicy>,
        /// Create this branch at the target first.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        create_branch: Option<String>,
        /// Detach HEAD at the target.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        detach: Option<bool>,
    }
    validate(i, s, P) {
        i.field("target", |i| ref_text(i, &s.target));
        opt_ref_text(i, "createBranch", s.create_branch.as_ref());
    }

    "branch.setUpstream" => BranchSetUpstreamCommand / BranchSetUpstreamParams {
        /// The local branch.
        branch: String,
        /// The upstream (`origin/main`), or `null` to unset it (the key is required).
        #[serde(deserialize_with = "required_nullable")]
        upstream: Option<String>,
    }
    validate(i, s, P) {
        i.field("branch", |i| ref_text(i, &s.branch));
        opt_ref_text(i, "upstream", s.upstream.as_ref());
    }

    "tag.create" => TagCreateCommand / TagCreateParams {
        /// The tag name.
        name: String,
        /// What it points at (default HEAD).
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        target: Option<String>,
        /// The annotation (an annotated tag; 1 byte to 1 MB).
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        message: Option<String>,
        /// Sign the tag.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        sign: Option<bool>,
        /// Replace an existing tag.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        force: Option<bool>,
    }
    validate(i, s, P) {
        i.field("name", |i| ref_text(i, &s.name));
        opt_ref_text(i, "target", s.target.as_ref());
        check::optional(i, "message", s.message.as_ref(), |i, m| text_min1(i, m));
    }

    "tag.delete" => TagDeleteCommand / TagDeleteParams {
        /// The tags (1 to 10 000).
        names: Vec<String>,
    }
    validate(i, s, P) {
        i.field("names", |i| ref_texts(i, &s.names));
    }

    "tag.rename" => TagRenameCommand / TagRenameParams {
        /// The current name.
        from: String,
        /// The new name.
        to: String,
    }
    validate(i, s, P) {
        i.field("from", |i| ref_text(i, &s.from));
        i.field("to", |i| ref_text(i, &s.to));
    }

    "tag.move" => TagMoveCommand / TagMoveParams {
        /// The tag.
        name: String,
        /// The new target.
        target: String,
    }
    validate(i, s, P) {
        i.field("name", |i| ref_text(i, &s.name));
        i.field("target", |i| ref_text(i, &s.target));
    }

    "stash.push" => StashPushCommand / StashPushParams {
        /// The stash message (up to 4096 characters).
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        message: Option<String>,
        /// Only these paths (1 to 100 000).
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        paths: Option<Vec<String>>,
        /// Include untracked files.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        include_untracked: Option<bool>,
        /// Keep the index.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        keep_index: Option<bool>,
        /// Only the staged changes.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        staged: Option<bool>,
    }
    validate(i, s, P) {
        check::optional(i, "message", s.message.as_ref(), |i, m| short_text(i, m));
        opt_paths::<P>(i, s.paths.as_ref());
    }

    "stash.apply" => StashApplyCommand / StashApplyParams {
        /// The stash index (0 to 1 000 000).
        index: u32,
        /// Restore the index too.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        reinstate_index: Option<bool>,
    }
    validate(i, s, P) {
        i.field("index", |i| stash_index(i, s.index));
    }

    "stash.pop" => StashPopCommand / StashPopParams {
        /// The stash index (0 to 1 000 000).
        index: u32,
        /// Restore the index too.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        reinstate_index: Option<bool>,
    }
    validate(i, s, P) {
        i.field("index", |i| stash_index(i, s.index));
    }

    "stash.drop" => StashDropCommand / StashDropParams {
        /// The stash indices (1 to 10 000 of them).
        indices: Vec<u32>,
    }
    validate(i, s, P) {
        i.field("indices", |i| {
            check::min_items(i, s.indices.len(), 1);
            check::max_items(i, s.indices.len(), MAX_NAMES);
            check::each(i, &s.indices, |i, n| stash_index(i, *n));
        });
    }

    "stash.applyPaths" => StashApplyPathsCommand / StashApplyPathsParams {
        /// The stash index (0 to 1 000 000).
        index: u32,
        /// The paths to restore (1 to 100 000).
        paths: Vec<String>,
        /// Into the index too.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        staged: Option<bool>,
    }
    validate(i, s, P) {
        i.field("index", |i| stash_index(i, s.index));
        i.field("paths", |i| path_array::<P>(i, &s.paths));
    }

    "stash.rename" => StashRenameCommand / StashRenameParams {
        /// The stash index (0 to 1 000 000).
        index: u32,
        /// The new message (1 to 4096 characters).
        message: String,
    }
    validate(i, s, P) {
        i.field("index", |i| stash_index(i, s.index));
        i.field("message", |i| short_text_min1(i, &s.message));
    }

    "reset" => ResetCommand / HistoryResetParams {
        /// The revision to reset to.
        target: String,
        /// The mode (default `mixed`).
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        mode: Option<LocalResetMode>,
    }
    validate(i, s, P) {
        i.field("target", |i| ref_text(i, &s.target));
    }

    "revert" => RevertCommand / HistoryRevertParams {
        /// The commits (1 to 10 000).
        oids: Vec<String>,
        /// Leave the changes uncommitted.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        no_commit: Option<bool>,
        /// The parent of a merge commit to revert against (1 to 64).
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        mainline: Option<u32>,
    }
    validate(i, s, P) {
        i.field("oids", |i| {
            check::min_items(i, s.oids.len(), 1);
            check::max_items(i, s.oids.len(), MAX_NAMES);
            check::each(i, &s.oids, |i, o| check::oid(i, o));
        });
        check::optional(i, "mainline", s.mainline.as_ref(), |i, m| {
            check::between(i, *m, 1, 64);
        });
    }

    "worktree.add" => WorktreeAddCommand / WorktreeAddParams {
        /// The new worktree (an absolute host path).
        path: String,
        /// Check out this existing branch.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        branch: Option<String>,
        /// Create this branch.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        new_branch: Option<String>,
        /// Start from this revision.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        commitish: Option<String>,
        /// Whether the new branch follows the remote branch it starts at.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        track: Option<bool>,
        /// Detach HEAD.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        detach: Option<bool>,
        /// Override safeguards.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        force: Option<bool>,
        /// Refuse a folder inside a worktree of the repository where nothing ignores it.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        outside: Option<bool>,
    }
    validate(i, s, P) {
        i.field("path", |i| abs_path(i, &s.path));
        opt_ref_text(i, "branch", s.branch.as_ref());
        opt_ref_text(i, "newBranch", s.new_branch.as_ref());
        opt_ref_text(i, "commitish", s.commitish.as_ref());
    }

    "worktree.remove" => WorktreeRemoveCommand / WorktreeRemoveParams {
        /// The worktree (an absolute host path).
        path: String,
        /// Remove with local changes.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        force: Option<bool>,
        /// Delete its branch too.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        delete_branch: Option<bool>,
        /// Delete the branch even when only it holds some commits.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        force_delete_branch: Option<bool>,
        /// The `fingerprint` of the `worktree.loss` that was agreed to: when something else
        /// would be lost by now, or it was locked, nothing is removed.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        agreed: Option<String>,
    }
    validate(i, s, P) {
        i.field("path", |i| abs_path(i, &s.path));
        check::optional(i, "agreed", s.agreed.as_ref(), |i, a| short_text(i, a));
    }

    "worktree.lock" => WorktreeLockCommand / WorktreeLockParams {
        /// The worktree (an absolute host path).
        path: String,
        /// Why (up to 4096 characters).
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        reason: Option<String>,
    }
    validate(i, s, P) {
        i.field("path", |i| abs_path(i, &s.path));
        check::optional(i, "reason", s.reason.as_ref(), |i, r| short_text(i, r));
    }

    "worktree.unlock" => WorktreeUnlockCommand / WorktreeUnlockParams {
        /// The worktree (an absolute host path).
        path: String,
    }
    validate(i, s, P) {
        i.field("path", |i| abs_path(i, &s.path));
    }

    "worktree.prune" => WorktreePruneCommand / WorktreePruneParams {
        /// The missing worktrees to forget (absolute host paths, 1 to 10 000).
        paths: Vec<String>,
    }
    validate(i, s, P) {
        i.field("paths", |i| abs_paths(i, &s.paths));
    }

    "submodule.add" => SubmoduleAddCommand / SubmoduleAddParams {
        /// The submodule's URL (1 to 4096 characters).
        url: String,
        /// Where it goes.
        path: String,
        /// Its name (default the path).
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        name: Option<String>,
        /// The branch to track.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        branch: Option<String>,
    }
    validate(i, s, P) {
        i.field("url", |i| short_text_min1(i, &s.url));
        i.field("path", |i| P::check(i, &s.path));
        opt_short_text_min1(i, "name", s.name.as_ref());
        opt_short_text_min1(i, "branch", s.branch.as_ref());
    }

    "submodule.init" => SubmoduleInitCommand / SubmoduleInitParams {
        /// Only these submodules (1 to 100 000 paths).
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        paths: Option<Vec<String>>,
    }
    validate(i, s, P) {
        opt_paths::<P>(i, s.paths.as_ref());
    }

    "submodule.update" => SubmoduleUpdateCommand / SubmoduleUpdateParams {
        /// Only these submodules (1 to 100 000 paths).
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        paths: Option<Vec<String>>,
        /// Initialise first (default true).
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        init: Option<bool>,
        /// Recurse into nested submodules.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        recursive: Option<bool>,
    }
    validate(i, s, P) {
        opt_paths::<P>(i, s.paths.as_ref());
    }

    "submodule.remove" => SubmoduleRemoveCommand / SubmoduleRemoveParams {
        /// The submodule's path.
        path: String,
    }
    validate(i, s, P) {
        i.field("path", |i| P::check(i, &s.path));
    }

    "ignore.add" => IgnoreAddCommand / IgnoreAddParams {
        /// The pattern (1 to 4096 characters).
        pattern: String,
        /// Which file (default `root`).
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        file: Option<IgnoreFile>,
    }
    validate(i, s, P) {
        i.field("pattern", |i| short_text_min1(i, &s.pattern));
    }

    "ignore.stopTracking" => IgnoreStopTrackingCommand / IgnoreStopTrackingParams {
        /// The paths to untrack (1 to 100 000).
        paths: Vec<String>,
    }
    validate(i, s, P) {
        i.field("paths", |i| path_array::<P>(i, &s.paths));
    }

    "hooks.setHooksPath" => HooksSetHooksPathCommand / HooksSetPathParams {
        /// `core.hooksPath` (1 to 4096 characters), or `null` to unset it (the key is
        /// required).
        #[serde(deserialize_with = "required_nullable")]
        path: Option<String>,
    }
    validate(i, s, P) {
        check::optional(i, "path", s.path.as_ref(), |i, p| short_text_min1(i, p));
    }

    "hooks.setEnabled" => HooksSetEnabledCommand / HooksSetEnabledParams {
        /// The hook (`pre-commit`; 1 to 255 characters).
        name: String,
        /// Enable or disable it.
        enabled: bool,
    }
    validate(i, s, P) {
        i.field("name", |i| check::len_between(i, &s.name, 1, 255));
    }

    "signing.configure" => SigningConfigureCommand / SigningConfigureParams {
        /// `openpgp` or `ssh`.
        format: SigningFormat,
        /// The key (an id, or the SSH public key path or text).
        key: String,
        /// The signing program.
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        program: Option<String>,
        /// Sign commits.
        sign_commits: bool,
        /// Sign tags.
        sign_tags: bool,
        /// Where to write the configuration.
        scope: SigningScope,
        /// The allowed signers file (SSH).
        #[serde(default, skip_serializing_if = "Option::is_none", deserialize_with = "gitaverse_api::wire::present")]
        allowed_signers_file: Option<String>,
    }
    validate(i, s, P) {
        i.field("key", |i| short_text_min1(i, &s.key));
        opt_short_text_min1(i, "program", s.program.as_ref());
        opt_short_text_min1(i, "allowedSignersFile", s.allowed_signers_file.as_ref());
    }
}

// --- methods that are not plain command wrappers ------------------------------------------------

/// `staging.restore` parameters: the service's fixed options only (TS
/// `withRepo({ oid, paths })`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase", deny_unknown_fields)]
pub struct StagingRestoreParams {
    /// The repository.
    pub repo_id: String,
    /// The commit.
    pub oid: String,
    /// The paths (1 to 100 000; native or repository-relative).
    pub paths: Vec<String>,
}

impl Validate for StagingRestoreParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("oid", |i| check::oid(i, &self.oid));
        issues.field("paths", |i| path_array::<Native>(i, &self.paths));
    }
}

impl RepoScoped for StagingRestoreParams {
    fn repo_id(&self) -> &str {
        &self.repo_id
    }
}

/// `commit.amendMessage` parameters (TS `withRepo({ message })`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase", deny_unknown_fields)]
pub struct CommitAmendMessageParams {
    /// The repository.
    pub repo_id: String,
    /// The new message (1 byte to 1 MB).
    pub message: String,
}

impl Validate for CommitAmendMessageParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("message", |i| text_min1(i, &self.message));
    }
}

impl RepoScoped for CommitAmendMessageParams {
    fn repo_id(&self) -> &str {
        &self.repo_id
    }
}

impl RepoScoped for gitaverse_api::RepoIdParams {
    fn repo_id(&self) -> &str {
        &self.repo_id
    }
}

/// The command spec of `commands.run` (TS `commandSpecParam`, strict): the kind, and
/// parameters checked against that kind's schema (their issues are reported under `params`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct CommandSpecParam {
    /// The command kind (one of `COMMAND_KINDS`).
    #[serde(rename = "type")]
    pub command_type: String,
    /// The parameters (TS `z.unknown()`; a missing key is checked as `undefined`).
    #[serde(default)]
    pub params: Value,
}

impl Validate for CommandSpecParam {
    fn validate(&self, issues: &mut Issues) {
        match validate_command(&self.command_type, &self.params) {
            None => {
                issues.field("type", |i| {
                    i.add(
                        gitaverse_api::IssueCode::InvalidEnumValue,
                        format!(
                            "Invalid enum value. Expected one of the command kinds, received '{}'",
                            self.command_type
                        ),
                    );
                });
            }
            Some(found) => {
                issues.field("params", |i| {
                    i.merge(found);
                });
            }
        }
    }
}

/// `commands.run` parameters (TS `withRepo({ spec: commandSpecParam })`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(remote = "Self", rename_all = "camelCase", deny_unknown_fields)]
pub struct CommandsRunParams {
    /// The repository.
    pub repo_id: String,
    /// The command.
    pub spec: CommandSpecParam,
}

impl Validate for CommandsRunParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.nested("spec", &self.spec);
    }
}

impl RepoScoped for CommandsRunParams {
    fn repo_id(&self) -> &str {
        &self.repo_id
    }
}

gitaverse_api::object_only!(
    CoAuthorParam,
    SelectedHunkParam,
    SelectionParam,
    StagingRestoreParams,
    CommitAmendMessageParams,
    CommandSpecParam,
    CommandsRunParams,
);
