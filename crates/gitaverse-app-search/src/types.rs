//! Data types of the search index (port of `search/types.ts`): what is indexed
//! ([`SearchEntry`]), what a query returns ([`SearchHit`]) and the providers that feed the index
//! (Registry of [`SearchProvider`]).

use std::fmt;
use std::sync::Arc;

use gitaverse_app_queries::QuerySession;
use gitaverse_domain::{ChangeArea, RepoId};
use gitaverse_kernel::{BoxFuture, CallOptions, Release, Result};
use serde::{Deserialize, Serialize};

use crate::fuzzy::MatchRange;
use crate::spec::DynSpec;

/// What can be searched (TS `SearchKind`). The declaration order is the default tie-break order
/// of equally scored hits (commands before branches before files, ...).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SearchKind {
    /// `command`.
    Command,
    /// `branch`.
    Branch,
    /// `tag`.
    Tag,
    /// `repo`.
    Repo,
    /// `worktree`.
    Worktree,
    /// `file`.
    File,
    /// `profile`.
    Profile,
    /// `setting`.
    Setting,
}

/// Every [`SearchKind`] in tie-break order (TS `searchKinds`).
pub const SEARCH_KINDS: [SearchKind; 8] = [
    SearchKind::Command,
    SearchKind::Branch,
    SearchKind::Tag,
    SearchKind::Repo,
    SearchKind::Worktree,
    SearchKind::File,
    SearchKind::Profile,
    SearchKind::Setting,
];

impl SearchKind {
    /// The TypeScript name (`command`, `branch`, ...).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Command => "command",
            Self::Branch => "branch",
            Self::Tag => "tag",
            Self::Repo => "repo",
            Self::Worktree => "worktree",
            Self::File => "file",
            Self::Profile => "profile",
            Self::Setting => "setting",
        }
    }

    /// Position in the tie-break order.
    pub(crate) const fn rank(self) -> usize {
        self as usize
    }
}

impl fmt::Display for SearchKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// One indexed item (TS `SearchEntry`). Plain data; `id` is unique within its kind and
/// repository.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchEntry {
    /// What the entry is.
    pub kind: SearchKind,
    /// Stable identity the host acts on (a ref name, a path, a command type, a setting key).
    pub id: String,
    /// What is matched first and shown.
    pub label: String,
    /// Secondary text (a path, a category); matched with a penalty after the label.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Extra search words that are not shown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keywords: Option<Vec<String>>,
    /// The repository of a repository-scoped entry (filled by the index).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub repo: Option<RepoId>,
}

impl SearchEntry {
    /// An entry of `kind` with `id` and `label` and nothing else.
    pub fn new(kind: SearchKind, id: impl Into<String>, label: impl Into<String>) -> Self {
        Self {
            kind,
            id: id.into(),
            label: label.into(),
            detail: None,
            keywords: None,
            repo: None,
        }
    }

    /// Sets `detail`.
    #[must_use]
    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// Sets `keywords`.
    #[must_use]
    pub fn with_keywords<I, S>(mut self, keywords: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.keywords = Some(keywords.into_iter().map(Into::into).collect());
        self
    }
}

/// A matched entry (TS `SearchHit`, which extends `SearchEntry`). `ranges` are UTF-16 code
/// unit ranges of `entry.label` for highlighting.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SearchHit {
    /// The entry (its fields are serialised inline, as in TypeScript).
    #[serde(flatten)]
    pub entry: SearchEntry,
    /// Higher is better; 0 for an empty query.
    pub score: i32,
    /// Matched ranges of the label.
    pub ranges: Vec<MatchRange>,
}

/// Options of [`SearchIndex::query`](crate::SearchIndex::query) (TS `SearchQueryOptions`).
#[derive(Clone, Default)]
pub struct SearchQueryOptions {
    /// Only these kinds (`None`: all).
    pub kinds: Option<Vec<SearchKind>>,
    /// Most hits returned (default 50, clamped to 1..=1000).
    pub limit: Option<usize>,
    /// Context: repository-scoped entries of other repositories are left out.
    pub repo: Option<RepoId>,
    /// An extra filter (Specification) every entry must satisfy.
    pub filter: Option<DynSpec<SearchEntry>>,
}

impl fmt::Debug for SearchQueryOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SearchQueryOptions")
            .field("kinds", &self.kinds)
            .field("limit", &self.limit)
            .field("repo", &self.repo)
            .field("filter", &self.filter.is_some())
            .finish()
    }
}

/// The session surface a repository-scoped provider reads (TS `SearchSession`, an alias of
/// `QuerySession`).
pub type SearchSession = QuerySession;

/// Where a provider's entries live (TS `SearchProvider['scope']`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SearchScope {
    /// Listed once for the whole application; changes come through
    /// [`SearchProvider::subscribe`].
    Global,
    /// Listed per session; refreshed when `repo.changed` reports one of the provider's areas.
    Repo,
}

/// The callback a global provider calls when its data changed.
pub type ChangeCallback = Arc<dyn Fn() + Send + Sync>;

/// A source of entries of one kind (TS `SearchProvider`; Registry: providers are registered with
/// the index).
///
/// - [`SearchScope::Global`] providers list once for the whole application (commands,
///   repositories, profiles, settings) and call [`subscribe`](Self::subscribe)'s callback when
///   their data changed;
/// - [`SearchScope::Repo`] providers list per session and are refreshed when `repo.changed`
///   reports one of [`areas`](Self::areas).
pub trait SearchProvider: Send + Sync {
    /// Unique name; registering a second provider with the same name is a defect.
    fn name(&self) -> &str;

    /// The kind of every entry.
    fn kind(&self) -> SearchKind;

    /// Global or per repository.
    fn scope(&self) -> SearchScope;

    /// Repository scope: areas whose change refreshes this provider's entries (`None`: every
    /// change).
    fn areas(&self) -> Option<&[ChangeArea]> {
        None
    }

    /// The current entries. Must honour `opts.cancel`. `session` is set for repository scope.
    ///
    /// # Errors
    ///
    /// The provider's failure; the index keeps the previous entries of the provider.
    fn list<'a>(
        &'a self,
        session: Option<&'a SearchSession>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<SearchEntry>>>;

    /// Global scope: reports changes of the provider's data through `on_change` until the
    /// returned guard is released or dropped. `None` when the provider does not report changes
    /// (TS: no `subscribe` member).
    fn subscribe(&self, on_change: ChangeCallback) -> Option<Release> {
        let _ = on_change;
        None
    }
}
