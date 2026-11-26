//! Specifications passed to the read ports (Specification pattern): plain immutable data that an
//! engine translates into git arguments. Engines validate them and return `InvalidArgument`
//! rather than guessing. Port of `packages/ports/src/git/queries.ts`.

use std::fmt;

use gitaverse_domain::{Oid, Revspec, UntrackedMode};
use gitaverse_graph::GraphOrder;
use serde::de::{self, Deserializer, Visitor};
use serde::{Deserialize, Serialize, Serializer};

/// Pathspec magic (`:(literal)`, `:(glob)`, `:(exclude)`, `:(top)`, `:(icase)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PathspecMagic {
    /// `:(literal)`: no wildcard matching.
    Literal,
    /// `:(glob)`: shell glob with `**`.
    Glob,
    /// `:(exclude)`: removes matches of other pathspecs.
    Exclude,
    /// `:(top)`: relative to the worktree root, whatever the current directory.
    Top,
    /// `:(icase)`: case-insensitive.
    Icase,
}

/// A pathspec. Without `magic` it is matched literally (engines pass `--literal-pathspecs` or
/// `:(literal)`), so user paths never act as patterns. Engines always place pathspecs after
/// `--`, so a `path` starting with `-` is data, not an option.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pathspec {
    /// Relative to the worktree root, forward slashes, non-empty (`.` selects everything).
    pub path: String,
    /// Magic applied to `path`; `None` matches literally.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub magic: Option<PathspecMagic>,
}

impl Pathspec {
    /// A literal pathspec (no magic).
    pub fn new(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            magic: None,
        }
    }

    /// A pathspec with `magic`.
    pub fn with_magic(path: impl Into<String>, magic: PathspecMagic) -> Self {
        Self {
            path: path.into(),
            magic: Some(magic),
        }
    }
}

/// Which commits a graph stream yields (`git log` revision walk).
///
/// Absent TypeScript arrays (`paths`, `authors`) are empty vectors here, and an absent
/// `firstParent` is `false`: both mean the same thing to every engine. The default walks nothing
/// in topological order.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphQuery {
    /// Tips to walk from (empty: nothing).
    pub include: Vec<Revspec>,
    /// Commits whose ancestors are excluded (`^rev`).
    pub exclude: Vec<Revspec>,
    /// Walk order.
    pub order: GraphOrder,
    /// At most this many commits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Skip this many commits first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip: Option<u32>,
    /// Restrict to commits touching these paths (empty: no restriction).
    #[serde(default)]
    pub paths: Vec<Pathspec>,
    /// Follow first parents only (`--first-parent`).
    #[serde(default)]
    pub first_parent: bool,
    /// Unix seconds, inclusive (`--since`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
    /// Unix seconds, inclusive (`--until`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<i64>,
    /// Author patterns (`--author`, any of them matches; empty: any author).
    #[serde(default)]
    pub authors: Vec<String>,
}

impl Default for GraphQuery {
    fn default() -> Self {
        Self {
            include: Vec::new(),
            exclude: Vec::new(),
            order: GraphOrder::Topo,
            limit: None,
            skip: None,
            paths: Vec::new(),
            first_parent: false,
            since: None,
            until: None,
            authors: Vec::new(),
        }
    }
}

impl From<gitaverse_graph::GraphQuery> for GraphQuery {
    /// Widens the graph crate's query (what `resolve_graph_query` returns) to the port query:
    /// every value of the narrower type is a valid port query (TypeScript checks this
    /// structurally).
    fn from(q: gitaverse_graph::GraphQuery) -> Self {
        Self {
            include: q.include,
            exclude: q.exclude,
            order: q.order,
            limit: q.limit,
            first_parent: q.first_parent,
            authors: q.authors,
            ..Self::default()
        }
    }
}

/// Which commit fields a text search looks in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CommitTextField {
    /// The commit message (`--grep`).
    Message,
    /// The author identity (`--author`).
    Author,
    /// The committer identity (`--committer`).
    Committer,
}

