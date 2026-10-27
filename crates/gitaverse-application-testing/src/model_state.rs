//! `ObservableState` derived from an in-memory scenario, for sessions without a real repository
//! (port of `model-state.ts`).

use std::collections::BTreeMap;

use gitaverse_git_fixtures::{HeadKind, HeadState, ObservableState, blob_oid};
use gitaverse_testing::read_model::ScenarioData;

/// The same four facts a real repository reports: HEAD, refs, index entries and the hashes of
/// tracked worktree files (TS `observableStateOfScenario`). The index defaults to HEAD's files,
/// the worktree to the index (as in `ScenarioData`).
///
/// `modes` is keyed like the files it describes: `"<commit>:<path>"` for a commit's files (the
/// default index), a bare path for `index` entries; a bare key wins.
pub fn observable_state_of_scenario(data: &ScenarioData) -> ObservableState {
    let format = data.repo.object_format;
    let refs: BTreeMap<String, String> = data
        .refs
        .iter()
        .map(|r| (r.name.as_str().to_owned(), r.oid.as_str().to_owned()))
        .collect();
    let head_ref = data.refs.iter().find(|r| r.is_head);
    let head = head_ref.map_or(
        HeadState {
            kind: HeadKind::Unborn,
            ref_name: None,
            oid: None,
        },
        |r| HeadState::branch(r.name.as_str(), r.oid.as_str()),
    );
    let mut head_files: BTreeMap<&str, &[u8]> = BTreeMap::new();
    if let Some(r) = head_ref {
        let prefix = format!("{}:", r.oid.as_str());
        for (key, bytes) in &data.blobs {
            if let Some(path) = key.strip_prefix(&prefix) {
                head_files.insert(path, bytes);
            }
        }
    }
    let index_files: BTreeMap<&str, &[u8]> = data.index.as_ref().map_or(head_files, |index| {
        index
            .iter()
            .map(|(p, b)| (p.as_str(), b.as_slice()))
            .collect()
    });
    let worktree: BTreeMap<&str, &[u8]> = data.worktree_files.as_ref().map_or_else(
        || index_files.clone(),
        |files| {
            files
                .iter()
                .map(|(p, b)| (p.as_str(), b.as_slice()))
                .collect()
        },
    );
    let mode_of = |path: &str| -> String {
        if let Some(mode) = data.modes.get(path) {
            return mode.clone();
        }
        if data.index.is_none()
            && let Some(r) = head_ref
            && let Some(mode) = data.modes.get(&format!("{}:{path}", r.oid.as_str()))
        {
            return mode.clone();
        }
        "100644".to_owned()
    };
    // BTreeMap keys are sorted by bytes, as JavaScript's default sort orders these paths.
    let index = index_files
        .iter()
        .map(|(path, bytes)| format!("{} {} 0\t{path}", mode_of(path), blob_oid(bytes, format)))
        .collect();
    let tracked_hashes = index_files
        .keys()
        .filter_map(|path| {
            worktree
                .get(path)
                .map(|bytes| ((*path).to_owned(), blob_oid(bytes, format)))
        })
        .collect();
    ObservableState {
        head,
        refs,
        index,
        tracked_hashes,
    }
}
