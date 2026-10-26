//! The in-memory read model (port of `read-model/`): [`InMemoryReadModel`] serves every read
//! port from a [`ScenarioData`], built with [`ScenarioBuilder`] (object ids computed as git
//! computes them) or converted from a fixture snapshot with [`scenario_from_snapshot`].

mod builder;
mod commit_index;
mod diff_model;
mod from_snapshot;
mod git_objects;
mod model;
mod pathspec;
mod revisions;
mod scenario_data;

pub use builder::{
    FileChanges, SCENARIO_EPOCH_SECONDS, ScenarioBuilder, ScenarioBuilderOptions, ScenarioCommit,
    changes, files,
};
pub use from_snapshot::{
    FixtureSnapshot, FromSnapshotOptions, RefPatch, SnapshotCommit, SnapshotHead, SnapshotLocation,
    SnapshotPerson, SnapshotStash, SnapshotState, SnapshotTag, SnapshotWorktree, StatusPatch,
    scenario_from_snapshot,
};
pub use model::{
    InMemoryReadModel, InMemoryReadModelOptions, ReadModelMethod, default_capabilities,
};
pub use scenario_data::{ScenarioData, blob_key};

#[cfg(test)]
pub(crate) use commit_index::{CommitIndex, WalkOrder};

/// The git object id of a blob with `content` (what `git hash-object` prints), for tests that
/// compare ids with real git.
pub fn blob_oid(format: gitaverse_domain::ObjectFormat, content: &[u8]) -> gitaverse_domain::Oid {
    git_objects::blob_id(format, content)
}

#[cfg(test)]
mod parts_tests;
#[cfg(test)]
mod tests;
