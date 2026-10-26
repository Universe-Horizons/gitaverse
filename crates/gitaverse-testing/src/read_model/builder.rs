//! Fluent builder of [`ScenarioData`] (port of `read-model/scenario-builder.ts`). Object ids are
//! computed as git computes them (blobs, trees, commits, annotated tags), from counter-based
//! dates, so a scenario is deterministic, internally consistent and equal to what real git
//! builds for the same recipe in the isolated fixture environment.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use gitaverse_domain::{
    Commit, ConfigEntry, ConfigScope, HeadKind, HeadState, Identity, ObjectFormat, Oid, Ref,
    RefName, RefObjectType, RefTrack, RepoId, RepoPath, RepositoryInfo, RepositoryOperationState,
    Signature, StashRef, StatusCode, StatusEntry, StatusModes, TagAnnotation, UntrackedMode,
    UpstreamStatus, WorkingTreeStatus, Worktree, WorktreeFlag,
};

use super::commit_index::CommitIndex;
use super::git_objects::{
    CommitObject, TreeFile, build_trees, commit_id, commit_message, format_offset, object_id,
    split_message,
};
use super::scenario_data::{ScenarioData, blob_key, scenario_path};

/// 2024-01-01T00:00:00Z: the first date of a scenario (and of the fixture environment).
pub const SCENARIO_EPOCH_SECONDS: i64 = 1_704_067_200;

const DATE_STEP: i64 = 60;

type Files = BTreeMap<String, Vec<u8>>;

/// File changes of a builder step: content, or `None` to delete the file.
pub type FileChanges = Vec<(String, Option<Vec<u8>>)>;

/// Options of [`ScenarioBuilder::commit`] (TS `ScenarioCommitOptions`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScenarioCommit {
    /// Changes applied to the first parent's files, in order.
    pub files: FileChanges,
    /// Full message (`subject\n\nbody`); default: the label.
    pub message: Option<String>,
    /// Author (default: the builder's identity).
    pub author: Option<Identity>,
    /// Committer (default: the builder's identity).
    pub committer: Option<Identity>,
    /// Parent labels, branch names or oids; default: HEAD (none when unborn).
    pub parents: Option<Vec<String>>,
}

impl ScenarioCommit {
    /// No file changes and the defaults.
    pub fn new() -> Self {
        Self::default()
    }

    /// Writes `path`.
    #[must_use]
    pub fn file(mut self, path: &str, content: impl AsRef<[u8]>) -> Self {
        self.files
            .push((path.to_owned(), Some(content.as_ref().to_vec())));
        self
    }

    /// Deletes `path`.
    #[must_use]
    pub fn delete(mut self, path: &str) -> Self {
        self.files.push((path.to_owned(), None));
        self
    }

    /// Sets the message.
    #[must_use]
    pub fn message(mut self, message: &str) -> Self {
        self.message = Some(message.to_owned());
        self
    }

    /// Sets the author.
    #[must_use]
    pub fn author(mut self, author: Identity) -> Self {
        self.author = Some(author);
        self
    }

    /// Sets the committer.
    #[must_use]
    pub fn committer(mut self, committer: Identity) -> Self {
        self.committer = Some(committer);
        self
    }

    /// Sets the parents.
    #[must_use]
    pub fn parents(mut self, parents: &[&str]) -> Self {
        self.parents = Some(parents.iter().map(|p| (*p).to_owned()).collect());
        self
    }
}

/// A commit that writes `files` (`(path, content)` pairs).
pub fn files<C: AsRef<[u8]>>(entries: &[(&str, C)]) -> ScenarioCommit {
    entries
        .iter()
        .fold(ScenarioCommit::new(), |c, (p, content)| c.file(p, content))
}

/// File changes for `index`/`worktree`/`stash`: `(path, Some(content))` writes, `(path, None)`
/// deletes.
pub fn changes<C: AsRef<[u8]>>(entries: &[(&str, Option<C>)]) -> FileChanges {
    entries
        .iter()
        .map(|(p, c)| ((*p).to_owned(), c.as_ref().map(|c| c.as_ref().to_vec())))
        .collect()
}

