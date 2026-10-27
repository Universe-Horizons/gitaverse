//! Gitflow configuration (F-069), stored in git config the way git-flow AVH does
//! (`gitflow.branch.master`, `gitflow.branch.develop`, `gitflow.prefix.<kind>`,
//! `gitflow.prefix.versiontag`), so repositories set up with the CLI are recognised. Port of
//! `rewrite/internal/gitflow.ts`.

use std::collections::HashMap;

use gitaverse_domain::RepositoryInfo;
use gitaverse_kernel::{CallOptions, Result};
use gitaverse_ports::ConfigPort;

use crate::types::{GitflowConfig, GitflowKind, GitflowPrefixes};

/// Every gitflow branch kind.
pub(crate) const GITFLOW_KINDS: [GitflowKind; 5] = [
    GitflowKind::Feature,
    GitflowKind::Bugfix,
    GitflowKind::Release,
    GitflowKind::Hotfix,
    GitflowKind::Support,
];

/// Config key of every setting, in write order.
pub(crate) fn gitflow_keys() -> Vec<String> {
    let mut keys = vec![
        "gitflow.branch.master".to_owned(),
        "gitflow.branch.develop".to_owned(),
    ];
    keys.extend(
        GITFLOW_KINDS
            .iter()
            .map(|k| format!("gitflow.prefix.{}", k.as_str())),
    );
    keys.push("gitflow.prefix.versiontag".to_owned());
    keys
}

/// The config values of `cfg`, by key, in write order.
pub(crate) fn gitflow_values(cfg: &GitflowConfig) -> Vec<(String, String)> {
    let mut out = vec![
        ("gitflow.branch.master".to_owned(), cfg.main.clone()),
        ("gitflow.branch.develop".to_owned(), cfg.develop.clone()),
    ];
    for k in GITFLOW_KINDS {
        out.push((
            format!("gitflow.prefix.{}", k.as_str()),
            cfg.prefixes.get(k).to_owned(),
        ));
    }
    out.push((
        "gitflow.prefix.versiontag".to_owned(),
        cfg.version_tag_prefix.clone(),
    ));
    out
}

/// The configuration from config entries (last value wins, keys compared case-insensitively),
/// or `None` when the repository is not initialised (no main or develop branch name).
pub(crate) fn gitflow_from_entries<'a>(
    entries: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Option<GitflowConfig> {
    let mut values: HashMap<String, &str> = HashMap::new();
    for (key, value) in entries {
        values.insert(key.to_lowercase(), value);
    }
    let main = values
        .get("gitflow.branch.master")
        .or_else(|| values.get("gitflow.branch.main"))
        .copied()?;
    let develop = values.get("gitflow.branch.develop").copied()?;
    if main.is_empty() || develop.is_empty() {
        return None;
    }
    let mut prefixes = GitflowPrefixes::default();
    for k in GITFLOW_KINDS {
        if let Some(v) = values.get(&format!("gitflow.prefix.{}", k.as_str())) {
            prefixes.set(k, *v);
        }
    }
    Some(GitflowConfig {
        main: main.to_owned(),
        develop: develop.to_owned(),
        prefixes,
        version_tag_prefix: values
            .get("gitflow.prefix.versiontag")
            .map(|v| (*v).to_owned())
            .unwrap_or_default(),
    })
}

/// Reads the configuration of `repo` (`None` when not initialised).
pub(crate) async fn read_gitflow_config(
    config: &dyn ConfigPort,
    repo: &RepositoryInfo,
    opts: &CallOptions,
) -> Result<Option<GitflowConfig>> {
    let entries = config.list(Some(repo), opts).await?;
    Ok(gitflow_from_entries(
        entries.iter().map(|e| (e.key.as_str(), e.value.as_str())),
    ))
}

/// The branch a kind starts from by default.
pub(crate) fn gitflow_base(cfg: &GitflowConfig, kind: GitflowKind) -> &str {
    match kind {
        GitflowKind::Hotfix | GitflowKind::Support => &cfg.main,
        GitflowKind::Feature | GitflowKind::Bugfix | GitflowKind::Release => &cfg.develop,
    }
}

/// The branches a finished branch merges into, in order (release/hotfix: main, then develop).
pub(crate) fn gitflow_finish_targets(cfg: &GitflowConfig, kind: GitflowKind) -> Vec<String> {
    match kind {
        GitflowKind::Feature | GitflowKind::Bugfix => vec![cfg.develop.clone()],
        GitflowKind::Release | GitflowKind::Hotfix => vec![cfg.main.clone(), cfg.develop.clone()],
        GitflowKind::Support => Vec::new(),
    }
}

/// Whether finishing a kind tags the main branch.
pub(crate) fn gitflow_tags(kind: GitflowKind) -> bool {
    matches!(kind, GitflowKind::Release | GitflowKind::Hotfix)
}
