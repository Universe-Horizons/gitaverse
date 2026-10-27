//! The parameter schemas of the rewrite group (the parameter half of `schemas.ts`): serde types
//! for the structure (`.strict()` is `deny_unknown_fields`) and [`Validate`] for the refinements
//! (lengths, control characters, a leading `-`, commit-id syntax), with the TS issue paths and
//! messages (rust-coding-standards.md §14.4).
//!
//! Two layers of validation, on purpose (as in TS): these types check shapes, limits and cheap
//! syntax so a bad request fails at the boundary; the services re-validate semantics
//! (revisions, paths, plans) and answer `InvalidArgument`. No defaults: the handlers and
//! services apply them.

use gitaverse_api::{IssueCode, Issues, RepoIdParams, Validate, check};
use gitaverse_application::OperationKind;
use gitaverse_ports::{ConflictSide, FastForwardMode, FixupMessage, RebaseMerges};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// Most entries of a plan (TS `maxPlanEntries`).
pub const MAX_PLAN_ENTRIES: usize = 20_000;
/// Most paths of a path list (TS `maxPaths`).
pub const MAX_PATHS: usize = 10_000;
/// Longest commit message or plan message (TS `messageText`).
pub const MAX_MESSAGE_LENGTH: usize = 1_000_000;
/// Longest merged file text (TS `fileText`: below the service's 32 MiB read limit).
pub const MAX_FILE_TEXT_LENGTH: usize = 32 * 1024 * 1024;
/// Longest todo text `rebase.parseTodo` accepts.
pub const MAX_TODO_LENGTH: usize = 10_000_000;
/// Largest `conflicts.stages` `maxBytes` (64 MiB).
pub const MAX_STAGE_BYTES: u64 = 64 * 1024 * 1024;

/// True when `s` contains a control character (C0 or DEL): never valid in names or paths (TS
/// `hasControl`).
pub fn has_control(s: &str) -> bool {
    s.chars().any(|c| c < '\u{20}' || c == '\u{7f}')
}

/// zod `.optional()`: an absent member is `None`, an explicit `null` is refused (serde alone
/// would read it as `None`). Pair with `#[serde(default)]`.
fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

// --- primitives -------------------------------------------------------------------------------

/// `revText`: a branch, tag, commit or revision expression (1 to 1024 characters, no control
/// characters, never an option).
fn rev_text(i: &mut Issues, s: &str) {
    check::len_between(i, s, 1, 1024);
    check::refine(i, !has_control(s), "control character in revision");
    check::refine(
        i,
        !s.starts_with('-'),
        "a revision cannot start with a dash",
    );
}

/// `oidText`: a commit id or an abbreviation of one (4 to 64 hex digits).
fn oid_text(i: &mut Issues, s: &str) {
    check::len_between(i, s, 4, 64);
    i.check(
        s.bytes().all(|b| b.is_ascii_hexdigit()),
        IssueCode::InvalidString,
        "not a commit id",
    );
}

/// `pathText`: a path inside the working tree (the service resolves and validates it).
fn path_text(i: &mut Issues, s: &str) {
    check::len_between(i, s, 1, 4096);
    check::refine(i, !has_control(s), "control character in path");
}

/// `labelText`: a label of a todo.
fn label_text(i: &mut Issues, s: &str) {
    check::len_between(i, s, 1, 255);
    check::refine(i, !has_control(s), "control character in label");
}

/// A text of bounded size without NUL (`messageText`, `fileText`, the todo text).
fn bounded_text(i: &mut Issues, s: &str, max: usize) {
    check::max_len(i, s, max);
    check::refine(i, !s.contains('\0'), "NUL in text");
}

fn path_list(i: &mut Issues, paths: &[String]) {
    check::min_items(i, paths.len(), 1);
    check::max_items(i, paths.len(), MAX_PATHS);
    check::each(i, paths, |i, p| path_text(i, p));
}

fn plan_entries(i: &mut Issues, entries: &[PlanEntryDto], min: usize) {
    check::min_items(i, entries.len(), min);
    check::max_items(i, entries.len(), MAX_PLAN_ENTRIES);
    check::each(i, entries, |i, e| e.validate(i));
}

fn opt_rev(i: &mut Issues, name: &str, value: Option<&String>) {
    check::optional(i, name, value, |i, s| rev_text(i, s));
}

fn repo(i: &mut Issues, repo_id: &str) {
    i.field("repoId", |i| check::repo_id(i, repo_id));
}

