//! Observable state and snapshots of a repository (port of `state.ts` and the records of
//! `types.ts`).
//!
//! [`ObservableState`] is what a correct engine must leave identical (undo checks, contract
//! suites); [`ScenarioData`] is a plain-data description of a whole repository that in-memory
//! fakes load, so a contract suite can bind the same scenario to real git and to a fake. Both
//! serialise to the TypeScript JSON shape (camelCase, optional fields omitted).

use std::collections::BTreeMap;
use std::path::Path;

use gitaverse_domain::ObjectFormat;
use gitaverse_kernel::Result;
use serde::{Deserialize, Serialize};

use crate::error::IoContext as _;
use crate::git_runner::text;
use crate::hash::{sha1_hex, sha256_hex};
use crate::repo::{GitCallOptions, Repo};

/// What `HEAD` is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HeadKind {
    /// On a born branch.
    Branch,
    /// On a branch without commits (or no `HEAD` commit at all).
    Unborn,
    /// Detached at a commit.
    Detached,
}

/// `HEAD` of an [`ObservableState`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeadState {
    /// Branch, unborn or detached.
    pub kind: HeadKind,
    /// The symbolic ref (`refs/heads/...`), unless detached.
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub ref_name: Option<String>,
    /// The commit `HEAD` resolves to, unless unborn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oid: Option<String>,
}

impl HeadState {
    /// On branch `ref_name` at `oid`.
    pub fn branch(ref_name: impl Into<String>, oid: impl Into<String>) -> Self {
        Self {
            kind: HeadKind::Branch,
            ref_name: Some(ref_name.into()),
            oid: Some(oid.into()),
        }
    }

    /// On the unborn branch `ref_name`.
    pub fn unborn(ref_name: impl Into<String>) -> Self {
        Self {
            kind: HeadKind::Unborn,
            ref_name: Some(ref_name.into()),
            oid: None,
        }
    }

    /// Detached at `oid`.
    pub fn detached(oid: impl Into<String>) -> Self {
        Self {
            kind: HeadKind::Detached,
            ref_name: None,
            oid: Some(oid.into()),
        }
    }
}

/// The observable part of a repository: what a correct engine must report identically.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ObservableState {
    /// `HEAD`.
    pub head: HeadState,
    /// Every ref (`refs/...`) to the object it points at (annotated tags point at the tag
    /// object).
    pub refs: BTreeMap<String, String>,
    /// `git ls-files -s` entries: `<mode> <oid> <stage>\t<path>`; empty for bare repositories.
    pub index: Vec<String>,
    /// Path to the blob id of the raw worktree bytes of every tracked, existing, non-gitlink
    /// file.
    pub tracked_hashes: BTreeMap<String, String>,
}

/// Author or committer of a [`ScenarioCommit`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScenarioSignature {
    /// Name.
    pub name: String,
    /// E-mail address.
    pub email: String,
    /// Unix seconds.
    pub time: i64,
}

/// A commit of a [`ScenarioData`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScenarioCommit {
    /// Commit id.
    pub oid: String,
    /// Parent ids, first parent first.
    pub parents: Vec<String>,
    /// Tree id.
    pub tree: String,
    /// Author.
    pub author: ScenarioSignature,
    /// Committer.
    pub committer: ScenarioSignature,
    /// The raw message (`%B`).
    pub message: String,
}

/// A tag of a [`ScenarioData`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScenarioTag {
    /// Short name (`v1.0.0`).
    pub name: String,
    /// Object the ref points at (the tag object when annotated).
    pub oid: String,
    /// The commit the tag finally points at.
    pub target: String,
    /// Whether this is an annotated tag.
    pub annotated: bool,
}

/// A stash entry of a [`ScenarioData`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScenarioStash {
    /// `stash@{n}`.
    #[serde(rename = "ref")]
    pub ref_name: String,
    /// The stash commit.
    pub oid: String,
    /// The reflog subject.
    pub message: String,
}

/// A worktree of a [`ScenarioData`] (`git worktree list --porcelain`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScenarioWorktree {
    /// Absolute path as git reports it.
    pub path: String,
    /// Checked-out commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    /// Checked-out branch (`refs/heads/...`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// Detached `HEAD`.
    pub detached: bool,
    /// The bare main repository.
    pub bare: bool,
    /// Locked worktree.
    pub locked: bool,
}

