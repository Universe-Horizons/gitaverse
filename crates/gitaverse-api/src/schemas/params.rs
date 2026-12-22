//! The parameter schemas of the read and app-state groups (`schemas/methods.ts`) and the shared
//! parameter pieces other groups reuse (`graphFiltersParam`, `diffSpecParam`,
//! `diffOptionsParam`, `commitQueryParam`, `identityParam`): serde types for the structure
//! (`.strict()` is `deny_unknown_fields`) and [`Validate`] for the refinements, with the TS
//! issue paths (rust-coding-standards.md §14.4).

use gitaverse_application::{
    GraphColumn, GraphOpenOrder, OpenTab, OpenTabKind, PANEL_SIZE_MAX, PANEL_SIZE_MIN,
    SessionVisibility, WhatsNewSeen, WindowGeometry, WindowLayout,
};
use gitaverse_domain::{DiffAlgorithm, IgnoreWhitespace};
use gitaverse_ports::{CommitTextField, PathspecMagic};
use serde::de::{self, Deserializer, Visitor};
use serde::{Deserialize, Serialize, Serializer};

use crate::check;
use crate::method_group::MAX_WINDOW_ROWS_LIMIT;
use crate::validate::{IssueCode, Issues, Validate};

// --- shared pieces ----------------------------------------------------------------------------

/// User graph filters on the wire (TS `graphFiltersParam`; ref names validated, parsed by the
/// handler).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GraphFiltersParam {
    /// Hidden refs (at most 10 000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub hidden: Option<Vec<String>>,
    /// Soloed refs (at most 10 000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub soloed: Option<Vec<String>>,
    /// Hide remote branches.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub hide_remotes: Option<bool>,
    /// Hide tags.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub hide_tags: Option<bool>,
    /// Hide stashes.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub hide_stashes: Option<bool>,
    /// Focus HEAD.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub focus_head: Option<bool>,
    /// Author filters (1 to 512 characters each, at most 1000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub authors: Option<Vec<String>>,
    /// First-parent history only.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub first_parent: Option<bool>,
}

impl Validate for GraphFiltersParam {
    fn validate(&self, issues: &mut Issues) {
        for (name, refs) in [("hidden", &self.hidden), ("soloed", &self.soloed)] {
            check::optional(issues, name, refs.as_ref(), |i, refs| {
                check::max_items(i, refs.len(), 10_000);
                check::each(i, refs, |i, r| check::ref_name(i, r));
            });
        }
        check::optional(issues, "authors", self.authors.as_ref(), |i, authors| {
            check::max_items(i, authors.len(), 1000);
            check::each(i, authors, |i, a| check::len_between(i, a, 1, 512));
        });
    }
}

/// What a diff compares (TS `diffSpecParam`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum DiffSpecParam {
    /// Index to worktree.
    Worktree {},
    /// HEAD to index.
    Index {},
    /// HEAD to worktree.
    Head {},
    /// A commit against a parent (the first by default).
    Commit {
        /// The commit.
        oid: String,
        /// An object id, `first` or `all`.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::wire::present"
        )]
        parent: Option<String>,
    },
    /// Two revisions.
    Range {
        /// From.
        from: String,
        /// To.
        to: String,
    },
    /// A stash entry.
    Stash {
        /// `stash@{index}`.
        index: u32,
    },
    /// A commit against the worktree.
    CommitVsWorktree {
        /// The commit.
        oid: String,
    },
}

impl Validate for DiffSpecParam {
    fn validate(&self, issues: &mut Issues) {
        match self {
            Self::Worktree {} | Self::Index {} | Self::Head {} | Self::Stash { .. } => {}
            Self::Commit { oid, parent } => {
                issues.field("oid", |i| check::oid(i, oid));
                check::optional(issues, "parent", parent.as_ref(), |i, p| {
                    if p != "first" && p != "all" {
                        // z.union([oidParam, 'first', 'all']).
                        i.check(
                            gitaverse_domain::Oid::parse(p).is_ok(),
                            IssueCode::InvalidUnion,
                            "Invalid input",
                        );
                    }
                });
            }
            Self::Range { from, to } => {
                issues.field("from", |i| check::revspec(i, from));
                issues.field("to", |i| check::revspec(i, to));
            }
            Self::CommitVsWorktree { oid } => {
                issues.field("oid", |i| check::oid(i, oid));
            }
        }
    }
}

