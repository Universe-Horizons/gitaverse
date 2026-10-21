import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { unsafeRefName, type RefName } from '../model/index.js';

import { arbCommitDag, commitsOf, oidFor, storeOf, type TestCommit } from './__fixtures__/dag.js';

import { NearestBranchResolver, type GraphStoreView } from './index.js';

const r = (s: string): RefName => unsafeRefName(s);

function resolver(
  commits: readonly TestCommit[],
  tips: Record<string, string[]>,
): { store: GraphStoreView; nearest: (name: string) => string | undefined } {
  const store = storeOf(commits);
  const map = new Map<number, RefName[]>();
  for (const [commit, names] of Object.entries(tips)) {
    map.set(
      store.indexOf(oidFor(commit)),
      names.map((n) => r(`refs/heads/${n}`)),
    );
  }
  const res = new NearestBranchResolver(store, map);
  return { store, nearest: (name) => res.nearest(store.indexOf(oidFor(name))) };
}

/**
 * Reference model: from every tip, enumerate every path down the DAG (small inputs only) and
 * keep, per commit, the lexicographically smallest (merge hops, hops, name).
 */
function bruteForce(
  store: GraphStoreView,
  tips: ReadonlyMap<number, readonly RefName[]>,
): (string | undefined)[] {
  const best: ([number, number, string] | undefined)[] = Array.from(
    { length: store.length },
    () => undefined,
  );
  const less = (a: [number, number, string], b: [number, number, string] | undefined): boolean =>
    b === undefined ||
    a[0] < b[0] ||
    (a[0] === b[0] && (a[1] < b[1] || (a[1] === b[1] && a[2] < b[2])));
  const walk = (row: number, merges: number, hops: number, name: string): void => {
    const cand: [number, number, string] = [merges, hops, name];
    if (!less(cand, best[row])) return; // a no-better path cannot improve anything below
    best[row] = cand;
    store.parentsOf(row).forEach((p, slot) => {
      if (p < store.length && p > row) walk(p, merges + (slot === 0 ? 0 : 1), hops + 1, name);
    });
  };
  for (const [row, names] of tips) for (const name of names) walk(row, 0, 0, name);
  return best.map((b) => b?.[2]);
}

// main: m3 - m2 - m1 - m0 ; feature f2 - f1 forked at m1 and merged into main at m3.
const dag = commitsOf(`
  m4: m3
  f3: f2
  m3: m2 f2
  f2: f1
  m2: m1
  f1: m1
  m1: m0
  m0:
`);