/// Options of [`ScenarioBuilder::with_options`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScenarioBuilderOptions {
    /// Object format (default SHA-1).
    pub object_format: Option<ObjectFormat>,
    /// A bare repository.
    pub bare: bool,
    /// Worktree root (or the bare repository directory); default `/repo`.
    pub path: Option<String>,
    /// `RepositoryInfo::id`; default `scenario-repo`.
    pub id: Option<String>,
    /// Name of the initial (unborn) branch; default `main`.
    pub initial_branch: Option<String>,
    /// Unix seconds of the first date; default [`SCENARIO_EPOCH_SECONDS`].
    pub start_time: Option<i64>,
    /// Default author and committer; default `Fixture User <fixture@example.com>`.
    pub identity: Option<Identity>,
}

/// The text and people of a commit being made.
struct CommitText {
    message: Option<String>,
    author: Option<Identity>,
    committer: Option<Identity>,
}

#[derive(Debug, Clone)]
struct TagInfo {
    oid: Oid,
    peeled: Option<Oid>,
    annotation: Option<TagAnnotation>,
}

#[derive(Debug, Clone)]
enum HeadSpec {
    Branch(String),
    Detached(Oid),
}

/// Insert-ordered map with replace semantics (TS `Map`).
#[derive(Debug, Clone)]
struct Ordered<V>(Vec<(String, V)>);

impl<V> Default for Ordered<V> {
    fn default() -> Self {
        Self(Vec::new())
    }
}

impl<V> Ordered<V> {
    fn get(&self, key: &str) -> Option<&V> {
        self.0.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    fn set(&mut self, key: &str, value: V) {
        match self.0.iter_mut().find(|(k, _)| k == key) {
            Some(slot) => slot.1 = value,
            None => self.0.push((key.to_owned(), value)),
        }
    }

    fn contains(&self, key: &str) -> bool {
        self.get(key).is_some()
    }
}

/// Fluent scenario description (TS `scenarioBuilder()`): starts as an empty repository whose
/// HEAD is the unborn `main` branch. Every step returns the builder; steps that need a commit
/// panic without one (TS `RangeError`), as do duplicate labels and unknown revisions.
#[derive(Debug, Clone)]
pub struct ScenarioBuilder {
    format: ObjectFormat,
    bare: bool,
    path: String,
    id: String,
    identity: Identity,
    time: i64,
    labels: HashMap<String, Oid>,
    commits: Vec<Commit>,
    files: HashMap<Oid, Files>,
    branches: Ordered<Oid>,
    remotes: Ordered<Oid>,
    upstreams: HashMap<String, String>,
    tags: Ordered<TagInfo>,
    stashes: Vec<StashRef>,
    stash_files: HashMap<Oid, Files>,
    head: HeadSpec,
    index: Option<BTreeMap<String, Option<Vec<u8>>>>,
    worktree: Option<BTreeMap<String, Option<Vec<u8>>>>,
    entries: Option<Vec<StatusEntry>>,
    operation: RepositoryOperationState,
    config: Vec<ConfigEntry>,
    linked: Vec<Worktree>,
}

impl Default for ScenarioBuilder {
    fn default() -> Self {
        Self::new()
    }
}

fn ref_name(name: &str) -> RefName {
    RefName::parse(name).unwrap_or_else(|e| panic!("scenario_builder: invalid ref {name:?}: {e}"))
}

fn repo_path(path: &str) -> RepoPath {
    RepoPath::parse(path).unwrap_or_else(|e| panic!("scenario_builder: invalid path {path:?}: {e}"))
}

impl ScenarioBuilder {
    /// An empty SHA-1 repository at `/repo`.
    pub fn new() -> Self {
        Self::with_options(ScenarioBuilderOptions::default())
    }