/// Diff options (TS `diffOptionsParam`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiffOptionsParam {
    /// Whitespace handling.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub ignore_whitespace: Option<IgnoreWhitespace>,
    /// Context lines (0 to 10 000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub context: Option<u32>,
    /// Detect renames.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub renames: Option<bool>,
    /// Detect copies.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub copies: Option<bool>,
    /// Rename detection limit (0 to 1 000 000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub rename_limit: Option<u32>,
    /// Diff algorithm.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub algorithm: Option<DiffAlgorithm>,
    /// Byte cap (positive).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub max_bytes: Option<u64>,
}

fn validate_diff_options(
    issues: &mut Issues,
    context: Option<u32>,
    rename_limit: Option<u32>,
    max_bytes: Option<u64>,
) {
    check::optional(issues, "context", context.as_ref(), |i, &c| {
        check::at_most(i, c, 10_000);
    });
    check::optional(issues, "renameLimit", rename_limit.as_ref(), |i, &r| {
        check::at_most(i, r, 1_000_000);
    });
    check::optional(issues, "maxBytes", max_bytes.as_ref(), |i, &m| {
        check::positive(i, m);
    });
}

impl Validate for DiffOptionsParam {
    fn validate(&self, issues: &mut Issues) {
        validate_diff_options(issues, self.context, self.rename_limit, self.max_bytes);
    }
}

impl DiffOptionsParam {
    /// The options as the domain takes them.
    pub fn to_domain(&self) -> gitaverse_domain::DiffOptions {
        gitaverse_domain::DiffOptions {
            ignore_whitespace: self.ignore_whitespace,
            context: self.context,
            renames: self.renames,
            copies: self.copies,
            rename_limit: self.rename_limit,
            algorithm: self.algorithm,
            max_bytes: self.max_bytes,
        }
    }
}

/// Options of `diff.file` (TS `diffOptionsParam.extend({ intraline }).strict()`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiffFileOptionsParam {
    /// Whitespace handling.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub ignore_whitespace: Option<IgnoreWhitespace>,
    /// Context lines (0 to 10 000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub context: Option<u32>,
    /// Detect renames.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub renames: Option<bool>,
    /// Detect copies.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub copies: Option<bool>,
    /// Rename detection limit (0 to 1 000 000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub rename_limit: Option<u32>,
    /// Diff algorithm.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub algorithm: Option<DiffAlgorithm>,
    /// Byte cap (positive).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub max_bytes: Option<u64>,
    /// Compute word-level changes (default true).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub intraline: Option<bool>,
}

impl Validate for DiffFileOptionsParam {
    fn validate(&self, issues: &mut Issues) {
        validate_diff_options(issues, self.context, self.rename_limit, self.max_bytes);
    }
}

impl DiffFileOptionsParam {
    /// The diff options without `intraline`.
    pub fn diff(&self) -> DiffOptionsParam {
        DiffOptionsParam {
            ignore_whitespace: self.ignore_whitespace,
            context: self.context,
            renames: self.renames,
            copies: self.copies,
            rename_limit: self.rename_limit,
            algorithm: self.algorithm,
            max_bytes: self.max_bytes,
        }
    }
}

/// A pathspec of a commit query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PathspecParam {
    /// The path (1 to 4096 characters, no NUL).
    pub path: String,
    /// Pathspec magic.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub magic: Option<PathspecMagic>,
}

impl Validate for PathspecParam {
    fn validate(&self, issues: &mut Issues) {
        issues.field("path", |i| {
            check::len_between(i, &self.path, 1, 4096);
            check::refine(i, !self.path.contains('\0'), "NUL in pathspec");
        });
    }
}

/// A content search of a commit query.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PickaxeParam {
    /// The text (at most 4096 characters).
    pub text: String,
    /// `-G` (regex) instead of `-S`.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub regex: Option<bool>,
}

