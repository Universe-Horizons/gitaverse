//! A [`ReadEngine`] served from a [`ScenarioData`] (ADR-0003: narrow fakes; port of
//! `read-model/in-memory-read-model.ts`).

use std::collections::{BTreeMap, HashMap, VecDeque};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gitaverse_domain::{
    AheadBehind, Blob, BlobInfo, Commit, CommitSummary, ConfigEntry, Diff, DiffOptions, DiffStatus,
    FileDiff, FileDiffSummary, FileHistoryEntry, FileHistoryStatus, HeadKind, HeadState, Oid, Ref,
    RefKind, RefName, RepoRelativePath, RepositoryInfo, RepositoryOperationState, Revspec,
    StashRef, StatusCode, TreeEntry, TreeEntryType, WorkingTreeStatus, sniff_binary, sniff_mime,
};
use gitaverse_graph::GraphOrder;
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, Message, Result, ResultStream, StreamSummary,
};
use gitaverse_ports::{
    BlobPort, BlobReadOptions, ColumnarBatch, CommitLogPort, CommitQuery, CommitRefs,
    CommitTextField, ConfigPort, ConfigScope, ContainingRefKind, DiffParent, DiffPort, DiffSpec,
    FileHistoryOptions, FileHistoryPort, GitCapabilities, GitVersion, GraphQuery, GraphSourcePort,
    InitOptions, ReadEngine, RefEnrichField, RefListOptions, RefsPort, RepositoryDiscoveryPort,
    StatusOptions, StatusPort,
};
use regex::Regex;

use super::commit_index::{CommitIndex, WalkOrder};
use super::diff_model::{FileChange, Side, SideFile, compare_sides, file_diff_of};
use super::git_objects::{TreeFile, blob_id, build_trees};
use super::pathspec::pathspec_matcher;
use super::revisions::{RevisionContext, ref_target_oid, resolve_revision};
use super::scenario_data::{ScenarioData, scenario_path};
use crate::fault::ErrorLike;
use crate::internal::lock;

/// `port.method` names of the read engine, for [`InMemoryReadModel::fail_next`] and call
/// counting (TS `ReadModelMethod`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[allow(missing_docs)]
pub enum ReadModelMethod {
    DiscoveryDiscover,
    DiscoveryHead,
    DiscoveryOperationState,
    DiscoveryInit,
    GraphStream,
    LogCommit,
    LogCommits,
    LogSearch,
    LogRevParse,
    LogMergeBase,
    LogIsAncestor,
    LogContainingRefs,
    RefsList,
    RefsEnrich,
    RefsStashes,
    StatusStatus,
    DiffSummary,
    DiffFile,
    DiffPatch,
    DiffCombinedSummary,
    BlobRead,
    BlobInfo,
    BlobLsTree,
    HistoryHistory,
    ConfigList,
    ConfigGet,
    ConfigSet,
    ConfigUnset,
}

impl ReadModelMethod {
    /// The TypeScript name (`refs.list`, ...).
    pub fn as_str(self) -> &'static str {
        match self {
            Self::DiscoveryDiscover => "discovery.discover",
            Self::DiscoveryHead => "discovery.head",
            Self::DiscoveryOperationState => "discovery.operationState",
            Self::DiscoveryInit => "discovery.init",
            Self::GraphStream => "graph.stream",
            Self::LogCommit => "log.commit",
            Self::LogCommits => "log.commits",
            Self::LogSearch => "log.search",
            Self::LogRevParse => "log.revParse",
            Self::LogMergeBase => "log.mergeBase",
            Self::LogIsAncestor => "log.isAncestor",
            Self::LogContainingRefs => "log.containingRefs",
            Self::RefsList => "refs.list",
            Self::RefsEnrich => "refs.enrich",
            Self::RefsStashes => "refs.stashes",
            Self::StatusStatus => "status.status",
            Self::DiffSummary => "diff.summary",
            Self::DiffFile => "diff.file",
            Self::DiffPatch => "diff.patch",
            Self::DiffCombinedSummary => "diff.combinedSummary",
            Self::BlobRead => "blob.read",
            Self::BlobInfo => "blob.info",
            Self::BlobLsTree => "blob.lsTree",
            Self::HistoryHistory => "history.history",
            Self::ConfigList => "config.list",
            Self::ConfigGet => "config.get",
            Self::ConfigSet => "config.set",
            Self::ConfigUnset => "config.unset",
        }
    }
}

