//! PR/CI decorations of the graph's ref labels (port of `integrations/decorations.ts`; F-004
//! plug-in point, F-119 merged-PR pill and CI status, F-124 tracker icon).
//! [`PrDecorationProvider`] is synchronous and pure over a snapshot, as `DecorationProvider`
//! requires; [`PrDecorationLoader`] builds the snapshot from the provider (open and recently
//! merged pull requests, CI of their heads) and the branch → issue links.

use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use gitaverse_app_session::RepositorySession;
use gitaverse_domain::Ref;
use gitaverse_graph::{Decoration, DecorationProvider, DecorationValue};
use gitaverse_kernel::{CallOptions, ErrorCode, EventBus, Result};
use gitaverse_ports::{
    HostedCiState, HostedCiStatus, HostedPageQuery, HostedPrQuery, HostedPrState,
    HostedPrStateFilter, HostedPullRequest,
};
use serde::{Deserialize, Serialize};

use crate::circuit_breaker::is_circuit_open;
use crate::remote_matcher::RemoteMatcher;
use crate::remote_url::same_repo;
use crate::support::emit_logged;
use crate::trackers::{IssueLink, IssueLinkSource};

/// One pull request placed on a remote branch (`remote/branch`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrBranchEntry {
    /// The git remote.
    pub remote: String,
    /// The branch on that remote.
    pub branch: String,
    /// The pull request whose head it is.
    pub pull_request: HostedPullRequest,
}

/// What the provider decorates with.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrDecorationSnapshot {
    /// The provider's factory id.
    pub provider_id: String,
    /// Pull requests on remote branches.
    pub entries: Vec<PrBranchEntry>,
    /// CI status by commit sha.
    pub ci: BTreeMap<String, HostedCiStatus>,
    /// Branch → issue links (local short names).
    pub issue_links: BTreeMap<String, IssueLink>,
    /// Some data could not be loaded (CI of some heads, merged PRs, links).
    pub partial: bool,
}

/// Events of [`PrDecorationProvider`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PrDecorationEvent {
    /// `decorations.changed`: the graph re-labels.
    Changed {
        /// Number of entries of the new snapshot.
        entries: usize,
    },
}

impl PrDecorationEvent {
    /// The TS event name.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Changed { .. } => "decorations.changed",
        }
    }
}

fn rank(pr: &HostedPullRequest) -> u8 {
    match pr.state {
        HostedPrState::Open => 2,
        HostedPrState::Merged => 1,
        HostedPrState::Closed => 0,
    }
}

#[derive(Default)]
struct ProviderState {
    snapshot: Arc<PrDecorationSnapshot>,
    by_remote_branch: HashMap<String, HostedPullRequest>,
}

/// Badges for PRs, CI and issues on branch labels (a `DecorationProvider`).
#[derive(Default)]
pub struct PrDecorationProvider {
    /// `decorations.changed`.
    pub events: EventBus<PrDecorationEvent>,
    state: Mutex<ProviderState>,
}

impl fmt::Debug for PrDecorationProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PrDecorationProvider")
            .field("entries", &self.lock().snapshot.entries.len())
            .finish_non_exhaustive()
    }
}

fn number(n: u64) -> DecorationValue {
    #[expect(
        clippy::cast_precision_loss,
        reason = "issue and PR numbers are safe integers (below 2^53)"
    )]
    let n = n as f64;
    DecorationValue::Number(n)
}

fn text(s: &str) -> DecorationValue {
    DecorationValue::Text(s.to_owned())
}

fn ci_text(state: HostedCiState) -> &'static str {
    match state {
        HostedCiState::Success => "success",
        HostedCiState::Failure => "failure",
        HostedCiState::Pending => "pending",
        HostedCiState::Error => "error",
        HostedCiState::None => "none",
    }
}

fn review_text(pr: &HostedPullRequest) -> &'static str {
    use gitaverse_ports::HostedReviewState as R;
    match pr.review_state {
        R::Approved => "approved",
        R::ChangesRequested => "changesRequested",
        R::ReviewRequired => "reviewRequired",
        R::None => "none",
    }
}