/// The revisions of a commit query: a list, or every ref (TS `z.union([..., z.literal('all')])`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RefsParam {
    /// These revisions (at most 1000).
    Revs(Vec<String>),
    /// Every ref.
    All,
}

impl Serialize for RefsParam {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Revs(revs) => revs.serialize(serializer),
            Self::All => serializer.serialize_str("all"),
        }
    }
}

impl<'de> Deserialize<'de> for RefsParam {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct RefsVisitor;
        impl<'de> Visitor<'de> for RefsVisitor {
            type Value = RefsParam;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a list of revisions or \"all\"")
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<RefsParam, E> {
                if v == "all" {
                    Ok(RefsParam::All)
                } else {
                    Err(E::invalid_value(de::Unexpected::Str(v), &self))
                }
            }
            fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<RefsParam, A::Error> {
                let mut revs = Vec::new();
                while let Some(r) = seq.next_element::<String>()? {
                    revs.push(r);
                }
                Ok(RefsParam::Revs(revs))
            }
        }
        deserializer.deserialize_any(RefsVisitor)
    }
}

/// A commit search (TS `commitQueryParam`, Specification); paging is the method's `cursor` and
/// `limit`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommitQueryParam {
    /// Text to find (at most 4096 characters).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub text: Option<String>,
    /// Where to look for `text` (at most 3).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub text_in: Option<Vec<CommitTextField>>,
    /// Content search.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub pickaxe: Option<PickaxeParam>,
    /// `text` is a regex.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub grep_regex: Option<bool>,
    /// Authors (1 to 512 characters each, at most 100).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub authors: Option<Vec<String>>,
    /// Paths (at most 1000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub paths: Option<Vec<PathspecParam>>,
    /// Unix seconds.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub since: Option<i64>,
    /// Unix seconds.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub until: Option<i64>,
    /// Revisions to walk.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub refs: Option<RefsParam>,
    /// Object id prefix (at most 64 characters).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub sha_prefix: Option<String>,
}

impl Validate for CommitQueryParam {
    fn validate(&self, issues: &mut Issues) {
        check::optional(issues, "text", self.text.as_ref(), |i, t| {
            check::max_len(i, t, 4096);
        });
        check::optional(issues, "textIn", self.text_in.as_ref(), |i, t| {
            check::max_items(i, t.len(), 3);
        });
        check::optional(issues, "pickaxe", self.pickaxe.as_ref(), |i, p| {
            i.field("text", |i| check::max_len(i, &p.text, 4096));
        });
        check::optional(issues, "authors", self.authors.as_ref(), |i, a| {
            check::max_items(i, a.len(), 100);
            check::each(i, a, |i, a| check::len_between(i, a, 1, 512));
        });
        check::optional(issues, "paths", self.paths.as_ref(), |i, p| {
            check::max_items(i, p.len(), 1000);
            p.validate(i);
        });
        if let Some(RefsParam::Revs(revs)) = &self.refs {
            issues.field("refs", |i| {
                check::max_items(i, revs.len(), 1000);
                check::each(i, revs, |i, r| check::revspec(i, r));
            });
        }
        check::optional(issues, "shaPrefix", self.sha_prefix.as_ref(), |i, s| {
            check::max_len(i, s, 64);
        });
    }
}

/// An identity given by a client (TS `identityParam.strict()`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IdentityParam {
    /// Name (at most 1024 characters).
    pub name: String,
    /// E-mail (at most 1024 characters).
    pub email: String,
}

impl Validate for IdentityParam {
    fn validate(&self, issues: &mut Issues) {
        issues.field("name", |i| check::max_len(i, &self.name, 1024));
        issues.field("email", |i| check::max_len(i, &self.email, 1024));
    }
}

// --- app and repositories ---------------------------------------------------------------------

/// Parameters of methods that only name a repository (`refs.list`, `status.get`,
/// `repos.close`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepoIdParams {
    /// The repository.
    pub repo_id: String,
}

impl Validate for RepoIdParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
    }
}

