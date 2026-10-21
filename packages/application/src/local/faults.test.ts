/**
 * Fault injection over every handler: with permissive write ports (plausible successes) over an
 * in-memory scenario, the N-th port call of a step fails with `Io`, for every N until the step
 * makes fewer calls. Every failure must come back as a value (never a throw), and the step must
 * stop at the failure (no later port call). Covers preconditions + execute, undo and redo.
 */
import { afterAll, beforeAll, describe, expect, it } from 'vitest';

import { createTestSession, type TestSession } from '@git-averse/application-testing';
import {
  unsafeOid,
  unsafeRefName,
  unsafeRepoPath,
  unsafeRepoRelativePath,
  type HeadState,
  type Oid,
  type Ref,
  type StashRef,
} from '@git-averse/domain';
import { AppError, createResultStream, err, ok, type Result } from '@git-averse/kernel';
import type { ReadEngine, WriteEngine } from '@git-averse/ports';
import { InMemoryFileSystem, scenarioBuilder } from '@git-averse/testing';

import type {
  CommandContext,
  CommandHandler,
  CommandKind,
  RepoSnapshot,
} from '../commands/index.js';

import { localHandlers } from './handlers/index.js';

const oid = (c: string): Oid => unsafeOid(c.repeat(40));

const data = scenarioBuilder({ path: '/repo' })
  .commit('a', { files: { 'a.txt': 'one\ntwo\nthree\n', 'b.txt': 'b\n', '.gitmodules': '' } })
  .commit('b', { files: { 'a.txt': 'one\nTWO\nthree\n' } })
  .branch('feature', { at: 'a' })
  .tag('v1', { at: 'a' })
  .tag('v2', { at: 'b', message: 'Release 2' })
  .remoteBranch('origin', 'main', { at: 'b' })
  .upstream('feature', 'origin', 'main')
  .stash({ message: 'one', files: { 'a.txt': 's1\n' } })
  .stash({ message: 'two', files: { 'b.txt': 's2\n' } })
  .config('core.hooksPath', '.h', 'local')
  .index({ 'b.txt': 'b staged\n', 'n.txt': 'new\n' })
  .worktree({ 'a.txt': 'ONE\nTWO\nthree\n', 'u.txt': 'untracked\n' })
  .build();

const headRef = data.status.head;
const headOid = headRef.oid ?? '';

/** Write ports that succeed with plausible values. */
function permissiveWrite(): WriteEngine {
  const anyRef = (name: string, extra: Partial<Ref> = {}): Ref => ({
    name: unsafeRefName(name),
    oid: unsafeOid(headOid),
    objectType: 'commit',
    isHead: false,
    ...extra,
  });
  const stashRef: StashRef = {
    index: 0,
    oid: oid('5'),
    baseOid: unsafeOid(headOid),
    indexOid: oid('6'),
    message: 'On main: m',
    time: 0,
  };
  const head: HeadState = {
    kind: 'branch',
    ref: unsafeRefName('refs/heads/feature'),
    oid: unsafeOid(headOid),
  };
  const sub = {
    name: 'lib',
    path: unsafeRepoRelativePath('vendor/lib'),
    url: 'https://example.invalid/lib.git',
    state: 'initialized' as const,
  };
  const wt = (path: string, isMain: boolean, extra: Record<string, unknown> = {}) => ({
    path: unsafeRepoPath(path),
    head: unsafeOid(headOid),
    isBare: false,
    isDetached: false,
    isMain,
    ...extra,
  });
  const done = () => Promise.resolve(ok(undefined));
  return {
    workingTree: {
      stage: done,
      unstage: done,
      applyPatch: done,
      discard: done,
      clean: () => Promise.resolve(ok([])),
      restore: done,
      removeFromIndex: done,
    },
    commit: {
      commit: () => Promise.resolve(ok(oid('e'))),
      verify: () => Promise.resolve(ok({ state: 'none' as const })),
    },
    branch: {
      create: (_r, o) => Promise.resolve(ok(anyRef(o.name))),
      delete: done,
      rename: (_r, o) => Promise.resolve(ok(anyRef(o.to))),
      checkout: () => Promise.resolve(ok(head)),
      setUpstream: done,
    },
    tag: {
      create: (_r, o) => Promise.resolve(ok(anyRef(o.name, { objectType: 'tag' }))),
      delete: done,
    },
    stash: {
      push: () => Promise.resolve(ok(stashRef)),
      apply: done,
      pop: done,
      drop: done,
      applyPaths: done,
      rename: () => Promise.resolve(ok({ ...stashRef, oid: oid('7') })),
      create: () => Promise.resolve(ok(null)),
      store: done,
    },
    reset: { reset: done },
    revert: { revert: done },
    refUpdate: {
      update: done,
      delete: done,
      symbolicUpdate: done,
      writeTree: () => Promise.resolve(ok(oid('8'))),
      readTree: done,
      commitTree: () => Promise.resolve(ok(oid('9'))),
      mktree: () => Promise.resolve(ok(oid('a'))),
      hashObject: () => Promise.resolve(ok(oid('b'))),
      updateIndexRefresh: done,
    },
    worktree: {
      list: () =>
        Promise.resolve(
          ok([
            wt('/repo', true),
            wt('/wt/one', false, {
              branch: unsafeRefName('refs/heads/feature'),
              locked: { reason: 'r' },
            }),
          ]),
        ),
      add: (_r, o) =>
        Promise.resolve(ok(wt(o.path, false, { branch: unsafeRefName('refs/heads/feature') }))),
      remove: done,
      lock: done,
      unlock: done,
      prune: done,
    },
    submodule: {
      list: () =>
        Promise.resolve(
          ok([
            sub,
            {
              ...sub,
              name: 'other',
              path: unsafeRepoRelativePath('other'),
              state: 'uninitialized' as const,
            },
          ]),
        ),
      add: () => Promise.resolve(ok(sub)),
      init: done,
      update: done,
      deinit: done,
      remove: done,
    },
    hooks: {
      list: () =>
        Promise.resolve(ok([{ name: 'pre-commit', path: '/repo/.h/pre-commit', enabled: true }])),
      hooksPath: () => Promise.resolve(ok('/repo/.h')),
      setEnabled: done,
    },
    maintenance: {
      writeCommitGraph: done,
      hasCommitGraph: () => Promise.resolve(ok({ present: false, changedPaths: false })),
      gc: done,
    },
  };
}