    /// An empty repository with `options`.
    pub fn with_options(o: ScenarioBuilderOptions) -> Self {
        Self {
            format: o.object_format.unwrap_or(ObjectFormat::Sha1),
            bare: o.bare,
            path: o.path.unwrap_or_else(|| "/repo".to_owned()),
            id: o.id.unwrap_or_else(|| "scenario-repo".to_owned()),
            identity: o
                .identity
                .unwrap_or_else(|| Identity::new("Fixture User", "fixture@example.com")),
            time: o.start_time.unwrap_or(SCENARIO_EPOCH_SECONDS),
            labels: HashMap::new(),
            commits: Vec::new(),
            files: HashMap::new(),
            branches: Ordered::default(),
            remotes: Ordered::default(),
            upstreams: HashMap::new(),
            tags: Ordered::default(),
            stashes: Vec::new(),
            stash_files: HashMap::new(),
            head: HeadSpec::Branch(o.initial_branch.unwrap_or_else(|| "main".to_owned())),
            index: None,
            worktree: None,
            entries: None,
            operation: RepositoryOperationState::None,
            config: Vec::new(),
            linked: Vec::new(),
        }
    }

    fn next_signature(&self, who: Option<&Identity>) -> Signature {
        let who = who.unwrap_or(&self.identity);
        Signature {
            name: who.name.clone(),
            email: who.email.clone(),
            time: self.time,
            offset_minutes: 0,
        }
    }

    fn head_oid(&self) -> Option<Oid> {
        match &self.head {
            HeadSpec::Detached(oid) => Some(oid.clone()),
            HeadSpec::Branch(name) => self.branches.get(name).cloned(),
        }
    }

    fn rev(&self, x: &str) -> Oid {
        let strip = |prefix: &str| x.strip_prefix(prefix).unwrap_or(x);
        let tag = self.tags.get(strip("refs/tags/"));
        self.labels
            .get(x)
            .cloned()
            .or_else(|| self.branches.get(strip("refs/heads/")).cloned())
            .or_else(|| self.remotes.get(strip("refs/remotes/")).cloned())
            .or_else(|| tag.and_then(|t| t.peeled.clone()))
            .or_else(|| tag.map(|t| t.oid.clone()))
            .or_else(|| if x == "HEAD" { self.head_oid() } else { None })
            .or_else(|| {
                self.commits
                    .iter()
                    .find(|c| c.oid.as_str() == x)
                    .map(|c| c.oid.clone())
            })
            .unwrap_or_else(|| panic!("scenario_builder: unknown revision {x:?}"))
    }

    fn apply(base: &Files, changes: impl IntoIterator<Item = (String, Option<Vec<u8>>)>) -> Files {
        let mut out = base.clone();
        for (path, content) in changes {
            match content {
                None => {
                    out.remove(&path);
                }
                Some(c) => {
                    out.insert(path, c);
                }
            }
        }
        out
    }

    fn root_tree(&self, files: &Files) -> Oid {
        let tree_files: BTreeMap<String, TreeFile> = files
            .iter()
            .map(|(p, c)| {
                (
                    p.clone(),
                    TreeFile {
                        content: c.clone(),
                        mode: None,
                    },
                )
            })
            .collect();
        build_trees(self.format, &tree_files)
            .remove("")
            .map_or_else(|| panic!("scenario_builder: root tree missing"), |t| t.oid)
    }

    fn make_commit(
        &mut self,
        label: Option<&str>,
        parents: Vec<Oid>,
        files: Files,
        who: CommitText,
    ) -> Oid {
        let tree = self.root_tree(&files);
        let message = who
            .message
            .unwrap_or_else(|| label.unwrap_or("commit").to_owned());
        let split = split_message(&message);
        let author = self.next_signature(who.author.as_ref());
        let committer = self.next_signature(who.committer.as_ref());
        self.time += DATE_STEP;
        let raw = commit_message(&split.subject, &split.body);
        let oid = commit_id(
            self.format,
            &CommitObject {
                tree: &tree,
                parents: &parents,
                author: &author,
                committer: &committer,
                message: &raw,
            },
        );
        self.commits.push(Commit {
            oid: oid.clone(),
            tree,
            parents,
            author,
            committer,
            subject: split.subject,
            body: split.body,
            signature: None,
            trailers: None,
        });
        self.files.insert(oid.clone(), files);
        if let Some(label) = label {
            self.labels.insert(label.to_owned(), oid.clone());
        }
        oid
    }