/// `repos.close` parameters.
pub type ReposCloseParams = RepoIdParams;
/// `refs.list` parameters.
pub type RefsListParams = RepoIdParams;
/// `status.get` parameters.
pub type StatusGetParams = RepoIdParams;
/// `repos.check` parameters.
pub type ReposCheckParams = RepoIdParams;

/// `repos.open` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReposOpenParams {
    /// A path inside the repository (1 to 4096 characters).
    pub path: String,
    /// Initial visibility (default visible).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub visibility: Option<SessionVisibility>,
}

impl Validate for ReposOpenParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("path", |i| check::path_string(i, &self.path));
    }
}

// --- graph ------------------------------------------------------------------------------------

/// Lane layout options of `graph.open`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LayoutParam {
    /// Close gaps after every row.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub compact: Option<bool>,
    /// Reserve column 0 for the first-parent chain of this commit.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub pinned_branch_tip: Option<String>,
    /// Columns before the overflow column (1 to 65535).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub max_lanes: Option<u32>,
}

impl Validate for LayoutParam {
    fn validate(&self, issues: &mut Issues) {
        check::optional(
            issues,
            "pinnedBranchTip",
            self.pinned_branch_tip.as_ref(),
            |i, t| {
                check::oid(i, t);
            },
        );
        check::optional(issues, "maxLanes", self.max_lanes.as_ref(), |i, &m| {
            check::between(i, m, 1, 0xffff);
        });
    }
}

/// `graph.open` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GraphOpenParams {
    /// The repository.
    pub repo_id: String,
    /// Commits of the first page (1 to 10 000 000; default 2000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub initial_limit: Option<u32>,
    /// What the graph shows.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub filters: Option<GraphFiltersParam>,
    /// Walk order (default `auto`).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub order: Option<GraphOpenOrder>,
    /// Lane layout.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub layout: Option<LayoutParam>,
}

impl Validate for GraphOpenParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        check::optional(
            issues,
            "initialLimit",
            self.initial_limit.as_ref(),
            |i, &n| {
                check::between(i, n, 1, 10_000_000);
            },
        );
        check::optional(issues, "filters", self.filters.as_ref(), |i, f| {
            f.validate(i);
        });
        check::optional(issues, "layout", self.layout.as_ref(), |i, l| l.validate(i));
    }
}

/// `graph.rows` parameters: view rows `[from, to)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphRowsParams {
    /// The handle.
    pub handle: String,
    /// First row.
    pub from: u64,
    /// End row (exclusive), at most 1000 rows after `from`.
    pub to: u64,
}

impl Validate for GraphRowsParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("handle", |i| check::graph_handle(i, &self.handle));
        issues.field("to", |i| {
            if self.to < self.from {
                i.add(IssueCode::Custom, "to must not be below from");
            } else if self.to - self.from > u64::from(MAX_WINDOW_ROWS_LIMIT) {
                i.add(
                    IssueCode::Custom,
                    format!("at most {MAX_WINDOW_ROWS_LIMIT} rows per window"),
                );
            }
        });
    }
}

/// How many commits `graph.loadMore` loads (TS `z.union([int 1..10 000 000, 'all'])`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoadCountParam {
    /// This many.
    Count(u64),
    /// The rest of the history.
    All,
}

impl Serialize for LoadCountParam {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Count(n) => serializer.serialize_u64(*n),
            Self::All => serializer.serialize_str("all"),
        }
    }
}

impl<'de> Deserialize<'de> for LoadCountParam {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct CountVisitor;
        impl Visitor<'_> for CountVisitor {
            type Value = LoadCountParam;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("a positive integer or \"all\"")
            }
            fn visit_u64<E: de::Error>(self, v: u64) -> Result<LoadCountParam, E> {
                Ok(LoadCountParam::Count(v))
            }
            fn visit_i64<E: de::Error>(self, v: i64) -> Result<LoadCountParam, E> {
                u64::try_from(v)
                    .map(LoadCountParam::Count)
                    .map_err(|_| E::invalid_value(de::Unexpected::Signed(v), &self))
            }
            fn visit_f64<E: de::Error>(self, v: f64) -> Result<LoadCountParam, E> {
                Err(E::invalid_type(de::Unexpected::Float(v), &self))
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<LoadCountParam, E> {
                if v == "all" {
                    Ok(LoadCountParam::All)
                } else {
                    Err(E::invalid_value(de::Unexpected::Str(v), &self))
                }
            }
        }
        deserializer.deserialize_any(CountVisitor)
    }
}