// --- rebase plans -----------------------------------------------------------------------------

/// The fields of a plan entry that replays a commit (`pick`, `reword`, `edit`, `squash`,
/// `fixup`, `drop`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PlanCommitDto {
    /// The commit (an id or an abbreviation of one).
    pub oid: String,
    /// Shown after the id (at most 10 000 characters).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub subject: Option<String>,
    /// Replacement message.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub message: Option<String>,
    /// `fixup` only: `use` keeps this commit's message.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub fixup_message: Option<FixupMessage>,
}

impl PlanCommitDto {
    /// The entry of `oid` with no subject, message or fixup option.
    pub fn new(oid: impl Into<String>) -> Self {
        Self {
            oid: oid.into(),
            subject: None,
            message: None,
            fixup_message: None,
        }
    }
}

impl Validate for PlanCommitDto {
    fn validate(&self, i: &mut Issues) {
        i.field("oid", |i| oid_text(i, &self.oid));
        check::optional(i, "subject", self.subject.as_ref(), |i, s| {
            check::max_len(i, s, 10_000);
        });
        check::optional(i, "message", self.message.as_ref(), |i, s| {
            bounded_text(i, s, MAX_MESSAGE_LENGTH);
        });
    }
}

/// One item of a plan (TS `planEntrySchema`, the JSON of `PlanEntry`): tagged by `action` with
/// git's command names; every variant is strict.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "action",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PlanEntryDto {
    /// `pick`.
    Pick(PlanCommitDto),
    /// `reword`.
    Reword(PlanCommitDto),
    /// `edit`.
    Edit(PlanCommitDto),
    /// `squash`.
    Squash(PlanCommitDto),
    /// `fixup`.
    Fixup(PlanCommitDto),
    /// `drop`.
    Drop(PlanCommitDto),
    /// `exec <command>` (one line, 1 to 8192 characters).
    Exec {
        /// The command line.
        command: String,
    },
    /// `break`.
    Break {},
    /// `label <name>`.
    Label {
        /// The label.
        label: String,
    },
    /// `reset <name>`.
    Reset {
        /// The label.
        label: String,
    },
    /// `merge [-C <original>] <head>...` (1 to 64 heads).
    Merge {
        /// The labelled heads.
        heads: Vec<String>,
        /// The original merge commit.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present"
        )]
        original: Option<String>,
        /// A new message.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "present"
        )]
        message: Option<String>,
    },
    /// `update-ref <ref>`.
    UpdateRef {
        /// The ref (TS `ref`).
        #[serde(rename = "ref")]
        ref_name: String,
    },
}

impl PlanEntryDto {
    /// The git command name of the entry (`pick`, `exec`, `update-ref`, ...).
    pub fn action(&self) -> &'static str {
        match self {
            Self::Pick(_) => "pick",
            Self::Reword(_) => "reword",
            Self::Edit(_) => "edit",
            Self::Squash(_) => "squash",
            Self::Fixup(_) => "fixup",
            Self::Drop(_) => "drop",
            Self::Exec { .. } => "exec",
            Self::Break {} => "break",
            Self::Label { .. } => "label",
            Self::Reset { .. } => "reset",
            Self::Merge { .. } => "merge",
            Self::UpdateRef { .. } => "update-ref",
        }
    }

    /// The commit fields of a commit entry.
    pub fn as_commit(&self) -> Option<&PlanCommitDto> {
        match self {
            Self::Pick(c)
            | Self::Reword(c)
            | Self::Edit(c)
            | Self::Squash(c)
            | Self::Fixup(c)
            | Self::Drop(c) => Some(c),
            Self::Exec { .. }
            | Self::Break {}
            | Self::Label { .. }
            | Self::Reset { .. }
            | Self::Merge { .. }
            | Self::UpdateRef { .. } => None,
        }
    }
}