/// An entry of the `HEAD` tree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScenarioTreeEntry {
    /// Octal mode (`100644`, `160000`, ...).
    pub mode: String,
    /// Object type (`blob`, `commit`).
    #[serde(rename = "type")]
    pub kind: String,
    /// Object id.
    pub oid: String,
}

/// A gitlink of the index.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScenarioSubmodule {
    /// Submodule path.
    pub path: String,
    /// The commit recorded there.
    pub oid: String,
}

/// A plain-data description of a built repository. In-memory fakes load it, so a contract
/// suite can bind the same scenario to real git and to the fake.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScenarioData {
    /// Object format.
    pub object_format: ObjectFormat,
    /// Bare repository.
    pub bare: bool,
    /// Shallow repository.
    pub shallow: bool,
    /// Commit labels of the builder to their ids.
    pub labels: BTreeMap<String, String>,
    /// The observable state.
    pub state: ObservableState,
    /// Every commit reachable from branches, tags, remotes (and a detached `HEAD`), in
    /// topological order.
    pub commits: Vec<ScenarioCommit>,
    /// Tags.
    pub tags: Vec<ScenarioTag>,
    /// Stash entries, newest first.
    pub stashes: Vec<ScenarioStash>,
    /// Worktrees, the main one first.
    pub worktrees: Vec<ScenarioWorktree>,
    /// Gitlinks of the index: submodule path and the commit recorded there.
    pub submodules: Vec<ScenarioSubmodule>,
    /// Remote name to URL.
    pub remotes: BTreeMap<String, String>,
    /// Files of the `HEAD` tree (empty when unborn).
    pub head_tree: BTreeMap<String, ScenarioTreeEntry>,
}

/// Hash of `blob <len>\0<content>` in the repository's object format: the id git gives the
/// content.
pub fn blob_oid(content: &[u8], format: ObjectFormat) -> String {
    let header = format!("blob {}\0", content.len());
    match format {
        ObjectFormat::Sha1 => sha1_hex(&[header.as_bytes(), content]),
        ObjectFormat::Sha256 => sha256_hex(&[header.as_bytes(), content]),
    }
}

fn decode(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn git(repo: &Repo, args: &[&str]) -> Result<String> {
    Ok(decode(&repo.git(args)?.stdout))
}

fn head_of(repo: &Repo) -> Result<HeadState> {
    let sym = repo.git_with(
        &["symbolic-ref", "-q", "HEAD"],
        &GitCallOptions::expect_fail(),
    )?;
    let oid = repo.git_with(
        &["rev-parse", "--verify", "-q", "HEAD"],
        &GitCallOptions::expect_fail(),
    )?;
    let ref_name = (sym.code == 0).then(|| text(&sym));
    let id = (oid.code == 0).then(|| text(&oid));
    Ok(match (ref_name, id) {
        (Some(r), Some(id)) => HeadState::branch(r, id),
        (Some(r), None) => HeadState::unborn(r),
        (None, Some(id)) => HeadState::detached(id),
        (None, None) => HeadState {
            kind: HeadKind::Unborn,
            ref_name: None,
            oid: None,
        },
    })
}

fn all_refs(repo: &Repo) -> Result<BTreeMap<String, String>> {
    let out = git(repo, &["for-each-ref", "--format=%(objectname) %(refname)"])?;
    Ok(out
        .split('\n')
        .filter(|l| !l.is_empty())
        .filter_map(|l| l.split_once(' '))
        .map(|(oid, name)| (name.to_owned(), oid.to_owned()))
        .collect())
}

/// `ls-files -s` lines of the index; empty for bare repositories.
fn index_lines(repo: &Repo) -> Result<Vec<String>> {
    if repo.is_bare() {
        return Ok(Vec::new());
    }
    let out = git(repo, &["ls-files", "-s", "-z"])?;
    Ok(out
        .split('\0')
        .filter(|l| !l.is_empty())
        .map(str::to_owned)
        .collect())
}

fn hash_tracked(repo: &Repo, lines: &[String]) -> Result<BTreeMap<String, String>> {
    let mut hashes = BTreeMap::new();
    for line in lines {
        let Some((meta, path)) = line.split_once('\t') else {
            continue;
        };
        if meta.starts_with("160000") {
            continue;
        }
        let abs = path
            .split('/')
            .fold(repo.path().to_path_buf(), |p, s| p.join(s));
        let Some(bytes) = worktree_bytes(&abs)? else {
            // A tracked file deleted from the worktree is simply absent from the hashes.
            continue;
        };
        hashes.insert(path.to_owned(), blob_oid(&bytes, repo.object_format()));
    }
    Ok(hashes)
}

/// The bytes git would hash for `abs`: the link target for a symbolic link, the content
/// otherwise; `None` when the file does not exist.
fn worktree_bytes(abs: &Path) -> Result<Option<Vec<u8>>> {
    let meta = match std::fs::symlink_metadata(abs) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).ctx("stat", abs),
    };
    if meta.file_type().is_symlink() {
        let target = std::fs::read_link(abs).ctx("read link", abs)?;
        return Ok(Some(link_bytes(&target)));
    }
    std::fs::read(abs).ctx("read", abs).map(Some)
}