/// `graph.loadMore` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphLoadMoreParams {
    /// The handle.
    pub handle: String,
    /// How many commits.
    pub count: LoadCountParam,
}

impl Validate for GraphLoadMoreParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("handle", |i| check::graph_handle(i, &self.handle));
        if let LoadCountParam::Count(n) = self.count {
            issues.field("count", |i| check::between(i, n, 1, 10_000_000));
        }
    }
}

/// `graph.setFilters` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphSetFiltersParams {
    /// The handle.
    pub handle: String,
    /// The new filters.
    pub filters: GraphFiltersParam,
}

impl Validate for GraphSetFiltersParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("handle", |i| check::graph_handle(i, &self.handle));
        issues.nested("filters", &self.filters);
    }
}

/// `graph.close` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GraphCloseParams {
    /// The handle.
    pub handle: String,
}

impl Validate for GraphCloseParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("handle", |i| check::graph_handle(i, &self.handle));
    }
}

// --- refs, diffs, commits, history, blobs, config, avatars ------------------------------------

/// `refs.enrich` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RefsEnrichParams {
    /// The repository.
    pub repo_id: String,
    /// Refs on screen (at most 1000).
    pub refs: Vec<String>,
}

impl Validate for RefsEnrichParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("refs", |i| {
            check::max_items(i, self.refs.len(), 1000);
            check::each(i, &self.refs, |i, r| check::ref_name(i, r));
        });
    }
}

/// `diff.summary` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiffSummaryParams {
    /// The repository.
    pub repo_id: String,
    /// What to compare.
    pub spec: DiffSpecParam,
    /// Options.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub options: Option<DiffOptionsParam>,
}

impl Validate for DiffSummaryParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.nested("spec", &self.spec);
        check::optional(issues, "options", self.options.as_ref(), |i, o| {
            o.validate(i);
        });
    }
}

/// `diff.file` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiffFileParams {
    /// The repository.
    pub repo_id: String,
    /// What to compare.
    pub spec: DiffSpecParam,
    /// The file.
    pub path: String,
    /// Options.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub options: Option<DiffFileOptionsParam>,
}

impl Validate for DiffFileParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.nested("spec", &self.spec);
        issues.field("path", |i| check::repo_relative_path(i, &self.path));
        check::optional(issues, "options", self.options.as_ref(), |i, o| {
            o.validate(i);
        });
    }
}

/// `diff.combinedSummary` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DiffCombinedSummaryParams {
    /// The repository.
    pub repo_id: String,
    /// Selected commits (at most 10 000).
    pub oids: Vec<String>,
    /// Include the uncommitted changes.
    pub include_wip: bool,
    /// Options.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub options: Option<DiffOptionsParam>,
}

impl Validate for DiffCombinedSummaryParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("oids", |i| {
            check::max_items(i, self.oids.len(), 10_000);
            check::each(i, &self.oids, |i, o| check::oid(i, o));
        });
        check::optional(issues, "options", self.options.as_ref(), |i, o| {
            o.validate(i);
        });
    }
}

/// `commit.details` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommitDetailsParams {
    /// The repository.
    pub repo_id: String,
    /// The commit.
    pub oid: String,
}

impl Validate for CommitDetailsParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("oid", |i| check::oid(i, &self.oid));
    }
}

fn validate_page(issues: &mut Issues, cursor: Option<&String>, limit: Option<&u32>) {
    check::optional(issues, "cursor", cursor, |i, c| check::cursor(i, c));
    check::optional(issues, "limit", limit, |i, &l| {
        check::between(i, l, 1, 1000);
    });
}

