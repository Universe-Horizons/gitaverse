//! Persisted workspace model: the serde types are the stored document (TS zod schemas, `.strict()`,
//! so unknown keys are refused), their `issue()` the rules zod checked beyond the structure; the
//! public view types ([`Workspace`], [`WorkspaceRepo`]) are what the services return. Port of
//! `workspaces/model.ts`.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::doc_slot::SlotDoc;
use crate::errors::js_len;

/// Schema version written by this build (TS `WORKSPACES_SCHEMA_VERSION`).
pub const WORKSPACES_SCHEMA_VERSION: u64 = 1;
/// Store document name (TS `workspacesDocumentName`).
pub const WORKSPACES_DOCUMENT_NAME: &str = "workspaces/workspaces";

/// Most workspaces (TS `MAX_WORKSPACES`).
pub const MAX_WORKSPACES: usize = 500;
/// Most repository records (TS `MAX_REPOS`, exported as `MAX_WORKSPACE_REPOS`).
pub const MAX_WORKSPACE_REPOS: usize = 10_000;
/// Most repositories per workspace (TS `MAX_REPOS_PER_WORKSPACE`, not in the TS barrel).
pub(crate) const MAX_REPOS_PER_WORKSPACE: usize = 5000;
/// Longest workspace name and alias, in UTF-16 code units (TS `MAX_NAME_LENGTH`, exported as
/// `MAX_WORKSPACE_NAME_LENGTH`).
pub const MAX_WORKSPACE_NAME_LENGTH: usize = 128;

const MAX_ID_LENGTH: usize = 96;
const MAX_PATH_LENGTH: usize = 4096;

/// How a workspace's membership is defined (TS `WorkspaceKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WorkspaceKind {
    /// Repositories added one by one.
    Manual,
    /// Every repository found below a synced folder.
    Folder,
    /// The folders of a VS Code `.code-workspace` file.
    CodeWorkspace,
}

impl WorkspaceKind {
    /// The TS string (`manual`, `folder`, `codeWorkspace`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Manual => "manual",
            Self::Folder => "folder",
            Self::CodeWorkspace => "codeWorkspace",
        }
    }
}

/// Every [`WorkspaceKind`] (TS `workspaceKinds`).
pub const WORKSPACE_KINDS: [WorkspaceKind; 3] = [
    WorkspaceKind::Manual,
    WorkspaceKind::Folder,
    WorkspaceKind::CodeWorkspace,
];

/// One known repository, shared by every workspace that lists it (TS `RepoRecord`, the zod
/// `repoRecordSchema`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RepoRecord {
    /// `^[a-z0-9][a-z0-9._-]*$`, 1 to 96 characters.
    pub id: String,
    /// Absolute path (1 to 4096 characters).
    pub path: String,
    /// Display name (1 to 128 characters).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// Shown among the favourites; a favourite record survives when no workspace lists it.
    pub favourite: bool,
    /// Unix milliseconds.
    pub added_at: u64,
}

impl RepoRecord {
    /// The first rule the record breaks (TS `repoRecordSchema` beyond the structure).
    pub fn issue(&self) -> Option<String> {
        id_issue(&self.id)
            .or_else(|| path_issue(&self.path))
            .or_else(|| {
                self.alias
                    .as_deref()
                    .and_then(|a| length_issue("alias", a, 1, MAX_WORKSPACE_NAME_LENGTH))
            })
    }
}

/// A stored workspace (TS `WorkspaceRecord`, the zod `workspaceRecordSchema`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceRecord {
    /// `^[a-z0-9][a-z0-9._-]*$`, 1 to 96 characters.
    pub id: String,
    /// 1 to 128 characters.
    pub name: String,
    /// How membership is defined.
    pub kind: WorkspaceKind,
    /// The synced folder or `.code-workspace` file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// `#rrggbb`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Hidden from the workspace list.
    pub hidden: bool,
    /// Shown among the favourites.
    pub favourite: bool,
    /// Display order.
    pub order: u64,
    /// Member repository ids (at most 5000), in stored order.
    pub repo_ids: Vec<String>,
    /// Paths removed by hand from a synced workspace; a sync does not bring them back.
    pub excluded: Vec<String>,
    /// Unix milliseconds.
    pub created_at: u64,
    /// Last sync (synced workspaces), Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synced_at: Option<u64>,
}

