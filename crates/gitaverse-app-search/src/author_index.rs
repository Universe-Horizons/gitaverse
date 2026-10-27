//! `AuthorIndex`: the authors of a repository grouped for the graph's author/team filter
//! (F-013). Port of `search/author-index.ts`.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use futures_lite::StreamExt;
use gitaverse_app_queries::QuerySession;
use gitaverse_app_session::{BackgroundTasks, RepoEvent};
use gitaverse_domain::{ChangeArea, Identity, RepoId};
use gitaverse_kernel::{
    BoxFuture, CallOptions, CancellationToken, ErrorCode, Priority, Release, Result,
};
use gitaverse_ports::{CommitQuery, CommitRefs};
use serde::{Deserialize, Serialize};

use crate::text::{cmp_utf16, js_trim, js_words, nfc};

/// One person as the filter shows them: every name and e-mail spelling merged (TS
/// `AuthorGroup`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthorGroup {
    /// Stable id of the group: the smallest lower-cased e-mail address it contains
    /// (`name:<name key>` when it has none).
    pub key: String,
    /// Display name: the spelling used by most commits (ties: most recent, then smallest).
    pub name: String,
    /// Distinct e-mail addresses, lower-cased, sorted.
    pub emails: Vec<String>,
    /// Every distinct `(name, email)` spelling seen, sorted by e-mail then name.
    pub identities: Vec<Identity>,
    /// Commits of the group.
    pub commits: u64,
    /// Author time (Unix seconds) of the group's newest commit.
    pub last_time: i64,
    /// Patterns for `GraphFilters.authors` / `CommitQuery.authors` (git `--author`; valid as
    /// basic and as extended regular expressions) that select exactly this group's e-mail
    /// addresses as written in the commits.
    pub filter: Vec<String>,
}

/// A user-defined team: a name and the people in it (TS `AuthorTeam`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthorTeam {
    /// Team id.
    pub id: String,
    /// Display name.
    pub name: String,
    /// E-mail addresses or names of members; compared case-insensitively.
    pub members: Vec<String>,
}

/// A team resolved against the repository's authors (TS `AuthorTeamGroup`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthorTeamGroup {
    /// The team.
    pub team: AuthorTeam,
    /// The author groups with a member (by e-mail or name), in [`AuthorIndex::groups`] order.
    pub authors: Vec<AuthorGroup>,
    /// Commits of those groups.
    pub commits: u64,
    /// The union of the authors' filter patterns.
    pub filter: Vec<String>,
}

/// One observed author spelling with the commits it wrote (TS `AuthorSample`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthorSample {
    /// The spelling.
    pub identity: Identity,
    /// Commits written with it.
    pub commits: u64,
    /// Author time (Unix seconds) of the newest of them.
    pub last_time: i64,
}

/// Normal form of an e-mail address for grouping: trimmed and lower-cased.
pub fn email_key(email: &str) -> String {
    fold_case(js_trim(email))
}

/// NFC and lower case (TS `s.normalize('NFC').toLowerCase()`).
fn fold_case(s: &str) -> String {
    nfc(s).to_lowercase()
}

/// Normal form of a name for grouping: NFC, collapsed white space, lower-cased.
pub fn name_key(name: &str) -> String {
    fold_case(&collapse_spaces(js_trim(name)))
}

/// `s.replace(/\s+/g, ' ')` of a trimmed string.
fn collapse_spaces(s: &str) -> String {
    js_words(s).collect::<Vec<_>>().join(" ")
}

/// Escapes `s` so the pattern matches it literally as both a POSIX basic and extended regular
/// expression (git's `--author` uses either, depending on the caller): special characters become
/// one-character bracket expressions (`.` -> `[.]`), which both dialects read the same way; `^`
/// becomes `\^` (inside brackets it would need a leading character that also matches).
pub fn escape_regex(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '^' => out.push_str("\\^"),
            '\\' => out.push_str("[\\]"),
            '$' | '.' | '|' | '?' | '*' | '+' | '(' | ')' | '[' | ']' | '{' | '}' => {
                out.push('[');
                out.push(c);
                out.push(']');
            }
            _ => out.push(c),
        }
    }
    out
}