/// `commits.search` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CommitsSearchParams {
    /// The repository.
    pub repo_id: String,
    /// The query.
    pub query: CommitQueryParam,
    /// Cursor of the page.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub cursor: Option<String>,
    /// Page size (1 to 1000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub limit: Option<u32>,
}

impl Validate for CommitsSearchParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.nested("query", &self.query);
        validate_page(issues, self.cursor.as_ref(), self.limit.as_ref());
    }
}

/// `history.file` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistoryFileParams {
    /// The repository.
    pub repo_id: String,
    /// The file.
    pub path: String,
    /// Cursor of the page.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub cursor: Option<String>,
    /// Page size (1 to 1000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub limit: Option<u32>,
}

impl Validate for HistoryFileParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("path", |i| check::repo_relative_path(i, &self.path));
        validate_page(issues, self.cursor.as_ref(), self.limit.as_ref());
    }
}

/// `blob.read` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BlobReadParams {
    /// The repository.
    pub repo_id: String,
    /// The revision.
    pub rev: String,
    /// The file.
    pub path: String,
    /// Byte cap (1 to 1 GiB; default 8 MiB).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub max_bytes: Option<u64>,
}

impl Validate for BlobReadParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("rev", |i| check::revspec(i, &self.rev));
        issues.field("path", |i| check::repo_relative_path(i, &self.path));
        check::optional(issues, "maxBytes", self.max_bytes.as_ref(), |i, &m| {
            check::positive(i, m);
            check::at_most(i, m, 1024 * 1024 * 1024);
        });
    }
}

/// `blob.info` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct BlobInfoParams {
    /// The repository.
    pub repo_id: String,
    /// The revision.
    pub rev: String,
    /// The file.
    pub path: String,
}

impl Validate for BlobInfoParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("repoId", |i| check::repo_id(i, &self.repo_id));
        issues.field("rev", |i| check::revspec(i, &self.rev));
        issues.field("path", |i| check::repo_relative_path(i, &self.path));
    }
}

/// `config.list` parameters.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ConfigListParams {
    /// The repository; without it the global and system scopes.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub repo_id: Option<String>,
}

impl Validate for ConfigListParams {
    fn validate(&self, issues: &mut Issues) {
        check::optional(issues, "repoId", self.repo_id.as_ref(), |i, r| {
            check::repo_id(i, r);
        });
    }
}

/// `avatars.resolve` parameters.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AvatarsResolveParams {
    /// The people (at most 500).
    pub identities: Vec<IdentityParam>,
}

impl Validate for AvatarsResolveParams {
    fn validate(&self, issues: &mut Issues) {
        issues.field("identities", |i| {
            check::max_items(i, self.identities.len(), 500);
            self.identities.validate(i);
        });
    }
}

// --- app state --------------------------------------------------------------------------------

/// `appstate.get` parameters (TS discriminated union on `key`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "key",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum AppstateGetParams {
    /// Recently opened repositories.
    Recents {},
    /// Favourite repositories.
    Favourites {},
    /// Open tabs.
    Tabs {},
    /// The UI state of one repository.
    RepoUi {
        /// The repository key (its path).
        repo_key: String,
    },
    /// The window's bounds and layout (Rust addition, F-020).
    Window {},
    /// The release notes the user has seen (Rust addition, F-148 "What's new").
    WhatsNew {},
}

impl Validate for AppstateGetParams {
    fn validate(&self, issues: &mut Issues) {
        if let Self::RepoUi { repo_key } = self {
            issues.field("repoKey", |i| check::path_string(i, repo_key));
        }
    }
}

/// An operation on the recents list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RecentsOp {
    /// Add or move to the top (with an optional alias).
    Touch,
    /// Remove.
    Remove,
    /// Mark the folder as missing.
    MarkMissing,
}

/// An operation on the favourites list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FavouritesOp {
    /// Add.
    Add,
    /// Remove.
    Remove,
}

/// The one operation on the tabs list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TabsOp {
    /// Replace the tabs.
    Set,
}

/// The one operation on the window state (Rust addition).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WindowOp {
    /// Replace the bounds and the layout.
    Set,
}

/// The one operation on the "What's new" record (Rust addition).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WhatsNewOp {
    /// Replace the record.
    Record,
}