impl fmt::Display for ReadModelMethod {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Capabilities of git 2.43 on Linux, the default of the fake.
pub fn default_capabilities() -> GitCapabilities {
    GitCapabilities {
        version: GitVersion {
            major: 2,
            minor: 43,
            patch: 0,
            raw: "2.43.0".to_owned(),
        },
        ahead_behind_format: true,
        reftable: false,
        fsmonitor_builtin: false,
        sparse_cone: true,
        executable: PathBuf::from("/usr/bin/git"),
    }
}

/// Options of [`InMemoryReadModel::with_options`].
#[derive(Debug, Clone, Default)]
pub struct InMemoryReadModelOptions {
    /// Capabilities (default [`default_capabilities`]).
    pub capabilities: Option<GitCapabilities>,
    /// Commits per `ColumnarBatch` of `graph.stream` (default 256, at least 1).
    pub batch_size: Option<usize>,
}

const INTERNAL_REF_PREFIX: &str = "refs/gitaverse/";

struct Derived {
    index: CommitIndex,
    head: Option<Oid>,
    trees: HashMap<String, Side>,
}

struct State {
    data: Arc<ScenarioData>,
    derived: Option<Arc<Derived>>,
    calls: Vec<ReadModelMethod>,
    failures: HashMap<ReadModelMethod, VecDeque<AppError>>,
}

struct Inner {
    state: Mutex<State>,
    batch_size: usize,
}

fn fake(code: ErrorCode, key: &'static str, fallback: &'static str) -> AppError {
    AppError::new(code, Message::new(key, fallback))
}

fn unknown_commit(oid: &str) -> AppError {
    fake(
        ErrorCode::UnknownRevision,
        "testing.readModel.unknownCommit",
        "Unknown commit.",
    )
    .with_detail("revision", oid)
}

fn invalid_key(key: &str) -> AppError {
    fake(
        ErrorCode::InvalidArgument,
        "testing.readModel.configKey",
        "Invalid config key.",
    )
    .with_detail("key", key)
}

fn to_summary(c: &Commit) -> CommitSummary {
    CommitSummary {
        oid: c.oid.clone(),
        parents: c.parents.clone(),
        author: c.author.clone(),
        committed: Some(c.committer.time),
        subject: c.subject.clone(),
    }
}

/// A text predicate (`--grep`, `--author`, ref patterns).
type TextTest = Box<dyn Fn(&str) -> bool + Send + Sync>;

fn compile_text(text: &str, regex: bool) -> Result<TextTest> {
    if !regex {
        let text = text.to_owned();
        return Ok(Box::new(move |s: &str| s.contains(&text)));
    }
    match Regex::new(text) {
        Ok(re) => Ok(Box::new(move |s: &str| re.is_match(s))),
        Err(_) => Err(fake(
            ErrorCode::InvalidArgument,
            "testing.readModel.regex",
            "Invalid regular expression.",
        )
        .with_detail("pattern", text)),
    }
}

/// git `--author` patterns are regular expressions; an invalid one is matched literally.
fn author_matcher(patterns: &[String]) -> impl Fn(&str) -> bool + use<> {
    let tests: Vec<TextTest> = patterns
        .iter()
        .map(|p| {
            if let Ok(re) = Regex::new(p) {
                Box::new(move |s: &str| re.is_match(s)) as TextTest
            } else {
                let p = p.clone();
                Box::new(move |s: &str| s.contains(&p))
            }
        })
        .collect();
    move |who: &str| tests.is_empty() || tests.iter().any(|t| t(who))
}

fn has_control(s: &str) -> bool {
    s.chars().any(|c| (c as u32) < 0x20 || c as u32 == 0x7f)
}

fn valid_config_key(key: &str) -> bool {
    if key.starts_with('-') || has_control(key) {
        return false;
    }
    let (Some(first), Some(last)) = (key.find('.'), key.rfind('.')) else {
        return false;
    };
    if first == 0 || last == key.len() - 1 {
        return false;
    }
    let section = &key[..first];
    let name = &key[last + 1..];
    section
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-')
        && name.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// Compares config keys: section and name case-insensitively, subsection exactly.
fn same_config_key(a: &str, b: &str) -> bool {
    let norm = |k: &str| match (k.find('.'), k.rfind('.')) {
        (Some(first), Some(last)) => format!(
            "{}{}{}",
            k[..first].to_lowercase(),
            &k[first..last],
            k[last..].to_lowercase()
        ),
        _ => k.to_lowercase(),
    };
    norm(a) == norm(b)
}

fn ref_pattern_matcher(patterns: &[String]) -> impl Fn(&str) -> bool + use<> {
    let tests: Vec<TextTest> = patterns
        .iter()
        .map(|p| {
            if p.contains(['*', '?', '[']) {
                let mut re = String::from("^");
                for c in p.chars() {
                    match c {
                        '*' => re.push_str(".*"),
                        '?' => re.push('.'),
                        '.' | '+' | '^' | '$' | '{' | '}' | '(' | ')' | '|' | '\\' => {
                            re.push('\\');
                            re.push(c);
                        }
                        other => re.push(other),
                    }
                }
                re.push('$');
                match Regex::new(&re) {
                    Ok(re) => Box::new(move |n: &str| re.is_match(n)) as TextTest,
                    Err(_) => Box::new(|_: &str| false),
                }
            } else {
                // for-each-ref: a plain pattern matches the ref itself or a prefix ending at '/'.
                let exact = p.clone();
                let prefix = if p.ends_with('/') {
                    p.clone()
                } else {
                    format!("{p}/")
                };
                Box::new(move |n: &str| n == exact || n.starts_with(&prefix))
            }
        })
        .collect();
    move |name: &str| tests.iter().any(|t| t(name))
}

/// `r` without the fields only `refs.enrich` fills.
fn cheap_ref(r: &Ref) -> Ref {
    Ref {
        annotation: None,
        ahead_behind_head: None,
        ..r.clone()
    }
}

fn status_to_diff(code: StatusCode) -> Option<DiffStatus> {
    match code {
        StatusCode::Modified => Some(DiffStatus::Modified),
        StatusCode::Added => Some(DiffStatus::Added),
        StatusCode::Deleted => Some(DiffStatus::Deleted),
        StatusCode::Renamed => Some(DiffStatus::Renamed),
        StatusCode::Copied => Some(DiffStatus::Copied),
        StatusCode::TypeChanged => Some(DiffStatus::TypeChanged),
        StatusCode::Unmerged => Some(DiffStatus::Unmerged),
        StatusCode::Unmodified | StatusCode::Untracked | StatusCode::Ignored => None,
    }
}

#[derive(Clone, Copy)]
enum Column {
    Index,
    Worktree,
    Either,
}

/// A view of the model's state for one call: the data and its derived indexes.
struct View {
    data: Arc<ScenarioData>,
    derived: Arc<Derived>,
}

impl Inner {
    fn derived(state: &mut State) -> Arc<Derived> {
        if let Some(d) = &state.derived {
            return Arc::clone(d);
        }
        let index = CommitIndex::new(&state.data.commits);
        let mut trees: HashMap<String, Side> = HashMap::new();
        for (key, content) in &state.data.blobs {
            let Some((oid, path)) = key.split_once(':') else {
                continue;
            };
            let mode = state
                .data
                .modes
                .get(key)
                .cloned()
                .unwrap_or_else(|| "100644".to_owned());
            trees.entry(oid.to_owned()).or_default().insert(
                path.to_owned(),
                SideFile {
                    content: content.clone(),
                    mode,
                },
            );
        }
        let head = head_oid(&state.data, &index);
        let derived = Arc::new(Derived { index, head, trees });
        state.derived = Some(Arc::clone(&derived));
        derived
    }

    /// Records the call and applies the common checks: cancellation, injected failures and the
    /// repository id. Returns a view of the data.
    fn begin(
        &self,
        method: ReadModelMethod,
        repo: Option<&RepositoryInfo>,
        opts: &CallOptions,
    ) -> Result<View> {
        let mut state = lock(&self.state);
        state.calls.push(method);
        opts.cancel.check()?;
        if let Some(error) = state
            .failures
            .get_mut(&method)
            .and_then(VecDeque::pop_front)
        {
            return Err(error);
        }
        if let Some(repo) = repo
            && repo.id != state.data.repo.id
        {
            return Err(fake(
                ErrorCode::NotARepository,
                "testing.readModel.otherRepo",
                "Not the repository of this scenario.",
            )
            .with_detail("repoId", repo.id.as_str()));
        }
        let derived = Self::derived(&mut state);
        Ok(View {
            data: Arc::clone(&state.data),
            derived,
        })
    }
}

fn head_oid(data: &ScenarioData, index: &CommitIndex) -> Option<Oid> {
    let h = &data.status.head;
    if let Some(oid) = &h.oid {
        return Some(oid.clone());
    }
    if h.kind == HeadKind::Branch
        && let Some(name) = &h.ref_name
        && let Some(r) = data.refs.iter().find(|r| &r.name == name)
        && index.has(ref_target_oid(r))
    {
        return Some(ref_target_oid(r).clone());
    }
    None
}

impl View {
    fn index(&self) -> &CommitIndex {
        &self.derived.index
    }

    fn resolve(&self, rev: &str) -> Result<Oid> {
        let ctx = RevisionContext {
            index: &self.derived.index,
            refs: &self.data.refs,
            stashes: &self.data.stashes,
            head: self.derived.head.as_ref(),
        };
        resolve_revision(&ctx, rev)
    }

    fn files_of(&self, oid: &Oid) -> Side {
        self.derived
            .trees
            .get(oid.as_str())
            .cloned()
            .unwrap_or_default()
    }

    fn side_from(&self, record: &BTreeMap<String, Vec<u8>>, prefix: &str) -> Side {
        record
            .iter()
            .map(|(path, content)| {
                let mode = self
                    .data
                    .modes
                    .get(&format!("{prefix}{path}"))
                    .or_else(|| self.data.modes.get(path))
                    .cloned()
                    .unwrap_or_else(|| "100644".to_owned());
                (
                    path.clone(),
                    SideFile {
                        content: content.clone(),
                        mode,
                    },
                )
            })
            .collect()
    }

    fn head_side(&self) -> Side {
        self.derived
            .head
            .as_ref()
            .map(|h| self.files_of(h))
            .unwrap_or_default()
    }

    fn index_side(&self) -> Side {
        match &self.data.index {
            None => self.head_side(),
            Some(index) => self.side_from(index, ":"),
        }
    }

    fn worktree_side(&self) -> Side {
        match &self.data.worktree_files {
            None => self.index_side(),
            Some(files) => self.side_from(files, "worktree:"),
        }
    }

    // --- log ------------------------------------------------------------------------------

    fn commit(&self, oid: &Oid) -> Result<Commit> {
        self.index().get(oid).cloned().ok_or_else(|| {
            fake(
                ErrorCode::NotFound,
                "testing.readModel.commit",
                "No such commit.",
            )
            .with_detail("oid", oid.as_str())
        })
    }

    fn containing(&self, oid: &Oid, kind: ContainingRefKind) -> Vec<RefName> {
        let wanted = match kind {
            ContainingRefKind::Branch => RefKind::Branch,
            ContainingRefKind::Remote => RefKind::RemoteBranch,
            ContainingRefKind::Tag => RefKind::Tag,
        };
        let index = self.index();
        let mut names: Vec<RefName> = self
            .data
            .refs
            .iter()
            .filter(|r| r.name.kind() == wanted && index.has(ref_target_oid(r)))
            .filter(|r| index.is_ancestor(oid, ref_target_oid(r)))
            .map(|r| r.name.clone())
            .collect();
        names.sort_by(|a, b| a.as_str().cmp(b.as_str()));
        names
    }

    fn tips_of(&self, refs: Option<&CommitRefs>) -> Result<Vec<Oid>> {
        let head = self.derived.head.clone();
        match refs {
            Some(CommitRefs::All) => {
                let mut tips: Vec<Oid> = self
                    .data
                    .refs
                    .iter()
                    .map(|r| ref_target_oid(r).clone())
                    .filter(|o| self.index().has(o))
                    .collect();
                if let Some(h) = head {
                    tips.insert(0, h);
                }
                Ok(tips)
            }
            Some(CommitRefs::Revs(revs)) if !revs.is_empty() => {
                revs.iter().map(|r| self.resolve(r.as_str())).collect()
            }
            _ => Ok(head.into_iter().collect()),
        }
    }

    fn changes_vs_first_parent(&self, oid: &Oid, opts: &DiffOptions) -> Vec<FileChange> {
        let old = self
            .index()
            .get(oid)
            .and_then(|c| c.parents.first())
            .map(|p| self.files_of(p))
            .unwrap_or_default();
        compare_sides(&old, &self.files_of(oid), opts)
    }

    /// True when `oid` changes a path selected by `select`: relative to its parent, or for a
    /// merge relative to every parent (git shows a merge only when it is not TREESAME to any
    /// parent).
    fn touches(&self, oid: &Oid, select: &dyn Fn(&str) -> bool) -> bool {
        let hit = |changes: &[FileChange]| {
            changes.iter().any(|c| {
                select(c.summary.path.as_str())
                    || c.summary
                        .orig_path
                        .as_ref()
                        .is_some_and(|o| select(o.as_str()))
            })
        };
        let parents = self
            .index()
            .get(oid)
            .map(|c| c.parents.clone())
            .unwrap_or_default();
        if parents.len() <= 1 {
            return hit(&self.changes_vs_first_parent(oid, &DiffOptions::default()));
        }
        let mine = self.files_of(oid);
        parents.iter().all(|p| {
            hit(&compare_sides(
                &self.files_of(p),
                &mine,
                &DiffOptions::default(),
            ))
        })
    }

    /// `-S`: the number of occurrences changes; `-G`: an added or removed line matches.
    fn pickaxe_hit(&self, oid: &Oid, regex: bool, test: &dyn Fn(&str) -> bool, text: &str) -> bool {
        for change in self.changes_vs_first_parent(oid, &DiffOptions::default()) {
            let before = change
                .old
                .as_ref()
                .map(|f| String::from_utf8_lossy(&f.content).into_owned())
                .unwrap_or_default();
            let after = change
                .new
                .as_ref()
                .map(|f| String::from_utf8_lossy(&f.content).into_owned())
                .unwrap_or_default();
            if regex {
                let diff = file_diff_of(
                    &change,
                    &DiffOptions {
                        context: Some(0),
                        ..DiffOptions::default()
                    },
                );
                let changed = diff.hunks.iter().any(|h| {
                    h.lines
                        .iter()
                        .any(|l| l.kind != gitaverse_domain::DiffLineKind::Context && test(&l.text))
                });
                if changed {
                    return true;
                }
            } else if !text.is_empty()
                && before.matches(text).count() != after.matches(text).count()
            {
                return true;
            }
        }
        false
    }

    fn search(&self, q: &CommitQuery) -> Result<Vec<CommitSummary>> {
        let tips = self.tips_of(q.refs.as_ref())?;
        let text = q
            .text
            .as_ref()
            .map(|t| compile_text(t, q.grep_regex))
            .transpose()?;
        let pick = q
            .pickaxe
            .as_ref()
            .map(|p| compile_text(&p.text, p.regex))
            .transpose()?;
        let fields = q
            .text_in
            .clone()
            .unwrap_or_else(|| vec![CommitTextField::Message]);
        let author = author_matcher(&q.authors);
        let select = (!q.paths.is_empty()).then(|| pathspec_matcher(&q.paths));
        let prefix = q.sha_prefix.as_ref().map(|p| p.to_lowercase());
        let mut out = Vec::new();
        let mut skipped = 0;
        for oid in self.index().walk(&tips, &[], WalkOrder::Date, false) {
            let Some(c) = self.index().get(&oid) else {
                continue;
            };
            if prefix
                .as_ref()
                .is_some_and(|p| !c.oid.as_str().starts_with(p.as_str()))
            {
                continue;
            }
            if q.since.is_some_and(|s| c.committer.time < s)
                || q.until.is_some_and(|u| c.committer.time > u)
            {
                continue;
            }
            if !author(&format!("{} <{}>", c.author.name, c.author.email)) {
                continue;
            }
            if let Some(text) = &text {
                let found = fields.iter().any(|f| {
                    let haystack = match f {
                        CommitTextField::Message if c.body.is_empty() => c.subject.clone(),
                        CommitTextField::Message => format!("{}\n\n{}", c.subject, c.body),
                        CommitTextField::Author => {
                            format!("{} <{}>", c.author.name, c.author.email)
                        }
                        CommitTextField::Committer => {
                            format!("{} <{}>", c.committer.name, c.committer.email)
                        }
                    };
                    text(&haystack)
                });
                if !found {
                    continue;
                }
            }
            if let Some(select) = &select
                && !self.touches(&oid, select)
            {
                continue;
            }
            if let (Some(pick), Some(p)) = (&pick, &q.pickaxe)
                && !self.pickaxe_hit(&oid, p.regex, &**pick, &p.text)
            {
                continue;
            }
            if q.skip.is_some_and(|s| skipped < s) {
                skipped += 1;
                continue;
            }
            out.push(to_summary(c));
            if q.limit
                .is_some_and(|l| out.len() >= usize::try_from(l).unwrap_or(usize::MAX))
            {
                break;
            }
        }
        Ok(out)
    }

    // --- graph ----------------------------------------------------------------------------

    fn graph_commits(&self, q: &GraphQuery) -> Result<Vec<Commit>> {
        let include: Vec<Oid> = q
            .include
            .iter()
            .map(|r| self.resolve(r.as_str()))
            .collect::<Result<_>>()?;
        let exclude: Vec<Oid> = q
            .exclude
            .iter()
            .map(|r| self.resolve(r.as_str()))
            .collect::<Result<_>>()?;
        let author = author_matcher(&q.authors);
        let select = (!q.paths.is_empty()).then(|| pathspec_matcher(&q.paths));
        let order = match q.order {
            GraphOrder::Topo => WalkOrder::Topo,
            GraphOrder::Date => WalkOrder::Date,
        };
        let mut commits = Vec::new();
        let mut skipped = 0;
        for oid in self.index().walk(&include, &exclude, order, q.first_parent) {
            let Some(c) = self.index().get(&oid) else {
                continue;
            };
            if q.since.is_some_and(|s| c.committer.time < s)
                || q.until.is_some_and(|u| c.committer.time > u)
            {
                continue;
            }
            if !author(&format!("{} <{}>", c.author.name, c.author.email)) {
                continue;
            }
            if let Some(select) = &select
                && !self.touches(&oid, select)
            {
                continue;
            }
            if q.skip.is_some_and(|s| skipped < s) {
                skipped += 1;
                continue;
            }
            commits.push(c.clone());
            if q.limit
                .is_some_and(|l| commits.len() >= usize::try_from(l).unwrap_or(usize::MAX))
            {
                break;
            }
        }
        Ok(commits)
    }

    fn columnar(&self, commits: &[Commit], first_parent: bool) -> ColumnarBatch {
        let mut batch = ColumnarBatch::empty(self.data.repo.object_format);
        batch.parent_offsets.clear();
        let mut p = 0u32;
        for c in commits {
            batch.oids.extend_from_slice(&c.oid.to_bytes());
            batch.parent_offsets.push(p);
            let parents = if first_parent {
                &c.parents[..c.parents.len().min(1)]
            } else {
                &c.parents[..]
            };
            for parent in parents {
                batch.parent_oids.extend_from_slice(&parent.to_bytes());
                p += 1;
            }
            batch.author_times.push(c.author.time);
            batch.author_names.push(c.author.name.clone());
            batch.author_emails.push(c.author.email.clone());
            batch.subjects.push(c.subject.clone());
            batch.is_merge.push(c.parents.len() > 1);
        }
        batch.parent_offsets.push(p);
        batch.count = commits.len();
        batch
    }

    // --- refs -----------------------------------------------------------------------------

    fn list_refs(&self, opts: &RefListOptions) -> Result<Vec<Ref>> {
        if let Some(bad) = opts
            .patterns
            .iter()
            .find(|p| p.starts_with('-') || has_control(p))
        {
            return Err(fake(
                ErrorCode::InvalidArgument,
                "testing.readModel.refPattern",
                "Invalid ref pattern.",
            )
            .with_detail("pattern", bad.as_str()));
        }
        let all = opts.patterns.is_empty();
        let matcher = ref_pattern_matcher(&opts.patterns);
        let mut refs: Vec<Ref> = self
            .data
            .refs
            .iter()
            .filter(|r| {
                !r.name.as_str().starts_with(INTERNAL_REF_PREFIX)
                    && (all || matcher(r.name.as_str()))
            })
            .map(cheap_ref)
            .collect();
        refs.sort_by(|a, b| a.name.as_str().cmp(b.name.as_str()));
        Ok(refs)
    }

    fn enrich(&self, names: &[RefName], fields: &[RefEnrichField]) -> Vec<Ref> {
        let mut out = Vec::new();
        for name in names {
            let Some(r) = self.data.refs.iter().find(|x| &x.name == name) else {
                continue;
            };
            if name.as_str().starts_with(INTERNAL_REF_PREFIX) {
                continue;
            }
            let mut enriched = cheap_ref(r);
            if fields.contains(&RefEnrichField::Annotation) {
                enriched.annotation.clone_from(&r.annotation);
            }
            let target = ref_target_oid(r);
            if fields.contains(&RefEnrichField::AheadBehindHead)
                && let Some(head) = &self.derived.head
                && self.index().has(target)
            {
                let ab = self.index().ahead_behind(target, head);
                enriched.ahead_behind_head = Some(AheadBehind {
                    ahead: ab.ahead,
                    behind: ab.behind,
                });
            }
            out.push(enriched);
        }
        out
    }

    // --- status ---------------------------------------------------------------------------

    fn status(&self, opts: &StatusOptions) -> Result<WorkingTreeStatus> {
        if self.data.repo.is_bare {
            return Err(fake(
                ErrorCode::Unsupported,
                "testing.readModel.bareStatus",
                "A bare repository has no working tree.",
            ));
        }
        let select = pathspec_matcher(&opts.paths);
        let mut s = self.data.status.clone();
        s.entries.retain(|e| {
            if e.index == StatusCode::Untracked
                && opts.untracked == gitaverse_domain::UntrackedMode::No
            {
                return false;
            }
            if e.index == StatusCode::Ignored && !opts.ignored {
                return false;
            }
            select(e.path.as_str())
        });
        s.untracked_mode = opts.untracked;
        Ok(s)
    }

    // --- diff -----------------------------------------------------------------------------

    fn changes_from_status(&self, column: Column) -> Vec<FileChange> {
        let mut out: Vec<FileChange> = self
            .data
            .status
            .entries
            .iter()
            .filter_map(|e| {
                let code = match column {
                    Column::Worktree => e.worktree,
                    Column::Either if e.worktree != StatusCode::Unmodified => e.worktree,
                    Column::Index | Column::Either => e.index,
                };
                let status = status_to_diff(code)?;
                Some(FileChange {
                    summary: FileDiffSummary {
                        path: e.path.clone(),
                        orig_path: e.orig_path.clone(),
                        status,
                        similarity: None,
                        additions: None,
                        deletions: None,
                        binary: false,
                        mode_old: None,
                        mode_new: None,
                        submodule: None,
                    },
                    old: None,
                    new: None,
                })
            })
            .collect();
        out.sort_by(|a, b| a.summary.path.as_str().cmp(b.summary.path.as_str()));
        out
    }

    fn changes(&self, spec: &DiffSpec, opts: &DiffOptions) -> Result<Vec<FileChange>> {
        let has_index = self.data.index.is_some();
        let has_worktree = self.data.worktree_files.is_some();
        match spec {
            DiffSpec::Worktree => Ok(if has_worktree {
                compare_sides(&self.index_side(), &self.worktree_side(), opts)
            } else {
                self.changes_from_status(Column::Worktree)
            }),
            DiffSpec::Index => Ok(if has_index {
                compare_sides(&self.head_side(), &self.index_side(), opts)
            } else {
                self.changes_from_status(Column::Index)
            }),
            DiffSpec::Head => Ok(if has_worktree || has_index {
                compare_sides(&self.head_side(), &self.worktree_side(), opts)
            } else {
                self.changes_from_status(Column::Either)
            }),
            DiffSpec::Commit { oid, parent } => {
                let c = self
                    .index()
                    .get(oid)
                    .ok_or_else(|| unknown_commit(oid.as_str()))?;
                if matches!(parent, Some(DiffParent::All)) && c.parents.len() > 1 {
                    let mine = self.files_of(&c.oid);
                    let per_parent: Vec<Vec<FileChange>> = c
                        .parents
                        .iter()
                        .map(|p| compare_sides(&self.files_of(p), &mine, opts))
                        .collect();
                    let first = per_parent.first().cloned().unwrap_or_default();
                    return Ok(first
                        .into_iter()
                        .filter(|ch| {
                            per_parent
                                .iter()
                                .all(|list| list.iter().any(|x| x.summary.path == ch.summary.path))
                        })
                        .collect());
                }
                let base = match parent {
                    None | Some(DiffParent::First | DiffParent::All) => c.parents.first().cloned(),
                    Some(DiffParent::Oid(p)) => {
                        if !c.parents.contains(p) {
                            return Err(fake(
                                ErrorCode::InvalidArgument,
                                "testing.readModel.notAParent",
                                "Not a parent of the commit.",
                            )
                            .with_detail("parent", p.as_str()));
                        }
                        Some(p.clone())
                    }
                };
                let old = base.map(|b| self.files_of(&b)).unwrap_or_default();
                Ok(compare_sides(&old, &self.files_of(&c.oid), opts))
            }
            DiffSpec::Range { from, to } => {
                let from = self.resolve(from.as_str())?;
                let to = self.resolve(to.as_str())?;
                Ok(compare_sides(
                    &self.files_of(&from),
                    &self.files_of(&to),
                    opts,
                ))
            }
            DiffSpec::Stash { index } => {
                let s = self
                    .data
                    .stashes
                    .iter()
                    .find(|s| s.index == *index)
                    .ok_or_else(|| unknown_commit(&format!("stash@{{{index}}}")))?;
                Ok(compare_sides(
                    &self.files_of(&s.base_oid),
                    &self.files_of(&s.oid),
                    opts,
                ))
            }
            DiffSpec::CommitVsWorktree { oid } => {
                if !self.index().has(oid) {
                    return Err(unknown_commit(oid.as_str()));
                }
                Ok(compare_sides(
                    &self.files_of(oid),
                    &self.worktree_side(),
                    opts,
                ))
            }
        }
    }

    fn combined_summary(&self, oids: &[Oid], opts: &DiffOptions) -> Result<Diff> {
        let mut by_path: BTreeMap<String, FileDiffSummary> = BTreeMap::new();
        for oid in oids {
            if !self.index().has(oid) {
                return Err(unknown_commit(oid.as_str()));
            }
            for c in self.changes_vs_first_parent(oid, opts) {
                by_path
                    .entry(c.summary.path.as_str().to_owned())
                    .or_insert(c.summary);
            }
        }
        Ok(Diff {
            files: by_path.into_values().collect(),
            truncated: false,
        })
    }

    // --- blob -----------------------------------------------------------------------------

    fn info(bytes: &[u8], path: &str) -> BlobInfo {
        BlobInfo {
            is_binary: sniff_binary(bytes),
            mime: sniff_mime(bytes, Some(path)).map(str::to_owned),
            size: u64::try_from(bytes.len()).unwrap_or(u64::MAX),
        }
    }

    fn file_at(&self, rev: &Revspec, path: &RepoRelativePath) -> Result<SideFile> {
        let oid = self.resolve(rev.as_str())?;
        self.files_of(&oid).remove(path.as_str()).ok_or_else(|| {
            fake(
                ErrorCode::NotFound,
                "testing.readModel.blobPath",
                "The path does not exist at this revision.",
            )
            .with_path(path.as_str())
        })
    }

    fn read_blob(
        &self,
        rev: &Revspec,
        path: &RepoRelativePath,
        read: &BlobReadOptions,
    ) -> Result<Blob> {
        let f = self.file_at(rev, path)?;
        let bytes = f.content;
        let size = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        let truncated = read.max_bytes.is_some_and(|m| size > m);
        let kept = match read.max_bytes {
            Some(m) if truncated => bytes[..usize::try_from(m).unwrap_or(usize::MAX)].to_vec(),
            _ => bytes.clone(),
        };
        Ok(Blob {
            oid: blob_id(self.data.repo.object_format, &bytes),
            size,
            bytes: kept,
            truncated,
            info: Self::info(&bytes, path.as_str()),
        })
    }

    fn ls_tree(&self, rev: &Revspec, path: Option<&RepoRelativePath>) -> Result<Vec<TreeEntry>> {
        let oid = self.resolve(rev.as_str())?;
        let files = self.files_of(&oid);
        let tree_files: BTreeMap<String, TreeFile> = files
            .iter()
            .map(|(p, f)| {
                (
                    p.clone(),
                    TreeFile {
                        content: f.content.clone(),
                        mode: Some(f.mode.clone()),
                    },
                )
            })
            .collect();
        let trees = build_trees(self.data.repo.object_format, &tree_files);
        let dir = path.map_or("", RepoRelativePath::as_str);
        let tree = trees.get(dir).ok_or_else(|| {
            fake(
                ErrorCode::NotFound,
                "testing.readModel.treePath",
                "No such directory at this revision.",
            )
            .with_path(dir)
        })?;
        Ok(tree
            .entries
            .iter()
            .map(|e| {
                let full = if dir.is_empty() {
                    e.name.clone()
                } else {
                    format!("{dir}/{}", e.name)
                };
                let rel = scenario_path(&full);
                match e.mode.as_str() {
                    "40000" => TreeEntry {
                        path: rel,
                        mode: "040000".to_owned(),
                        entry_type: TreeEntryType::Tree,
                        oid: e.oid.clone(),
                        size: None,
                    },
                    "160000" => TreeEntry {
                        path: rel,
                        mode: e.mode.clone(),
                        entry_type: TreeEntryType::Commit,
                        oid: e.oid.clone(),
                        size: None,
                    },
                    _ => TreeEntry {
                        path: rel,
                        mode: e.mode.clone(),
                        entry_type: TreeEntryType::Blob,
                        oid: e.oid.clone(),
                        size: Some(
                            files
                                .get(&full)
                                .map_or(0, |f| u64::try_from(f.content.len()).unwrap_or(u64::MAX)),
                        ),
                    },
                }
            })
            .collect())
    }

    // --- history --------------------------------------------------------------------------

    fn history(
        &self,
        path: &RepoRelativePath,
        opts: &FileHistoryOptions,
    ) -> Result<Vec<FileHistoryEntry>> {
        let start = match &opts.since {
            Some(rev) => Some(self.resolve(rev.as_str())?),
            None => self.derived.head.clone(),
        };
        let Some(start) = start else {
            return Ok(Vec::new());
        };
        let mut out = Vec::new();
        let mut current = path.as_str().to_owned();
        let mut skipped = 0;
        for oid in self.index().walk(&[start], &[], WalkOrder::Date, false) {
            let Some(c) = self.index().get(&oid) else {
                continue;
            };
            let here = self.files_of(&oid);
            let there = c
                .parents
                .first()
                .map(|p| self.files_of(p))
                .unwrap_or_default();
            let now = here.get(&current);
            let before = there.get(&current);
            let entry = match (now, before) {
                (Some(now), None) => {
                    let source = if opts.follow {
                        there
                            .iter()
                            .find(|(p, f)| !here.contains_key(*p) && f.content == now.content)
                            .map(|(p, _)| p.clone())
                    } else {
                        None
                    };
                    let rel = scenario_path(&current);
                    match source {
                        Some(src) => {
                            current.clone_from(&src);
                            Some((rel, Some(scenario_path(&src)), FileHistoryStatus::Renamed))
                        }
                        None => Some((rel, None, FileHistoryStatus::Added)),
                    }
                }
                (None, Some(_)) => {
                    Some((scenario_path(&current), None, FileHistoryStatus::Deleted))
                }
                (Some(now), Some(before))
                    if now.content != before.content || now.mode != before.mode =>
                {
                    let status = if (now.mode == "120000") == (before.mode == "120000") {
                        FileHistoryStatus::Modified
                    } else {
                        FileHistoryStatus::TypeChanged
                    };
                    Some((scenario_path(&current), None, status))
                }
                _ => None,
            };
            let Some((path, previous_path, status)) = entry else {
                continue;
            };
            if opts.skip.is_some_and(|s| skipped < s) {
                skipped += 1;
                continue;
            }
            out.push(FileHistoryEntry {
                commit: to_summary(c),
                path,
                previous_path,
                status,
            });
            if opts
                .limit
                .is_some_and(|l| out.len() >= usize::try_from(l).unwrap_or(usize::MAX))
            {
                break;
            }
        }
        Ok(out)
    }

    fn origin_of(&self, scope: ConfigScope) -> String {
        let sep = if self.data.repo.git_dir.as_str().contains('\\') {
            '\\'
        } else {
            '/'
        };
        match scope {
            ConfigScope::Local => format!("file:{}{sep}config", self.data.repo.common_dir),
            ConfigScope::Worktree => format!("file:{}{sep}config.worktree", self.data.repo.git_dir),
            ConfigScope::Global => "file:~/.gitconfig".to_owned(),
        }
    }
}

fn domain_scope(scope: ConfigScope) -> gitaverse_domain::ConfigScope {
    match scope {
        ConfigScope::Local => gitaverse_domain::ConfigScope::Local,
        ConfigScope::Global => gitaverse_domain::ConfigScope::Global,
        ConfigScope::Worktree => gitaverse_domain::ConfigScope::Worktree,
    }
}

/// Serves every read port from plain data (TS `InMemoryReadModel`).
///
/// Writes (`config.set`/`unset`) change the data; `discovery.init` is `Unsupported`. Behaviour
/// is git's where the data allows it, with these simplifications: renames are exact-content
/// only; `graph.stream` and `log.search` with paths keep real parents (no history
/// simplification); `diff` of a merge with `DiffParent::All` lists files that differ from every
/// parent, with hunks against the first parent; when `index` or `worktree_files` are absent,
/// worktree/index diffs are derived from `status.entries` (no hunks).
///
/// Every method returns `Cancelled` for a cancelled token, `NotARepository` for a
/// `RepositoryInfo` with a different `id`, and the error queued by
/// [`fail_next`](Self::fail_next). The ports are public fields, as in TypeScript;
/// [`engine`](Self::engine) bundles them into a [`ReadEngine`].
pub struct InMemoryReadModel {
    inner: Arc<Inner>,
    /// Capabilities (default [`default_capabilities`]).
    pub capabilities: GitCapabilities,
    /// Discovery, HEAD and operation state.
    pub discovery: Arc<dyn RepositoryDiscoveryPort>,
    /// The columnar commit stream.
    pub graph: Arc<dyn GraphSourcePort>,
    /// Commit details, search and ancestry.
    pub log: Arc<dyn CommitLogPort>,
    /// Refs and stashes.
    pub refs: Arc<dyn RefsPort>,
    /// Working tree status.
    pub status: Arc<dyn StatusPort>,
    /// Diffs.
    pub diff: Arc<dyn DiffPort>,
    /// File contents at a revision.
    pub blob: Arc<dyn BlobPort>,
    /// File history.
    pub history: Arc<dyn FileHistoryPort>,
    /// Configuration.
    pub config: Arc<dyn ConfigPort>,
}

impl fmt::Debug for InMemoryReadModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let state = lock(&self.inner.state);
        f.debug_struct("InMemoryReadModel")
            .field("repo", &state.data.repo.id)
            .field("calls", &state.calls.len())
            .finish_non_exhaustive()
    }
}

