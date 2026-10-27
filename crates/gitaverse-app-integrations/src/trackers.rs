//! `DefaultTrackerService` (port of `integrations/trackers.ts`): the issue tracker of each
//! repository (F-125: per repository or for all repositories) and the branch → issue links that
//! "branch from issue" records (F-124: the tracker icon on a branch label).

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use gitaverse_kernel::{BoxFuture, CallOptions, ErrorCode, Result};
use gitaverse_ports::DocumentStorePort;
use serde::{Deserialize, Serialize};

use crate::documents::{StoredDocument, load_document, update_document};
use crate::support::{integration_error, js_len};

/// Name of the trackers document.
pub const TRACKERS_DOCUMENT_NAME: &str = "integrations/trackers";

/// Version of the trackers document (TS `version: 1`, a literal).
pub const TRACKERS_DOCUMENT_VERSION: u64 = 1;

/// Most branch links kept per repository (the oldest are dropped).
pub const MAX_ISSUE_LINKS_PER_REPO: usize = 2000;

/// Longest provider id, host, owner, name and remote name (TS `nameRule`).
const MAX_NAME: usize = 512;

/// Where a repository's issues live (TS zod `discriminatedUnion('kind')`, each variant
/// `.strict()`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    from = "StrictConfig"
)]
pub enum IssueTrackerConfig {
    /// The hosted repository behind a git remote (default the primary one).
    Remote {
        /// The remote's name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote: Option<String>,
    },
    /// Another hosted repository.
    Repository {
        /// The provider's factory id.
        provider_id: String,
        /// Its host.
        host: String,
        /// Its owner.
        owner: String,
        /// Its name.
        name: String,
    },
    /// No issue tracker.
    None,
}

/// The stored shape of [`IssueTrackerConfig`], strict per variant (`deny_unknown_fields` is not
/// enforced for a unit variant, so `none` is an empty struct variant here).
#[derive(Deserialize)]
#[serde(
    tag = "kind",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
enum StrictConfig {
    Remote {
        #[serde(default)]
        remote: Option<String>,
    },
    Repository {
        provider_id: String,
        host: String,
        owner: String,
        name: String,
    },
    None {},
}

impl From<StrictConfig> for IssueTrackerConfig {
    fn from(c: StrictConfig) -> Self {
        match c {
            StrictConfig::Remote { remote } => Self::Remote { remote },
            StrictConfig::Repository {
                provider_id,
                host,
                owner,
                name,
            } => Self::Repository {
                provider_id,
                host,
                owner,
                name,
            },
            StrictConfig::None {} => Self::None,
        }
    }
}

impl IssueTrackerConfig {
    /// The default: the primary remote.
    pub fn primary_remote() -> Self {
        Self::Remote { remote: None }
    }

    fn problems(&self) -> Vec<String> {
        let names: Vec<(&str, &String)> = match self {
            Self::Remote { remote } => remote.iter().map(|r| ("remote", r)).collect(),
            Self::Repository {
                provider_id,
                host,
                owner,
                name,
            } => vec![
                ("providerId", provider_id),
                ("host", host),
                ("owner", owner),
                ("name", name),
            ],
            Self::None => Vec::new(),
        };
        names
            .into_iter()
            .filter(|(_, v)| !name_ok(v))
            .map(|(k, _)| format!("{k}: 1 to {MAX_NAME} characters"))
            .collect()
    }
}

fn name_ok(s: &str) -> bool {
    (1..=MAX_NAME).contains(&js_len(s))
}

/// Which setting decided a repository's tracker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum IssueTrackerSource {
    /// The repository's own setting.
    Repository,
    /// The setting for all repositories.
    Global,
    /// Nothing set: the primary remote.
    Default,
}

/// A repository's tracker and where the setting came from (TS `get` result).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrackerSetting {
    /// The tracker.
    pub config: IssueTrackerConfig,
    /// Which setting decided it.
    pub source: IssueTrackerSource,
}

/// Which repositories [`DefaultTrackerService::set`] applies to (TS `{ repoId } | 'all'`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TrackerScope {
    /// One repository.
    Repo(String),
    /// Every repository: the global setting, and every per-repository setting is removed.
    All,
}