    fn advance_head(&mut self, oid: Oid) {
        match &self.head {
            HeadSpec::Branch(name) => {
                let name = name.clone();
                self.branches.set(&name, oid);
            }
            HeadSpec::Detached(_) => self.head = HeadSpec::Detached(oid),
        }
    }

    /// A commit labelled `label` on HEAD (or on `o.parents`).
    #[must_use]
    pub fn commit(mut self, label: &str, o: ScenarioCommit) -> Self {
        assert!(
            !self.labels.contains_key(label),
            "scenario_builder: duplicate label {label}"
        );
        let ScenarioCommit {
            files,
            message,
            author,
            committer,
            parents,
        } = o;
        let parents: Vec<Oid> = match parents {
            None => self.head_oid().into_iter().collect(),
            Some(ps) => ps.iter().map(|p| self.rev(p)).collect(),
        };
        let base = parents
            .first()
            .and_then(|p| self.files.get(p))
            .cloned()
            .unwrap_or_default();
        let files = Self::apply(&base, files);
        let who = CommitText {
            message,
            author,
            committer,
        };
        let oid = self.make_commit(Some(label), parents, files, who);
        self.advance_head(oid);
        self
    }

    /// Creates `refs/heads/<name>` at `at` (label, branch or oid; default HEAD), optionally
    /// checking it out.
    #[must_use]
    pub fn branch(mut self, name: &str, at: Option<&str>, checkout: bool) -> Self {
        let at = match at {
            Some(a) => Some(self.rev(a)),
            None => self.head_oid(),
        };
        let at = at.unwrap_or_else(|| panic!("scenario_builder: branch {name} needs a commit"));
        self.branches.set(name, at);
        if checkout {
            self.head = HeadSpec::Branch(name.to_owned());
        }
        self
    }

    /// Attaches HEAD to branch `target`, or detaches it at a label/oid.
    #[must_use]
    pub fn checkout(mut self, target: &str) -> Self {
        let name = target.strip_prefix("refs/heads/").unwrap_or(target);
        self.head = if self.branches.contains(name) {
            HeadSpec::Branch(name.to_owned())
        } else {
            HeadSpec::Detached(self.rev(target))
        };
        self
    }

    /// A lightweight tag, or an annotated one when `message` is given, at `at` (default HEAD).
    #[must_use]
    pub fn tag(mut self, name: &str, at: Option<&str>, message: Option<&str>) -> Self {
        let target = match at {
            Some(a) => Some(self.rev(a)),
            None => self.head_oid(),
        };
        let target =
            target.unwrap_or_else(|| panic!("scenario_builder: tag {name} needs a commit"));
        let Some(message) = message else {
            self.tags.set(
                name,
                TagInfo {
                    oid: target,
                    peeled: None,
                    annotation: None,
                },
            );
            return self;
        };
        let tagger = self.next_signature(None);
        self.time += DATE_STEP;
        let split = split_message(message);
        let text = format!(
            "object {target}\ntype commit\ntag {name}\ntagger {} <{}> {} {}\n\n{}",
            tagger.name,
            tagger.email,
            tagger.time,
            format_offset(tagger.offset_minutes),
            commit_message(&split.subject, &split.body)
        );
        let oid = object_id(self.format, "tag", text.as_bytes());
        self.tags.set(
            name,
            TagInfo {
                oid,
                peeled: Some(target),
                annotation: Some(TagAnnotation {
                    tagger: Some(tagger),
                    subject: split.subject,
                    body: split.body,
                    signature: None,
                }),
            },
        );
        self
    }

