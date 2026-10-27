//! An `InMemoryReadModel` of a real fixture repository: its snapshot plus the file contents of
//! its commits (the snapshot carries no blobs), read with real git (port of `repo-model.ts`).

use std::collections::{BTreeMap, HashMap};

use gitaverse_git_fixtures::{GitCallOptions, Repo};
use gitaverse_kernel::{AppError, Result};
use gitaverse_testing::read_model::{
    FixtureSnapshot, FromSnapshotOptions, InMemoryReadModel, ScenarioData, SnapshotCommit,
    SnapshotLocation, blob_key, scenario_from_snapshot,
};

/// Commits whose file contents are loaded into the model (larger histories keep HEAD's only).
pub const MAX_COMMITS_WITH_BLOBS: usize = 500;

/// File contents (`"<commit>:<path>"` to bytes) and non-default modes.
type Contents = (BTreeMap<String, Vec<u8>>, BTreeMap<String, String>);

struct TreeEntry {
    mode: String,
    oid: String,
    path: String,
}

/// Blob entries of one tree (`ls-tree -r`); an empty list when the tree cannot be listed.
fn tree_entries(repo: &Repo, tree: &str) -> Result<Vec<TreeEntry>> {
    let r = repo.git_with(
        &["ls-tree", "-r", "-z", "--full-tree", tree],
        &GitCallOptions::expect_fail(),
    )?;
    if r.code != 0 {
        return Ok(Vec::new());
    }
    let text = String::from_utf8_lossy(&r.stdout);
    let mut entries = Vec::new();
    for record in text.split('\0') {
        let Some((meta, path)) = record.split_once('\t') else {
            continue;
        };
        let mut parts = meta.split(' ');
        let (mode, kind, oid) = (
            parts.next().unwrap_or_default(),
            parts.next().unwrap_or_default(),
            parts.next().unwrap_or_default(),
        );
        if kind == "blob" {
            entries.push(TreeEntry {
                mode: mode.to_owned(),
                oid: oid.to_owned(),
                path: path.to_owned(),
            });
        }
    }
    Ok(entries)
}

/// File contents (`"<commit>:<path>"` to bytes, plus non-default modes) of `commits`. Each
/// commit's tree is listed once (commits sharing a tree share the listing) and each blob is
/// read once.
fn blobs_of(repo: &Repo, commits: &[&SnapshotCommit]) -> Result<Contents> {
    let mut blobs = BTreeMap::new();
    let mut modes = BTreeMap::new();
    let mut by_tree: HashMap<String, Vec<TreeEntry>> = HashMap::new();
    let mut by_oid: HashMap<String, Vec<u8>> = HashMap::new();
    for commit in commits {
        if !by_tree.contains_key(&commit.tree) {
            let entries = tree_entries(repo, &commit.tree)?;
            by_tree.insert(commit.tree.clone(), entries);
        }
        for entry in by_tree
            .get(&commit.tree)
            .map(Vec::as_slice)
            .unwrap_or_default()
        {
            let bytes = if let Some(bytes) = by_oid.get(&entry.oid) {
                bytes.clone()
            } else {
                let bytes = repo.git(&["cat-file", "blob", &entry.oid])?.stdout;
                by_oid.insert(entry.oid.clone(), bytes.clone());
                bytes
            };
            let key = blob_key(&commit.oid, &entry.path);
            if entry.mode != "100644" {
                modes.insert(key.clone(), entry.mode.clone());
            }
            blobs.insert(key, bytes);
        }
    }
    Ok((blobs, modes))
}

/// The snapshot of `repo` as the read model's structural `FixtureSnapshot` (the same camelCase
/// JSON as git-fixtures' `ScenarioData`).
pub(crate) fn fixture_snapshot(repo: &Repo) -> Result<FixtureSnapshot> {
    let snapshot = repo.snapshot()?;
    serde_json::to_value(&snapshot)
        .and_then(serde_json::from_value)
        .map_err(|e| AppError::internal(format!("fixture snapshot: {e}")))
}

/// Where `repo` lives, for `scenario_from_snapshot`.
pub(crate) fn location_of(repo: &Repo) -> SnapshotLocation {
    let text = |p: &std::path::Path| p.to_string_lossy().into_owned();
    SnapshotLocation {
        path: text(repo.path()),
        git_dir: text(repo.git_dir()),
        common_dir: text(repo.common_dir()),
    }
}

/// The scenario data of `repo` with the file contents of every commit (HEAD's only beyond
/// [`MAX_COMMITS_WITH_BLOBS`] commits).
///
/// # Errors
///
/// A git failure while snapshotting or reading blobs.
pub fn scenario_data_of_repo(repo: &Repo) -> Result<ScenarioData> {
    let snapshot = fixture_snapshot(repo)?;
    let head_oid = snapshot.state.head.oid.clone();
    let wanted: Vec<&SnapshotCommit> = if snapshot.commits.len() <= MAX_COMMITS_WITH_BLOBS {
        snapshot.commits.iter().collect()
    } else {
        snapshot
            .commits
            .iter()
            .filter(|c| Some(&c.oid) == head_oid.as_ref())
            .collect()
    };
    let (blobs, modes) = blobs_of(repo, &wanted)?;
    let mut data = scenario_from_snapshot(
        &snapshot,
        &location_of(repo),
        FromSnapshotOptions {
            blobs,
            ..FromSnapshotOptions::default()
        },
    );
    if !modes.is_empty() {
        data.modes = modes;
    }
    Ok(data)
}

/// Snapshots `repo` into an `InMemoryReadModel` with the file contents of every commit (TS
/// `readModelOfRepo`; HEAD's only beyond [`MAX_COMMITS_WITH_BLOBS`] commits). The model's
/// `RepositoryInfo` is the snapshot's default (real paths).
///
/// # Errors
///
/// A git failure while snapshotting or reading blobs.
pub fn read_model_of_repo(repo: &Repo) -> Result<InMemoryReadModel> {
    Ok(InMemoryReadModel::new(&scenario_data_of_repo(repo)?))
}