impl Validate for PlanEntryDto {
    fn validate(&self, i: &mut Issues) {
        match self {
            Self::Pick(c)
            | Self::Reword(c)
            | Self::Edit(c)
            | Self::Squash(c)
            | Self::Fixup(c)
            | Self::Drop(c) => c.validate(i),
            Self::Exec { command } => {
                i.field("command", |i| {
                    check::len_between(i, command, 1, 8192);
                    check::refine(i, !has_control(command), "an exec command is one line");
                });
            }
            Self::Break {} => {}
            Self::Label { label } | Self::Reset { label } => {
                i.field("label", |i| label_text(i, label));
            }
            Self::Merge {
                heads,
                original,
                message,
            } => {
                i.field("heads", |i| {
                    check::min_items(i, heads.len(), 1);
                    check::max_items(i, heads.len(), 64);
                    check::each(i, heads, |i, h| label_text(i, h));
                });
                check::optional(i, "original", original.as_ref(), |i, s| oid_text(i, s));
                check::optional(i, "message", message.as_ref(), |i, s| {
                    bounded_text(i, s, MAX_MESSAGE_LENGTH);
                });
            }
            Self::UpdateRef { ref_name } => {
                i.field("ref", |i| rev_text(i, ref_name));
            }
        }
    }
}

/// What a rebase replays and where to (TS `rangeSchema`, strict).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RebaseRangeDto {
    /// Commits of HEAD (or `to`) not in `upstream` are replayed onto it.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub upstream: Option<String>,
    /// Replays onto this commit instead of `upstream`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub onto: Option<String>,
    /// Replays only `from..to` (exclusive `from`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub from: Option<String>,
    /// The branch whose commits are replayed (default HEAD).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub to: Option<String>,
    /// Every commit down to the root.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub root: Option<bool>,
}

impl RebaseRangeDto {
    /// The range of the commits not in `upstream`.
    pub fn upstream(upstream: impl Into<String>) -> Self {
        Self {
            upstream: Some(upstream.into()),
            ..Self::default()
        }
    }
}

impl Validate for RebaseRangeDto {
    fn validate(&self, i: &mut Issues) {
        opt_rev(i, "upstream", self.upstream.as_ref());
        opt_rev(i, "onto", self.onto.as_ref());
        opt_rev(i, "from", self.from.as_ref());
        opt_rev(i, "to", self.to.as_ref());
    }
}

/// `rebaseMerges`: a boolean or `rebase-cousins` (TS `z.union([z.boolean(),
/// z.literal('rebase-cousins')])`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RebaseMergesParam {
    /// `true` or `false`.
    Flag(bool),
    /// `rebase-cousins`.
    RebaseCousins,
}

impl RebaseMergesParam {
    /// The service option.
    pub fn to_option(self) -> RebaseMerges {
        match self {
            Self::Flag(false) => RebaseMerges::Off,
            Self::Flag(true) => RebaseMerges::On,
            Self::RebaseCousins => RebaseMerges::RebaseCousins,
        }
    }
}

impl Serialize for RebaseMergesParam {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Flag(b) => s.serialize_bool(*b),
            Self::RebaseCousins => s.serialize_str("rebase-cousins"),
        }
    }
}

impl<'de> Deserialize<'de> for RebaseMergesParam {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        enum Literal {
            #[serde(rename = "rebase-cousins")]
            RebaseCousins,
        }
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Flag(bool),
            Literal(Literal),
        }
        match Raw::deserialize(d) {
            Ok(Raw::Flag(b)) => Ok(Self::Flag(b)),
            Ok(Raw::Literal(Literal::RebaseCousins)) => Ok(Self::RebaseCousins),
            Err(_) => Err(serde::de::Error::custom(
                "expected a boolean or \"rebase-cousins\"",
            )),
        }
    }
}

// --- conflicts --------------------------------------------------------------------------------

/// How `conflicts.resolve` resolves a path (TS `resolutionSchema`, a closed union of strict
/// objects).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", deny_unknown_fields)]
pub enum ResolutionParam {
    /// The whole current version.
    Ours {},
    /// The whole incoming version.
    Theirs {},
    /// The path is deleted.
    Delete {},
    /// The merged text (at most 32 MiB, no NUL), written as given.
    Text {
        /// The text.
        text: String,
    },
}

impl Validate for ResolutionParam {
    fn validate(&self, i: &mut Issues) {
        if let Self::Text { text } = self {
            i.field("text", |i| bounded_text(i, text, MAX_FILE_TEXT_LENGTH));
        }
    }
}

/// An external merge tool: a program name or an absolute path and an argument list, never a
/// shell string (TS `toolSchema`, strict).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MergeToolParam {
    /// A program name (no separators) or an absolute path; never an option.
    pub executable: String,
    /// Arguments (`$BASE`, `$LOCAL`, `$REMOTE` and `$MERGED` are substituted; at most 64).
    pub args: Vec<String>,
    /// Trust the tool's exit code instead of checking for markers.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub trust_exit_code: Option<bool>,
}