/** Wraps every port so that call number `failAt` (0-based) answers `Err(Io)`. */
function faulty(engine: ReadEngine & WriteEngine, failAt: number) {
  const state = { calls: 0, failed: false, afterFailure: 0 };
  const wrapped: Record<string, unknown> = {};
  for (const [name, port] of Object.entries(engine)) {
    if (name === 'capabilities') {
      wrapped[name] = port;
      continue;
    }
    wrapped[name] = new Proxy(port, {
      get(target, prop, receiver) {
        const member: unknown = Reflect.get(target, prop, receiver);
        if (typeof member !== 'function') return member;
        return (...args: unknown[]) => {
          if (state.failed) state.afterFailure++;
          const n = state.calls++;
          if (n === failAt) {
            state.failed = true;
            const injected = err(
              AppError.create({
                code: 'Io',
                message: { key: 'test.injected', fallback: 'injected' },
              }),
            );
            // Streaming members (`log.search`) fail through their stream's completion.
            if (name === 'log' && prop === 'search') {
              return createResultStream(() => Promise.resolve(injected));
            }
            return Promise.resolve(injected);
          }
          // Port members are functions of their port object.
          return (member as (...a: unknown[]) => unknown).apply(target, args);
        };
      },
    });
  }
  // Every key of the engine was copied (ports wrapped), so the shape is unchanged.
  return { engine: wrapped as unknown as ReadEngine & WriteEngine, state };
}

let session: TestSession;
const fs = new InMemoryFileSystem();
const handlers = new Map(localHandlers({ fs }).map((h) => [h.type, h]));

beforeAll(async () => {
  session = await createTestSession({ readModel: data, write: permissiveWrite() });
  fs.seed({ '/repo/.gitignore': 'old\n' });
});
afterAll(async () => {
  await session.dispose();
});

function context(engine: ReadEngine & WriteEngine): CommandContext {
  return {
    session,
    engine,
    signal: new AbortController().signal,
    output: () => undefined,
    progress: () => undefined,
    logger: session.logger,
  };
}

const base = (): ReadEngine & WriteEngine => ({
  ...(session.engine as ReadEngine),
  ...permissiveWrite(),
});

const snap: RepoSnapshot = {
  id: 's',
  worktree: unsafeRepoPath('/repo'),
  head: headRef,
  refs: oid('c'),
  refsMode: 'list',
  indexTree: oid('8'),
  indexCaptured: true,
  backup: oid('d'),
  backupPaths: ['a.txt'],
  at: 0,
  commit: oid('d'),
  warnings: [],
};

