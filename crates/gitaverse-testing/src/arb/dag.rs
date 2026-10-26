//! Strategies for commit DAGs, for graph-layout and ancestry properties (port of `arb/dag.ts`).

use gitaverse_domain::{Commit, ObjectFormat, Oid, Signature};
use proptest::prelude::*;

/// A commit DAG in creation order: `parents[i]` lists the parent indices of commit `i`, all
/// smaller than `i` (so the graph is acyclic), distinct, first parent first. Index 0 is a root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitDag {
    /// Parent indices per commit.
    pub parents: Vec<Vec<usize>>,
}

/// Options of [`arb_commit_dag`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommitDagOptions {
    /// Upper bound on the number of commits (default 30, at least 1).
    pub max_commits: usize,
    /// Allow merges with 3-4 parents.
    pub octopus: bool,
    /// Append a criss-cross merge (two merges with the same two parents in swapped order).
    pub criss_cross: bool,
    /// Allow additional roots (orphan branches; default true).
    pub multiple_roots: bool,
}

impl Default for CommitDagOptions {
    fn default() -> Self {
        Self {
            max_commits: 30,
            octopus: false,
            criss_cross: false,
            multiple_roots: true,
        }
    }
}

/// Random DAGs; shrinking removes commits and simplifies merges.
pub fn arb_commit_dag(o: CommitDagOptions) -> BoxedStrategy<CommitDag> {
    let max = o.max_commits.max(1);
    let choice = (0..=99u32, prop::array::uniform4(0..=u32::MAX >> 1));
    prop::collection::vec(choice, 0..max)
        .prop_map(move |choices| {
            let mut parents: Vec<Vec<usize>> = vec![Vec::new()];
            for (k, (kind, picks)) in choices.into_iter().enumerate() {
                let i = k + 1;
                // 5% new root, 20% merge (octopus: a third of merges with 3-4 parents), else
                // linear.
                let mut count = if kind < 5 && o.multiple_roots {
                    0
                } else if kind < 25 {
                    2
                } else {
                    1
                };
                if count == 2 && o.octopus && kind < 12 {
                    count = if kind < 8 { 3 } else { 4 };
                }
                let mut chosen: Vec<usize> = Vec::new();
                for pick in picks {
                    if chosen.len() >= count.min(i) {
                        break;
                    }
                    let pick = usize::try_from(pick).unwrap_or(0);
                    // Linear history prefers the previous commit, keeping long first-parent
                    // chains.
                    let p = if chosen.is_empty() && count == 1 && pick % 3 != 0 {
                        i - 1
                    } else {
                        pick % i
                    };
                    if !chosen.contains(&p) {
                        chosen.push(p);
                    }
                }
                parents.push(chosen);
            }
            if o.criss_cross {
                let base = parents.len() - 1;
                parents.push(vec![base]);
                parents.push(vec![base]);
                parents.push(vec![base + 1, base + 2]);
                parents.push(vec![base + 2, base + 1]);
            }
            CommitDag { parents }
        })
        .boxed()
}

/// Deterministic id of commit `i` (readable: the index in hex, zero-padded).
pub fn dag_oid(i: usize, format: ObjectFormat) -> Oid {
    let hex = format!("{:0width$x}", i + 1, width = format.hex_len());
    Oid::parse(&hex).expect("zero-padded lower-case hex of the canonical length")
}

/// The empty tree's id in `format`.
fn empty_tree(format: ObjectFormat) -> Oid {
    let hex = match format {
        ObjectFormat::Sha1 => "4b825dc642cb6eb9a060e54bf8d69288fbee4904",
        ObjectFormat::Sha256 => "6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321",
    };
    Oid::parse(hex).expect("the empty tree id")
}

/// Domain commits of `dag`, newest first (reverse creation order, a valid topological order).
/// Commit `i` has id [`dag_oid`]`(i)`, subject `c<i>`, author/committer time
/// `1_700_000_000 + 60 i` and the empty tree.
pub fn dag_to_commits(dag: &CommitDag, format: ObjectFormat) -> Vec<Commit> {
    let tree = empty_tree(format);
    let mut out: Vec<Commit> = dag
        .parents
        .iter()
        .enumerate()
        .map(|(i, ps)| {
            let n = i64::try_from(i).unwrap_or(i64::MAX);
            let sig = Signature {
                name: format!("Author {}", i % 5),
                email: format!("a{}@example.com", i % 5),
                time: 1_700_000_000 + 60 * n,
                offset_minutes: 0,
            };
            Commit {
                oid: dag_oid(i, format),
                tree: tree.clone(),
                parents: ps.iter().map(|p| dag_oid(*p, format)).collect(),
                author: sig.clone(),
                committer: sig,
                subject: format!("c{i}"),
                body: String::new(),
                signature: None,
                trailers: None,
            }
        })
        .collect();
    out.reverse();
    out
}