struct Ports(Arc<Inner>);

impl InMemoryReadModel {
    /// A model of `data` (copied) with the default capabilities and batch size.
    pub fn new(data: &ScenarioData) -> Self {
        Self::with_options(data, InMemoryReadModelOptions::default())
    }

    /// A model of `data` (copied) with `options`.
    pub fn with_options(data: &ScenarioData, options: InMemoryReadModelOptions) -> Self {
        let inner = Arc::new(Inner {
            state: Mutex::new(State {
                data: Arc::new(data.clone()),
                derived: None,
                calls: Vec::new(),
                failures: HashMap::new(),
            }),
            batch_size: options.batch_size.unwrap_or(256).max(1),
        });
        let ports = Arc::new(Ports(Arc::clone(&inner)));
        Self {
            inner,
            capabilities: options.capabilities.unwrap_or_else(default_capabilities),
            discovery: Arc::clone(&ports) as Arc<dyn RepositoryDiscoveryPort>,
            graph: Arc::clone(&ports) as Arc<dyn GraphSourcePort>,
            log: Arc::clone(&ports) as Arc<dyn CommitLogPort>,
            refs: Arc::clone(&ports) as Arc<dyn RefsPort>,
            status: Arc::clone(&ports) as Arc<dyn StatusPort>,
            diff: Arc::clone(&ports) as Arc<dyn DiffPort>,
            blob: Arc::clone(&ports) as Arc<dyn BlobPort>,
            history: Arc::clone(&ports) as Arc<dyn FileHistoryPort>,
            config: ports as Arc<dyn ConfigPort>,
        }
    }