    /// A merge commit of HEAD and `from`; files of `from` are overlaid on HEAD's (no
    /// conflicts). The default message is `Merge 'a', 'b'`.
    #[must_use]
    pub fn merge(mut self, label: &str, from: &[&str], message: Option<&str>) -> Self {
        let head = self
            .head_oid()
            .unwrap_or_else(|| panic!("scenario_builder: merge needs a commit on HEAD"));
        let others: Vec<Oid> = from.iter().map(|f| self.rev(f)).collect();
        let mut files = self.files.get(&head).cloned().unwrap_or_default();
        for other in &others {
            if let Some(theirs) = self.files.get(other) {
                files.extend(theirs.iter().map(|(k, v)| (k.clone(), v.clone())));
            }
        }
        let message = message.map_or_else(
            || {
                let names: Vec<String> = from.iter().map(|n| format!("'{n}'")).collect();
                format!("Merge {}", names.join(", "))
            },
            str::to_owned,
        );
        let mut parents = vec![head];
        parents.extend(others);
        let who = CommitText {
            message: Some(message),
            author: None,
            committer: None,
        };
        let oid = self.make_commit(Some(label), parents, files, who);
        self.advance_head(oid);
        self
    }

    /// Creates `refs/remotes/<remote>/<name>` at `at` (default HEAD).
    #[must_use]
    pub fn remote_branch(mut self, remote: &str, name: &str, at: Option<&str>) -> Self {
        let at = match at {
            Some(a) => Some(self.rev(a)),
            None => self.head_oid(),
        };
        let at = at.unwrap_or_else(|| panic!("scenario_builder: remote branch needs a commit"));
        self.remotes.set(&format!("{remote}/{name}"), at);
        self
    }

    /// Sets the upstream of branch `name` to `refs/remotes/<remote>/<remote_branch>` (default:
    /// the same name).
    #[must_use]
    pub fn upstream(mut self, name: &str, remote: &str, remote_branch: Option<&str>) -> Self {
        let branch = remote_branch.unwrap_or(name);
        self.upstreams
            .insert(name.to_owned(), format!("{remote}/{branch}"));
        self
    }

    fn make_stash_commit(&mut self, parents: &[Oid], files: Files, message: &str) -> Oid {
        let tree = self.root_tree(&files);
        let sig = self.next_signature(None);
        self.time += DATE_STEP;
        let raw = format!("{message}\n");
        let oid = commit_id(
            self.format,
            &CommitObject {
                tree: &tree,
                parents,
                author: &sig,
                committer: &sig,
                message: &raw,
            },
        );
        self.stash_files.insert(oid.clone(), files);
        oid
    }

    /// A stash entry on top of HEAD whose worktree commit holds `files` changed.
    #[must_use]
    pub fn stash(mut self, message: Option<&str>, files: FileChanges) -> Self {
        let head = self
            .head_oid()
            .unwrap_or_else(|| panic!("scenario_builder: stash needs a commit on HEAD"));
        let base = self.files.get(&head).cloned().unwrap_or_default();
        let branch = match &self.head {
            HeadSpec::Branch(name) => name.clone(),
            HeadSpec::Detached(_) => "(no branch)".to_owned(),
        };
        let subject = self
            .commits
            .iter()
            .find(|c| c.oid == head)
            .map(|c| c.subject.clone())
            .unwrap_or_default();
        let short = &head.as_str()[..7];
        let index_oid = self.make_stash_commit(
            std::slice::from_ref(&head),
            base.clone(),
            &format!("index on {branch}: {short} {subject}"),
        );
        let message = match message {
            None => format!("WIP on {branch}: {short} {subject}"),
            Some(m) => format!("On {branch}: {m}"),
        };
        let files = Self::apply(&base, files);
        let oid = self.make_stash_commit(&[head.clone(), index_oid.clone()], files, &message);
        for s in &mut self.stashes {
            s.index += 1;
        }
        self.stashes.insert(
            0,
            StashRef {
                index: 0,
                oid,
                base_oid: head,
                index_oid,
                untracked_oid: None,
                message,
                time: self.time - DATE_STEP,
            },
        );
        self
    }