#[cfg(unix)]
fn link_bytes(target: &Path) -> Vec<u8> {
    use std::os::unix::ffi::OsStrExt as _;
    target.as_os_str().as_bytes().to_vec()
}

#[cfg(not(unix))]
fn link_bytes(target: &Path) -> Vec<u8> {
    target.to_string_lossy().replace('\\', "/").into_bytes()
}

/// Observable state of `repo`: `HEAD`, refs, index entries and raw worktree hashes.
///
/// # Errors
///
/// [`ErrorCode::GitFailed`](gitaverse_kernel::ErrorCode::GitFailed) when a git query fails,
/// [`ErrorCode::Io`](gitaverse_kernel::ErrorCode::Io) when a tracked file cannot be read.
pub fn observable_state(repo: &Repo) -> Result<ObservableState> {
    let index = index_lines(repo)?;
    let tracked_hashes = hash_tracked(repo, &index)?;
    Ok(ObservableState {
        head: head_of(repo)?,
        refs: all_refs(repo)?,
        index,
        tracked_hashes,
    })
}

const FIELD: char = '\u{1f}';

fn commits_of(repo: &Repo, state: &ObservableState) -> Result<Vec<ScenarioCommit>> {
    let detached = state.head.kind == HeadKind::Detached;
    if state.refs.is_empty() && !detached {
        return Ok(Vec::new());
    }
    let mut args = vec![
        "log",
        "-z",
        "--topo-order",
        "--format=%H%x1f%P%x1f%an%x1f%ae%x1f%at%x1f%cn%x1f%ce%x1f%ct%x1f%T%x1f%B",
        "--branches",
        "--tags",
        "--remotes",
    ];
    if detached {
        args.push("HEAD");
    }
    let r = repo.git_with(&args, &GitCallOptions::expect_fail())?;
    if r.code != 0 {
        return Ok(Vec::new());
    }
    let out = decode(&r.stdout);
    let mut commits = Vec::new();
    for rec in out.split('\0').filter(|r| !r.is_empty()) {
        let f: Vec<&str> = rec.split(FIELD).collect();
        let (Some(oid), Some(tree)) = (f.first(), f.get(8)) else {
            continue;
        };
        let field = |i: usize| f.get(i).copied().unwrap_or_default().to_owned();
        let time = |i: usize| f.get(i).and_then(|t| t.parse().ok()).unwrap_or_default();
        commits.push(ScenarioCommit {
            oid: (*oid).to_owned(),
            parents: field(1)
                .split(' ')
                .filter(|p| !p.is_empty())
                .map(str::to_owned)
                .collect(),
            tree: (*tree).to_owned(),
            author: ScenarioSignature {
                name: field(2),
                email: field(3),
                time: time(4),
            },
            committer: ScenarioSignature {
                name: field(5),
                email: field(6),
                time: time(7),
            },
            message: f.get(9..).map(|m| m.join("\u{1f}")).unwrap_or_default(),
        });
    }
    Ok(commits)
}

