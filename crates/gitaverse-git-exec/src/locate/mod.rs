//! Locating git, its version and capabilities, and per-repository probes.

mod git_locator;
mod installation;
mod paths;

#[cfg(test)]
mod tests;

pub use git_locator::{
    GitLocator, GitLocatorDeps, MAX_COMMIT_GRAPH_PROBE_BYTES, PROBE_TIMEOUT,
    commit_graph_chunk_ids, well_known_git_paths,
};
pub use installation::{
    GitInstallation, RefFormat, RepoCapabilities, capabilities_for, compare_git_versions,
    git_at_least, minimum_git_version, parse_git_version,
};
