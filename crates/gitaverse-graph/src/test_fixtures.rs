//! Test fixtures for the graph engine (port of `graph/__fixtures__/dag.ts`): deterministic OIDs,
//! hand-written DAGs, columnar batch builders, a random-DAG strategy and controllable clocks.
//!
//! Shared by the unit tests and, through `#[path]`, by the integration tests in `tests/`. It
//! therefore names only items re-exported at the crate root (`crate::X` resolves to the library
//! in unit tests and to the test crate's `use gitaverse_graph::X` imports in `tests/`).

use std::sync::{Arc, Mutex};
use std::time::Duration;

use gitaverse_domain::{ObjectFormat, Oid};
use gitaverse_kernel::{Release, TimerSource};
use proptest::prelude::*;

use crate::{
    ColumnarBatch, CommitGraphStore, CommitGraphStoreOptions, EDGE_WORDS, Edge, LaneRows, read_edge,
};

/// FNV-1a over the UTF-16 units of a string, then a few rounds of mixing: 32 well-spread bits.
fn hash32(s: &str, round: u32) -> u32 {
    let mut h = 0x811c_9dc5_u32 ^ round;
    for unit in s.encode_utf16() {
        h ^= u32::from(unit);
        h = h.wrapping_mul(0x0100_0193);
    }
    h ^= h >> 15;
    h = h.wrapping_mul(0x2c1b_3c6d);
    h ^= h >> 12;
    h
}

/// Deterministic, practically unique OID bytes for a name.
pub(crate) fn oid_bytes_for(name: &str, format: ObjectFormat) -> Vec<u8> {
    let len = format.hex_len() / 2;
    let mut out = Vec::with_capacity(len);
    for w in 0..len / 4 {
        out.extend_from_slice(&hash32(name, u32::try_from(w).unwrap()).to_le_bytes());
    }
    out
}

/// The SHA-1 OID of a name.
pub(crate) fn oid_for(name: &str) -> Oid {
    Oid::from_bytes(&oid_bytes_for(name, ObjectFormat::Sha1)).unwrap()
}

/// The OID of a name in `format`.
pub(crate) fn oid_for_format(name: &str, format: ObjectFormat) -> Oid {
    Oid::from_bytes(&oid_bytes_for(name, format)).unwrap()
}

/// One commit of a test DAG, by name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TestCommit {
    pub(crate) name: String,
    pub(crate) parents: Vec<String>,
    pub(crate) time: Option<i64>,
    pub(crate) author: Option<String>,
    pub(crate) email: Option<String>,
    pub(crate) subject: Option<String>,
}

impl TestCommit {
    /// A commit with default author, time and subject.
    pub(crate) fn new(name: impl Into<String>, parents: &[&str]) -> Self {
        Self {
            name: name.into(),
            parents: parents.iter().map(|p| (*p).to_owned()).collect(),
            time: None,
            author: None,
            email: None,
            subject: None,
        }
    }

    /// The same commit with an author.
    pub(crate) fn by(mut self, author: &str, email: &str) -> Self {
        self.author = Some(author.to_owned());
        self.email = Some(email.to_owned());
        self
    }
}

/// Builds a batch from commits given in display order (children first).
pub(crate) fn batch_of_format(commits: &[TestCommit], format: ObjectFormat) -> ColumnarBatch {
    let count = commits.len();
    let len = format.hex_len() / 2;
    let mut oids = Vec::with_capacity(count * len);
    let mut parent_offsets = Vec::with_capacity(count + 1);
    let mut parent_oids = Vec::new();
    let mut author_times = Vec::with_capacity(count);
    let mut is_merge = Vec::with_capacity(count);
    let mut parents = 0u32;
    for (k, c) in commits.iter().enumerate() {
        oids.extend_from_slice(&oid_bytes_for(&c.name, format));
        parent_offsets.push(parents);
        for p in &c.parents {
            parent_oids.extend_from_slice(&oid_bytes_for(p, format));
            parents += 1;
        }
        let default_time = 1_700_000_000 + i64::try_from((count - k) * 60).unwrap();
        author_times.push(c.time.unwrap_or(default_time));
        is_merge.push(c.parents.len() > 1);
    }
    parent_offsets.push(parents);
    ColumnarBatch {
        count,
        object_format: format,
        oids,
        parent_offsets,
        parent_oids,
        author_times,
        author_names: commits
            .iter()
            .map(|c| c.author.clone().unwrap_or_else(|| "Ada Lovelace".into()))
            .collect(),
        author_emails: commits
            .iter()
            .map(|c| c.email.clone().unwrap_or_else(|| "ada@example.com".into()))
            .collect(),
        subjects: commits
            .iter()
            .map(|c| c.subject.clone().unwrap_or_else(|| c.name.clone()))
            .collect(),
        is_merge,
    }
}