    /// The ports as a [`ReadEngine`] (sharing this model's state).
    pub fn engine(&self) -> ReadEngine {
        ReadEngine {
            capabilities: self.capabilities.clone(),
            discovery: Arc::clone(&self.discovery),
            graph: Arc::clone(&self.graph),
            log: Arc::clone(&self.log),
            refs: Arc::clone(&self.refs),
            status: Arc::clone(&self.status),
            diff: Arc::clone(&self.diff),
            blob: Arc::clone(&self.blob),
            history: Arc::clone(&self.history),
            config: Arc::clone(&self.config),
        }
    }

    /// A copy of the current scenario.
    pub fn data(&self) -> ScenarioData {
        ScenarioData::clone(&lock(&self.inner.state).data)
    }

    /// Every port call in order.
    pub fn calls(&self) -> Vec<ReadModelMethod> {
        lock(&self.inner.state).calls.clone()
    }

    /// Number of calls of `method` (of every method for `None`).
    pub fn call_count(&self, method: Option<ReadModelMethod>) -> usize {
        let state = lock(&self.inner.state);
        match method {
            None => state.calls.len(),
            Some(m) => state.calls.iter().filter(|c| **c == m).count(),
        }
    }

    /// Changes the scenario in place (e.g. a new commit, a moved ref); later calls see it.
    pub fn mutate(&self, f: impl FnOnce(&mut ScenarioData)) {
        let mut state = lock(&self.inner.state);
        f(Arc::make_mut(&mut state.data));
        state.derived = None;
    }