/// `/^(?:[A-Za-z]:[\\/]|\/|\\\\)/`: a Windows drive path, a Unix absolute path or a UNC path.
fn is_absolute_program(s: &str) -> bool {
    let b = s.as_bytes();
    let drive = b.len() >= 3
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && (b[2] == b'\\' || b[2] == b'/');
    drive || s.starts_with('/') || s.starts_with("\\\\")
}

impl Validate for MergeToolParam {
    fn validate(&self, i: &mut Issues) {
        let exe = &self.executable;
        i.field("executable", |i| {
            check::len_between(i, exe, 1, 4096);
            check::refine(i, !has_control(exe), "control character in executable");
            check::refine(
                i,
                !exe.starts_with('-'),
                "an executable cannot start with a dash",
            );
            check::refine(
                i,
                is_absolute_program(exe) || !exe.contains(['\\', '/']),
                "a program name or an absolute path is required",
            );
        });
        i.field("args", |i| {
            check::max_items(i, self.args.len(), 64);
            check::each(i, &self.args, |i, a| {
                check::max_len(i, a, 8192);
                check::refine(i, !a.contains('\0'), "NUL in argument");
            });
        });
    }
}

// --- method parameters ------------------------------------------------------------------------

/// `merge.run`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MergeRunParams {
    /// The repository.
    pub repo_id: String,
    /// What to merge into HEAD.
    pub source: String,
    /// Fast-forward policy (`auto`, `only`, `no`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub ff: Option<FastForwardMode>,
    /// The merge commit message.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub message: Option<String>,
    /// Allow merging histories without a common ancestor.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub allow_unrelated_histories: Option<bool>,
    /// Skip the merge hooks.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub no_verify: Option<bool>,
}

impl MergeRunParams {
    /// Merges `source` with every option absent.
    pub fn new(repo_id: impl Into<String>, source: impl Into<String>) -> Self {
        Self {
            repo_id: repo_id.into(),
            source: source.into(),
            ff: None,
            message: None,
            allow_unrelated_histories: None,
            no_verify: None,
        }
    }
}

impl Validate for MergeRunParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.field("source", |i| rev_text(i, &self.source));
        check::optional(i, "message", self.message.as_ref(), |i, s| {
            bounded_text(i, s, MAX_MESSAGE_LENGTH);
        });
    }
}

/// `merge.fastForward`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MergeFastForwardParams {
    /// The repository.
    pub repo_id: String,
    /// The revision to fast-forward to.
    pub target: String,
    /// The local branch (default: the checked-out one).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub branch: Option<String>,
}

impl Validate for MergeFastForwardParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.field("target", |i| rev_text(i, &self.target));
        opt_rev(i, "branch", self.branch.as_ref());
    }
}

/// `merge.squash`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MergeSquashParams {
    /// The repository.
    pub repo_id: String,
    /// What to squash into HEAD.
    pub source: String,
    /// Allow merging histories without a common ancestor.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub allow_unrelated_histories: Option<bool>,
}

impl Validate for MergeSquashParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.field("source", |i| rev_text(i, &self.source));
    }
}

/// `merge.squashMessage`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MergeSquashMessageParams {
    /// The repository.
    pub repo_id: String,
    /// What would be squashed.
    pub source: String,
}

impl Validate for MergeSquashMessageParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.field("source", |i| rev_text(i, &self.source));
    }
}

/// `merge.analyze`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MergeAnalyzeParams {
    /// The repository.
    pub repo_id: String,
    /// The merged side.
    pub source: String,
    /// The receiving side (default HEAD).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub ours: Option<String>,
}

impl Validate for MergeAnalyzeParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.field("source", |i| rev_text(i, &self.source));
        opt_rev(i, "ours", self.ours.as_ref());
    }
}

/// `rebase.plan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RebasePlanParams {
    /// The repository.
    pub repo_id: String,
    /// What the plan replays.
    pub range: RebaseRangeDto,
    /// Most commits accepted (1 to 10 000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub limit: Option<u32>,
}

impl Validate for RebasePlanParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.nested("range", &self.range);
        check::optional(i, "limit", self.limit.as_ref(), |i, n| {
            check::between(i, *n, 1, 10_000);
        });
    }
}

/// `rebase.todo` (no repository).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RebaseTodoParams {
    /// The entries (an empty list is accepted, to be reported by the plan's validation).
    pub entries: Vec<PlanEntryDto>,
    /// The range the plan applies to.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub range: Option<RebaseRangeDto>,
}