impl WorkspaceRecord {
    /// The first rule the record breaks (TS `workspaceRecordSchema` beyond the structure).
    pub fn issue(&self) -> Option<String> {
        if let Some(i) = id_issue(&self.id) {
            return Some(i);
        }
        if let Some(i) = length_issue("name", &self.name, 1, MAX_WORKSPACE_NAME_LENGTH) {
            return Some(i);
        }
        if let Some(i) = self.source.as_deref().and_then(path_issue) {
            return Some(i);
        }
        if let Some(c) = &self.color
            && !is_color(c)
        {
            return Some(format!("invalid color {c}"));
        }
        if self.repo_ids.len() > MAX_REPOS_PER_WORKSPACE {
            return Some(format!(
                "repoIds must contain at most {MAX_REPOS_PER_WORKSPACE} element(s)"
            ));
        }
        if let Some(i) = self.repo_ids.iter().find_map(|id| id_issue(id)) {
            return Some(i);
        }
        if self.excluded.len() > MAX_REPOS_PER_WORKSPACE {
            return Some(format!(
                "excluded must contain at most {MAX_REPOS_PER_WORKSPACE} element(s)"
            ));
        }
        self.excluded.iter().find_map(|p| path_issue(p))
    }
}

/// The stored document (TS `WorkspacesDocument`, the zod `workspacesDocumentSchema`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspacesDocument {
    /// Always [`WORKSPACES_SCHEMA_VERSION`].
    pub schema_version: u64,
    /// Every known repository (at most 10 000).
    pub repos: Vec<RepoRecord>,
    /// Every workspace (at most 500).
    pub workspaces: Vec<WorkspaceRecord>,
}

impl WorkspacesDocument {
    /// The empty document.
    pub fn empty() -> Self {
        Self {
            schema_version: WORKSPACES_SCHEMA_VERSION,
            repos: Vec::new(),
            workspaces: Vec::new(),
        }
    }

    /// The first rule the document breaks: field rules, then the TS `superRefine` (unique ids,
    /// no repository listed twice, no unknown repository).
    pub fn issue(&self) -> Option<String> {
        if self.schema_version != WORKSPACES_SCHEMA_VERSION {
            return Some(format!(
                "Invalid literal value, expected {WORKSPACES_SCHEMA_VERSION}"
            ));
        }
        if self.repos.len() > MAX_WORKSPACE_REPOS {
            return Some(format!(
                "repos must contain at most {MAX_WORKSPACE_REPOS} element(s)"
            ));
        }
        if self.workspaces.len() > MAX_WORKSPACES {
            return Some(format!(
                "workspaces must contain at most {MAX_WORKSPACES} element(s)"
            ));
        }
        if let Some(i) = self.repos.iter().find_map(RepoRecord::issue) {
            return Some(i);
        }
        if let Some(i) = self.workspaces.iter().find_map(WorkspaceRecord::issue) {
            return Some(i);
        }
        let mut repo_ids = HashSet::new();
        for r in &self.repos {
            if !repo_ids.insert(r.id.as_str()) {
                return Some(format!("duplicate repo id {}", r.id));
            }
        }
        let mut ws_ids = HashSet::new();
        for w in &self.workspaces {
            if !ws_ids.insert(w.id.as_str()) {
                return Some(format!("duplicate workspace id {}", w.id));
            }
            let unique: HashSet<&str> = w.repo_ids.iter().map(String::as_str).collect();
            if unique.len() != w.repo_ids.len() {
                return Some(format!("workspace {} lists a repository twice", w.id));
            }
            if let Some(id) = w.repo_ids.iter().find(|id| !repo_ids.contains(id.as_str())) {
                return Some(format!("workspace {} lists unknown repo {id}", w.id));
            }
        }
        None
    }