/// Union-find over sample indices; the smaller index stays the root, so results do not depend
/// on union order.
struct DisjointSet {
    parent: Vec<usize>,
}

impl DisjointSet {
    fn add(&mut self) -> usize {
        self.parent.push(self.parent.len());
        self.parent.len() - 1
    }

    fn find(&mut self, x: usize) -> usize {
        let mut r = x;
        while let Some(&p) = self.parent.get(r) {
            if p == r {
                break;
            }
            r = p;
        }
        let mut c = x;
        while let Some(&next) = self.parent.get(c) {
            if next == r {
                break;
            }
            if let Some(slot) = self.parent.get_mut(c) {
                *slot = r;
            }
            c = next;
        }
        r
    }

    fn union(&mut self, a: usize, b: usize) {
        let ra = self.find(a);
        let rb = self.find(b);
        match ra.cmp(&rb) {
            Ordering::Less => {
                if let Some(slot) = self.parent.get_mut(rb) {
                    *slot = ra;
                }
            }
            Ordering::Greater => {
                if let Some(slot) = self.parent.get_mut(ra) {
                    *slot = rb;
                }
            }
            Ordering::Equal => {}
        }
    }
}

/// Groups author spellings into people (pure and order independent). Two spellings belong to
/// the same group when their e-mail addresses are equal ignoring case, or their names are equal
/// ignoring case and white space (a person committing from several addresses). Spellings with
/// an empty name are grouped by e-mail only; with an empty e-mail, by name only.
///
/// Returns the groups sorted by commit count (descending), then display name, then key.
pub fn group_authors(samples: &[AuthorSample]) -> Vec<AuthorGroup> {
    // Merge identical spellings first so counts add up.
    let mut merged: HashMap<(&str, &str), AuthorSample> = HashMap::new();
    for s in samples {
        let k = (s.identity.name.as_str(), s.identity.email.as_str());
        match merged.get_mut(&k) {
            Some(prior) => {
                prior.commits += s.commits;
                prior.last_time = prior.last_time.max(s.last_time);
            }
            None => {
                merged.insert(k, s.clone());
            }
        }
    }
    let mut list: Vec<AuthorSample> = merged.into_values().collect();
    list.sort_by(|a, b| {
        cmp_utf16(&email_key(&a.identity.email), &email_key(&b.identity.email))
            .then_with(|| cmp_utf16(&a.identity.name, &b.identity.name))
            .then_with(|| cmp_utf16(&a.identity.email, &b.identity.email))
    });
    let mut sets = DisjointSet { parent: Vec::new() };
    let mut by_email: HashMap<String, usize> = HashMap::new();
    let mut by_name: HashMap<String, usize> = HashMap::new();
    for s in &list {
        let id = sets.add();
        let e = email_key(&s.identity.email);
        let n = name_key(&s.identity.name);
        if !e.is_empty() {
            match by_email.get(&e) {
                Some(&seen) => sets.union(seen, id),
                None => {
                    by_email.insert(e, id);
                }
            }
        }
        if !n.is_empty() {
            match by_name.get(&n) {
                Some(&seen) => sets.union(seen, id),
                None => {
                    by_name.insert(n, id);
                }
            }
        }
    }
    // Members per root, roots in order of first appearance.
    let mut roots: Vec<usize> = Vec::new();
    let mut members: HashMap<usize, Vec<&AuthorSample>> = HashMap::new();
    for (i, s) in list.iter().enumerate() {
        let root = sets.find(i);
        members
            .entry(root)
            .or_insert_with(|| {
                roots.push(root);
                Vec::new()
            })
            .push(s);
    }
    let mut groups: Vec<AuthorGroup> = roots
        .iter()
        .filter_map(|r| members.get(r))
        .map(|arr| build_group(arr))
        .collect();
    groups.sort_by(|a, b| {
        b.commits
            .cmp(&a.commits)
            .then_with(|| cmp_utf16(&name_key(&a.name), &name_key(&b.name)))
            .then_with(|| cmp_utf16(&a.key, &b.key))
    });
    groups
}

