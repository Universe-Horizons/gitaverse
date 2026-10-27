//! Pure operations on the workspaces document. Every function returns a new document (the input
//! is never modified) and keeps the document invariants of [`WorkspacesDocument::issue`]: unique
//! ids, no unknown repository references, no repository listed twice in a workspace. Port of
//! `workspaces/doc-ops.ts`.

use std::collections::{HashMap, HashSet};

use unicode_normalization::UnicodeNormalization;

use crate::model::{
    RepoRecord, Workspace, WorkspaceKind, WorkspaceRecord, WorkspaceRepo, WorkspacesDocument,
    unique_id,
};
use crate::paths::{base_name, path_key_of};

/// A repository a synced workspace should contain.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct SyncEntry {
    pub(crate) path: String,
    /// Display name proposed by the source (a `.code-workspace` folder name).
    pub(crate) alias: Option<String>,
}

impl SyncEntry {
    pub(crate) fn at(path: impl Into<String>) -> Self {
        Self {
            path: path.into(),
            alias: None,
        }
    }
}

/// What a reconcile changed.
#[derive(Debug, Clone)]
pub(crate) struct ReconcileOutcome {
    pub(crate) doc: WorkspacesDocument,
    pub(crate) workspace_id: String,
    pub(crate) created: bool,
    /// Repositories newly listed / no longer listed in the workspace.
    pub(crate) added: Vec<String>,
    pub(crate) removed: Vec<String>,
}

/// Case-insensitive, normalised name comparison key (NFC, lower case).
pub(crate) fn name_key(name: &str) -> String {
    name.nfc().collect::<String>().to_lowercase()
}

/// The record for `path` (compared by path key), if any.
pub(crate) fn repo_by_path<'a>(doc: &'a WorkspacesDocument, path: &str) -> Option<&'a RepoRecord> {
    let key = path_key_of(path);
    doc.repos.iter().find(|r| path_key_of(&r.path) == key)
}

/// A workspace name that is unique (case-insensitively): `name`, `name (2)`, ...
pub(crate) fn unique_name(doc: &WorkspacesDocument, name: &str, ignore_id: Option<&str>) -> String {
    let taken: HashSet<String> = doc
        .workspaces
        .iter()
        .filter(|w| Some(w.id.as_str()) != ignore_id)
        .map(|w| name_key(&w.name))
        .collect();
    if !taken.contains(&name_key(name)) {
        return name.to_owned();
    }
    // At most `taken.len() + 1` candidates are needed: one of them is free.
    (2..=taken.len() + 2)
        .map(|i| format!("{name} ({i})"))
        .find(|candidate| !taken.contains(&name_key(candidate)))
        .unwrap_or_else(|| name.to_owned())
}

/// Drops repository records that no workspace lists and that are not favourites.
pub(crate) fn collect_garbage(doc: WorkspacesDocument) -> WorkspacesDocument {
    let used: HashSet<&str> = doc
        .workspaces
        .iter()
        .flat_map(|w| w.repo_ids.iter().map(String::as_str))
        .collect();
    if doc
        .repos
        .iter()
        .all(|r| used.contains(r.id.as_str()) || r.favourite)
    {
        return doc;
    }
    let repos = doc
        .repos
        .iter()
        .filter(|r| used.contains(r.id.as_str()) || r.favourite)
        .cloned()
        .collect();
    WorkspacesDocument { repos, ..doc }
}

/// Input of [`add_workspace`].
#[derive(Debug, Clone)]
pub(crate) struct NewWorkspace {
    pub(crate) name: String,
    pub(crate) kind: WorkspaceKind,
    pub(crate) source: Option<String>,
    pub(crate) color: Option<String>,
}

/// Appends a new empty workspace; the new document and the record.
pub(crate) fn add_workspace(
    doc: &WorkspacesDocument,
    spec: NewWorkspace,
    now: u64,
) -> (WorkspacesDocument, WorkspaceRecord) {
    let taken: HashSet<String> = doc.workspaces.iter().map(|w| w.id.clone()).collect();
    let record = WorkspaceRecord {
        id: unique_id(&spec.name, "workspace", &taken),
        name: spec.name,
        kind: spec.kind,
        source: spec.source,
        color: spec.color,
        hidden: false,
        favourite: false,
        order: doc
            .workspaces
            .iter()
            .map(|w| w.order + 1)
            .max()
            .unwrap_or(0),
        repo_ids: Vec::new(),
        excluded: Vec::new(),
        created_at: now,
        synced_at: None,
    };
    let mut next = doc.clone();
    next.workspaces.push(record.clone());
    (next, record)
}

/// What [`ensure_repo`] did.
#[derive(Debug, Clone)]
pub(crate) struct Ensured {
    pub(crate) doc: WorkspacesDocument,
    pub(crate) record: RepoRecord,
    #[cfg_attr(
        not(test),
        allow(dead_code, reason = "read by the tests (TS `created`)")
    )]
    pub(crate) created: bool,
}

/// Adds a repository record for `path` (an existing one is returned unchanged).
pub(crate) fn ensure_repo(
    doc: &WorkspacesDocument,
    path: &str,
    now: u64,
    alias: Option<String>,
) -> Ensured {
    if let Some(existing) = repo_by_path(doc, path) {
        return Ensured {
            doc: doc.clone(),
            record: existing.clone(),
            created: false,
        };
    }
    let taken: HashSet<String> = doc.repos.iter().map(|r| r.id.clone()).collect();
    let record = RepoRecord {
        id: unique_id(&base_name(path), "repo", &taken),
        path: path.to_owned(),
        alias,
        favourite: false,
        added_at: now,
    };
    let mut next = doc.clone();
    next.repos.push(record.clone());
    Ensured {
        doc: next,
        record,
        created: true,
    }
}