    /// Parses a stored document: the structure (serde), then [`issue`](Self::issue).
    ///
    /// # Errors
    ///
    /// The reason, worded like the first zod issue.
    pub fn from_json(value: &Value) -> Result<Self, String> {
        let doc: Self = serde_json::from_value(value.clone()).map_err(|e| e.to_string())?;
        match doc.issue() {
            Some(reason) => Err(reason),
            None => Ok(doc),
        }
    }
}

impl SlotDoc for WorkspacesDocument {
    fn issue(&self) -> Option<String> {
        Self::issue(self)
    }
}

fn length_issue(field: &str, s: &str, min: usize, max: usize) -> Option<String> {
    let n = js_len(s);
    if n < min {
        Some(format!("{field} must contain at least {min} character(s)"))
    } else if n > max {
        Some(format!("{field} must contain at most {max} character(s)"))
    } else {
        None
    }
}

/// `^[a-z0-9][a-z0-9._-]*$`, 1 to 96 characters.
fn id_issue(id: &str) -> Option<String> {
    if let Some(i) = length_issue("id", id, 1, MAX_ID_LENGTH) {
        return Some(i);
    }
    let b = id.as_bytes();
    let first = b
        .first()
        .is_some_and(|c| c.is_ascii_lowercase() || c.is_ascii_digit());
    let rest = b
        .iter()
        .skip(1)
        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, b'.' | b'_' | b'-'));
    (!(first && rest)).then(|| format!("invalid id {id}"))
}

fn path_issue(path: &str) -> Option<String> {
    length_issue("path", path, 1, MAX_PATH_LENGTH)
}

/// `#rrggbb` (TS `colorSchema`).
pub(crate) fn is_color(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 7 && b[0] == b'#' && b[1..].iter().all(u8::is_ascii_hexdigit)
}

/// A repository of a workspace as returned by the services (TS `WorkspaceRepo`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceRepo {
    /// The record id.
    pub id: String,
    /// The path.
    pub path: String,
    /// The display name set by the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alias: Option<String>,
    /// The alias, else the folder name.
    pub name: String,
    /// Shown among the favourites.
    pub favourite: bool,
    /// Only set when the listing checked the file system (`ListOptions::check_missing`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missing: Option<bool>,
}

/// A workspace with its repositories, in stored order (TS `Workspace`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Workspace {
    /// The id.
    pub id: String,
    /// The name.
    pub name: String,
    /// How membership is defined.
    pub kind: WorkspaceKind,
    /// The synced folder or `.code-workspace` file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// `#rrggbb`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Hidden from the workspace list.
    pub hidden: bool,
    /// Shown among the favourites.
    pub favourite: bool,
    /// Display order.
    pub order: u64,
    /// The repositories.
    pub repos: Vec<WorkspaceRepo>,
    /// Repositories removed by hand from a synced workspace.
    pub excluded: Vec<String>,
    /// Unix milliseconds.
    pub created_at: u64,
    /// Last sync, Unix milliseconds.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub synced_at: Option<u64>,
}