fn tags_of(repo: &Repo) -> Result<Vec<ScenarioTag>> {
    let out = git(
        repo,
        &[
            "for-each-ref",
            "--format=%(refname:strip=2) %(objectname) %(objecttype) %(*objectname)",
            "refs/tags",
        ],
    )?;
    let mut tags = Vec::new();
    for line in out.split('\n').filter(|l| !l.is_empty()) {
        let mut parts = line.split(' ');
        let (Some(name), Some(oid)) = (parts.next(), parts.next()) else {
            continue;
        };
        let annotated = parts.next() == Some("tag");
        let peeled = parts.next().filter(|p| !p.is_empty());
        let target = match peeled {
            Some(p) if annotated => p,
            _ => oid,
        };
        tags.push(ScenarioTag {
            name: name.to_owned(),
            oid: oid.to_owned(),
            target: target.to_owned(),
            annotated,
        });
    }
    Ok(tags)
}

fn stashes_of(repo: &Repo) -> Result<Vec<ScenarioStash>> {
    // `git stash list` refuses to run in a bare repository; the reflog of refs/stash is the
    // same data.
    let r = repo.git_with(
        &["reflog", "show", "--format=%gd%x1f%H%x1f%gs", "refs/stash"],
        &GitCallOptions::expect_fail(),
    )?;
    let out = if r.code == 0 {
        decode(&r.stdout)
    } else {
        String::new()
    };
    let mut stashes = Vec::new();
    for line in out.split('\n').filter(|l| !l.is_empty()) {
        let mut parts = line.split(FIELD);
        let (Some(raw_ref), Some(oid)) = (parts.next(), parts.next()) else {
            continue;
        };
        let ref_name = match raw_ref.strip_prefix("refs/stash@") {
            Some(rest) => format!("stash@{rest}"),
            None => raw_ref.to_owned(),
        };
        stashes.push(ScenarioStash {
            ref_name,
            oid: oid.to_owned(),
            message: parts.collect::<Vec<_>>().join("\u{1f}"),
        });
    }
    Ok(stashes)
}

fn worktrees_of(repo: &Repo) -> Result<Vec<ScenarioWorktree>> {
    let out = git(repo, &["worktree", "list", "--porcelain"])?;
    let mut result = Vec::new();
    for block in out.split("\n\n").filter(|b| !b.trim().is_empty()) {
        let mut wt = ScenarioWorktree {
            path: String::new(),
            head: None,
            branch: None,
            detached: false,
            bare: false,
            locked: false,
        };
        for line in block.split('\n') {
            if let Some(path) = line.strip_prefix("worktree ") {
                path.clone_into(&mut wt.path);
            } else if let Some(head) = line.strip_prefix("HEAD ") {
                wt.head = Some(head.to_owned());
            } else if let Some(branch) = line.strip_prefix("branch ") {
                wt.branch = Some(branch.to_owned());
            } else if line == "detached" {
                wt.detached = true;
            } else if line == "bare" {
                wt.bare = true;
            } else if line.starts_with("locked") {
                wt.locked = true;
            }
        }
        result.push(wt);
    }
    Ok(result)
}

fn remotes_of(repo: &Repo) -> Result<BTreeMap<String, String>> {
    let r = repo.git_with(
        &["config", "--get-regexp", "^remote\\..*\\.url$"],
        &GitCallOptions::expect_fail(),
    )?;
    let mut remotes = BTreeMap::new();
    for line in decode(&r.stdout).split('\n') {
        // `^remote\.(.+)\.url (.*)$`: the greedy name ends at the last `.url `.
        let Some(rest) = line.strip_prefix("remote.") else {
            continue;
        };
        if let Some(i) = rest.rfind(".url ").filter(|i| *i > 0) {
            remotes.insert(rest[..i].to_owned(), rest[i + 5..].to_owned());
        }
    }
    Ok(remotes)
}

fn head_tree_of(
    repo: &Repo,
    state: &ObservableState,
) -> Result<BTreeMap<String, ScenarioTreeEntry>> {
    let mut tree = BTreeMap::new();
    if state.head.oid.is_none() {
        return Ok(tree);
    }
    let out = git(repo, &["ls-tree", "-r", "-z", "HEAD"])?;
    for rec in out.split('\0') {
        let Some((meta, path)) = rec.split_once('\t') else {
            continue;
        };
        let parts: Vec<&str> = meta.split(' ').collect();
        let word =
            |s: &str| !s.is_empty() && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'_');
        if let [mode, kind, oid] = parts[..]
            && !mode.is_empty()
            && mode.bytes().all(|b| b.is_ascii_digit())
            && word(kind)
            && word(oid)
        {
            tree.insert(
                path.to_owned(),
                ScenarioTreeEntry {
                    mode: mode.to_owned(),
                    kind: kind.to_owned(),
                    oid: oid.to_owned(),
                },
            );
        }
    }
    Ok(tree)
}