const sel = { path: 'a.txt', hunks: [{ index: 0 }] };
const cases: readonly (readonly [CommandKind, unknown])[] = [
  ['stage', { paths: ['a.txt'] }],
  ['unstage', { paths: 'all' }],
  ['stageHunks', { selection: sel }],
  ['unstageHunks', { selection: { path: 'b.txt', hunks: [{ index: 0 }] } }],
  ['applyPatch', { patch: 'P', index: true, worktree: true }],
  [
    'discard',
    { target: { kind: 'paths', paths: 'all' }, staged: true, untracked: true, ignored: true },
  ],
  ['discard', { target: { kind: 'hunks', selection: sel } }],
  ['clean', {}],
  ['revertHunkFromCommit', { oid: headOid, selection: sel, toIndex: true }],
  ['restoreFromCommit', { oid: headOid, paths: ['a.txt'] }],
  ['commit', { message: 'x', amend: true }],
  ['commit.amendMessage', { message: 'x' }],
  ['branch.create', { name: 'new', startPoint: 'origin/main', track: true }],
  ['branch.create', { name: 'feature', force: true }],
  ['branch.delete', { names: ['feature'] }],
  ['branch.delete', { names: ['origin/main'], remote: true }],
  ['branch.rename', { from: 'feature', to: 'renamed' }],
  ['branch.checkout', { target: 'feature', policy: 'autostash' }],
  ['branch.checkout', { target: 'v1', policy: 'force', createBranch: 'fresh' }],
  ['branch.checkout', { target: 'feature', policy: 'refuse' }],
  ['branch.setUpstream', { branch: 'main', upstream: 'origin/main' }],
  ['tag.create', { name: 'v9', message: 'm' }],
  ['tag.delete', { names: ['v1', 'v2'] }],
  ['tag.rename', { from: 'v2', to: 'v3' }],
  ['tag.rename', { from: 'v1', to: 'v4' }],
  ['tag.move', { name: 'v2', target: 'feature' }],
  ['stash.push', { keepIndex: true }],
  ['stash.apply', { index: 1 }],
  ['stash.pop', { index: 1 }],
  ['stash.drop', { indices: [0, 1] }],
  ['stash.applyPaths', { index: 0, paths: ['a.txt'] }],
  ['stash.rename', { index: 1, message: 'renamed' }],
  ['reset', { target: 'feature', mode: 'hard' }],
  ['reset', { target: 'feature', mode: 'soft' }],
  ['revert', { oids: [headOid] }],
  ['revert', { oids: [headOid], noCommit: true }],
  ['worktree.add', { path: '/wt/new', newBranch: 'nb' }],
  ['worktree.add', { path: '/wt/new2', branch: 'feature' }],
  ['worktree.remove', { path: '/wt/one', force: true, deleteBranch: true }],
  ['worktree.lock', { path: '/wt/one', reason: 'r' }],
  ['worktree.unlock', { path: '/wt/one' }],
  ['worktree.prune', {}],
  ['submodule.add', { url: 'u', path: 'vendor/lib', name: 'lib', branch: 'main' }],
  ['submodule.init', { paths: ['other'] }],
  ['submodule.update', { paths: ['vendor/lib'] }],
  ['submodule.remove', { path: 'vendor/lib' }],
  ['ignore.add', { pattern: 'x/y.log', file: 'nested' }],
  ['ignore.stopTracking', { paths: ['a.txt'] }],
  ['hooks.setHooksPath', { path: null }],
  ['hooks.setEnabled', { name: 'pre-commit', enabled: false }],
];

type Phase = (
  h: CommandHandler,
  ctx: CommandContext,
  p: unknown,
  result: unknown,
) => Promise<Result<unknown>>;

const phases: Readonly<Record<'execute' | 'undo' | 'redo', Phase>> = {
  async execute(h, ctx, p) {
    const pre = await h.preconditions(ctx, p);
    if (!pre.ok) return pre;
    return h.execute(ctx, p);
  },
  undo: (h, ctx, p, r) => h.undo?.(ctx, p, snap, r) ?? Promise.resolve(ok(undefined)),
  redo: (h, ctx, p, r) => h.redo?.(ctx, p, snap, r) ?? Promise.resolve(ok(undefined)),
};

/** Runs `phase` with a failure at every call position; returns how many positions were tried. */
async function inject(
  h: CommandHandler,
  p: unknown,
  result: unknown,
  phase: Phase,
): Promise<number> {
  for (let n = 0; n < 200; n++) {
    const { engine, state } = faulty(base(), n);
    let r: Result<unknown>;
    try {
      r = await phase(h, context(engine), p, result);
    } catch (e: unknown) {
      throw new Error(`${h.type}: threw with a failure at call ${String(n)}: ${String(e)}`);
    }
    if (!state.failed) return n;
    if (!r.ok) expect(r.error.code, `${h.type} call ${String(n)}`).not.toBe('Internal');
    // Steps stop at the failure, except best-effort clean-ups that run without the caller's
    // signal (amendMessage puts the index back; autostash puts the changes back; a failed bulk
    // branch or stash delete restores what it already deleted).
    const rollsBack = [
      'commit.amendMessage',
      'branch.checkout',
      'branch.delete',
      'stash.drop',
      'tag.delete',
      'tag.rename',
    ];
    if (!r.ok && r.error.code === 'Io' && !rollsBack.includes(h.type)) {
      expect(state.afterFailure, `${h.type}: calls after the failure at ${String(n)}`).toBe(0);
    }
  }
  throw new Error(`${h.type}: too many port calls`);
}

describe('fault injection', () => {
  it.each(cases.map(([k, p], i) => [`${k} #${String(i)}`, k, p] as const))(
    '%s',
    async (_label, kind, raw) => {
      const h = handlers.get(kind);
      if (h === undefined) throw new Error(kind);
      const p = h.schema.parse(raw);
      const clean = await phases.execute(h, context(base()), p, undefined);
      const calls = await inject(h, p, undefined, phases.execute);
      // `ignore.add` edits files only (no engine port).
      if (kind !== 'ignore.add') expect(calls, kind).toBeGreaterThan(0);
      if (!clean.ok) return;
      await inject(h, p, clean.value, phases.undo);
      await inject(h, p, clean.value, phases.redo);
    },
  );
});