/// `base` as a slug made unique among `taken` with a numeric suffix (`app`, `app-2`, ...):
/// lower case, compatibility-decomposed without marks, runs of other characters as `-`,
/// at most 48 characters, `fallback` when nothing is left (TS `uniqueId`).
pub(crate) fn unique_id(base: &str, fallback: &str, taken: &HashSet<String>) -> String {
    let mut slug = String::with_capacity(base.len());
    let mut gap = false;
    for c in base
        .to_lowercase()
        .nfkd()
        .filter(|c| !is_combining_mark(*c))
    {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if gap && !slug.is_empty() {
                slug.push('-');
            }
            gap = false;
            slug.push(c);
        } else {
            gap = true;
        }
    }
    // Leading and trailing runs were trimmed above; the cut may leave a trailing `-`, as in TS.
    slug.truncate(48);
    if slug.is_empty() {
        fallback.clone_into(&mut slug);
    }
    let mut id = slug.clone();
    let mut i = 2_u64;
    while taken.contains(&id) {
        id = format!("{slug}-{i}");
        i += 1;
    }
    id
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn round_trips_the_json_a_ts_build_writes() {
        let stored = json!({
            "schemaVersion": 1,
            "repos": [
                {"id": "app", "path": "/p/app", "alias": "App", "favourite": true, "addedAt": 5},
                {"id": "lib", "path": "/p/lib", "favourite": false, "addedAt": 6}
            ],
            "workspaces": [{
                "id": "w", "name": "W", "kind": "codeWorkspace", "source": "/w/t.code-workspace",
                "color": "#aabbcc", "hidden": false, "favourite": true, "order": 0,
                "repoIds": ["app", "lib"], "excluded": ["/x"], "createdAt": 1, "syncedAt": 2
            }]
        });
        let doc = WorkspacesDocument::from_json(&stored).unwrap();
        assert_eq!(doc.workspaces[0].kind, WorkspaceKind::CodeWorkspace);
        assert_eq!(serde_json::to_value(&doc).unwrap(), stored);
    }

    #[test]
    fn refuses_unknown_keys_and_broken_rules() {
        let base = || {
            json!({
                "schemaVersion": 1,
                "repos": [{"id": "app", "path": "/p/app", "favourite": false, "addedAt": 5}],
                "workspaces": [{
                    "id": "w", "name": "W", "kind": "manual", "hidden": false, "favourite": false,
                    "order": 0, "repoIds": ["app"], "excluded": [], "createdAt": 1
                }]
            })
        };
        assert!(WorkspacesDocument::from_json(&base()).is_ok());
        let mut extra = base();
        extra["other"] = json!(1);
        assert!(WorkspacesDocument::from_json(&extra).is_err());
        let mut ghost = base();
        ghost["workspaces"][0]["repoIds"] = json!(["ghost"]);
        assert_eq!(
            WorkspacesDocument::from_json(&ghost).unwrap_err(),
            "workspace w lists unknown repo ghost"
        );
        let mut twice = base();
        twice["workspaces"][0]["repoIds"] = json!(["app", "app"]);
        assert!(
            WorkspacesDocument::from_json(&twice)
                .unwrap_err()
                .contains("twice")
        );
        let mut dup = base();
        let first = dup["repos"][0].clone();
        dup["repos"].as_array_mut().unwrap().push(first);
        assert!(
            WorkspacesDocument::from_json(&dup)
                .unwrap_err()
                .contains("duplicate repo")
        );
        let mut dup_ws = base();
        let first = dup_ws["workspaces"][0].clone();
        dup_ws["workspaces"].as_array_mut().unwrap().push(first);
        assert!(
            WorkspacesDocument::from_json(&dup_ws)
                .unwrap_err()
                .contains("duplicate workspace")
        );
        let mut bad_id = base();
        bad_id["repos"][0]["id"] = json!("-x");
        bad_id["workspaces"][0]["repoIds"] = json!(["-x"]);
        assert!(
            WorkspacesDocument::from_json(&bad_id)
                .unwrap_err()
                .contains("invalid id")
        );
        let mut colour = base();
        colour["workspaces"][0]["color"] = json!("red");
        assert!(WorkspacesDocument::from_json(&colour).is_err());
        let mut version = base();
        version["schemaVersion"] = json!(2);
        assert!(WorkspacesDocument::from_json(&version).is_err());
        let mut negative = base();
        negative["repos"][0]["addedAt"] = json!(-1);
        assert!(WorkspacesDocument::from_json(&negative).is_err());
        let mut empty_name = base();
        empty_name["workspaces"][0]["name"] = json!("");
        assert!(WorkspacesDocument::from_json(&empty_name).is_err());
        let mut long_alias = base();
        long_alias["repos"][0]["alias"] = json!("x".repeat(129));
        assert!(WorkspacesDocument::from_json(&long_alias).is_err());
        let mut empty_path = base();
        empty_path["workspaces"][0]["excluded"] = json!([""]);
        assert!(WorkspacesDocument::from_json(&empty_path).is_err());
    }

    #[test]
    fn kinds_and_colours() {
        let names: Vec<&str> = WORKSPACE_KINDS.iter().map(|k| k.as_str()).collect();
        assert_eq!(names, ["manual", "folder", "codeWorkspace"]);
        assert!(is_color("#A0b1C2"));
        assert!(!is_color("#abc"));
        assert!(!is_color("aabbccd"));
    }
}
