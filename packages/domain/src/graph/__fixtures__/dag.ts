/**
 * Test fixtures for the graph engine: deterministic OIDs, hand-written DAGs, columnar batch
 * builders, a random-DAG arbitrary (local stand-in for `arb.commitDag` until M-09 ships it)
 * and a controllable clock.
 */
import * as fc from 'fast-check';

import type { Release, TimerSource } from '@git-averse/kernel';

import { oidFromBytes, type Oid } from '../../model/index.js';
import { CommitGraphStore } from '../commit-graph-store.js';
import { EDGE_WORDS, readEdge, type Edge, type LaneRows } from '../lane-layout.js';
import type { ColumnarBatch } from '../types.js';

/** FNV-1a over a string, then a few rounds of mixing: 32 well-spread bits. */
function hash32(s: string, round: number): number {
  let h = (0x811c9dc5 ^ round) >>> 0;
  for (let i = 0; i < s.length; i += 1) {
    h ^= s.charCodeAt(i);
    h = Math.imul(h, 0x01000193) >>> 0;
  }
  h ^= h >>> 15;
  h = Math.imul(h, 0x2c1b3c6d) >>> 0;
  h ^= h >>> 12;
  return h >>> 0;
}

/** Deterministic, practically unique OID bytes for a name. */
export function oidBytesFor(name: string, oidLen: 20 | 32 = 20): Uint8Array {
  const out = new Uint8Array(oidLen);
  for (let w = 0; w < oidLen / 4; w += 1) {
    const h = hash32(name, w);
    out[w * 4] = h & 0xff;
    out[w * 4 + 1] = (h >>> 8) & 0xff;
    out[w * 4 + 2] = (h >>> 16) & 0xff;
    out[w * 4 + 3] = (h >>> 24) & 0xff;
  }
  return out;
}

export function oidFor(name: string, oidLen: 20 | 32 = 20): Oid {
  const r = oidFromBytes(oidBytesFor(name, oidLen));
  if (!r.ok) throw new Error('bad oid');
  return r.value;
}

/** One commit of a test DAG, by name. */
export interface TestCommit {
  readonly name: string;
  readonly parents: readonly string[];
  readonly time?: number;
  readonly author?: string;
  readonly email?: string;
  readonly subject?: string;
}

/** Builds a batch from commits given in display order (children first). */
export function batchOf(commits: readonly TestCommit[], oidLen: 20 | 32 = 20): ColumnarBatch {
  const count = commits.length;
  const oids = new Uint8Array(count * oidLen);
  const parentOffsets = new Uint32Array(count + 1);
  const parentList: Uint8Array[] = [];
  const authorTimes = new Float64Array(count);
  const isMerge = new Uint8Array(count);
  commits.forEach((c, k) => {
    oids.set(oidBytesFor(c.name, oidLen), k * oidLen);
    parentOffsets[k] = parentList.length;
    for (const p of c.parents) parentList.push(oidBytesFor(p, oidLen));
    authorTimes[k] = c.time ?? 1_700_000_000 + (count - k) * 60;
    isMerge[k] = c.parents.length > 1 ? 1 : 0;
  });
  parentOffsets[count] = parentList.length;
  const parentOids = new Uint8Array(parentList.length * oidLen);
  parentList.forEach((p, j) => {
    parentOids.set(p, j * oidLen);
  });
  return {
    count,
    oidLen,
    oids,
    parentOffsets,
    parentOids,
    authorTimes,
    authorNames: commits.map((c) => c.author ?? 'Ada Lovelace'),
    authorEmails: commits.map((c) => c.email ?? 'ada@example.com'),
    subjects: commits.map((c) => c.subject ?? c.name),
    isMerge,
  };
}

/** Parses `'name: p1 p2'` lines (display order) into commits. */
export function commitsOf(spec: string): TestCommit[] {
  return spec
    .trim()
    .split('\n')
    .map((line) => line.trim())
    .filter((line) => line !== '')
    .map((line) => {
      const [name = '', rest = ''] = line.split(':');
      return {
        name: name.trim(),
        parents: rest
          .trim()
          .split(/\s+/)
          .filter((p) => p !== ''),
      };
    });
}

/** A store holding the commits, in one batch or split at the given counts. */
export function storeOf(
  commits: readonly TestCommit[],
  opts: { oidLen?: 20 | 32; splits?: readonly number[]; initialCapacity?: number } = {},
): CommitGraphStore {
  const oidLen = opts.oidLen ?? 20;
  const store = new CommitGraphStore({
    oidLen,
    ...(opts.initialCapacity === undefined ? {} : { initialCapacity: opts.initialCapacity }),
  });
  let at = 0;
  for (const s of [...(opts.splits ?? []), commits.length]) {
    const end = Math.min(Math.max(s, at), commits.length);
    store.append(batchOf(commits.slice(at, end), oidLen));
    at = end;
  }
  return store;
}

/** A clock whose time never moves: layouts never yield. */
export const frozenClock: TimerSource = {
  now: () => 0,
  setTimeout: (fn: () => void): Release => {
    fn();
    return { release: () => undefined };
  },
};

/**
 * A clock that advances `stepMs` per `now()` call and fires timers on a real macrotask, counting
 * them (to observe time slicing) and their releases (to observe timer clean-up).
 */
export class SteppingClock implements TimerSource {
  t = 0;
  timers = 0;
  released = 0;
  readonly #stepMs: number;
  readonly #onTimer: (() => void) | undefined;

  constructor(stepMs: number, onTimer?: () => void) {
    this.#stepMs = stepMs;
    this.#onTimer = onTimer;
  }

  now(): number {
    this.t += this.#stepMs;
    return this.t;
  }