fn sorted_unique(values: impl Iterator<Item = String>) -> Vec<String> {
    let mut v: Vec<String> = values.filter(|e| !e.is_empty()).collect();
    v.sort_by(|a, b| cmp_utf16(a, b));
    v.dedup();
    v
}

struct NameVote<'a> {
    name: &'a str,
    commits: u64,
    last: i64,
}

fn build_group(arr: &[&AuthorSample]) -> AuthorGroup {
    let emails = sorted_unique(arr.iter().map(|s| email_key(&s.identity.email)));
    let mut votes: Vec<NameVote<'_>> = Vec::new();
    for s in arr {
        let k = js_trim(&s.identity.name);
        if k.is_empty() {
            continue;
        }
        let i = if let Some(i) = votes.iter().position(|v| v.name == k) {
            i
        } else {
            votes.push(NameVote {
                name: k,
                commits: 0,
                last: 0,
            });
            votes.len() - 1
        };
        if let Some(v) = votes.get_mut(i) {
            v.commits += s.commits;
            v.last = v.last.max(s.last_time);
        }
    }
    votes.sort_by(|a, b| {
        b.commits
            .cmp(&a.commits)
            .then_with(|| b.last.cmp(&a.last))
            .then_with(|| cmp_utf16(a.name, b.name))
    });
    let raw_emails = sorted_unique(arr.iter().map(|s| js_trim(&s.identity.email).to_owned()));
    let first_name = votes.first().map(|v| v.name);
    let key = emails.first().cloned().unwrap_or_else(|| {
        format!(
            "name:{}",
            name_key(arr.first().map_or("", |s| s.identity.name.as_str()))
        )
    });
    let filter = if raw_emails.is_empty() {
        vec![format!("^{} [<]", escape_regex(first_name.unwrap_or("")))]
    } else {
        raw_emails
            .iter()
            .map(|e| format!("<{}>", escape_regex(e)))
            .collect()
    };
    AuthorGroup {
        key,
        name: first_name
            .map(str::to_owned)
            .or_else(|| emails.first().cloned())
            .unwrap_or_default(),
        identities: arr.iter().map(|s| s.identity.clone()).collect(),
        commits: arr.iter().map(|s| s.commits).sum(),
        last_time: arr.iter().fold(0, |t, s| t.max(s.last_time)),
        emails,
        filter,
    }
}

/// Resolves a team against author groups (pure).
pub fn resolve_team(team: &AuthorTeam, groups: &[AuthorGroup]) -> AuthorTeamGroup {
    let wanted: HashSet<String> = team
        .members
        .iter()
        .flat_map(|m| [fold_case(js_trim(m)), name_key(m)])
        .collect();
    let authors: Vec<AuthorGroup> = groups
        .iter()
        .filter(|g| {
            g.emails.iter().any(|e| wanted.contains(e))
                || g.identities.iter().any(|i| {
                    wanted.contains(&name_key(&i.name))
                        || wanted.contains(&fold_case(js_trim(&i.email)))
                })
        })
        .cloned()
        .collect();
    let mut filter: Vec<String> = Vec::new();
    for f in authors.iter().flat_map(|g| g.filter.iter()) {
        if !filter.contains(f) {
            filter.push(f.clone());
        }
    }
    AuthorTeamGroup {
        team: team.clone(),
        commits: authors.iter().map(|g| g.commits).sum(),
        authors,
        filter,
    }
}

/// The user's teams, read on every [`AuthorIndex::teams`] call.
pub type AuthorTeamsSource = Arc<dyn Fn() -> Vec<AuthorTeam> + Send + Sync>;

/// Options of [`AuthorIndex`] (TS `AuthorIndexOptions`; the logger is `tracing`).
#[derive(Clone, Default)]
pub struct AuthorIndexOptions {
    /// Most commits read per repository (default [`DEFAULT_MAX_AUTHOR_COMMITS`]), newest first.
    pub max_commits: Option<usize>,
    /// The user's teams (read on every `teams` call).
    pub teams: Option<AuthorTeamsSource>,
}

impl fmt::Debug for AuthorIndexOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthorIndexOptions")
            .field("max_commits", &self.max_commits)
            .field("teams", &self.teams.is_some())
            .finish()
    }
}