/// Content search of a [`CommitQuery`]: `-S<text>`, or `-G<text>` when `regex`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pickaxe {
    /// Text (or regular expression) to look for in added or removed lines.
    pub text: String,
    /// `-G` (regular expression) instead of `-S` (occurrence count).
    #[serde(default)]
    pub regex: bool,
}

/// Where a [`CommitQuery`] searches: listed revisions, or every ref (`--all`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommitRefs {
    /// These revisions.
    Revs(Vec<Revspec>),
    /// Every ref (`--all`) but Gitaverse's own, notes and `git maintenance` prefetch refs.
    All,
}

impl Serialize for CommitRefs {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Revs(revs) => revs.serialize(serializer),
            Self::All => serializer.serialize_str("all"),
        }
    }
}

impl<'de> Deserialize<'de> for CommitRefs {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Raw {
            Revs(Vec<Revspec>),
            Word(String),
        }
        match Raw::deserialize(deserializer)? {
            Raw::Revs(revs) => Ok(Self::Revs(revs)),
            Raw::Word(word) if word == "all" => Ok(Self::All),
            Raw::Word(word) => Err(de::Error::invalid_value(
                de::Unexpected::Str(&word),
                &"an array of revisions or \"all\"",
            )),
        }
    }
}

/// A commit search (`git log`/`rev-list` with `--grep`, `--author`, `-S`, `-G`, paths, dates).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitQuery {
    /// Text to find; fixed string unless `grep_regex`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Fields `text` is matched against (`None`: the message).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text_in: Option<Vec<CommitTextField>>,
    /// Content search: `-S<text>`, or `-G<text>` when `regex`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pickaxe: Option<Pickaxe>,
    /// Treat `text` as an extended regular expression.
    #[serde(default)]
    pub grep_regex: bool,
    /// Author patterns (empty: any author).
    #[serde(default)]
    pub authors: Vec<String>,
    /// Restrict to commits touching these paths (empty: no restriction).
    #[serde(default)]
    pub paths: Vec<Pathspec>,
    /// Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
    /// Unix seconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until: Option<i64>,
    /// Where to search (`None`: HEAD).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refs: Option<CommitRefs>,
    /// At most this many commits.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Skip this many commits first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip: Option<u32>,
    /// Hexadecimal prefix of an object id (matched against commit ids).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha_prefix: Option<String>,
}

/// The parent a [`DiffSpec::Commit`] compares against.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DiffParent {
    /// This parent.
    Oid(Oid),
    /// The first parent (the default).
    First,
    /// Every parent: a combined diff for merges.
    All,
}

impl Serialize for DiffParent {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Oid(oid) => oid.serialize(serializer),
            Self::First => serializer.serialize_str("first"),
            Self::All => serializer.serialize_str("all"),
        }
    }
}

impl<'de> Deserialize<'de> for DiffParent {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ParentVisitor;
        impl Visitor<'_> for ParentVisitor {
            type Value = DiffParent;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object id, \"first\" or \"all\"")
            }

            fn visit_str<E: de::Error>(self, v: &str) -> Result<DiffParent, E> {
                match v {
                    "first" => Ok(DiffParent::First),
                    "all" => Ok(DiffParent::All),
                    _ => Oid::parse(v)
                        .map(DiffParent::Oid)
                        .map_err(|_| E::invalid_value(de::Unexpected::Str(v), &self)),
                }
            }
        }
        deserializer.deserialize_str(ParentVisitor)
    }
}

/// What a diff compares.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum DiffSpec {
    /// Index → worktree (unstaged changes).
    Worktree,
    /// HEAD → index (staged changes).
    Index,
    /// HEAD → worktree.
    Head,
    /// A commit against its first parent (default), a given parent, or every parent.
    Commit {
        /// The commit.
        oid: Oid,
        /// The parent side (`None`: the first parent).
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent: Option<DiffParent>,
    },
    /// `from` → `to`.
    Range {
        /// Old side.
        from: Revspec,
        /// New side.
        to: Revspec,
    },
    /// A stash entry against its base.
    Stash {
        /// `stash@{index}`.
        index: u32,
    },
    /// A commit → the worktree.
    #[serde(rename = "commitVsWorktree")]
    CommitVsWorktree {
        /// The commit.
        oid: Oid,
    },
}