/// A SHA-1 batch of the commits.
pub(crate) fn batch_of(commits: &[TestCommit]) -> ColumnarBatch {
    batch_of_format(commits, ObjectFormat::Sha1)
}

/// Parses `name: p1 p2` lines (display order) into commits.
pub(crate) fn commits_of(spec: &str) -> Vec<TestCommit> {
    spec.trim()
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| {
            let mut parts = line.split(':');
            let name = parts.next().unwrap_or("").trim();
            let rest = parts.next().unwrap_or("");
            let parents: Vec<&str> = rest.split_whitespace().collect();
            TestCommit::new(name, &parents)
        })
        .collect()
}

/// Options of [`store_of_with`].
#[derive(Debug, Clone, Default)]
pub(crate) struct StoreOf {
    pub(crate) format: Option<ObjectFormat>,
    pub(crate) splits: Vec<usize>,
    pub(crate) initial_capacity: Option<usize>,
}

/// A store holding the commits, in one batch or split at the given counts.
pub(crate) fn store_of_with(commits: &[TestCommit], opts: &StoreOf) -> CommitGraphStore {
    let format = opts.format.unwrap_or(ObjectFormat::Sha1);
    let mut store = CommitGraphStore::new(CommitGraphStoreOptions {
        object_format: format,
        initial_capacity: opts.initial_capacity,
    });
    let mut at = 0;
    for &s in opts.splits.iter().chain([commits.len()].iter()) {
        let end = s.max(at).min(commits.len());
        store
            .append(&batch_of_format(&commits[at..end], format))
            .unwrap();
        at = end;
    }
    store
}

/// A SHA-1 store holding the commits in one batch.
pub(crate) fn store_of(commits: &[TestCommit]) -> CommitGraphStore {
    store_of_with(commits, &StoreOf::default())
}

/// A clock whose time never moves (layouts never yield); timers fire immediately.
#[derive(Debug, Default)]
pub(crate) struct FrozenClock;

impl TimerSource for FrozenClock {
    fn now(&self) -> Duration {
        Duration::ZERO
    }

    fn set_timeout(&self, _delay: Duration, callback: Box<dyn FnOnce() + Send>) -> Release {
        callback();
        Release::noop()
    }
}

/// The shared frozen clock.
pub(crate) fn frozen_clock() -> Arc<dyn TimerSource> {
    Arc::new(FrozenClock)
}

type Callback = Box<dyn FnOnce() + Send>;

#[derive(Default)]
struct SteppingState {
    t: Duration,
    next_id: u64,
    timers: Vec<(u64, Duration, Callback)>,
    created: usize,
    released: usize,
}

/// A clock that advances `step` per `now()` call and fires due timers from `now()`, counting the
/// timers created (to observe timeouts) and released (to observe timer clean-up).
#[derive(Clone)]
pub(crate) struct SteppingClock {
    step: Duration,
    state: Arc<Mutex<SteppingState>>,
}

impl SteppingClock {
    pub(crate) fn new(step_ms: u64) -> Self {
        Self {
            step: Duration::from_millis(step_ms),
            state: Arc::default(),
        }
    }

    /// Timers created so far.
    pub(crate) fn timers(&self) -> usize {
        self.state.lock().unwrap().created
    }