    /// Staged content (overlaid on HEAD's files).
    #[must_use]
    pub fn index(mut self, files: FileChanges) -> Self {
        let map = self.index.get_or_insert_with(BTreeMap::new);
        map.extend(files);
        self
    }

    /// Worktree content (overlaid on the index).
    #[must_use]
    pub fn worktree(mut self, files: FileChanges) -> Self {
        let map = self.worktree.get_or_insert_with(BTreeMap::new);
        map.extend(files);
        self
    }

    /// Explicit status entries (replaces the derived ones).
    #[must_use]
    pub fn status_entries(mut self, entries: Vec<StatusEntry>) -> Self {
        self.entries = Some(entries);
        self
    }

    /// The operation in progress.
    #[must_use]
    pub fn operation(mut self, state: RepositoryOperationState) -> Self {
        self.operation = state;
        self
    }

    /// A config entry (`scope` default local).
    #[must_use]
    pub fn config(mut self, key: &str, value: &str, scope: Option<ConfigScope>) -> Self {
        let scope = scope.unwrap_or(ConfigScope::Local);
        let origin = match scope {
            ConfigScope::Local => format!("file:{}/config", self.git_dir()),
            ConfigScope::Global => "file:/home/test/.gitconfig".to_owned(),
            ConfigScope::System => "system:".to_owned(),
            ConfigScope::Worktree => "worktree:".to_owned(),
            ConfigScope::Command => "command:".to_owned(),
        };
        self.config.push(ConfigEntry {
            key: key.to_owned(),
            value: value.to_owned(),
            scope,
            origin,
        });
        self
    }

    /// A linked worktree at an absolute `path`, on `branch` or detached at `detach_at`
    /// (default HEAD); `locked` gives the lock reason (`""` for none).
    #[must_use]
    pub fn linked_worktree(
        mut self,
        path: &str,
        branch: Option<&str>,
        detach_at: Option<&str>,
        locked: Option<&str>,
    ) -> Self {
        let head = match branch {
            Some(b) => self.rev(b),
            None => self.rev(detach_at.unwrap_or("HEAD")),
        };
        self.linked.push(Worktree {
            path: repo_path(path),
            head: Some(head),
            branch: branch.map(|b| ref_name(&format!("refs/heads/{b}"))),
            is_bare: false,
            is_detached: branch.is_none(),
            locked: locked.map(|reason| WorktreeFlag {
                reason: (!reason.is_empty()).then(|| reason.to_owned()),
            }),
            prunable: None,
            is_main: false,
        });
        self
    }

    /// Object id of a commit label; panics for an unknown label.
    pub fn oid(&self, label: &str) -> Oid {
        self.labels
            .get(label)
            .cloned()
            .unwrap_or_else(|| panic!("scenario_builder: unknown label {label:?}"))
    }

    fn git_dir(&self) -> String {
        if self.bare {
            self.path.clone()
        } else {
            format!("{}/.git", self.path.trim_end_matches('/'))
        }
    }