/// An issue a branch was created from.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IssueLink {
    /// The provider's factory id.
    pub provider_id: String,
    /// The issue's host.
    pub host: String,
    /// The repository owner.
    pub owner: String,
    /// The repository name.
    pub name: String,
    /// The issue number.
    pub number: u64,
    /// Display key (`#12`, `PROJ-12`).
    pub key: String,
    /// The issue title.
    pub title: String,
    /// The issue's web page.
    pub web_url: String,
}

impl IssueLink {
    fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        for (k, v) in [
            ("providerId", &self.provider_id),
            ("host", &self.host),
            ("owner", &self.owner),
            ("name", &self.name),
        ] {
            if !name_ok(v) {
                out.push(format!("{k}: 1 to {MAX_NAME} characters"));
            }
        }
        if js_len(&self.key) > 512 {
            out.push("key: at most 512 characters".to_owned());
        }
        for (k, v) in [("title", &self.title), ("webUrl", &self.web_url)] {
            if js_len(v) > 4096 {
                out.push(format!("{k}: at most 4096 characters"));
            }
        }
        out
    }
}

/// One stored link.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LinkEntry {
    repo_id: String,
    branch: String,
    link: IssueLink,
}

/// The stored document. Maps are entry lists, not objects: repository ids and branch names are
/// arbitrary strings (`__proto__` is a valid branch name), as in TS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct TrackersDoc {
    version: u64,
    global: Option<IssueTrackerConfig>,
    repos: Vec<(String, IssueTrackerConfig)>,
    links: Vec<LinkEntry>,
}

impl StoredDocument for TrackersDoc {
    fn empty() -> Self {
        Self {
            version: TRACKERS_DOCUMENT_VERSION,
            global: None,
            repos: Vec::new(),
            links: Vec::new(),
        }
    }

    fn validate(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.version != TRACKERS_DOCUMENT_VERSION {
            out.push(format!("version: expected {TRACKERS_DOCUMENT_VERSION}"));
        }
        if let Some(g) = &self.global {
            out.extend(g.problems().into_iter().map(|p| format!("global.{p}")));
        }
        for (i, (_, c)) in self.repos.iter().enumerate() {
            out.extend(c.problems().into_iter().map(|p| format!("repos.{i}.1.{p}")));
        }
        for (i, l) in self.links.iter().enumerate() {
            if l.branch.is_empty() {
                out.push(format!("links.{i}.branch: must not be empty"));
            }
            out.extend(
                l.link
                    .problems()
                    .into_iter()
                    .map(|p| format!("links.{i}.link.{p}")),
            );
        }
        out
    }
}

/// Per-repository issue tracker settings and branch → issue links.
#[derive(Clone)]
pub struct DefaultTrackerService {
    store: Arc<dyn DocumentStorePort>,
}

impl fmt::Debug for DefaultTrackerService {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DefaultTrackerService")
            .finish_non_exhaustive()
    }
}

impl DefaultTrackerService {
    /// The service over `store` (TS `{ store }`).
    pub fn new(store: Arc<dyn DocumentStorePort>) -> Self {
        Self { store }
    }

    /// The tracker of `repo_id`: its own setting, else the global one, else the primary
    /// remote.
    ///
    /// # Errors
    ///
    /// `ParseError` and the store's errors.
    pub async fn get(&self, repo_id: &str, o: &CallOptions) -> Result<TrackerSetting> {
        let d = self.load(o).await?;
        if let Some((_, config)) = d.repos.into_iter().find(|(k, _)| k == repo_id) {
            return Ok(TrackerSetting {
                config,
                source: IssueTrackerSource::Repository,
            });
        }
        if let Some(config) = d.global {
            return Ok(TrackerSetting {
                config,
                source: IssueTrackerSource::Global,
            });
        }
        Ok(TrackerSetting {
            config: IssueTrackerConfig::primary_remote(),
            source: IssueTrackerSource::Default,
        })
    }

    /// Sets the tracker of one repository, or of all ([`TrackerScope::All`]: the global
    /// setting, and every per-repository setting is removed so it applies everywhere).
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for a malformed setting, and the store's errors.
    pub async fn set(
        &self,
        scope: &TrackerScope,
        config: &IssueTrackerConfig,
        o: &CallOptions,
    ) -> Result<()> {
        if !config.problems().is_empty() {
            return Err(integration_error(
                ErrorCode::InvalidArgument,
                "integration.tracker.invalid",
                "Invalid issue tracker setting.",
            ));
        }
        self.update(
            |mut doc| {
                match scope {
                    TrackerScope::All => {
                        doc.global = Some(config.clone());
                        doc.repos.clear();
                    }
                    TrackerScope::Repo(repo_id) => {
                        doc.repos.retain(|(k, _)| k != repo_id);
                        doc.repos.push((repo_id.clone(), config.clone()));
                    }
                }
                doc
            },
            o,
        )
        .await
    }