/// The one operation on a repository's UI state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RepoUiOp {
    /// Merge a patch.
    Update,
}

/// A patch of a repository's UI state (TS `repoUiPatchParam`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepoUiPatchParam {
    /// Column layout (at most 32).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub graph_columns: Option<Vec<GraphColumn>>,
    /// Hidden refs (1 to 1024 characters each, at most 10 000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub hidden_refs: Option<Vec<String>>,
    /// Soloed refs (1 to 1024 characters each, at most 10 000).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub soloed_refs: Option<Vec<String>>,
    /// Graph filters.
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub filters: Option<GraphFiltersParam>,
    /// Initial commits in the graph (the service checks the range).
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "crate::wire::present"
    )]
    pub initial_commit_limit: Option<u32>,
}

impl Validate for RepoUiPatchParam {
    fn validate(&self, issues: &mut Issues) {
        check::optional(
            issues,
            "graphColumns",
            self.graph_columns.as_ref(),
            |i, c| {
                check::max_items(i, c.len(), 32);
                check::each(i, c, |i, column| {
                    check::optional(i, "width", column.width.as_ref(), |i, &w| {
                        check::between(i, w, 16, 4000);
                    });
                });
            },
        );
        for (name, refs) in [
            ("hiddenRefs", &self.hidden_refs),
            ("soloedRefs", &self.soloed_refs),
        ] {
            check::optional(issues, name, refs.as_ref(), |i, refs| {
                check::max_items(i, refs.len(), 10_000);
                check::each(i, refs, |i, r| check::len_between(i, r, 1, 1024));
            });
        }
        check::optional(issues, "filters", self.filters.as_ref(), |i, f| {
            f.validate(i);
        });
    }
}

/// `appstate.set` parameters (TS `z.union` of five strict objects, discriminated by `key`
/// and `op`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(
    tag = "key",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum AppstateSetParams {
    /// `recents`: touch (with an optional alias), remove or mark missing.
    Recents {
        /// The operation.
        op: RecentsOp,
        /// The repository path.
        path: String,
        /// Display alias (only with `touch`; 1 to 256 characters).
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::wire::present"
        )]
        alias: Option<String>,
    },
    /// `favourites`: add or remove.
    Favourites {
        /// The operation.
        op: FavouritesOp,
        /// The repository path.
        path: String,
    },
    /// `tabs`: replace the open tabs.
    Tabs {
        /// The operation (`set`).
        op: TabsOp,
        /// The tabs (at most 100), in display order when `active` is given.
        tabs: Vec<OpenTab>,
        /// The active tab, an index into `tabs` (Rust addition). Without it the tabs are sorted
        /// by `order` and no tab is active.
        #[serde(
            default,
            skip_serializing_if = "Option::is_none",
            deserialize_with = "crate::wire::present"
        )]
        active: Option<u64>,
    },
    /// `window`: replace the window's bounds and layout (Rust addition, F-020).
    Window {
        /// The operation (`set`).
        op: WindowOp,
        /// Where the window is; `None` keeps no bounds.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        geometry: Option<WindowGeometry>,
        /// The layout.
        layout: WindowLayout,
    },
    /// `whatsNew`: record the release notes the user has seen (Rust addition, F-148).
    WhatsNew {
        /// The operation (`record`).
        op: WhatsNewOp,
        /// What was seen.
        value: WhatsNewSeen,
    },
    /// `repoUi`: merge a patch into a repository's UI state.
    RepoUi {
        /// The operation (`update`).
        op: RepoUiOp,
        /// The repository key (its path).
        repo_key: String,
        /// The patch.
        patch: RepoUiPatchParam,
    },
}