/// Full plain-data description of `repo` with the given commit `labels`.
///
/// # Errors
///
/// As [`observable_state`].
pub fn snapshot_of(repo: &Repo, labels: BTreeMap<String, String>) -> Result<ScenarioData> {
    let state = observable_state(repo)?;
    let shallow = text(&repo.git(&["rev-parse", "--is-shallow-repository"])?) == "true";
    let submodules = state
        .index
        .iter()
        .filter(|l| l.starts_with("160000 "))
        .map(|l| ScenarioSubmodule {
            path: l
                .split_once('\t')
                .map(|(_, p)| p)
                .unwrap_or_default()
                .to_owned(),
            oid: l.split(' ').nth(1).unwrap_or_default().to_owned(),
        })
        .collect();
    Ok(ScenarioData {
        object_format: repo.object_format(),
        bare: repo.is_bare(),
        shallow,
        labels,
        commits: commits_of(repo, &state)?,
        tags: tags_of(repo)?,
        stashes: stashes_of(repo)?,
        worktrees: worktrees_of(repo)?,
        submodules,
        remotes: remotes_of(repo)?,
        head_tree: head_tree_of(repo, &state)?,
        state,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn matches_git_for_the_empty_blob_and_for_hello() {
        assert_eq!(
            blob_oid(b"", ObjectFormat::Sha1),
            "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391"
        );
        assert_eq!(
            blob_oid(b"hello\n", ObjectFormat::Sha1),
            "ce013625030ba8dba906f756967f9e9ca394464a"
        );
    }

    #[test]
    fn uses_sha256_with_64_hex_digits_when_asked() {
        let oid = blob_oid(b"hello\n", ObjectFormat::Sha256);
        assert_eq!(oid.len(), 64);
        assert!(
            oid.bytes()
                .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        );
        assert_eq!(
            blob_oid(b"", ObjectFormat::Sha256),
            "473a0f4c3be8a93681a267e3b1e9a7dcda1185436fe141f7749120a303721813"
        );
    }

    proptest! {
        #[test]
        fn property_equals_sha1_over_the_git_blob_header_plus_content(
            bytes in proptest::collection::vec(any::<u8>(), 0..=300),
        ) {
            let mut whole = format!("blob {}\0", bytes.len()).into_bytes();
            whole.extend_from_slice(&bytes);
            prop_assert_eq!(blob_oid(&bytes, ObjectFormat::Sha1), sha1_hex(&[&whole]));
        }
    }

    #[test]
    fn records_serialise_to_the_typescript_shape() {
        let state = ObservableState {
            head: HeadState::unborn("refs/heads/main"),
            refs: BTreeMap::new(),
            index: Vec::new(),
            tracked_hashes: BTreeMap::new(),
        };
        assert_eq!(
            serde_json::to_value(&state).unwrap(),
            serde_json::json!({
                "head": { "kind": "unborn", "ref": "refs/heads/main" },
                "refs": {},
                "index": [],
                "trackedHashes": {}
            })
        );
        let entry = ScenarioTreeEntry {
            mode: "100644".into(),
            kind: "blob".into(),
            oid: "x".into(),
        };
        assert_eq!(
            serde_json::to_value(&entry).unwrap(),
            serde_json::json!({ "mode": "100644", "type": "blob", "oid": "x" })
        );
        let wt = ScenarioWorktree {
            path: "/w".into(),
            head: None,
            branch: Some("refs/heads/main".into()),
            detached: false,
            bare: false,
            locked: false,
        };
        let json = serde_json::to_value(&wt).unwrap();
        assert!(json.get("head").is_none());
        let back: ScenarioWorktree = serde_json::from_value(json).unwrap();
        assert_eq!(back, wt);
        assert_eq!(
            serde_json::to_value(HeadState::detached("abc")).unwrap(),
            serde_json::json!({ "kind": "detached", "oid": "abc" })
        );
    }
}