describe('NearestBranchResolver', () => {
  it('prefers the branch whose first-parent line holds the commit', () => {
    const { nearest } = resolver(dag, { m4: ['main'], f3: ['feature'] });
    expect(nearest('m4')).toBe('refs/heads/main');
    expect(nearest('m2')).toBe('refs/heads/main');
    expect(nearest('f2')).toBe('refs/heads/feature');
    expect(nearest('f1')).toBe('refs/heads/feature');
    // m1 is on both first-parent lines: fewer hops wins (main: m4 m3 m2 m1 = 3, feature: 3) -> tie -> name
    expect(nearest('m1')).toBe('refs/heads/feature');
    expect(nearest('m0')).toBe('refs/heads/feature');
  });

  it('falls back to a merge path when the feature branch is gone', () => {
    const { nearest } = resolver(dag, { m4: ['main'] });
    expect(nearest('f2')).toBe('refs/heads/main');
    expect(nearest('f3')).toBeUndefined(); // not contained in any branch
  });

  it('breaks ties between branches at the same tip by name', () => {
    const { nearest } = resolver(dag, { m4: ['zeta', 'alpha'] });
    expect(nearest('m0')).toBe('refs/heads/alpha');
  });

  it('a tip row resolves to its own branch; closer tips win', () => {
    const { nearest } = resolver(dag, { m4: ['main'], m2: ['release'] });
    expect(nearest('m3')).toBe('refs/heads/main');
    expect(nearest('m2')).toBe('refs/heads/release');
    expect(nearest('m0')).toBe('refs/heads/release');
  });

  it('answers out-of-range rows with undefined and ignores bad tip rows', () => {
    const store = storeOf(dag);
    const res = new NearestBranchResolver(
      store,
      new Map([
        [-1, [r('refs/heads/x')]],
        [99, [r('refs/heads/y')]],
        [1.5, [r('refs/heads/z')]],
      ]),
    );
    expect(res.nearest(-1)).toBeUndefined();
    expect(res.nearest(8)).toBeUndefined();
    expect(res.nearest(0.5)).toBeUndefined();
    expect(res.nearest(7)).toBeUndefined();
  });

  it('does not propagate through unloaded parents or upward edges', () => {
    // b is listed above its child c; x waits for an unloaded parent.
    const { nearest } = resolver(commitsOf('x: gone\nb:\nc: b'), { x: ['x'], c: ['c'] });
    expect(nearest('x')).toBe('refs/heads/x');
    expect(nearest('b')).toBeUndefined();
  });

  it('a merge hop costs more than any number of first-parent hops', () => {
    // b is the second parent of topic's tip (1 hop, 1 merge) and three first-parent hops below
    // main's tip (3 hops, 0 merges): main is nearer.
    const { nearest } = resolver(
      commitsOf(`
        t: q b
        q:
        m3: m2
        m2: m1
        m1: b
        b:
      `),
      { t: ['topic'], m3: ['main'] },
    );
    expect(nearest('b')).toBe('refs/heads/main');
    expect(nearest('q')).toBe('refs/heads/topic');
  });

  it('counts each merge hop on the way down', () => {
    // via x: two merge hops; via y: one merge hop but more commits.
    const { nearest } = resolver(
      commitsOf(`
        x: x1 k
        x1:
        k: k1 c
        k1:
        y: y1
        y1: y2
        y2: y3 c
        y3:
        c:
      `),
      { x: ['a-two-merges'], y: ['z-one-merge'] },
    );
    expect(nearest('c')).toBe('refs/heads/z-one-merge');
  });

  it('with equal merge hops, fewer commits win over a smaller name', () => {
    const { nearest } = resolver(commitsOf('a2: a1\na1: c\nz1: c\nc:'), {
      a2: ['alpha'],
      z1: ['zeta'],
    });
    expect(nearest('c')).toBe('refs/heads/zeta');
    expect(nearest('a1')).toBe('refs/heads/alpha');
  });

  it('with equal hops, the smaller name wins whichever tip is processed last', () => {
    expect(
      resolver(commitsOf('a1: c\nz1: c\nc:'), { a1: ['alpha'], z1: ['zeta'] }).nearest('c'),
    ).toBe('refs/heads/alpha');
    expect(
      resolver(commitsOf('z1: c\na1: c\nc:'), { a1: ['alpha'], z1: ['zeta'] }).nearest('c'),
    ).toBe('refs/heads/alpha');
  });

  it('a tip with no branch names answers undefined; an empty store has no answers', () => {
    const store = storeOf(commitsOf('a:'));
    expect(new NearestBranchResolver(store, new Map([[0, []]])).nearest(0)).toBeUndefined();
    const empty = storeOf([]);
    expect(new NearestBranchResolver(empty, new Map()).nearest(0)).toBeUndefined();
  });

  it('agrees with a brute-force search over random DAGs', () => {
    fc.assert(
      fc.property(
        arbCommitDag({ maxCommits: 30, octopus: true, crissCross: true }).chain((commits) =>
          fc.tuple(
            fc.constant(commits),
            fc.array(
              fc.tuple(fc.nat({ max: commits.length - 1 }), fc.constantFrom('a', 'b', 'c', 'd')),
              { maxLength: 6 },
            ),
          ),
        ),
        ([commits, tipSpecs]) => {
          const store = storeOf(commits);
          const tips = new Map<number, RefName[]>();
          for (const [row, n] of tipSpecs) {
            tips.set(row, [...(tips.get(row) ?? []), r(`refs/heads/${n}`)]);
          }
          const res = new NearestBranchResolver(store, tips);
          const expected = bruteForce(store, tips);
          // Query in reverse order to exercise lazy propagation too.
          for (let row = store.length - 1; row >= 0; row -= 1) {
            expect(res.nearest(row)).toBe(expected[row]);
          }
        },
      ),
      { numRuns: 300 },
    );
  });

  it('answers in any query order (lazy propagation)', () => {
    const { nearest } = resolver(dag, { m4: ['main'], f3: ['feature'] });
    expect(nearest('m0')).toBe('refs/heads/feature');
    expect(nearest('m4')).toBe('refs/heads/main');
  });
});