impl Validate for RebaseTodoParams {
    fn validate(&self, i: &mut Issues) {
        i.field("entries", |i| plan_entries(i, &self.entries, 0));
        check::optional(i, "range", self.range.as_ref(), |i, r| r.validate(i));
    }
}

/// `rebase.parseTodo` (no repository).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RebaseParseTodoParams {
    /// The todo text (at most 10 000 000 characters, no NUL).
    pub text: String,
    /// The range the plan applies to.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub range: Option<RebaseRangeDto>,
}

impl Validate for RebaseParseTodoParams {
    fn validate(&self, i: &mut Issues) {
        i.field("text", |i| bounded_text(i, &self.text, MAX_TODO_LENGTH));
        check::optional(i, "range", self.range.as_ref(), |i, r| r.validate(i));
    }
}

/// `rebase.run`: a plain rebase of `range`, or the interactive `plan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RebaseRunParams {
    /// The repository.
    pub repo_id: String,
    /// What to replay (required without a plan).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub range: Option<RebaseRangeDto>,
    /// The interactive plan (1 to 20 000 entries).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub plan: Option<Vec<PlanEntryDto>>,
    /// `--rebase-merges`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub rebase_merges: Option<RebaseMergesParam>,
    /// `--[no-]autostash` (absent: `rebase.autoStash`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub autostash: Option<bool>,
    /// `--update-refs`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub update_refs: Option<bool>,
}

impl RebaseRunParams {
    /// A plain rebase of `range` with every option absent.
    pub fn of_range(repo_id: impl Into<String>, range: RebaseRangeDto) -> Self {
        Self {
            repo_id: repo_id.into(),
            range: Some(range),
            plan: None,
            rebase_merges: None,
            autostash: None,
            update_refs: None,
        }
    }
}

impl Validate for RebaseRunParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        check::optional(i, "range", self.range.as_ref(), |i, r| r.validate(i));
        check::optional(i, "plan", self.plan.as_ref(), |i, p| plan_entries(i, p, 1));
    }
}

/// `rebase.reword`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RebaseRewordParams {
    /// The repository.
    pub repo_id: String,
    /// The commit.
    pub oid: String,
    /// Its new message.
    pub message: String,
    /// `--[no-]autostash`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub autostash: Option<bool>,
}

impl Validate for RebaseRewordParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.field("oid", |i| oid_text(i, &self.oid));
        i.field("message", |i| {
            bounded_text(i, &self.message, MAX_MESSAGE_LENGTH);
        });
    }
}

/// `rebase.drop`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RebaseDropParams {
    /// The repository.
    pub repo_id: String,
    /// The commits (1 to 1000).
    pub oids: Vec<String>,
    /// `--[no-]autostash`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub autostash: Option<bool>,
}

fn oid_list(i: &mut Issues, oids: &[String]) {
    i.field("oids", |i| {
        check::min_items(i, oids.len(), 1);
        check::max_items(i, oids.len(), 1000);
        check::each(i, oids, |i, o| oid_text(i, o));
    });
}

impl Validate for RebaseDropParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        oid_list(i, &self.oids);
    }
}

/// `cherryPick.run`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CherryPickRunParams {
    /// The repository.
    pub repo_id: String,
    /// The commits to apply, in order (revisions, 1 to 1000).
    pub oids: Vec<String>,
    /// Parent number (1 to 64) when picking a merge.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub mainline: Option<u32>,
    /// Apply to index and worktree only.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub no_commit: Option<bool>,
    /// Append "(cherry picked from commit …)".
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub record_origin: Option<bool>,
    /// Allow commits that were empty originally.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub allow_empty: Option<bool>,
    /// Keep commits that become empty.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub keep_redundant: Option<bool>,
}

impl CherryPickRunParams {
    /// Picks `oids` with every option absent.
    pub fn new(repo_id: impl Into<String>, oids: Vec<String>) -> Self {
        Self {
            repo_id: repo_id.into(),
            oids,
            mainline: None,
            no_commit: None,
            record_origin: None,
            allow_empty: None,
            keep_redundant: None,
        }
    }
}

impl Validate for CherryPickRunParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.field("oids", |i| {
            check::min_items(i, self.oids.len(), 1);
            check::max_items(i, self.oids.len(), 1000);
            check::each(i, &self.oids, |i, o| rev_text(i, o));
        });
        check::optional(i, "mainline", self.mainline.as_ref(), |i, n| {
            check::between(i, *n, 1, 64);
        });
    }
}