fn pr_decoration(pr: &HostedPullRequest, provider_id: &str) -> Decoration {
    let label = format!("#{}", pr.number);
    let base = Decoration::new(if pr.state == HostedPrState::Merged {
        "mergedPr"
    } else {
        "pr"
    })
    .with_text(label)
    .with_data("number", number(pr.number))
    .with_data("url", text(&pr.web_url));
    if pr.state == HostedPrState::Merged {
        return base.with_data("provider", text(provider_id));
    }
    base.with_data(
        "state",
        text(if pr.state == HostedPrState::Open {
            "open"
        } else {
            "closed"
        }),
    )
    .with_data("draft", DecorationValue::Bool(pr.draft))
    .with_data("review", text(review_text(pr)))
    .with_data("provider", text(provider_id))
}

impl PrDecorationProvider {
    /// An empty provider.
    pub fn new() -> Self {
        Self::default()
    }

    fn lock(&self) -> MutexGuard<'_, ProviderState> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The current snapshot.
    pub fn snapshot(&self) -> Arc<PrDecorationSnapshot> {
        Arc::clone(&self.lock().snapshot)
    }

    /// Replaces the snapshot and emits `decorations.changed` (the graph re-labels).
    pub fn update(&self, snapshot: PrDecorationSnapshot) {
        let mut map: HashMap<String, HostedPullRequest> = HashMap::new();
        for e in &snapshot.entries {
            let key = format!("{}/{}", e.remote, e.branch);
            let better = map.get(&key).is_none_or(|prev| {
                rank(&e.pull_request) > rank(prev)
                    || (rank(&e.pull_request) == rank(prev)
                        && e.pull_request.updated_at > prev.updated_at)
            });
            if better {
                map.insert(key, e.pull_request.clone());
            }
        }
        let entries = snapshot.entries.len();
        {
            let mut s = self.lock();
            s.snapshot = Arc::new(snapshot);
            s.by_remote_branch = map;
        }
        // A failing listener must not undo the update; listeners report their own defects.
        emit_logged(
            &self.events,
            &PrDecorationEvent::Changed { entries },
            "decorations listener failed",
        );
    }

    /// Drops every decoration (account disconnected, repository closed).
    pub fn clear(&self) {
        self.update(PrDecorationSnapshot::default());
    }
}

impl DecorationProvider for PrDecorationProvider {
    fn decorations_for(&self, r: &Ref) -> Vec<Decoration> {
        let s = self.lock();
        let name = r.name.as_str();
        let (pr, local_branch) = if let Some(rest) = name.strip_prefix("refs/remotes/") {
            (s.by_remote_branch.get(rest), None)
        } else if let Some(branch) = name.strip_prefix("refs/heads/") {
            let pr = r
                .upstream
                .as_ref()
                .and_then(|u| u.as_str().strip_prefix("refs/remotes/"))
                .and_then(|u| s.by_remote_branch.get(u));
            (pr, Some(branch))
        } else {
            return Vec::new();
        };
        let mut out = Vec::new();
        if let Some(pr) = pr {
            out.push(pr_decoration(pr, &s.snapshot.provider_id));
        }
        // CI of the ref's own commit (an open PR's head is the same commit when it is current).
        if let Some(ci) = s.snapshot.ci.get(r.oid.as_str())
            && ci.state != HostedCiState::None
        {
            let mut d = Decoration::new("ci")
                .with_text(ci_text(ci.state))
                .with_data("state", text(ci_text(ci.state)))
                .with_data("sha", text(&ci.sha));
            if let Some(url) = &ci.url {
                d = d.with_data("url", text(url));
            }
            out.push(d);
        }
        if let Some(link) = local_branch.and_then(|b| s.snapshot.issue_links.get(b)) {
            out.push(
                Decoration::new("issue")
                    .with_text(link.key.clone())
                    .with_data("number", number(link.number))
                    .with_data("url", text(&link.web_url))
                    .with_data("provider", text(&link.provider_id)),
            );
        }
        out
    }
}