    /// Timers released (dropped before or after firing) so far.
    pub(crate) fn released(&self) -> usize {
        self.state.lock().unwrap().released
    }
}

impl TimerSource for SteppingClock {
    fn now(&self) -> Duration {
        let (now, due) = {
            let mut s = self.state.lock().unwrap();
            s.t = s.t.saturating_add(self.step);
            let now = s.t;
            let (due, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut s.timers)
                .into_iter()
                .partition(|t| t.1 <= now);
            s.timers = keep;
            (now, due)
        };
        for (_, _, callback) in due {
            callback();
        }
        now
    }

    fn set_timeout(&self, delay: Duration, callback: Box<dyn FnOnce() + Send>) -> Release {
        let mut s = self.state.lock().unwrap();
        s.created += 1;
        let id = s.next_id;
        s.next_id += 1;
        let at = s.t.saturating_add(delay);
        s.timers.push((id, at, callback));
        let state = Arc::clone(&self.state);
        Release::new(move || {
            let mut s = state.lock().unwrap();
            s.released += 1;
            s.timers.retain(|t| t.0 != id);
        })
    }
}

/// All edges of row `r`.
pub(crate) fn edges_at(rows: &LaneRows<'_>, r: usize) -> Vec<Edge> {
    let from = rows.edge_offsets.get(r).copied().unwrap_or(0) as usize;
    let to = rows.edge_offsets.get(r + 1).copied().unwrap_or(0) as usize;
    (from..to)
        .filter_map(|e| read_edge(rows.edges, e))
        .collect()
}

/// A plain, comparable copy of the rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RowsSnapshot {
    pub(crate) lane: Vec<u16>,
    pub(crate) color: Vec<u16>,
    pub(crate) edge_offsets: Vec<u32>,
    pub(crate) edges: Vec<u32>,
}

pub(crate) fn snapshot_rows(rows: &LaneRows<'_>) -> RowsSnapshot {
    let n = rows.lane.len();
    let words = rows.edge_offsets.get(n).copied().unwrap_or(0) as usize * EDGE_WORDS;
    RowsSnapshot {
        lane: rows.lane.to_vec(),
        color: rows.color.to_vec(),
        edge_offsets: rows.edge_offsets.to_vec(),
        edges: rows.edges[..words].to_vec(),
    }
}

/// Options of [`arb_commit_dag`].
#[derive(Debug, Clone, Copy)]
pub(crate) struct DagOptions {
    pub(crate) max_commits: usize,
    pub(crate) octopus: bool,
    pub(crate) criss_cross: bool,
    /// Extra roots (orphan branches); default on.
    pub(crate) orphans: bool,
}

impl DagOptions {
    pub(crate) fn new(max_commits: usize) -> Self {
        Self {
            max_commits,
            octopus: false,
            criss_cross: false,
            orphans: true,
        }
    }
}

