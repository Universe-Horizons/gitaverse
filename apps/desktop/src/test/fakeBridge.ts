// A scriptable GitBridge for renderer tests of real-repository mode.
import { vi } from 'vitest';

import type {
  BridgeResult,
  CommitDetail,
  CredentialPrompt,
  FileDiff,
  GitBridge,
  OpOutcome,
  RecentRepository,
  RepoOp,
  RepoSnapshot,
} from '../../shared/bridge';
import type { Commit } from '../model/types';

export const oid = (n: number): string => n.toString(16).padStart(40, '0');

/** A small repository: main (3 commits) and topic (1 commit), two working files. */
export function snapshot(over: Partial<RepoSnapshot> = {}): RepoSnapshot {
  const t0 = new Date(2026, 8, 1).getTime();
  const commit = (n: number, lane: number, parents: number[], msg: string): Commit => ({
    id: oid(n),
    lane,
    parents: parents.map(oid),
    msg,
    author: 'ana@example.dev',
    col: n - 1,
    ts: t0 + n * 864e5,
    tags: n === 1 ? ['v1.0'] : [],
    body: '',
    co: [],
  });
  return {
    repoId: 'r1',
    path: '/home/ana/code/shop',
    name: 'shop',
    commits: [
      commit(1, 0, [], 'Initial commit'),
      commit(2, 0, [1], 'Add cart'),
      commit(3, 1, [2], 'Topic work'),
      commit(4, 0, [2], 'Fix totals'),
    ],
    lanes: [
      {
        name: 'main',
        color: '#56B4E9',
        up: 'origin/main',
        remote: oid(2),
        ahead: 1,
        behind: 0,
        kind: 'local',
        ref: 'refs/heads/main',
      },
      {
        name: 'origin/topic',
        color: '#2BB589',
        up: null,
        remote: null,
        ahead: 0,
        behind: 0,
        kind: 'remote',
        ref: 'refs/remotes/origin/topic',
      },
    ],
    head: 0,
    headName: 'main',
    headState: 'branch',
    wip: [
      { p: 'src/cart.ts', s: 'M', st: 'u' },
      { p: 'README.md', s: 'M', st: 's' },
    ],
    stashes: [{ base: oid(2), msg: 'WIP on main: parked', files: [] }],
    refs: [],
    branches: [
      {
        name: 'main',
        at: oid(4),
        current: true,
        upstream: 'origin/main',
        ahead: 1,
        behind: 0,
        lane: 0,
      },
    ],
    tags: [{ name: 'v1.0', at: oid(1) }],
    remotes: [
      {
        remote: 'origin',
        branches: [
          { name: 'origin/main', at: oid(2) },
          { name: 'origin/topic', at: oid(3) },
        ],
      },
    ],
    authors: { 'ana@example.dev': { name: 'Ana Ruiz', color: '#B9A6FF', initials: 'AR' } },
    operation: { kind: 'none' },
    conflicted: [],
    journal: [],
    loaded: 4,
    complete: true,
    ...over,
  };
}

const ok = <T>(value: T): BridgeResult<T> => ({ ok: true, value });

export class FakeBridge implements GitBridge {
  snap: RepoSnapshot = snapshot();
  recentList: RecentRepository[] = [
    {
      path: '/home/ana/code/shop',
      name: 'shop',
      lastOpenedAt: Date.now() - 864e5,
      missing: false,
      favourite: true,
    },
  ];
  launch: string[] = [];
  folder: string | null = '/home/ana/code/shop';
  /** Next result of `run` (default: success with `snap`). */
  nextRun: BridgeResult<OpOutcome> | null = null;
  openResult: BridgeResult<RepoSnapshot> | null = null;
  readonly ops: RepoOp[] = [];
  private changed: ((repoId: string) => void) | null = null;
  private credential: ((p: CredentialPrompt) => void) | null = null;
  private progress: ((repoId: string, label: string, pct: number) => void) | null = null;

  launchPaths = vi.fn(async () => this.launch);
  pickFolder = vi.fn(async () => this.folder);
  recents = vi.fn(async () => ok<readonly RecentRepository[]>(this.recentList));
  open = vi.fn(async (path: string) => this.openResult ?? ok({ ...this.snap, path }));
  close = vi.fn(async (_repoId: string) => undefined);
  refresh = vi.fn(async (_repoId: string, limit?: number) =>
    ok({
      ...this.snap,
      ...(limit === undefined ? {} : { loaded: Math.min(limit, this.snap.commits.length) }),
    }),
  );
  details = vi.fn(async (_repoId: string, id: string): Promise<BridgeResult<CommitDetail>> =>
    ok({
      oid: id,
      body: 'Body text',
      files: [{ p: 'src/cart.ts', s: 'M' }],
      churn: { add: 12, del: 3, files: 1 },
      coAuthors: ['kenji@example.dev'],
      authors: { 'kenji@example.dev': { name: 'Kenji Mori', color: '#6FD3C1', initials: 'KM' } },
      signed: true,
    }),
  );
  churn = vi.fn(async (_repoId: string, oids: readonly string[]) =>
    ok(Object.fromEntries(oids.map((o, i) => [o, { add: 10 + i, del: i, files: 1 }]))),
  );
  diff = vi.fn(
    async (_repoId: string, _target: unknown, path: string): Promise<BridgeResult<FileDiff>> =>
      ok({
        path,
        binary: false,
        hunks: [
          {
            h: '@@ -1,2 +1,2 @@',
            lines: [
              [' ', 1, 1, 'export const total = 0;'],
              ['-', 2, null, 'export const tax = 0.2;'],
              ['+', null, 2, 'export const tax = 0.21;'],
            ],
          },
        ],
      }),
  );
  run = vi.fn(async (_repoId: string, op: RepoOp): Promise<BridgeResult<OpOutcome>> => {
    this.ops.push(op);
    const r =
      this.nextRun ?? ok({ message: '', warnings: [], conflicts: false, snapshot: this.snap });
    this.nextRun = null;
    return r;
  });
  respondCredential = vi.fn(async () => undefined);
  openTerminal = vi.fn(async () => ok(null));
  onChanged = (fn: (repoId: string) => void): (() => void) => {
    this.changed = fn;
    return () => {
      this.changed = null;
    };
  };
  onCredential = (fn: (p: CredentialPrompt) => void): (() => void) => {
    this.credential = fn;
    return () => {
      this.credential = null;
    };
  };
  onProgress = (fn: (repoId: string, label: string, pct: number) => void): (() => void) => {
    this.progress = fn;
    return () => {
      this.progress = null;
    };
  };
  pathForFile = (file: File): string => `/dropped/${file.name}`;

  emitChanged(repoId: string): void {
    this.changed?.(repoId);
  }
  emitCredential(p: CredentialPrompt): void {
    this.credential?.(p);
  }
  emitProgress(repoId: string, label: string, pct: number): void {
    this.progress?.(repoId, label, pct);
  }
}

/** Lets pending promise callbacks run. */
export async function settle(rounds = 20): Promise<void> {
  for (let i = 0; i < rounds; i++) await Promise.resolve();
}
