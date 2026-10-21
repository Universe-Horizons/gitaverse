/** Arbitrary commit DAGs for graph-layout and ancestry properties. */
import * as fc from 'fast-check';

import type { Commit, ObjectFormat, Oid } from '@git-averse/domain';

/**
 * A commit DAG in creation order: `parents[i]` lists the parent indices of commit `i`, all
 * smaller than `i` (so the graph is acyclic), distinct, first parent first. Index 0 is a root.
 */
export interface CommitDag {
  readonly parents: readonly (readonly number[])[];
}

/** Options of {@link arbCommitDag}. */
export interface CommitDagOptions {
  /** Upper bound on the number of commits (default 30, at least 1). */
  readonly maxCommits?: number;
  /** Allow merges with 3-4 parents. */
  readonly octopus?: boolean;
  /** Append a criss-cross merge (two merges with the same two parents in swapped order). */
  readonly crissCross?: boolean;
  /** Allow additional roots (orphan branches; default true). */
  readonly multipleRoots?: boolean;
}

/** One commit's raw choices: how many parents and which (taken modulo the index). */
const arbChoice = fc.record({
  kind: fc.nat({ max: 99 }),
  picks: fc.array(fc.nat(), { minLength: 4, maxLength: 4 }),
});

/** Random DAGs; shrinking removes commits and simplifies merges. */
export function arbCommitDag(o: CommitDagOptions = {}): fc.Arbitrary<CommitDag> {
  const max = Math.max(1, o.maxCommits ?? 30);
  const roots = o.multipleRoots !== false;
  return fc.array(arbChoice, { minLength: 0, maxLength: max - 1 }).map((choices) => {
    const parents: number[][] = [[]];
    choices.forEach((c, k) => {
      const i = k + 1;
      // 5% new root, 20% merge (octopus: a third of merges with 3-4 parents), else linear.
      let count = c.kind < 5 && roots ? 0 : c.kind < 25 ? 2 : 1;
      if (count === 2 && o.octopus === true && c.kind < 12) count = c.kind < 8 ? 3 : 4;
      const chosen: number[] = [];
      for (const pick of c.picks) {
        if (chosen.length >= Math.min(count, i)) break;
        // Linear history prefers the previous commit, keeping long first-parent chains.
        const p = chosen.length === 0 && count === 1 && pick % 3 !== 0 ? i - 1 : pick % i;
        if (!chosen.includes(p)) chosen.push(p);
      }
      parents.push(chosen);
    });
    if (o.crissCross === true) {
      const base = parents.length - 1;
      parents.push([base], [base], [base + 1, base + 2], [base + 2, base + 1]);
    }
    return { parents };
  });
}

/** Deterministic id of commit `i` (readable: the index in hex, zero-padded). */
export function dagOid(i: number, format: ObjectFormat = 'sha1'): Oid {
  // Zero-padded lower-case hex of the canonical length is a valid Oid.
  return (i + 1).toString(16).padStart(format === 'sha1' ? 40 : 64, '0') as Oid;
}

const emptyTree: Readonly<Record<ObjectFormat, string>> = {
  sha1: '4b825dc642cb6eb9a060e54bf8d69288fbee4904',
  sha256: '6ef19b41225c5369f1c104d45d8d85efa9b057b53b14b4b9b939dd74decc5321',
};

/**
 * Domain commits of `dag`, newest first (reverse creation order, a valid topological order).
 * Commit `i` has id {@link dagOid}(i), subject `c<i>`, author/committer time
 * 1_700_000_000 + 60 i and the empty tree.
 */
export function dagToCommits(dag: CommitDag, format: ObjectFormat = 'sha1'): readonly Commit[] {
  // The empty tree id of the format is a valid Oid.
  const tree = emptyTree[format] as Oid;
  const out: Commit[] = dag.parents.map((ps, i) => {
    const sig = {
      name: `Author ${String(i % 5)}`,
      email: `a${String(i % 5)}@example.com`,
      time: 1_700_000_000 + 60 * i,
      offsetMinutes: 0,
    };
    return {
      oid: dagOid(i, format),
      tree,
      parents: ps.map((p) => dagOid(p, format)),
      author: sig,
      committer: sig,
      subject: `c${String(i)}`,
      body: '',
    };
  });
  return out.reverse();
}