/// Random commit DAGs in a random valid display order (every child before its parents).
/// Names are `c<k>` with `k` the creation order; parents are older commits.
pub(crate) fn arb_commit_dag(opts: DagOptions) -> impl Strategy<Value = Vec<TestCommit>> {
    let max_extra = if opts.octopus { 4 } else { 1 };
    let root_max = if opts.orphans { 19u32 } else { 0 };
    let commit = (
        0..=4usize,
        0..=root_max,
        prop::collection::vec(any::<u32>(), 0..=max_extra),
        0..=3u32,
    );
    (
        prop::collection::vec(commit, 1..=opts.max_commits),
        prop::collection::vec(any::<u32>(), 0..=opts.max_commits),
        any::<bool>(),
    )
        .prop_map(move |(specs, picks, criss_cross)| {
            let mut parents: Vec<Vec<usize>> = specs
                .iter()
                .enumerate()
                .map(|(k, (back, root, extra, merge_roll))| {
                    if k == 0 || *root == 0 {
                        return Vec::new();
                    }
                    let mut ps = vec![k.saturating_sub(1 + back)];
                    if *merge_roll == 0 {
                        for x in extra {
                            let p = *x as usize % k;
                            if !ps.contains(&p) {
                                ps.push(p);
                            }
                        }
                    }
                    ps
                })
                .collect();
            if opts.criss_cross && criss_cross && specs.len() >= 6 {
                // a=1, b=2 diverge from 0; m1 = merge(a, b), m2 = merge(b, a) (criss-cross).
                parents[1] = vec![0];
                parents[2] = vec![0];
                parents[3] = vec![1, 2];
                parents[4] = vec![2, 1];
                parents[5] = vec![3, 4];
            }
            // Random linear extension, children first (Kahn on the reversed graph).
            let n = specs.len();
            let mut children = vec![0usize; n];
            for ps in &parents {
                for &p in ps {
                    children[p] += 1;
                }
            }
            let mut ready: Vec<usize> = (0..n).filter(|&k| children[k] == 0).collect();
            let mut order = Vec::with_capacity(n);
            let mut pick = 0usize;
            while !ready.is_empty() {
                let chosen = if picks.is_empty() {
                    0
                } else {
                    picks[pick % picks.len()] as usize
                };
                let i = chosen % ready.len();
                pick += 1;
                let k = ready.remove(i);
                order.push(k);
                for &p in &parents[k] {
                    children[p] -= 1;
                    if children[p] == 0 {
                        ready.push(p);
                    }
                }
            }
            order
                .into_iter()
                .map(|k| TestCommit {
                    name: format!("c{k}"),
                    parents: parents[k].iter().map(|p| format!("c{p}")).collect(),
                    time: Some(1_600_000_000 + i64::try_from(k).unwrap() * 37),
                    author: Some(format!("Author {}", k % 5)),
                    email: Some(format!("a{}@example.com", k % 5)),
                    subject: None,
                })
                .collect()
        })
}

/// Random split points for a list of `n` items.
pub(crate) fn arb_splits(n: usize) -> impl Strategy<Value = Vec<usize>> {
    prop::collection::vec(0..=n, 0..=6).prop_map(|mut xs| {
        xs.sort_unstable();
        xs.dedup();
        xs
    })
}

/// A random DAG with random split points.
pub(crate) fn arb_dag_with_splits(
    opts: DagOptions,
) -> impl Strategy<Value = (Vec<TestCommit>, Vec<usize>)> {
    arb_commit_dag(opts).prop_flat_map(|c| {
        let n = c.len();
        (Just(c), arb_splits(n))
    })
}

/// A deterministic, repository-like history of `n` commits (newest first): a few long-lived
/// branches that fork, advance and merge back (about 10% merges), like a busy project.
pub(crate) fn synthetic_history(n: usize, seed: u32, max_branches: usize) -> Vec<TestCommit> {
    let mut state = if seed == 0 { 1 } else { seed };
    let mut rand = |m: usize| -> usize {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        state as usize % m
    };
    let mut parents: Vec<Vec<usize>> = vec![Vec::new()];
    let mut heads: Vec<usize> = vec![0];
    for k in 1..n {
        let b = rand(heads.len());
        let head = heads[b];
        let roll = rand(100);
        if roll < 10 && heads.len() > 1 {
            let c = (b + 1 + rand(heads.len() - 1)) % heads.len();
            parents.push(vec![head, heads[c]]);
            heads[b] = k;
            heads.remove(c);
        } else if roll < 16 && heads.len() < max_branches {
            parents.push(vec![head]);
            heads.push(k);
        } else {
            parents.push(vec![head]);
            heads[b] = k;
        }
    }
    (0..n)
        .rev()
        .map(|k| TestCommit {
            name: format!("c{k}"),
            parents: parents[k].iter().map(|p| format!("c{p}")).collect(),
            time: Some(1_500_000_000 + i64::try_from(k).unwrap() * 60),
            author: Some(format!("Author {}", k % 97)),
            email: Some(format!("a{}@example.com", k % 97)),
            subject: Some(format!("commit {k}")),
        })
        .collect()
}
