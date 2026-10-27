//! `GitflowService` (F-069): configuration, the prefixed branches, start and finish. Port of
//! `rewrite/services/gitflow.ts`.

use std::sync::Arc;

use gitaverse_app_commands::{CommandResult, RunOptions};
use gitaverse_app_session::RepositorySession;
use gitaverse_kernel::{CallOptions, Result};
use gitaverse_ports::RefListOptions;
use serde::Serialize;

use super::facade::{RewriteFacade, RewriteServiceDeps};
use crate::internal::gitflow::{GITFLOW_KINDS, read_gitflow_config};
use crate::types::{
    GitflowConfig, GitflowFinishParams, GitflowFinishResult, GitflowInitParams, GitflowInitResult,
    GitflowKind, GitflowPrefixes, GitflowStartParams, GitflowStartResult,
};

/// A branch of the gitflow panel (TS `GitflowBranch`).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize)]
pub struct GitflowBranch {
    /// The kind.
    pub kind: GitflowKind,
    /// The name without the prefix.
    pub name: String,
    /// Full ref name (TS `ref`).
    #[serde(rename = "ref")]
    pub ref_name: String,
}

/// Options of [`GitflowService::finish`] (TS `GitflowFinishOptions`, which extends
/// `RunOptions`).
#[derive(Debug, Clone, Default)]
pub struct GitflowFinishOptions {
    /// Release/hotfix tag message (a lightweight tag when absent).
    pub tag_message: Option<String>,
    /// Keep the finished branch.
    pub keep_branch: bool,
    /// Feature/bugfix: rebase onto develop first.
    pub rebase: bool,
    /// Operation id and cancellation.
    pub run: RunOptions,
}

/// Gitflow, natively from git config (compatible with git-flow AVH).
#[derive(Debug, Clone)]
pub struct GitflowService {
    facade: RewriteFacade,
}

impl GitflowService {
    /// A service over `deps`.
    pub fn new(deps: &RewriteServiceDeps) -> Self {
        Self {
            facade: RewriteFacade::new(deps),
        }
    }

    /// The configuration, or `None` when gitflow is not set up.
    ///
    /// # Errors
    ///
    /// The configuration read's errors.
    pub async fn config(
        &self,
        session: &Arc<RepositorySession>,
        o: &CallOptions,
    ) -> Result<Option<GitflowConfig>> {
        read_gitflow_config(&*session.engine.config, &session.info, o).await
    }

    /// A suggested configuration: `main` when that branch exists, else `master` when it
    /// exists, else the checked-out branch; `develop` (`dev` when main is called `develop`);
    /// the AVH prefixes; no tag prefix.
    ///
    /// # Errors
    ///
    /// The engine's errors reading refs and HEAD.
    pub async fn defaults(
        &self,
        session: &Arc<RepositorySession>,
        o: &CallOptions,
    ) -> Result<GitflowConfig> {
        let refs = session
            .engine
            .refs
            .list(
                &session.info,
                &RefListOptions {
                    patterns: vec!["refs/heads/".to_owned()],
                },
                o,
            )
            .await?;
        let has = |n: &str| refs.iter().any(|r| r.name.as_str() == n);
        let mut main = "main".to_owned();
        if !has("refs/heads/main") {
            if has("refs/heads/master") {
                "master".clone_into(&mut main);
            } else {
                let head = session.engine.discovery.head(&session.info, o).await?;
                if let Some(short) = head
                    .ref_name
                    .as_ref()
                    .and_then(|r| r.as_str().strip_prefix("refs/heads/"))
                {
                    short.clone_into(&mut main);
                }
            }
        }
        let develop = if main == "develop" { "dev" } else { "develop" };
        Ok(GitflowConfig {
            main,
            develop: develop.to_owned(),
            prefixes: GitflowPrefixes::default(),
            version_tag_prefix: String::new(),
        })
    }

    /// The prefixed branches by kind (the gitflow panel lists only these), sorted by ref.
    ///
    /// # Errors
    ///
    /// The engine's errors reading the configuration and refs.
    pub async fn branches(
        &self,
        session: &Arc<RepositorySession>,
        o: &CallOptions,
    ) -> Result<Vec<GitflowBranch>> {
        let Some(cfg) = self.config(session, o).await? else {
            return Ok(Vec::new());
        };
        let refs = session
            .engine
            .refs
            .list(
                &session.info,
                &RefListOptions {
                    patterns: vec!["refs/heads/".to_owned()],
                },
                o,
            )
            .await?;
        // Longest prefix first, so `feature/` wins over `f` when both are configured (a
        // stable sort keeps the kind order among equal lengths, as TS does).
        let mut kinds: Vec<GitflowKind> = GITFLOW_KINDS
            .into_iter()
            .filter(|k| !cfg.prefixes.get(*k).is_empty())
            .collect();
        kinds.sort_by_key(|k| std::cmp::Reverse(cfg.prefixes.get(*k).encode_utf16().count()));
        let mut out = Vec::new();
        for r in &refs {
            let short = r
                .name
                .as_str()
                .strip_prefix("refs/heads/")
                .unwrap_or(r.name.as_str());
            let Some(kind) = kinds
                .iter()
                .find(|k| short.starts_with(cfg.prefixes.get(**k)))
            else {
                continue;
            };
            let name = &short[cfg.prefixes.get(*kind).len()..];
            if !name.is_empty() {
                out.push(GitflowBranch {
                    kind: *kind,
                    name: name.to_owned(),
                    ref_name: r.name.as_str().to_owned(),
                });
            }
        }
        out.sort_by(|a, b| a.ref_name.cmp(&b.ref_name));
        Ok(out)
    }

    /// Writes the configuration and creates missing main/develop branches.
    ///
    /// # Errors
    ///
    /// The `gitflow.init` command's errors.
    pub async fn init(
        &self,
        session: &Arc<RepositorySession>,
        config: &GitflowConfig,
        o: &RunOptions,
    ) -> Result<CommandResult<GitflowInitResult>> {
        let params = GitflowInitParams {
            config: config.clone(),
        };
        self.facade
            .command(session, "gitflow.init", &params, o)
            .await
    }

    /// Starts `<prefix><name>` from its base (or `base`) and checks it out.
    ///
    /// # Errors
    ///
    /// The `gitflow.start` command's errors.
    pub async fn start(
        &self,
        session: &Arc<RepositorySession>,
        kind: GitflowKind,
        name: &str,
        base: Option<&str>,
        o: &RunOptions,
    ) -> Result<CommandResult<GitflowStartResult>> {
        let params = GitflowStartParams {
            kind,
            name: name.to_owned(),
            base: base.map(str::to_owned),
        };
        self.facade
            .command(session, "gitflow.start", &params, o)
            .await
    }

    /// Finishes a feature, bugfix, release or hotfix (all-or-nothing; `Conflict` when a
    /// merge would conflict, with nothing changed).
    ///
    /// # Errors
    ///
    /// The `gitflow.finish` command's errors (`InvalidArgument` for `support`).
    pub async fn finish(
        &self,
        session: &Arc<RepositorySession>,
        kind: GitflowKind,
        name: &str,
        o: &GitflowFinishOptions,
    ) -> Result<CommandResult<GitflowFinishResult>> {
        let params = GitflowFinishParams {
            kind,
            name: name.to_owned(),
            tag_message: o.tag_message.clone(),
            keep_branch: o.keep_branch,
            rebase: o.rebase,
        };
        self.facade
            .command(session, "gitflow.finish", &params, &o.run)
            .await
    }
}