  setTimeout(fn: () => void): Release {
    this.timers += 1;
    this.#onTimer?.();
    const h = setTimeout(fn, 0);
    return {
      release: () => {
        this.released += 1;
        clearTimeout(h);
      },
    };
  }
}

/** All edges of row `r`. */
export function edgesAt(rows: LaneRows, r: number): Edge[] {
  const out: Edge[] = [];
  const from = rows.edgeOffsets[r] ?? 0;
  const to = rows.edgeOffsets[r + 1] ?? 0;
  for (let e = from; e < to; e += 1) out.push(readEdge(rows.edges, e));
  return out;
}

/** A plain, comparable copy of the rows. */
export function snapshotRows(rows: LaneRows): {
  lane: number[];
  color: number[];
  edgeOffsets: number[];
  edges: number[];
} {
  return {
    lane: [...rows.lane],
    color: [...rows.color],
    edgeOffsets: [...rows.edgeOffsets],
    edges: [...rows.edges.subarray(0, (rows.edgeOffsets[rows.lane.length] ?? 0) * EDGE_WORDS)],
  };
}

/** Options of {@link arbCommitDag}. */
export interface DagOptions {
  readonly maxCommits: number;
  readonly octopus?: boolean;
  readonly crissCross?: boolean;
  /** Probability-ish weight of extra roots (orphan branches); default on. */
  readonly orphans?: boolean;
}

/**
 * Random commit DAGs in a random valid display order (every child before its parents).
 * Names are `c<k>` with `k` the creation order; parents are older commits.
 */
export function arbCommitDag(opts: DagOptions): fc.Arbitrary<TestCommit[]> {
  const maxExtra = opts.octopus === true ? 4 : 1;
  const commit = fc.record({
    back: fc.nat({ max: 4 }),
    root: fc.nat({ max: opts.orphans === false ? 0 : 19 }),
    extra: fc.array(fc.nat(), { maxLength: maxExtra }),
    mergeRoll: fc.nat({ max: 3 }),
  });
  return fc
    .tuple(
      fc.array(commit, { minLength: 1, maxLength: opts.maxCommits }),
      fc.array(fc.nat(), { maxLength: opts.maxCommits }),
      fc.boolean(),
    )
    .map(([specs, picks, crissCross]) => {
      const parents: number[][] = specs.map((s, k) => {
        if (k === 0 || s.root === 0) return [];
        const ps = [Math.max(0, k - 1 - s.back)];
        if (s.mergeRoll === 0) {
          for (const x of s.extra) {
            const p = x % k;
            if (!ps.includes(p)) ps.push(p);
          }
        }
        return ps;
      });
      if (opts.crissCross === true && crissCross && specs.length >= 6) {
        // a=1, b=2 diverge from 0; m1 = merge(a, b), m2 = merge(b, a) (criss-cross).
        parents[1] = [0];
        parents[2] = [0];
        parents[3] = [1, 2];
        parents[4] = [2, 1];
        parents[5] = [3, 4];
      }
      // Random linear extension, children first (Kahn on the reversed graph).
      const n = specs.length;
      const children = new Array<number>(n).fill(0);
      for (const ps of parents) for (const p of ps) children[p] = (children[p] ?? 0) + 1;
      const ready: number[] = [];
      for (let k = 0; k < n; k += 1) if (children[k] === 0) ready.push(k);
      const order: number[] = [];
      let pick = 0;
      while (ready.length > 0) {
        const i = (picks[pick % Math.max(1, picks.length)] ?? 0) % ready.length;
        pick += 1;
        const [k] = ready.splice(i, 1);
        if (k === undefined) break;
        order.push(k);
        for (const p of parents[k] ?? []) {
          children[p] = (children[p] ?? 0) - 1;
          if (children[p] === 0) ready.push(p);
        }
      }
      return order.map((k) => ({
        name: `c${k}`,
        parents: (parents[k] ?? []).map((p) => `c${p}`),
        author: `Author ${k % 5}`,
        email: `a${k % 5}@example.com`,
        time: 1_600_000_000 + k * 37,
      }));
    });
}

/** Random split points for a list of `n` items. */
export function arbSplits(n: number): fc.Arbitrary<number[]> {
  return fc
    .array(fc.integer({ min: 0, max: Math.max(0, n) }), { maxLength: 6 })
    .map((xs) => [...new Set(xs)].sort((a, b) => a - b));
}

/**
 * A deterministic, repository-like history of `n` commits (newest first): a few long-lived
 * branches that fork, advance and merge back (about 10% merges), like a busy project.
 */
export function syntheticHistory(n: number, seed = 1, maxBranches = 12): TestCommit[] {
  let state = seed >>> 0 || 1;
  const rand = (m: number): number => {
    state = (Math.imul(state, 1664525) + 1013904223) >>> 0;
    return state % m;
  };
  const parents: number[][] = [[]];
  const heads: number[] = [0];
  for (let k = 1; k < n; k += 1) {
    const b = rand(heads.length);
    const head = heads[b] ?? 0;
    const roll = rand(100);
    if (roll < 10 && heads.length > 1) {
      const c = (b + 1 + rand(heads.length - 1)) % heads.length;
      parents.push([head, heads[c] ?? 0]);
      heads[b] = k;
      heads.splice(c, 1);
    } else if (roll < 16 && heads.length < maxBranches) {
      parents.push([head]);
      heads.push(k);
    } else {
      parents.push([head]);
      heads[b] = k;
    }
  }
  const out: TestCommit[] = [];
  for (let k = n - 1; k >= 0; k -= 1) {
    out.push({
      name: `c${k}`,
      parents: (parents[k] ?? []).map((p) => `c${p}`),
      author: `Author ${k % 97}`,
      email: `a${k % 97}@example.com`,
      time: 1_500_000_000 + k * 60,
      subject: `commit ${k}`,
    });
  }
  return out;
}