    fn build_refs(&self, index: &CommitIndex, head_branch: Option<&str>) -> Vec<Ref> {
        let mut refs = Vec::new();
        for (name, oid) in &self.branches.0 {
            let up = self.upstreams.get(name);
            let linked = self.linked.iter().find(|w| {
                w.branch.as_ref().map(RefName::as_str) == Some(&format!("refs/heads/{name}"))
            });
            let track = up.map(|u| match self.remotes.get(u) {
                None => RefTrack {
                    ahead: 0,
                    behind: 0,
                    gone: Some(true),
                },
                Some(up_oid) => {
                    let ab = index.ahead_behind(oid, up_oid);
                    RefTrack {
                        ahead: ab.ahead,
                        behind: ab.behind,
                        gone: None,
                    }
                }
            });
            let is_head = Some(name.as_str()) == head_branch;
            let mut worktree_path = linked.map(|w| w.path.as_str().to_owned());
            if is_head && !self.bare {
                worktree_path = Some(self.path.clone());
            }
            refs.push(Ref {
                name: ref_name(&format!("refs/heads/{name}")),
                oid: oid.clone(),
                object_type: RefObjectType::Commit,
                peeled: None,
                is_head,
                upstream: up.map(|u| ref_name(&format!("refs/remotes/{u}"))),
                upstream_remote: up.map(|u| u.split('/').next().unwrap_or_default().to_owned()),
                track,
                worktree_path,
                annotation: None,
                ahead_behind_head: None,
            });
        }
        let plain = |name: String, oid: Oid| Ref {
            name: ref_name(&name),
            oid,
            object_type: RefObjectType::Commit,
            peeled: None,
            is_head: false,
            upstream: None,
            upstream_remote: None,
            track: None,
            worktree_path: None,
            annotation: None,
            ahead_behind_head: None,
        };
        for (name, oid) in &self.remotes.0 {
            refs.push(plain(format!("refs/remotes/{name}"), oid.clone()));
        }
        for (name, t) in &self.tags.0 {
            let mut r = plain(format!("refs/tags/{name}"), t.oid.clone());
            if t.peeled.is_some() {
                r.object_type = RefObjectType::Tag;
            }
            r.peeled.clone_from(&t.peeled);
            r.annotation.clone_from(&t.annotation);
            refs.push(r);
        }
        if let Some(top) = self.stashes.first() {
            refs.push(plain("refs/stash".to_owned(), top.oid.clone()));
        }
        refs.sort_by(|a, b| a.name.as_str().cmp(b.name.as_str()));
        refs
    }