    /// Makes the next call of `method` fail with `error` (queued per method).
    pub fn fail_next(&self, method: ReadModelMethod, error: impl Into<ErrorLike>) {
        let error = error
            .into()
            .into_error(&format!("readModel.{}", method.as_str()));
        lock(&self.inner.state)
            .failures
            .entry(method)
            .or_default()
            .push_back(error);
    }
}

fn ready<'a, T: Send + 'a>(value: T) -> BoxFuture<'a, T> {
    Box::pin(std::future::ready(value))
}

impl Ports {
    fn run<T>(
        &self,
        method: ReadModelMethod,
        repo: Option<&RepositoryInfo>,
        opts: &CallOptions,
        body: impl FnOnce(&View) -> Result<T>,
    ) -> Result<T> {
        let view = self.0.begin(method, repo, opts)?;
        body(&view)
    }

    fn stream<T: Send + 'static>(
        &self,
        method: ReadModelMethod,
        repo: &RepositoryInfo,
        opts: &CallOptions,
        produce: impl FnOnce(&View) -> Result<Vec<T>> + Send + 'static,
    ) -> ResultStream<T> {
        let inner = Arc::clone(&self.0);
        let repo = repo.clone();
        let call = opts.clone();
        ResultStream::with_cancel(
            move |push, token| async move {
                let view = inner.begin(method, Some(&repo), &call)?;
                let items = produce(&view)?;
                let mut count = 0u64;
                for item in items {
                    if token.is_cancelled() {
                        break;
                    }
                    push.push(item).await;
                    count += 1;
                }
                Ok(StreamSummary {
                    count,
                    partial: false,
                })
            },
            &opts.cancel,
        )
    }
}