/// The synced workspace a reconcile makes (TS `{ kind, source, name }`).
#[derive(Debug, Clone)]
pub(crate) struct SyncedSpec {
    /// `Folder` or `CodeWorkspace`.
    pub(crate) kind: WorkspaceKind,
    pub(crate) source: String,
    pub(crate) name: String,
}

/// Makes the synced workspace (`kind`, `source`) list exactly `entries` (minus its excluded
/// paths), creating it when it does not exist. Existing repository records (and so favourites,
/// aliases and ids) are kept; records no longer used by any workspace are collected. With
/// `partial` (the entries come from a truncated scan) current members missing from `entries`
/// stay.
pub(crate) fn reconcile_synced(
    doc: &WorkspacesDocument,
    spec: &SyncedSpec,
    entries: &[SyncEntry],
    now: u64,
    partial: bool,
) -> ReconcileOutcome {
    let source_key = path_key_of(&spec.source);
    let mut working = doc.clone();
    let mut created = false;
    let found = working
        .workspaces
        .iter()
        .find(|w| {
            w.kind == spec.kind && w.source.as_deref().map(path_key_of) == Some(source_key.clone())
        })
        .cloned();
    let ws = if let Some(ws) = found {
        ws
    } else {
        let name = unique_name(&working, &spec.name, None);
        let (next, record) = add_workspace(
            &working,
            NewWorkspace {
                name,
                kind: spec.kind,
                source: Some(spec.source.clone()),
                color: None,
            },
            now,
        );
        working = next;
        created = true;
        record
    };
    let excluded: HashSet<String> = ws.excluded.iter().map(|p| path_key_of(p)).collect();
    // Indexed once: a scan can return thousands of entries against thousands of records.
    let mut by_key: HashMap<String, String> = working
        .repos
        .iter()
        .map(|r| (path_key_of(&r.path), r.id.clone()))
        .collect();
    let mut taken_ids: HashSet<String> = working.repos.iter().map(|r| r.id.clone()).collect();
    let mut new_records: Vec<RepoRecord> = Vec::new();
    let mut ids: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for entry in entries {
        let key = path_key_of(&entry.path);
        if excluded.contains(&key) || seen.contains(&key) {
            continue;
        }
        seen.insert(key.clone());
        let id = if let Some(id) = by_key.get(&key) {
            id.clone()
        } else {
            let record = RepoRecord {
                id: unique_id(&base_name(&entry.path), "repo", &taken_ids),
                path: entry.path.clone(),
                alias: entry.alias.clone(),
                favourite: false,
                added_at: now,
            };
            taken_ids.insert(record.id.clone());
            by_key.insert(key, record.id.clone());
            let id = record.id.clone();
            new_records.push(record);
            id
        };
        ids.push(id);
    }
    working.repos.extend(new_records);
    if partial {
        let listed: HashSet<String> = ids.iter().cloned().collect();
        for id in &ws.repo_ids {
            if !listed.contains(id) {
                ids.push(id.clone());
            }
        }
    }
    let previous: HashSet<&str> = ws.repo_ids.iter().map(String::as_str).collect();
    let next: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let added: Vec<String> = ids
        .iter()
        .filter(|id| !previous.contains(id.as_str()))
        .cloned()
        .collect();
    let removed: Vec<String> = ws
        .repo_ids
        .iter()
        .filter(|id| !next.contains(id.as_str()))
        .cloned()
        .collect();
    let workspace_id = ws.id.clone();
    let updated = WorkspaceRecord {
        repo_ids: ids,
        synced_at: Some(now),
        ..ws
    };
    for w in &mut working.workspaces {
        if w.id == workspace_id {
            *w = updated.clone();
        }
    }
    ReconcileOutcome {
        doc: collect_garbage(working),
        workspace_id,
        created,
        added,
        removed,
    }
}

/// The public view of a repository record.
pub(crate) fn repo_view(r: &RepoRecord, missing: Option<bool>) -> WorkspaceRepo {
    let base = base_name(&r.path);
    WorkspaceRepo {
        id: r.id.clone(),
        path: r.path.clone(),
        alias: r.alias.clone(),
        name: r.alias.clone().unwrap_or_else(|| {
            if base.is_empty() {
                r.path.clone()
            } else {
                base
            }
        }),
        favourite: r.favourite,
        missing,
    }
}

/// The public view of a workspace. `missing` maps repo ids to the file-system check, if made.
pub(crate) fn view_of(
    doc: &WorkspacesDocument,
    ws: &WorkspaceRecord,
    missing: Option<&HashMap<String, bool>>,
) -> Workspace {
    let by_id: HashMap<&str, &RepoRecord> = doc.repos.iter().map(|r| (r.id.as_str(), r)).collect();
    let repos = ws
        .repo_ids
        .iter()
        .filter_map(|id| {
            let r = by_id.get(id.as_str())?;
            Some(repo_view(r, missing.and_then(|m| m.get(id).copied())))
        })
        .collect();
    Workspace {
        id: ws.id.clone(),
        name: ws.name.clone(),
        kind: ws.kind,
        source: ws.source.clone(),
        color: ws.color.clone(),
        hidden: ws.hidden,
        favourite: ws.favourite,
        order: ws.order,
        repos,
        excluded: ws.excluded.clone(),
        created_at: ws.created_at,
        synced_at: ws.synced_at,
    }
}

#[cfg(test)]
#[path = "doc_ops_tests.rs"]
mod tests;