    /// The scenario.
    pub fn build(&self) -> ScenarioData {
        let index = CommitIndex::new(&self.commits);
        let head_oid = self.head_oid();
        let head_branch = match &self.head {
            HeadSpec::Branch(name) => Some(name.as_str()),
            HeadSpec::Detached(_) => None,
        };
        let refs = self.build_refs(&index, head_branch);

        let mut blobs = BTreeMap::new();
        for (oid, files) in self.files.iter().chain(self.stash_files.iter()) {
            for (path, content) in files {
                blobs.insert(blob_key(oid.as_str(), path), content.clone());
            }
        }
        let head_files = head_oid
            .as_ref()
            .and_then(|h| self.files.get(h))
            .cloned()
            .unwrap_or_default();
        let index_files = self
            .index
            .as_ref()
            .map(|changes| Self::apply(&head_files, changes.clone()));
        let worktree_files = self.worktree.as_ref().map(|changes| {
            Self::apply(index_files.as_ref().unwrap_or(&head_files), changes.clone())
        });

        let head = match (&self.head, &head_oid) {
            (HeadSpec::Detached(oid), _) => HeadState {
                kind: HeadKind::Detached,
                ref_name: None,
                oid: Some(oid.clone()),
            },
            (HeadSpec::Branch(name), None) => HeadState {
                kind: HeadKind::Unborn,
                ref_name: Some(ref_name(&format!("refs/heads/{name}"))),
                oid: None,
            },
            (HeadSpec::Branch(name), Some(oid)) => HeadState {
                kind: HeadKind::Branch,
                ref_name: Some(ref_name(&format!("refs/heads/{name}"))),
                oid: Some(oid.clone()),
            },
        };
        let head_ref = refs.iter().find(|r| r.is_head);
        let upstream = head_ref.and_then(|r| match (&r.upstream, &r.track) {
            (Some(up), Some(track)) if track.gone != Some(true) => Some(UpstreamStatus {
                ref_name: up.clone(),
                ahead: track.ahead,
                behind: track.behind,
            }),
            _ => None,
        });
        let entries = self.entries.clone().unwrap_or_else(|| {
            let idx = index_files.as_ref().unwrap_or(&head_files);
            let wt = worktree_files.as_ref().unwrap_or(idx);
            derive_entries(&head_files, idx, wt)
        });
        let path = repo_path(&self.path);
        let git_dir = repo_path(&self.git_dir());
        let stash_count = u32::try_from(self.stashes.len()).unwrap_or(u32::MAX);
        let mut worktrees = vec![Worktree {
            path: path.clone(),
            head: head_oid.clone(),
            branch: match head.kind {
                HeadKind::Branch | HeadKind::Unborn => head
                    .ref_name
                    .clone()
                    .or_else(|| Some(ref_name("refs/heads/main"))),
                HeadKind::Detached => None,
            },
            is_bare: self.bare,
            is_detached: head.kind == HeadKind::Detached,
            locked: None,
            prunable: None,
            is_main: true,
        }];
        worktrees.extend(self.linked.iter().cloned());
        ScenarioData {
            repo: RepositoryInfo {
                id: RepoId::parse(&self.id)
                    .unwrap_or_else(|e| panic!("scenario_builder: invalid id: {e}")),
                worktree: (!self.bare).then(|| path.clone()),
                git_dir: git_dir.clone(),
                common_dir: git_dir,
                is_bare: self.bare,
                is_shallow: false,
                object_format: self.format,
            },
            commits: self.commits.clone(),
            refs,
            stashes: self.stashes.clone(),
            status: WorkingTreeStatus {
                head,
                upstream,
                entries,
                stash_count: (stash_count > 0).then_some(stash_count),
                operation: self.operation.clone(),
                untracked_mode: UntrackedMode::Normal,
                truncated: false,
            },
            blobs,
            config: self.config.clone(),
            worktrees,
            index: index_files,
            worktree_files,
            modes: BTreeMap::new(),
        }
    }
}

fn modes(head: &str, index: &str, worktree: &str) -> StatusModes {
    StatusModes {
        head: head.to_owned(),
        index: index.to_owned(),
        worktree: worktree.to_owned(),
    }
}

/// Porcelain-v2-like status entries from HEAD, index and worktree file sets.
#[expect(
    clippy::many_single_char_names,
    reason = "h/i/w and x/y follow git's HEAD/index/worktree and XY status notation"
)]
fn derive_entries(head: &Files, index: &Files, worktree: &Files) -> Vec<StatusEntry> {
    let paths: BTreeSet<&String> = head
        .keys()
        .chain(index.keys())
        .chain(worktree.keys())
        .collect();
    let mut out = Vec::new();
    for p in paths {
        let (h, i, w) = (head.get(p), index.get(p), worktree.get(p));
        let entry = |x: StatusCode, y: StatusCode, m: StatusModes| StatusEntry {
            path: scenario_path(p),
            orig_path: None,
            index: x,
            worktree: y,
            submodule: None,
            modes: m,
            conflict: None,
            path_lossy: false,
        };
        if h.is_none() && i.is_none() {
            out.push(entry(
                StatusCode::Untracked,
                StatusCode::Untracked,
                modes("000000", "000000", "000000"),
            ));
            continue;
        }
        let x = match (h, i) {
            (None, _) => StatusCode::Added,
            (_, None) => StatusCode::Deleted,
            (Some(a), Some(b)) if a == b => StatusCode::Unmodified,
            _ => StatusCode::Modified,
        };
        let y = match (i, w) {
            (None, _) => StatusCode::Unmodified,
            (_, None) => StatusCode::Deleted,
            (Some(a), Some(b)) if a == b => StatusCode::Unmodified,
            _ => StatusCode::Modified,
        };
        if x == StatusCode::Unmodified && y == StatusCode::Unmodified {
            continue;
        }
        let mode = |b: Option<&Vec<u8>>| if b.is_some() { "100644" } else { "000000" };
        out.push(entry(x, y, modes(mode(h), mode(i), mode(w))));
    }
    out
}