/// The `kind` of a [`DiffSpec`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiffSpecKind {
    /// [`DiffSpec::Worktree`].
    Worktree,
    /// [`DiffSpec::Index`].
    Index,
    /// [`DiffSpec::Head`].
    Head,
    /// [`DiffSpec::Commit`].
    Commit,
    /// [`DiffSpec::Range`].
    Range,
    /// [`DiffSpec::Stash`].
    Stash,
    /// [`DiffSpec::CommitVsWorktree`].
    CommitVsWorktree,
}

impl DiffSpecKind {
    /// Every kind, in declaration order.
    pub const ALL: [Self; 7] = [
        Self::Worktree,
        Self::Index,
        Self::Head,
        Self::Commit,
        Self::Range,
        Self::Stash,
        Self::CommitVsWorktree,
    ];

    /// The TypeScript `kind` string.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Worktree => "worktree",
            Self::Index => "index",
            Self::Head => "head",
            Self::Commit => "commit",
            Self::Range => "range",
            Self::Stash => "stash",
            Self::CommitVsWorktree => "commitVsWorktree",
        }
    }
}

impl DiffSpec {
    /// The kind of this specification.
    pub fn kind(&self) -> DiffSpecKind {
        match self {
            Self::Worktree => DiffSpecKind::Worktree,
            Self::Index => DiffSpecKind::Index,
            Self::Head => DiffSpecKind::Head,
            Self::Commit { .. } => DiffSpecKind::Commit,
            Self::Range { .. } => DiffSpecKind::Range,
            Self::Stash { .. } => DiffSpecKind::Stash,
            Self::CommitVsWorktree { .. } => DiffSpecKind::CommitVsWorktree,
        }
    }
}

/// Options of a file history walk (`git log --follow --name-status -- <path>`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileHistoryOptions {
    /// Follow renames (`--follow`).
    pub follow: bool,
    /// At most this many entries.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<u32>,
    /// Skip this many entries first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skip: Option<u32>,
    /// Start from this revision instead of HEAD.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<Revspec>,
}