    /// Removes the repository's own setting (the global or default one applies again).
    ///
    /// # Errors
    ///
    /// `ParseError` and the store's errors.
    pub async fn clear(&self, repo_id: &str, o: &CallOptions) -> Result<()> {
        self.update(
            |mut doc| {
                doc.repos.retain(|(k, _)| k != repo_id);
                doc
            },
            o,
        )
        .await
    }

    /// Records that `branch` (short name) was created from `link`.
    ///
    /// # Errors
    ///
    /// `InvalidArgument` for an empty branch or a malformed link, and the store's errors.
    pub async fn link(
        &self,
        repo_id: &str,
        branch: &str,
        link: &IssueLink,
        o: &CallOptions,
    ) -> Result<()> {
        if branch.is_empty() || !link.problems().is_empty() {
            return Err(integration_error(
                ErrorCode::InvalidArgument,
                "integration.tracker.invalidLink",
                "Invalid issue link.",
            ));
        }
        self.update(
            |mut doc| {
                doc.links
                    .retain(|l| !(l.repo_id == repo_id && l.branch == branch));
                let mine = doc.links.iter().filter(|l| l.repo_id == repo_id).count();
                let mut drop = (mine + 1).saturating_sub(MAX_ISSUE_LINKS_PER_REPO);
                doc.links.retain(|l| {
                    if drop > 0 && l.repo_id == repo_id {
                        drop -= 1;
                        false
                    } else {
                        true
                    }
                });
                doc.links.push(LinkEntry {
                    repo_id: repo_id.to_owned(),
                    branch: branch.to_owned(),
                    link: link.clone(),
                });
                doc
            },
            o,
        )
        .await
    }

    /// Forgets the link of `branch` (after the branch was deleted).
    ///
    /// # Errors
    ///
    /// `ParseError` and the store's errors.
    pub async fn unlink(&self, repo_id: &str, branch: &str, o: &CallOptions) -> Result<()> {
        self.update(
            |mut doc| {
                doc.links
                    .retain(|l| !(l.repo_id == repo_id && l.branch == branch));
                doc
            },
            o,
        )
        .await
    }

    /// Branch → issue links of a repository.
    ///
    /// # Errors
    ///
    /// `ParseError` and the store's errors.
    pub async fn links(
        &self,
        repo_id: &str,
        o: &CallOptions,
    ) -> Result<BTreeMap<String, IssueLink>> {
        let d = self.load(o).await?;
        Ok(d.links
            .into_iter()
            .filter(|l| l.repo_id == repo_id)
            .map(|l| (l.branch, l.link))
            .collect())
    }

    async fn load(&self, o: &CallOptions) -> Result<TrackersDoc> {
        Ok(
            load_document::<TrackersDoc>(&*self.store, TRACKERS_DOCUMENT_NAME, o)
                .await?
                .value,
        )
    }

    async fn update(
        &self,
        mut f: impl FnMut(TrackersDoc) -> TrackersDoc,
        o: &CallOptions,
    ) -> Result<()> {
        update_document(
            &*self.store,
            TRACKERS_DOCUMENT_NAME,
            |doc| Ok((f(doc), ())),
            o,
        )
        .await
    }
}

/// The branch → issue links of a repository (TS `Pick<DefaultTrackerService, 'links'>`, the
/// decoration loader's dependency).
pub trait IssueLinkSource: Send + Sync {
    /// See [`DefaultTrackerService::links`].
    ///
    /// # Errors
    ///
    /// See [`DefaultTrackerService::links`].
    fn links<'a>(
        &'a self,
        repo_id: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<BTreeMap<String, IssueLink>>>;
}

impl IssueLinkSource for DefaultTrackerService {
    fn links<'a>(
        &'a self,
        repo_id: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<BTreeMap<String, IssueLink>>> {
        Box::pin(DefaultTrackerService::links(self, repo_id, opts))
    }
}