/// Default of [`AuthorIndexOptions::max_commits`] (TS `defaultMaxAuthorCommits`).
pub const DEFAULT_MAX_AUTHOR_COMMITS: usize = 200_000;

/// Groups shared between the index and its callers.
pub type AuthorGroups = Arc<Vec<AuthorGroup>>;

/// Following one session (TS `attach`'s closure state).
struct Attachment {
    id: u64,
    session: QuerySession,
    sub: Option<Release>,
    life: CancellationToken,
    /// A reload is running (or spawned).
    running: bool,
    /// Ref changes seen; a reload runs again when it moved during the reload.
    changes: u64,
}

#[derive(Default)]
struct State {
    groups: AuthorGroups,
    truncated: bool,
    attached: Option<Attachment>,
    seq: u64,
}

struct Inner {
    max_commits: usize,
    teams: Option<AuthorTeamsSource>,
    states: Mutex<HashMap<RepoId, State>>,
    tasks: BackgroundTasks,
    next_attachment: AtomicU64,
}

/// What a detached attachment leaves to drop outside the lock.
fn retire(a: Attachment) {
    a.life.cancel();
    drop(a.sub);
}

impl Inner {
    fn states(&self) -> MutexGuard<'_, HashMap<RepoId, State>> {
        self.states.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn load(
        self: &Arc<Self>,
        session: &QuerySession,
        o: &CallOptions,
    ) -> BoxFuture<'static, Result<AuthorGroups>> {
        if let Some(reason) = o.cancel.reason() {
            return Box::pin(std::future::ready(Err(reason)));
        }
        let ticket = {
            let mut states = self.states();
            let state = states.entry(session.id.clone()).or_default();
            state.seq += 1;
            state.seq
        };
        let max = self.max_commits;
        let query = CommitQuery {
            refs: Some(CommitRefs::All),
            limit: Some(u32::try_from(max.saturating_add(1)).unwrap_or(u32::MAX)),
            ..CommitQuery::default()
        };
        let opts = CallOptions {
            priority: Some(o.priority.unwrap_or(Priority::Background)),
            ..o.clone()
        };
        let mut stream = session.engine.log.search(&session.info, &query, &opts);
        let cancel = o.cancel.clone();
        let repo = session.id.clone();
        let weak = Arc::downgrade(self);
        Box::pin(async move {
            let mut counts: HashMap<(String, String), AuthorSample> = HashMap::new();
            let mut n = 0;
            let mut truncated = false;
            while let Some(c) = stream.next().await {
                if n >= max {
                    truncated = true;
                    stream.cancel();
                    break;
                }
                n += 1;
                let time = c.author.time;
                let sample = counts
                    .entry((c.author.name, c.author.email))
                    .or_insert_with_key(|(name, email)| AuthorSample {
                        identity: Identity {
                            name: name.clone(),
                            email: email.clone(),
                        },
                        commits: 0,
                        last_time: 0,
                    });
                sample.commits += 1;
                sample.last_time = sample.last_time.max(time);
                if let Some(reason) = cancel.reason() {
                    stream.cancel();
                    return Err(reason);
                }
            }
            if !truncated {
                stream.completion().await?;
            }
            if let Some(reason) = cancel.reason() {
                return Err(reason);
            }
            let samples: Vec<AuthorSample> = counts.into_values().collect();
            let groups: AuthorGroups = Arc::new(group_authors(&samples));
            if let Some(inner) = weak.upgrade() {
                let mut states = inner.states();
                let state = states.entry(repo).or_default();
                // A newer refresh or ingest started meanwhile owns the state.
                if state.seq == ticket {
                    state.groups = Arc::clone(&groups);
                    state.truncated = truncated;
                }
            }
            Ok(groups)
        })
    }

    /// `repo.changed` with `refs` for attachment `id` of `repo`.
    fn on_refs_changed(self: &Arc<Self>, repo: &RepoId, id: u64) {
        let start = {
            let mut states = self.states();
            let Some(att) = states
                .get_mut(repo)
                .and_then(|s| s.attached.as_mut())
                .filter(|a| a.id == id)
            else {
                return;
            };
            if att.life.is_cancelled() {
                return;
            }
            att.changes += 1;
            if att.running {
                None
            } else {
                att.running = true;
                Some((att.session.clone(), att.life.clone(), att.changes))
            }
        };
        if let Some((session, life, seen)) = start {
            let weak = Arc::downgrade(self);
            let repo = repo.clone();
            self.tasks
                .spawn(reload(weak, repo, id, session, life, seen));
        }
    }
}