impl Validate for AppstateSetParams {
    fn validate(&self, issues: &mut Issues) {
        match self {
            Self::Recents { op, path, alias } => {
                issues.field("path", |i| check::path_string(i, path));
                if let Some(alias) = alias {
                    if *op == RecentsOp::Touch {
                        issues.field("alias", |i| check::len_between(i, alias, 1, 256));
                    } else {
                        // Only the `touch` member of the TS union declares `alias`.
                        issues.add(
                            IssueCode::UnrecognizedKeys,
                            "Unrecognized key(s) in object: 'alias'",
                        );
                    }
                }
            }
            Self::Favourites { path, .. } => {
                issues.field("path", |i| check::path_string(i, path));
            }
            Self::Tabs { tabs, active, .. } => {
                issues.field("tabs", |i| {
                    check::max_items(i, tabs.len(), 100);
                    check::each(i, tabs, |i, tab| {
                        i.field("repoPath", |i| match tab.kind {
                            OpenTabKind::Repo | OpenTabKind::Folder => {
                                check::path_string(i, &tab.repo_path);
                            }
                            // An empty path is the demo's sketchbook.
                            OpenTabKind::Imagination => {
                                if !tab.repo_path.is_empty() {
                                    check::path_string(i, &tab.repo_path);
                                }
                            }
                            OpenTabKind::Start | OpenTabKind::Demo => {
                                i.check(
                                    tab.repo_path.is_empty(),
                                    IssueCode::Custom,
                                    "A start or demo tab has no path",
                                );
                            }
                        });
                        check::optional(i, "alias", tab.alias.as_ref(), |i, a| {
                            check::len_between(i, a, 1, 256);
                        });
                        check::optional(i, "worktreeGroup", tab.worktree_group.as_ref(), |i, g| {
                            check::path_string(i, g);
                        });
                    });
                });
                if let Some(active) = active {
                    let len = u64::try_from(tabs.len()).unwrap_or(u64::MAX);
                    issues.field("active", |i| {
                        i.check(
                            *active < len,
                            IssueCode::TooBig,
                            "The active tab must be one of the tabs",
                        );
                    });
                }
            }
            Self::Window {
                geometry, layout, ..
            } => {
                check::optional(issues, "geometry", geometry.as_ref(), |i, g| {
                    i.field("width", |i| check::between(i, g.width, 200, 100_000));
                    i.field("height", |i| check::between(i, g.height, 200, 100_000));
                    check::optional(i, "display", g.display.as_ref(), |i, d| {
                        check::len_between(i, d, 1, 64);
                    });
                });
                issues.field("layout", |i| {
                    i.field("graphZoomMilli", |i| {
                        check::between(i, layout.graph_zoom_milli, 100, 10_000);
                    });
                    for (name, size) in [
                        ("leftWidth", layout.left_width),
                        ("rightWidth", layout.right_width),
                        ("bottomHeight", layout.bottom_height),
                    ] {
                        check::optional(i, name, size.as_ref(), |i, size| {
                            check::between(i, *size, PANEL_SIZE_MIN, PANEL_SIZE_MAX);
                        });
                    }
                    i.field("sections", |i| {
                        check::max_items(i, layout.sections.len(), 64);
                        check::each(i, &layout.sections, |i, s| {
                            i.field("name", |i| check::len_between(i, &s.name, 1, 256));
                        });
                    });
                });
            }
            Self::WhatsNew { value, .. } => {
                issues.field("value", |i| whats_new_seen(i, value));
            }
            Self::RepoUi {
                repo_key, patch, ..
            } => {
                issues.field("repoKey", |i| check::path_string(i, repo_key));
                issues.nested("patch", patch);
            }
        }
    }
}

/// 16 lowercase hex digits: a release-note hash.
fn hash_hex(issues: &mut Issues, s: &str) {
    check::refine(
        issues,
        s.len() == 16
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "Expected 16 lowercase hex digits",
    );
}

fn whats_new_seen(issues: &mut Issues, seen: &WhatsNewSeen) {
    issues.field("build", |i| check::len_between(i, &seen.build, 1, 256));
    issues.field("entries", |i| {
        check::max_items(i, seen.entries.len(), 5000);
        check::each(i, &seen.entries, |i, e| {
            i.field("id", |i| hash_hex(i, &e.id));
            i.field("content", |i| hash_hex(i, &e.content));
        });
    });
    issues.field("lastShown", |i| {
        check::max_items(i, seen.last_shown.len(), 5000);
        check::each(i, &seen.last_shown, |i, id| hash_hex(i, id));
    });
}