impl RepositoryDiscoveryPort for Ports {
    fn discover<'a>(
        &'a self,
        path: &'a Path,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        let r = self.run(ReadModelMethod::DiscoveryDiscover, None, opts, |v| {
            let repo = &v.data.repo;
            let trim = |p: &str| p.trim_end_matches(['\\', '/']).to_owned();
            let p = trim(&path.to_string_lossy());
            let roots: Vec<String> = [
                Some(&repo.git_dir),
                Some(&repo.common_dir),
                repo.worktree.as_ref(),
            ]
            .into_iter()
            .flatten()
            .map(|r| trim(r.as_str()))
            .collect();
            let inside = roots.iter().any(|r| {
                p == *r || p.starts_with(&format!("{r}/")) || p.starts_with(&format!("{r}\\"))
            });
            if inside {
                Ok(repo.clone())
            } else {
                Err(fake(
                    ErrorCode::NotARepository,
                    "testing.readModel.notARepository",
                    "Not a git repository.",
                )
                .with_path(path.to_string_lossy()))
            }
        });
        ready(r)
    }

    fn head<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HeadState>> {
        ready(
            self.run(ReadModelMethod::DiscoveryHead, Some(repo), opts, |v| {
                Ok(v.data.status.head.clone())
            }),
        )
    }

    fn operation_state<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryOperationState>> {
        ready(self.run(
            ReadModelMethod::DiscoveryOperationState,
            Some(repo),
            opts,
            |v| Ok(v.data.status.operation.clone()),
        ))
    }

    fn init<'a>(
        &'a self,
        _path: &'a Path,
        _init: &'a InitOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        ready(self.run(ReadModelMethod::DiscoveryInit, None, opts, |_| {
            Err(fake(
                ErrorCode::Unsupported,
                "testing.readModel.init",
                "InMemoryReadModel cannot create repositories.",
            ))
        }))
    }
}