/// Dependencies of [`PrDecorationLoader`].
#[derive(Clone)]
pub struct PrDecorationLoaderDeps {
    /// The hosted remotes.
    pub matcher: Arc<RemoteMatcher>,
    /// Branch → issue links.
    pub trackers: Option<Arc<dyn IssueLinkSource>>,
    /// Open PRs whose CI is fetched (default 20).
    pub max_ci_lookups: Option<usize>,
    /// Merged PRs loaded for the merged pill (default 30; 0 disables).
    pub merged_limit: Option<usize>,
}

impl fmt::Debug for PrDecorationLoaderDeps {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PrDecorationLoaderDeps")
            .field("trackers", &self.trackers.is_some())
            .field("max_ci_lookups", &self.max_ci_lookups)
            .field("merged_limit", &self.merged_limit)
            .finish_non_exhaustive()
    }
}

/// Loads decoration snapshots for a repository.
#[derive(Debug, Clone)]
pub struct PrDecorationLoader {
    deps: PrDecorationLoaderDeps,
}

fn listing(state: HostedPrStateFilter, per_page: usize) -> HostedPrQuery {
    HostedPrQuery {
        page: HostedPageQuery {
            cursor: None,
            per_page: Some(u32::try_from(per_page).unwrap_or(100)),
        },
        state: Some(state),
        ..HostedPrQuery::default()
    }
}

impl PrDecorationLoader {
    /// The loader over `deps`.
    pub fn new(deps: PrDecorationLoaderDeps) -> Self {
        Self { deps }
    }

    /// Builds the snapshot. Open PRs are required; merged PRs, CI and issue links are best
    /// effort (`partial` tells). Stops querying CI once the provider's circuit opens or the
    /// call is cancelled.
    ///
    /// # Errors
    ///
    /// `NotFound` (no hosted remote) and the provider's errors for open PRs.
    pub async fn load(
        &self,
        session: &RepositorySession,
        o: &CallOptions,
    ) -> Result<PrDecorationSnapshot> {
        let base = self.deps.matcher.primary(session, None, o).await?;
        let hosted = self.deps.matcher.match_all(session, o).await?;
        let pulls = base.provider.pull_requests();
        let open = pulls
            .list(&base.repo, &listing(HostedPrStateFilter::Open, 100), o)
            .await?;
        let mut partial = false;
        let mut prs: Vec<HostedPullRequest> = open.items.clone();
        let merged_limit = self.deps.merged_limit.unwrap_or(30);
        if merged_limit > 0 {
            let merged = pulls
                .list(
                    &base.repo,
                    &listing(HostedPrStateFilter::Merged, merged_limit.min(100)),
                    o,
                )
                .await;
            match merged {
                Ok(page) => prs.extend(page.items.into_iter().take(merged_limit)),
                Err(_) => partial = true,
            }
        }
        let mut entries = Vec::new();
        for pr in &prs {
            let Some(head_repo) = &pr.head.repo else {
                continue;
            };
            for r in hosted.iter().filter(|r| same_repo(&r.repo, head_repo)) {
                entries.push(PrBranchEntry {
                    remote: r.remote.clone(),
                    branch: pr.head.ref_name.clone(),
                    pull_request: pr.clone(),
                });
            }
        }
        let mut ci = BTreeMap::new();
        for pr in open
            .items
            .iter()
            .take(self.deps.max_ci_lookups.unwrap_or(20))
        {
            if o.cancel.is_cancelled() {
                partial = true;
                break;
            }
            if ci.contains_key(&pr.head.sha) {
                continue;
            }
            match base.provider.ci_status(&base.repo, &pr.head.sha, o).await {
                Ok(status) => {
                    ci.insert(pr.head.sha.clone(), status);
                }
                Err(e) => {
                    partial = true;
                    if is_circuit_open(&e) || e.code() == ErrorCode::Cancelled {
                        break;
                    }
                }
            }
        }
        let mut issue_links = BTreeMap::new();
        if let Some(trackers) = &self.deps.trackers {
            match trackers.links(session.id.as_str(), o).await {
                Ok(links) => issue_links = links,
                Err(_) => partial = true,
            }
        }
        Ok(PrDecorationSnapshot {
            provider_id: base.provider_id,
            entries,
            ci,
            issue_links,
            partial,
        })
    }
}