/// Reloads until no ref change arrived during the last reload (TS `attach`'s `reload`).
async fn reload(
    weak: Weak<Inner>,
    repo: RepoId,
    id: u64,
    session: QuerySession,
    life: CancellationToken,
    mut seen: u64,
) {
    loop {
        let Some(inner) = weak.upgrade() else {
            return;
        };
        let opts = CallOptions {
            cancel: life.clone(),
            priority: Some(Priority::Background),
            ..CallOptions::default()
        };
        let load = inner.load(&session, &opts);
        drop(inner);
        if let Err(e) = load.await
            && e.code() != ErrorCode::Cancelled
        {
            tracing::warn!(code = ?e.code(), "author refresh failed");
        }
        let Some(inner) = weak.upgrade() else {
            return;
        };
        let mut states = inner.states();
        let Some(att) = states
            .get_mut(&repo)
            .and_then(|s| s.attached.as_mut())
            .filter(|a| a.id == id)
        else {
            return;
        };
        if att.changes == seen || life.is_cancelled() {
            att.running = false;
            return;
        }
        seen = att.changes;
    }
}

/// The authors of each repository, grouped case-insensitively by e-mail and by name, for the
/// graph's author and team filter (TS `AuthorIndex`).
///
/// [`groups`](Self::groups) is synchronous and returns what was last loaded (empty before the
/// first [`refresh`](Self::refresh)); `refresh` reads the commit history of all refs from the
/// engine. After [`attach`](Self::attach) the groups reload when refs change.
/// [`ingest`](Self::ingest) lets a caller that already holds author data (a loaded graph) feed
/// it without reading git again.
///
/// Background reloads run on the index's task set: a host spawns [`run`](Self::run);
/// [`when_idle`](Self::when_idle) drives them until none is left (libraries never spawn,
/// rust-coding-standards.md §13.2).
pub struct AuthorIndex {
    inner: Arc<Inner>,
}

impl fmt::Debug for AuthorIndex {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AuthorIndex")
            .field("max_commits", &self.inner.max_commits)
            .finish_non_exhaustive()
    }
}

impl Default for AuthorIndex {
    fn default() -> Self {
        Self::new(AuthorIndexOptions::default())
    }
}

impl AuthorIndex {
    /// An empty index.
    pub fn new(opts: AuthorIndexOptions) -> Self {
        Self {
            inner: Arc::new(Inner {
                max_commits: opts
                    .max_commits
                    .unwrap_or(DEFAULT_MAX_AUTHOR_COMMITS)
                    .max(1),
                teams: opts.teams,
                states: Mutex::new(HashMap::new()),
                tasks: BackgroundTasks::new(),
                next_attachment: AtomicU64::new(1),
            }),
        }
    }

    /// The grouped authors of repository `id` as last loaded.
    pub fn groups(&self, id: &RepoId) -> AuthorGroups {
        self.inner
            .states()
            .get(id)
            .map(|s| Arc::clone(&s.groups))
            .unwrap_or_default()
    }

    /// True when the last load stopped at `max_commits` (older authors may be missing).
    pub fn truncated(&self, id: &RepoId) -> bool {
        self.inner.states().get(id).is_some_and(|s| s.truncated)
    }

    /// The configured teams resolved against repository `id`'s authors.
    pub fn teams(&self, id: &RepoId) -> Vec<AuthorTeamGroup> {
        let groups = self.groups(id);
        let teams = self.inner.teams.as_ref().map(|f| f()).unwrap_or_default();
        teams.iter().map(|t| resolve_team(t, &groups)).collect()
    }