impl GraphSourcePort for Ports {
    fn stream(
        &self,
        repo: &RepositoryInfo,
        query: &GraphQuery,
        opts: &CallOptions,
    ) -> ResultStream<ColumnarBatch> {
        let inner = Arc::clone(&self.0);
        let repo = repo.clone();
        let query = query.clone();
        let call = opts.clone();
        let batch_size = self.0.batch_size;
        ResultStream::with_cancel(
            move |push, token| async move {
                let view = inner.begin(ReadModelMethod::GraphStream, Some(&repo), &call)?;
                let commits = view.graph_commits(&query)?;
                let mut count = 0u64;
                for chunk in commits.chunks(batch_size) {
                    if token.is_cancelled() {
                        break;
                    }
                    let batch = view.columnar(chunk, query.first_parent);
                    let n = u64::try_from(batch.count).unwrap_or(u64::MAX);
                    push.push(batch).await;
                    count += n;
                }
                Ok(StreamSummary {
                    count,
                    partial: false,
                })
            },
            &opts.cancel,
        )
    }
}

impl CommitLogPort for Ports {
    fn commit<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Commit>> {
        ready(self.run(ReadModelMethod::LogCommit, Some(repo), opts, |v| {
            v.commit(oid)
        }))
    }

    fn commits<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oids: &'a [Oid],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Commit>>> {
        ready(
            self.run(ReadModelMethod::LogCommits, Some(repo), opts, |v| {
                oids.iter().map(|o| v.commit(o)).collect()
            }),
        )
    }

    fn search(
        &self,
        repo: &RepositoryInfo,
        query: &CommitQuery,
        opts: &CallOptions,
    ) -> ResultStream<CommitSummary> {
        let query = query.clone();
        self.stream(ReadModelMethod::LogSearch, repo, opts, move |v| {
            v.search(&query)
        })
    }

    fn rev_parse<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        ready(
            self.run(ReadModelMethod::LogRevParse, Some(repo), opts, |v| {
                v.resolve(rev.as_str())
            }),
        )
    }

    fn merge_base<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        a: &'a Revspec,
        b: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Oid>>> {
        ready(
            self.run(ReadModelMethod::LogMergeBase, Some(repo), opts, |v| {
                let x = v.resolve(a.as_str())?;
                let y = v.resolve(b.as_str())?;
                Ok(v.index().merge_base(&x, &y))
            }),
        )
    }

    fn is_ancestor<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        a: &'a Revspec,
        b: &'a Revspec,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<bool>> {
        ready(
            self.run(ReadModelMethod::LogIsAncestor, Some(repo), opts, |v| {
                let x = v.resolve(a.as_str())?;
                let y = v.resolve(b.as_str())?;
                Ok(v.index().is_ancestor(&x, &y))
            }),
        )
    }

    fn containing_refs<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oid: &'a Oid,
        kind: ContainingRefKind,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<RefName>>> {
        ready(
            self.run(ReadModelMethod::LogContainingRefs, Some(repo), opts, |v| {
                Ok(v.containing(oid, kind))
            }),
        )
    }
}