/// Filter of a status read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatusOptions {
    /// Untracked files mode (`-u`).
    pub untracked: UntrackedMode,
    /// Report ignored files too.
    #[serde(default)]
    pub ignored: bool,
    /// Restrict to these paths (empty: everything).
    #[serde(default)]
    pub paths: Vec<Pathspec>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn oid() -> Oid {
        Oid::parse("0123456789abcdef0123456789abcdef01234567").unwrap()
    }

    #[test]
    fn diff_spec_kind_is_a_closed_set_matching_the_ts_strings() {
        let specs = [
            DiffSpec::Worktree,
            DiffSpec::Index,
            DiffSpec::Head,
            DiffSpec::Commit {
                oid: oid(),
                parent: None,
            },
            DiffSpec::Range {
                from: Revspec::parse("main").unwrap(),
                to: Revspec::parse("HEAD").unwrap(),
            },
            DiffSpec::Stash { index: 0 },
            DiffSpec::CommitVsWorktree { oid: oid() },
        ];
        let kinds: Vec<_> = specs.iter().map(DiffSpec::kind).collect();
        assert_eq!(kinds, DiffSpecKind::ALL);
        for spec in &specs {
            let value = serde_json::to_value(spec).unwrap();
            assert_eq!(value["kind"], spec.kind().as_str());
            let back: DiffSpec = serde_json::from_value(value).unwrap();
            assert_eq!(&back, spec);
        }
    }

    #[test]
    fn diff_parent_serialises_as_an_oid_or_keyword() {
        let spec = DiffSpec::Commit {
            oid: oid(),
            parent: Some(DiffParent::All),
        };
        assert_eq!(
            serde_json::to_value(&spec).unwrap(),
            json!({ "kind": "commit", "oid": oid().as_str(), "parent": "all" })
        );
        for parent in [DiffParent::First, DiffParent::All, DiffParent::Oid(oid())] {
            let value = serde_json::to_value(&parent).unwrap();
            assert_eq!(serde_json::from_value::<DiffParent>(value).unwrap(), parent);
        }
        assert!(serde_json::from_value::<DiffParent>(json!("second")).is_err());
    }

    #[test]
    fn pathspec_magic_is_a_closed_set_matching_the_ts_strings() {
        let names: Vec<_> = [
            PathspecMagic::Literal,
            PathspecMagic::Glob,
            PathspecMagic::Exclude,
            PathspecMagic::Top,
            PathspecMagic::Icase,
        ]
        .iter()
        .map(|m| serde_json::to_value(m).unwrap())
        .collect();
        assert_eq!(
            names,
            [
                json!("literal"),
                json!("glob"),
                json!("exclude"),
                json!("top"),
                json!("icase")
            ]
        );
        assert_eq!(
            serde_json::to_value(Pathspec::new("-x")).unwrap(),
            json!({ "path": "-x" })
        );
        assert_eq!(
            Pathspec::with_magic("*.rs", PathspecMagic::Glob).magic,
            Some(PathspecMagic::Glob)
        );
    }

    #[test]
    fn commit_refs_serialise_as_revisions_or_all() {
        let all = CommitRefs::All;
        assert_eq!(serde_json::to_value(&all).unwrap(), json!("all"));
        let revs = CommitRefs::Revs(vec![Revspec::parse("main").unwrap()]);
        assert_eq!(serde_json::to_value(&revs).unwrap(), json!(["main"]));
        for refs in [all, revs] {
            let value = serde_json::to_value(&refs).unwrap();
            assert_eq!(serde_json::from_value::<CommitRefs>(value).unwrap(), refs);
        }
        assert!(serde_json::from_value::<CommitRefs>(json!("some")).is_err());
    }

    #[test]
    fn a_graph_crate_query_is_a_port_query() {
        let narrow = gitaverse_graph::GraphQuery {
            include: vec![Revspec::from(oid())],
            exclude: vec![Revspec::parse("v1").unwrap()],
            order: GraphOrder::Date,
            limit: Some(50),
            first_parent: true,
            authors: vec!["ada".into()],
        };
        let wide = GraphQuery::from(narrow.clone());
        assert_eq!(wide.include, narrow.include);
        assert_eq!(wide.exclude, narrow.exclude);
        assert_eq!(wide.order, GraphOrder::Date);
        assert_eq!(wide.limit, Some(50));
        assert!(wide.first_parent);
        assert_eq!(wide.authors, ["ada"]);
        assert_eq!(wide.skip, None);
        assert_eq!(wide.paths, Vec::<Pathspec>::new());
        assert_eq!((wide.since, wide.until), (None, None));
        // The shared fields serialise identically.
        let n = serde_json::to_value(&narrow).unwrap();
        let w = serde_json::to_value(&wide).unwrap();
        for key in [
            "include",
            "exclude",
            "order",
            "limit",
            "firstParent",
            "authors",
        ] {
            assert_eq!(n[key], w[key], "{key}");
        }
    }

    #[test]
    fn queries_serialise_with_camel_case_keys() {
        let q = GraphQuery {
            include: vec![Revspec::parse("HEAD").unwrap()],
            first_parent: true,
            ..GraphQuery::default()
        };
        let value = serde_json::to_value(&q).unwrap();
        assert_eq!(value["firstParent"], json!(true));
        assert_eq!(value["order"], json!("topo"));
        assert_eq!(serde_json::from_value::<GraphQuery>(value).unwrap(), q);
        let c = CommitQuery {
            sha_prefix: Some("abc".into()),
            grep_regex: true,
            ..CommitQuery::default()
        };
        let value = serde_json::to_value(&c).unwrap();
        assert_eq!(value["shaPrefix"], json!("abc"));
        assert_eq!(value["grepRegex"], json!(true));
    }
}