    /// Replaces repository `id`'s groups with those of `samples` (for example from graph rows).
    pub fn ingest(&self, id: &RepoId, samples: &[AuthorSample]) -> AuthorGroups {
        let groups: AuthorGroups = Arc::new(group_authors(samples));
        let mut states = self.inner.states();
        let state = states.entry(id.clone()).or_default();
        // A refresh that started earlier must not overwrite this newer data.
        state.seq += 1;
        state.groups = Arc::clone(&groups);
        state.truncated = false;
        groups
    }

    /// Reads the authors of every ref's history (at most `max_commits` newest commits) and
    /// groups them.
    ///
    /// The load starts when this is called, as in TypeScript: a later [`ingest`](Self::ingest)
    /// or refresh owns the groups even if this one finishes after it.
    ///
    /// # Errors
    ///
    /// The engine's failure, or `Cancelled`/`Timeout` from `o`; the previous groups stay.
    pub fn refresh(
        &self,
        session: &QuerySession,
        o: &CallOptions,
    ) -> impl Future<Output = Result<AuthorGroups>> + Send + 'static {
        self.inner.load(session, o)
    }

    /// Reloads `session`'s groups (in the background) whenever its refs change. Reloads never
    /// overlap: changes that arrive during one cause exactly one more after it. The returned
    /// guard stops following and cancels a running reload when released or dropped (call
    /// `detach()` on it to follow until [`forget`](Self::forget)); the loaded groups stay until
    /// `forget`.
    pub fn attach(&self, session: &QuerySession) -> Release {
        let id = self
            .inner
            .next_attachment
            .fetch_add(1, AtomicOrdering::Relaxed);
        let life = CancellationToken::new();
        let repo = session.id.clone();
        let prior = {
            let mut states = self.inner.states();
            states
                .entry(repo.clone())
                .or_default()
                .attached
                .replace(Attachment {
                    id,
                    session: session.clone(),
                    sub: None,
                    life: life.clone(),
                    running: false,
                    changes: 0,
                })
        };
        if let Some(prior) = prior {
            retire(prior);
        }
        let weak = Arc::downgrade(&self.inner);
        let on_repo = repo.clone();
        let sub = session.events.on(move |e| {
            if let RepoEvent::Changed(c) = e
                && c.areas.contains(&ChangeArea::Refs)
                && let Some(inner) = weak.upgrade()
            {
                inner.on_refs_changed(&on_repo, id);
            }
        });
        let unused = {
            let mut states = self.inner.states();
            match states
                .get_mut(&repo)
                .and_then(|s| s.attached.as_mut())
                .filter(|a| a.id == id)
            {
                Some(att) => {
                    att.sub = Some(sub);
                    None
                }
                None => Some(sub),
            }
        };
        drop(unused);
        let weak = Arc::downgrade(&self.inner);
        Release::new(move || {
            life.cancel();
            let Some(inner) = weak.upgrade() else {
                return;
            };
            let taken = {
                let mut states = inner.states();
                states.get_mut(&repo).and_then(|s| {
                    if s.attached.as_ref().is_some_and(|a| a.id == id) {
                        s.attached.take()
                    } else {
                        None
                    }
                })
            };
            if let Some(att) = taken {
                retire(att);
            }
        })
    }

    /// Drops what is known about a repository (call when its session closes).
    pub fn forget(&self, id: &RepoId) {
        let removed = self.inner.states().remove(id);
        if let Some(att) = removed.and_then(|s| s.attached) {
            retire(att);
        }
    }

    /// Drives the background reloads until none is left (Rust addition: the TS event loop ran
    /// them).
    pub async fn when_idle(&self) {
        self.inner.tasks.run_until_idle().await;
    }

    /// Drives the background reloads until `cancel` is cancelled (what a host spawns).
    pub async fn run(&self, cancel: CancellationToken) {
        self.inner.tasks.run(cancel).await;
    }

    /// Drives the background reloads while `fut` is pending; returns `fut`'s output.
    pub async fn drive_until<F: Future>(&self, fut: F) -> F::Output {
        self.inner.tasks.drive_until(fut).await
    }
}

#[cfg(test)]
mod props;
#[cfg(test)]
mod tests;