/// `cherryPick.plan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CherryPickPlanParams {
    /// The repository.
    pub repo_id: String,
    /// The commits, in the order to apply them (1 to 1000).
    pub oids: Vec<String>,
}

impl Validate for CherryPickPlanParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        oid_list(i, &self.oids);
    }
}

/// `cherryPick.runPlan`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CherryPickRunPlanParams {
    /// The repository.
    pub repo_id: String,
    /// The plan (1 to 20 000 entries).
    pub plan: Vec<PlanEntryDto>,
    /// `--[no-]autostash`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub autostash: Option<bool>,
}

impl Validate for CherryPickRunPlanParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.field("plan", |i| plan_entries(i, &self.plan, 1));
    }
}

/// `operation.state` (TS `repoOnly`).
pub type OperationStateParams = RepoIdParams;

/// `conflicts.list` (TS `repoOnly`).
pub type ConflictsListParams = RepoIdParams;

/// `operation.continue`, `operation.skip` and `operation.abort` (TS `sequencerParams`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SequencerParams {
    /// The repository.
    pub repo_id: String,
    /// The operation the caller saw (the banner); refused with `Stale` when another one is in
    /// progress.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub expect: Option<OperationKind>,
}

impl SequencerParams {
    /// Whatever is in progress in `repo_id`.
    pub fn new(repo_id: impl Into<String>) -> Self {
        Self {
            repo_id: repo_id.into(),
            expect: None,
        }
    }

    /// Expecting `kind` in progress.
    pub fn expecting(repo_id: impl Into<String>, kind: OperationKind) -> Self {
        Self {
            repo_id: repo_id.into(),
            expect: Some(kind),
        }
    }
}

impl Validate for SequencerParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
    }
}

/// `operation.continue`.
pub type OperationContinueParams = SequencerParams;
/// `operation.skip`.
pub type OperationSkipParams = SequencerParams;
/// `operation.abort`.
pub type OperationAbortParams = SequencerParams;

/// `conflicts.stages`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConflictsStagesParams {
    /// The repository.
    pub repo_id: String,
    /// The conflicted path.
    pub path: String,
    /// Most bytes read per stage (0 to 64 MiB; default 16 MiB).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "present"
    )]
    pub max_bytes: Option<u64>,
}

impl Validate for ConflictsStagesParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.field("path", |i| path_text(i, &self.path));
        check::optional(i, "maxBytes", self.max_bytes.as_ref(), |i, n| {
            check::between(i, *n, 0, MAX_STAGE_BYTES);
        });
    }
}

/// `conflicts.parse`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConflictsParseParams {
    /// The repository.
    pub repo_id: String,
    /// The conflicted path.
    pub path: String,
}

impl Validate for ConflictsParseParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.field("path", |i| path_text(i, &self.path));
    }
}

/// `conflicts.takeSide`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConflictsTakeSideParams {
    /// The repository.
    pub repo_id: String,
    /// The paths (1 to 10 000).
    pub paths: Vec<String>,
    /// `ours` or `theirs`.
    pub side: ConflictSide,
}

impl Validate for ConflictsTakeSideParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.field("paths", |i| path_list(i, &self.paths));
    }
}

/// `conflicts.resolve`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConflictsResolveParams {
    /// The repository.
    pub repo_id: String,
    /// The conflicted path.
    pub path: String,
    /// How to resolve it.
    pub resolution: ResolutionParam,
}

impl Validate for ConflictsResolveParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.field("path", |i| path_text(i, &self.path));
        i.nested("resolution", &self.resolution);
    }
}

/// `conflicts.markResolved`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConflictsMarkResolvedParams {
    /// The repository.
    pub repo_id: String,
    /// The paths (1 to 10 000).
    pub paths: Vec<String>,
}

impl Validate for ConflictsMarkResolvedParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.field("paths", |i| path_list(i, &self.paths));
    }
}

/// `conflicts.launchTool`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConflictsLaunchToolParams {
    /// The repository.
    pub repo_id: String,
    /// The conflicted path.
    pub path: String,
    /// The tool.
    pub tool: MergeToolParam,
}

impl Validate for ConflictsLaunchToolParams {
    fn validate(&self, i: &mut Issues) {
        repo(i, &self.repo_id);
        i.field("path", |i| path_text(i, &self.path));
        i.nested("tool", &self.tool);
    }
}