impl RefsPort for Ports {
    fn list<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        list: &'a RefListOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Ref>>> {
        ready(self.run(ReadModelMethod::RefsList, Some(repo), opts, |v| {
            v.list_refs(list)
        }))
    }

    fn enrich<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        refs: &'a [RefName],
        fields: &'a [RefEnrichField],
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Ref>>> {
        ready(
            self.run(ReadModelMethod::RefsEnrich, Some(repo), opts, |v| {
                Ok(v.enrich(refs, fields))
            }),
        )
    }

    fn stashes<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<StashRef>>> {
        ready(
            self.run(ReadModelMethod::RefsStashes, Some(repo), opts, |v| {
                let mut stashes = v.data.stashes.clone();
                stashes.sort_by_key(|s| s.index);
                Ok(stashes)
            }),
        )
    }
}

impl StatusPort for Ports {
    fn status<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        status: &'a StatusOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<WorkingTreeStatus>> {
        ready(
            self.run(ReadModelMethod::StatusStatus, Some(repo), opts, |v| {
                v.status(status)
            }),
        )
    }
}

impl DiffPort for Ports {
    fn summary<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        spec: &'a DiffSpec,
        diff: &'a DiffOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Diff>> {
        ready(
            self.run(ReadModelMethod::DiffSummary, Some(repo), opts, |v| {
                let changes = v.changes(spec, diff)?;
                Ok(Diff {
                    files: changes.into_iter().map(|c| c.summary).collect(),
                    truncated: false,
                })
            }),
        )
    }

    fn file<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        spec: &'a DiffSpec,
        path: &'a RepoRelativePath,
        diff: &'a DiffOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<FileDiff>> {
        ready(self.run(ReadModelMethod::DiffFile, Some(repo), opts, |v| {
            let changes = v.changes(spec, diff)?;
            let change = changes
                .iter()
                .find(|c| &c.summary.path == path)
                .ok_or_else(|| {
                    fake(
                        ErrorCode::NotFound,
                        "testing.readModel.diffPath",
                        "The path is not part of this diff.",
                    )
                    .with_path(path.as_str())
                })?;
            Ok(file_diff_of(change, diff))
        }))
    }

    fn patch(
        &self,
        repo: &RepositoryInfo,
        spec: &DiffSpec,
        paths: &[RepoRelativePath],
        diff: &DiffOptions,
        opts: &CallOptions,
    ) -> ResultStream<FileDiff> {
        let (spec, paths, diff) = (spec.clone(), paths.to_vec(), *diff);
        self.stream(ReadModelMethod::DiffPatch, repo, opts, move |v| {
            let changes = v.changes(&spec, &diff)?;
            Ok(changes
                .iter()
                .filter(|c| paths.is_empty() || paths.contains(&c.summary.path))
                .map(|c| file_diff_of(c, &diff))
                .collect())
        })
    }

    fn combined_summary<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        oids: &'a [Oid],
        diff: &'a DiffOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Diff>> {
        ready(self.run(
            ReadModelMethod::DiffCombinedSummary,
            Some(repo),
            opts,
            |v| v.combined_summary(oids, diff),
        ))
    }
}

impl BlobPort for Ports {
    fn read<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: &'a RepoRelativePath,
        read: &'a BlobReadOptions,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Blob>> {
        ready(self.run(ReadModelMethod::BlobRead, Some(repo), opts, |v| {
            v.read_blob(rev, path, read)
        }))
    }

    fn info<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: &'a RepoRelativePath,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<BlobInfo>> {
        ready(self.run(ReadModelMethod::BlobInfo, Some(repo), opts, |v| {
            let f = v.file_at(rev, path)?;
            Ok(View::info(&f.content, path.as_str()))
        }))
    }

    fn ls_tree<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        path: Option<&'a RepoRelativePath>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<TreeEntry>>> {
        ready(
            self.run(ReadModelMethod::BlobLsTree, Some(repo), opts, |v| {
                v.ls_tree(rev, path)
            }),
        )
    }
}

impl FileHistoryPort for Ports {
    fn history(
        &self,
        repo: &RepositoryInfo,
        path: &RepoRelativePath,
        history: &FileHistoryOptions,
        opts: &CallOptions,
    ) -> ResultStream<FileHistoryEntry> {
        let (path, history) = (path.clone(), history.clone());
        self.stream(ReadModelMethod::HistoryHistory, repo, opts, move |v| {
            v.history(&path, &history)
        })
    }
}

impl ConfigPort for Ports {
    fn list<'a>(
        &'a self,
        repo: Option<&'a RepositoryInfo>,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<ConfigEntry>>> {
        ready(self.run(ReadModelMethod::ConfigList, repo, opts, |v| {
            Ok(if repo.is_none() {
                v.data
                    .config
                    .iter()
                    .filter(|e| {
                        matches!(
                            e.scope,
                            gitaverse_domain::ConfigScope::System
                                | gitaverse_domain::ConfigScope::Global
                        )
                    })
                    .cloned()
                    .collect()
            } else {
                v.data.config.clone()
            })
        }))
    }

    fn get<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        key: &'a str,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<String>>> {
        ready(self.run(ReadModelMethod::ConfigGet, Some(repo), opts, |v| {
            if !valid_config_key(key) {
                return Err(invalid_key(key));
            }
            Ok(v.data
                .config
                .iter()
                .rev()
                .find(|e| same_config_key(&e.key, key))
                .map(|e| e.value.clone()))
        }))
    }

    fn set<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        key: &'a str,
        value: &'a str,
        scope: ConfigScope,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let result = self
            .run(ReadModelMethod::ConfigSet, Some(repo), opts, |v| {
                if !valid_config_key(key) {
                    return Err(invalid_key(key));
                }
                Ok(v.origin_of(scope))
            })
            .map(|origin| {
                let mut state = lock(&self.0.state);
                let target = domain_scope(scope);
                let data = Arc::make_mut(&mut state.data);
                data.config
                    .retain(|e| !(e.scope == target && same_config_key(&e.key, key)));
                data.config.push(ConfigEntry {
                    key: key.to_owned(),
                    value: value.to_owned(),
                    scope: target,
                    origin,
                });
            });
        ready(result)
    }

    fn unset<'a>(
        &'a self,
        repo: &'a RepositoryInfo,
        key: &'a str,
        scope: ConfigScope,
        opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let result = self
            .run(ReadModelMethod::ConfigUnset, Some(repo), opts, |_| {
                if valid_config_key(key) {
                    Ok(())
                } else {
                    Err(invalid_key(key))
                }
            })
            .map(|()| {
                let target = domain_scope(scope);
                Arc::make_mut(&mut lock(&self.0.state).data)
                    .config
                    .retain(|e| !(e.scope == target && same_config_key(&e.key, key)));
            });
        ready(result)
    }
}
